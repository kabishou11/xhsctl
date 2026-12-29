//! 直播间监听、评论分析、通知收件箱与私信互动。

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use xhsctl_core::api::{LiveApi, MAX_ITEMS_LIMIT, PcApi, PushClient};
use xhsctl_core::calendar::datetime_from_ms;
use xhsctl_core::error::CtlError;
use xhsctl_core::model::{analyze_comments, extract_note_summary, normalize_comment_rows};
use xhsctl_core::session::now_ms;

use super::analytics::md_cell;
use super::args::{ImAction, LiveAction, NotifyAction};
use super::auth::{api_err, ensure_success, load_api, response_ok, write_audit};
use super::browse::{
    cached_xsec_token, ensure_collected, ensure_data, ensure_note_token, resolve_note_ref,
    write_text_file,
};

pub(crate) async fn cmd_live(action: LiveAction) -> Result<(Value, Value), CtlError> {
    if let LiveAction::Listen {
        room_id,
        seconds,
        max_events,
    } = action
    {
        return cmd_live_listen(&room_id, seconds, max_events).await;
    }
    let mut live = LiveApi { pc: load_api()? };
    let data = match action {
        LiveAction::Categories => live.list_categories().await,
        LiveAction::Square {
            source,
            category,
            pre_source,
            size,
        } => {
            live.square_feed(
                source,
                &category,
                &pre_source,
                size,
                &["jpg", "webp", "avif"],
            )
            .await
        }
        LiveAction::Room { room_id } => live.current_room_info(&room_id, None, "web_live", 1).await,
        LiveAction::Listen { .. } => unreachable!("listen 已在前面处理"),
    }
    .map_err(api_err)?;
    Ok((data, json!({})))
}

pub(crate) fn push_event_kind(event: &Value) -> String {
    if let Some(room) = event
        .get("decoded")
        .and_then(|d| d.get("room"))
        .and_then(Value::as_array)
        && !room.is_empty()
    {
        let kinds: Vec<&str> = room
            .iter()
            .filter_map(|item| item.get("event_type").and_then(Value::as_str))
            .collect();
        if !kinds.is_empty() {
            return kinds.join("+");
        }
        return "room".to_owned();
    }
    if event.get("decoded").and_then(|d| d.get("im")).is_some() {
        return "im".to_owned();
    }
    event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("other")
        .to_owned()
}

pub(crate) async fn cmd_live_listen(
    room_id: &str,
    seconds: u64,
    max_events: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    if room_id.trim().is_empty() {
        return Err(CtlError::usage("room_id 不能为空"));
    }
    let seconds = seconds.clamp(1, 300);
    let max_events = max_events.unwrap_or(200).clamp(1, 500);
    let PcApi { auth, .. } = load_api()?;
    let mut push = PushClient::from_auth_storage(auth, None).map_err(|err| {
        CtlError::failure(format!("直播监听初始化失败: {err}"))
            .with_hint("需要 RWP 登录令牌：重新运行 xhsctl login 扫码登录后再试")
    })?;
    push.connect(Some(room_id))
        .await
        .map_err(|err| CtlError::failure(format!("直播监听连接失败: {err}")))?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut events = Vec::new();
    let mut counts = serde_json::Map::new();
    let mut total_events = 0usize;
    while events.len() < max_events {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        match tokio::time::timeout(remaining, push.next_event()).await {
            Err(_) | Ok(Ok(None)) => break,
            Ok(Ok(Some(event))) => {
                total_events += 1;
                let kind = push_event_kind(&event);
                let next = counts.get(&kind).and_then(Value::as_u64).unwrap_or(0) + 1;
                counts.insert(kind.clone(), json!(next));
                if events.len() < max_events {
                    events.push(json!({
                        "received_at": now_ms(),
                        "kind": kind,
                        "event": event,
                    }));
                }
            }
            Ok(Err(err)) => {
                push.close().await;
                return Err(CtlError::failure(format!("直播监听中断: {err}")));
            }
        }
    }
    push.close().await;
    let count = events.len();
    Ok((
        json!({
            "room_id": room_id,
            "seconds": seconds,
            "read_only": true,
            "total_events": total_events,
            "counts": Value::Object(counts),
            "events": events,
        }),
        json!({"count": count}),
    ))
}

pub(crate) async fn comments_analysis_data(
    note_id: &str,
    xsec_token: &str,
    xsec_source: &str,
    limit: Option<usize>,
    include_items: bool,
) -> Result<(Value, Value), CtlError> {
    if note_id.is_empty() {
        return Err(CtlError::usage("无法从链接解析 note_id"));
    }
    let mut token = if xsec_token.is_empty() {
        cached_xsec_token(note_id).unwrap_or_default()
    } else {
        xsec_token.to_owned()
    };
    let mut source = xsec_source.to_owned();
    let mut api = load_api()?;
    if token.is_empty() {
        (token, source) = ensure_note_token(&mut api, note_id, token, source).await?;
    }
    let xsec_token = token.as_str();
    let xsec_source = source.as_str();
    let detail = api
        .get_note_info(note_id, xsec_token, xsec_source)
        .await
        .map_err(api_err)?;
    ensure_success(&detail)?;
    let author_id = extract_note_summary(detail.data())
        .map(|summary| summary.user_id)
        .unwrap_or_default();
    let max_items = limit.unwrap_or(100).clamp(1, MAX_ITEMS_LIMIT);
    api.aggregate_limits.max_items = max_items;
    let collected = api
        .get_note_all_comment(note_id, xsec_token)
        .await
        .map_err(api_err)?;
    ensure_collected(&collected)?;
    let analysis = analyze_comments(&collected.items, &author_id);
    let count = collected.items.len();
    let rows = include_items.then(|| normalize_comment_rows(&collected.items));
    let mut data = json!({
        "note_id": note_id,
        "author_id": author_id,
        "analysis": analysis,
    });
    if let Some(rows) = rows
        && let Some(map) = data.as_object_mut()
    {
        map.insert("rows".to_owned(), json!(rows));
        map.insert("items".to_owned(), json!(collected.items));
    }
    Ok((
        data,
        json!({"count": count, "limit": max_items, "truncated": collected.truncated}),
    ))
}

pub(crate) fn render_comments_markdown(data: &Value) -> String {
    let note_id = data["note_id"].as_str().unwrap_or("-");
    let author_id = data["author_id"].as_str().unwrap_or("-");
    let analysis = &data["analysis"];
    let mut out = String::new();
    let _ = writeln!(out, "# 评论分析：{note_id}\n");
    let _ = writeln!(out, "- 生成时间: {}", datetime_from_ms(now_ms()));
    let _ = writeln!(out, "- 作者 ID: {author_id}");
    let _ = writeln!(
        out,
        "- 一级评论: {} · 二级回复: {} · 参与用户: {}",
        analysis["top_comments"].as_u64().unwrap_or(0),
        analysis["sub_comments"].as_u64().unwrap_or(0),
        analysis["authors"].as_u64().unwrap_or(0)
    );
    let reply_rate = analysis["author_reply_rate"]
        .as_f64()
        .map_or_else(|| "-".to_owned(), |rate| format!("{:.1}%", rate * 100.0));
    let _ = writeln!(
        out,
        "- 作者回复: {} 条（回复率 {reply_rate}）\n",
        analysis["author_replied"].as_u64().unwrap_or(0)
    );
    let _ = writeln!(out, "## 高频词\n");
    if let Some(words) = analysis["top_words"].as_array() {
        if words.is_empty() {
            let _ = writeln!(out, "（无）");
        } else {
            let list: Vec<String> = words
                .iter()
                .filter_map(|word| {
                    Some(format!(
                        "{}（{}）",
                        word["word"].as_str()?,
                        word["count"].as_u64()?
                    ))
                })
                .collect();
            let _ = writeln!(out, "{}", list.join("、"));
        }
    }
    out.push('\n');
    let pending = analysis["pending_replies"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let _ = writeln!(out, "## 待回复（{}）\n", pending.len());
    if pending.is_empty() {
        let _ = writeln!(out, "（无）");
    } else {
        let _ = writeln!(out, "| 点赞 | 用户 | 内容 | 评论ID |");
        let _ = writeln!(out, "|---|---|---|---|");
        for item in &pending {
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} |",
                item["like_count"],
                md_cell(item["user_name"].as_str().unwrap_or("-")),
                md_cell(item["content"].as_str().unwrap_or_default()),
                item["comment_id"].as_str().unwrap_or("-")
            );
        }
    }
    out
}

pub(crate) async fn cmd_comments(
    url: &str,
    limit: Option<usize>,
    md_out: Option<&str>,
    explicit_token: Option<&str>,
    explicit_source: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let (note_id, xsec_token, xsec_source) =
        resolve_note_ref(url, explicit_token, explicit_source).await?;
    let (mut data, meta) =
        comments_analysis_data(&note_id, &xsec_token, &xsec_source, limit, true).await?;
    if let Some(path) = md_out {
        let markdown = render_comments_markdown(&data);
        write_text_file(path, markdown, "写评论简报")?;
        if let Some(map) = data.as_object_mut() {
            map.insert("md_out".to_owned(), json!(path));
        }
    }
    Ok((data, meta))
}

pub(crate) async fn cmd_sub_comments(
    note: &str,
    comment_id: &str,
    limit: Option<usize>,
    xsec_token: Option<&str>,
    xsec_source: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    if comment_id.trim().is_empty() {
        return Err(CtlError::usage("comment_id 不能为空"));
    }
    let (note_id, xsec_token, _source) = resolve_note_ref(note, xsec_token, xsec_source).await?;
    let max_items = limit.unwrap_or(100).clamp(1, MAX_ITEMS_LIMIT);
    let mut api = load_api()?;
    let mut cursor = String::new();
    let mut items: Vec<Value> = Vec::new();
    let mut truncated = false;
    let mut pages = 0usize;
    let max_pages = 20usize;
    loop {
        if pages >= max_pages {
            truncated = true;
            break;
        }
        let result = api
            .get_note_inner_comment(&note_id, comment_id, &cursor, &xsec_token)
            .await
            .map_err(api_err)?;
        ensure_success(&result)?;
        pages += 1;
        let Some(data) = result.json.get("data") else {
            break;
        };
        let batch = data
            .get("comments")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        items.extend(batch);
        let has_more = data["has_more"].as_bool().unwrap_or(false);
        if items.len() >= max_items {
            if items.len() > max_items || has_more {
                truncated = true;
            }
            items.truncate(max_items);
            break;
        }
        if !has_more {
            break;
        }
        let next = match data.get("cursor") {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        };
        if next.is_empty() {
            break;
        }
        cursor = next;
    }
    let count = items.len();
    Ok((
        json!({"note_id": note_id, "comment_id": comment_id, "items": items}),
        json!({"count": count, "limit": max_items, "truncated": truncated}),
    ))
}

pub(crate) async fn cmd_notify_list(
    kind: &str,
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    let max_items = limit.unwrap_or(50).clamp(1, MAX_ITEMS_LIMIT);
    let mut api = load_api()?;
    api.aggregate_limits.max_items = max_items;
    let collected = match kind {
        "mentions" => api.get_all_metions().await,
        "likes" => api.get_all_likes_and_collects().await,
        _ => api.get_all_new_connections().await,
    }
    .map_err(api_err)?;
    ensure_collected(&collected)?;
    let count = collected.items.len();
    Ok((
        json!({"kind": kind, "items": collected.items}),
        json!({"count": count, "limit": max_items, "truncated": collected.truncated}),
    ))
}

pub(crate) fn extract_value_list(value: &Value, keys: &[&str]) -> Vec<Value> {
    if let Some(map) = value.as_object() {
        for key in keys {
            if let Some(list) = map.get(*key).and_then(Value::as_array) {
                return list.clone();
            }
        }
        if let Some(inner) = map.get("data") {
            if let Some(list) = inner.as_array() {
                return list.clone();
            }
            if let Some(inner_map) = inner.as_object() {
                for key in keys {
                    if let Some(list) = inner_map.get(*key).and_then(Value::as_array) {
                        return list.clone();
                    }
                }
            }
        }
    }
    if let Some(list) = value.as_array() {
        return list.clone();
    }
    Vec::new()
}

pub(crate) fn chat_unread_count(item: &Value) -> i64 {
    for key in [
        "unread",
        "unread_count",
        "unreadCount",
        "unread_num",
        "red_dot",
    ] {
        if let Some(count) = item.get(key).and_then(Value::as_i64) {
            return count;
        }
    }
    0
}

pub(crate) async fn cmd_notify_inbox(limit: Option<usize>) -> Result<(Value, Value), CtlError> {
    let max_items = limit.unwrap_or(20).clamp(1, MAX_ITEMS_LIMIT);
    let mut api = load_api()?;
    let unread = api.get_unread_message().await.map_err(api_err)?;
    ensure_success(&unread)?;
    api.aggregate_limits.max_items = max_items;
    let mentions = api.get_all_metions().await.map_err(api_err)?;
    let likes = api.get_all_likes_and_collects().await.map_err(api_err)?;
    let connections = api.get_all_new_connections().await.map_err(api_err)?;
    let mut pending = Vec::new();
    for item in mentions.items.iter().take(max_items) {
        pending.push(json!({"source": "mention", "item": item}));
    }
    let mut live = LiveApi { pc: load_api()? };
    let im_unread = live.get_unread().await.map_err(api_err)?;
    let im_chats = live.get_chats(100, true, 0, "pc").await.map_err(api_err)?;
    let chat_items = extract_value_list(&im_chats, &["items", "chats", "data"]);
    let unread_chats: Vec<Value> = chat_items
        .into_iter()
        .filter(|item| chat_unread_count(item) > 0)
        .take(max_items)
        .collect();
    for item in &unread_chats {
        pending.push(json!({"source": "im", "item": item}));
    }
    let pending_count = pending.len();
    Ok((
        json!({
            "unread_count": unread.data(),
            "notifications": {
                "mentions": {
                    "count": mentions.items.len(),
                    "truncated": mentions.truncated,
                    "ok": mentions.success,
                    "msg": mentions.msg,
                    "items": mentions.items,
                },
                "likes": {
                    "count": likes.items.len(),
                    "truncated": likes.truncated,
                    "ok": likes.success,
                    "msg": likes.msg,
                    "items": likes.items,
                },
                "connections": {
                    "count": connections.items.len(),
                    "truncated": connections.truncated,
                    "ok": connections.success,
                    "msg": connections.msg,
                    "items": connections.items,
                },
            },
            "im": {
                "unread": im_unread,
                "unread_chats": unread_chats.len(),
                "pending_chats": unread_chats,
            },
            "pending": pending,
            "pending_count": pending_count,
        }),
        json!({"count": pending_count}),
    ))
}

pub(crate) async fn cmd_notify(action: NotifyAction) -> Result<(Value, Value), CtlError> {
    match action {
        NotifyAction::Unread => {
            let mut api = load_api()?;
            Ok((ensure_data(api.get_unread_message().await)?, json!({})))
        }
        NotifyAction::Mentions { limit } => cmd_notify_list("mentions", limit).await,
        NotifyAction::Likes { limit } => cmd_notify_list("likes", limit).await,
        NotifyAction::Connections { limit } => cmd_notify_list("connections", limit).await,
        NotifyAction::Inbox { limit } => cmd_notify_inbox(limit).await,
    }
}

pub(crate) fn normalize_im_items(data: Value, keys: &[&str]) -> Value {
    let mut data = data;
    let rename = |map: &mut serde_json::Map<String, Value>| {
        if map.contains_key("items") {
            return;
        }
        for key in keys {
            if map.contains_key(*key) {
                if let Some(value) = map.shift_remove(*key) {
                    map.insert("items".to_owned(), value);
                }
                break;
            }
        }
    };
    if let Some(map) = data.as_object_mut() {
        rename(map);
        if let Some(inner) = map.get_mut("data").and_then(Value::as_object_mut) {
            rename(inner);
        }
    }
    data
}

pub(crate) async fn cmd_im_inbox(limit: Option<usize>) -> Result<(Value, Value), CtlError> {
    let max_items = limit.unwrap_or(20).clamp(1, MAX_ITEMS_LIMIT);
    let mut live = LiveApi { pc: load_api()? };
    let unread = live.get_unread().await.map_err(api_err)?;
    let chats = live.get_chats(100, true, 0, "pc").await.map_err(api_err)?;
    let chat_items = extract_value_list(&chats, &["items", "chats", "data"]);
    let mut pending: Vec<Value> = chat_items
        .into_iter()
        .filter(|item| chat_unread_count(item) > 0)
        .collect();
    pending.truncate(max_items);
    let count = pending.len();
    Ok((
        json!({
            "unread": normalize_im_items(unread, &["chats", "messages", "list", "items"]),
            "pending": pending,
            "pending_count": count,
        }),
        json!({"count": count}),
    ))
}

pub(crate) async fn cmd_im(action: ImAction) -> Result<(Value, Value), CtlError> {
    if let ImAction::Send {
        receiver,
        content,
        yes,
    } = action
    {
        if !yes {
            return Err(CtlError::write_blocked(
                "发送私信是写操作：加上 --yes 才会发送（单次执行并写入审计）",
            ));
        }
        let audit_args =
            json!({"receiver": receiver, "content_len": content.chars().count()}).to_string();
        write_audit("im_send", &receiver, &audit_args, "attempt", "short_link")?;
        let mut live = match load_api() {
            Ok(api) => LiveApi { pc: api },
            Err(err) => {
                let _ = write_audit("im_send", &receiver, &audit_args, "blocked", err.message());
                return Err(err);
            }
        };
        let result = match live
            .send_short_link_message(&receiver, Some(&content), 1)
            .await
        {
            Ok(result) => result,
            Err(err) => {
                let detail = err.to_string();
                let _ = write_audit("im_send", &receiver, &audit_args, "failed", &detail);
                return Err(api_err(err));
            }
        };
        let ok = response_ok(&result);
        let detail = result
            .get("msg")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or(if ok {
                "short_link"
            } else {
                "short_link failed"
            });
        write_audit(
            "im_send",
            &receiver,
            &audit_args,
            if ok { "success" } else { "failed" },
            detail,
        )?;
        if !ok {
            return Err(CtlError::failure(format!("私信发送返回失败: {result}")));
        }
        return Ok((result, json!({})));
    }
    if let ImAction::Inbox { limit } = action {
        return cmd_im_inbox(limit).await;
    }
    let mut live = LiveApi { pc: load_api()? };
    let data = match action {
        ImAction::Chats { limit, page } => live
            .get_chats(limit, true, page, "pc")
            .await
            .map(|data| normalize_im_items(data, &["chats", "items"])),
        ImAction::History { user_id, limit } => live
            .get_message_history(&user_id, 0, 0, limit)
            .await
            .map(|data| normalize_im_items(data, &["messages", "items"])),
        ImAction::Unread => live
            .get_unread()
            .await
            .map(|data| normalize_im_items(data, &["chats", "messages", "list", "items"])),
        ImAction::Following { page, size } => live
            .get_following(page, size)
            .await
            .map(|data| normalize_im_items(data, &["users", "list", "items"])),
        ImAction::Inbox { .. } | ImAction::Send { .. } => unreachable!("已在前面处理"),
    }
    .map_err(api_err)?;
    let count = data
        .get("items")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    Ok((data, json!({"count": count})))
}
