//! 批量归档采集（note / user / search）与去水印媒体下载。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use xhsctl_core::api::{
    MAX_ITEMS_LIMIT, PcApi, SearchNoteParams, no_water_img_url, parse_note_url,
};
use xhsctl_core::calendar::datetime_from_ms;
use xhsctl_core::download::{DownloadLimits, download_media_to_dir_with};
use xhsctl_core::error::CtlError;
use xhsctl_core::model::{
    dedupe_note_items, extract_note_summary, extract_xhscdn_urls, note_item_id, note_item_title,
    note_item_user, note_item_xsec_token, sanitize_segment,
};
use xhsctl_core::session::now_ms;
use xhsctl_core::xlsx::{Cell, Sheet, Workbook};

use super::analytics::csv_field;
use super::args::CollectAction;
use super::auth::{api_err, ensure_success, load_api, log};
use super::browse::{
    XsecTokenCache, ensure_collected, ensure_note_token, normalize_user_ref, resolve_note_ref,
    write_text_file,
};

pub(crate) async fn cmd_collect(action: CollectAction) -> Result<(Value, Value), CtlError> {
    match action {
        CollectAction::Note {
            note,
            out,
            with_media,
            xlsx,
            xsec_token,
            xsec_source,
        } => {
            collect_note(
                &note,
                &out,
                with_media,
                xlsx,
                xsec_token.as_deref(),
                xsec_source.as_deref(),
            )
            .await
        }
        CollectAction::User {
            url,
            out,
            limit,
            with_media,
            xlsx,
            no_detail,
        } => {
            if no_detail && with_media {
                return Err(CtlError::usage("--no-detail 与 --with-media 不能同时使用"));
            }
            collect_user(
                &url,
                &out,
                limit.unwrap_or(20).clamp(1, MAX_ITEMS_LIMIT),
                with_media,
                xlsx,
                !no_detail,
            )
            .await
        }
        CollectAction::Search {
            keyword,
            out,
            limit,
            with_media,
            xlsx,
            no_detail,
            sort,
            note_time,
            note_type,
        } => {
            if no_detail && with_media {
                return Err(CtlError::usage("--no-detail 与 --with-media 不能同时使用"));
            }
            collect_search(
                &keyword,
                &out,
                limit.clamp(1, MAX_ITEMS_LIMIT),
                with_media,
                xlsx,
                !no_detail,
                sort,
                note_time,
                note_type,
            )
            .await
        }
    }
}

pub(crate) async fn collect_note(
    note: &str,
    out: &str,
    with_media: bool,
    xlsx: bool,
    xsec_token: Option<&str>,
    xsec_source: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let (note_id, token, _source) = resolve_note_ref(note, xsec_token, xsec_source).await?;
    let item = json!({"id": note_id, "xsec_token": token});
    let mut api = load_api()?;
    let root = Path::new(out);
    let (rows, csv_path, xlsx_path) = collect_items(
        &mut api,
        &[item],
        root,
        with_media,
        true,
        xlsx,
        "notes.csv",
        None,
    )
    .await?;
    let count = rows.len();
    Ok((
        json!({
            "kind": "note",
            "out": root.display().to_string(),
            "csv": csv_path.display().to_string(),
            "xlsx": xlsx_path.map(|path| path.display().to_string()),
            "items": rows,
        }),
        json!({"count": count}),
    ))
}

pub(crate) async fn collect_user(
    url: &str,
    out: &str,
    max: usize,
    with_media: bool,
    xlsx: bool,
    fetch_detail: bool,
) -> Result<(Value, Value), CtlError> {
    let url = normalize_user_ref(url);
    let (user_id, _) = parse_note_url(&url);
    if user_id.is_empty() {
        return Err(CtlError::usage(
            "无法从链接解析 user_id（可传主页链接、分享文案或 user_id）",
        ));
    }
    let mut api = load_api()?;
    let info = api.get_user_info(&user_id).await.map_err(api_err)?;
    ensure_success(&info)?;
    let nickname = info
        .data()
        .get("basic_info")
        .and_then(|basic| basic.get("nickname"))
        .or_else(|| {
            info.data()
                .get("user")
                .unwrap_or(info.data())
                .get("nickname")
        })
        .or_else(|| info.data().get("nickname"))
        .and_then(Value::as_str)
        .unwrap_or("user")
        .to_owned();
    api.aggregate_limits.max_items = max;
    let collected = api.get_user_all_notes(&url).await.map_err(api_err)?;
    ensure_collected(&collected)?;
    let truncated = collected.truncated;
    let items: Vec<Value> = collected.items.into_iter().take(max).collect();
    let root = Path::new(out);
    let (rows, csv_path, xlsx_path) = collect_items(
        &mut api,
        &items,
        root,
        with_media,
        fetch_detail,
        xlsx,
        "notes.csv",
        Some((&user_id, &nickname)),
    )
    .await?;
    let count = rows.len();
    Ok((
        json!({
            "kind": "user",
            "user_id": user_id,
            "user_name": nickname,
            "out": root.display().to_string(),
            "csv": csv_path.display().to_string(),
            "xlsx": xlsx_path.map(|path| path.display().to_string()),
            "items": rows,
        }),
        json!({"count": count, "truncated": truncated}),
    ))
}

#[expect(
    clippy::too_many_arguments,
    reason = "批量采集搜索参数（媒体/表格/详情/排序/时间/类型）集中传递"
)]
pub(crate) async fn collect_search(
    keyword: &str,
    out: &str,
    max: usize,
    with_media: bool,
    xlsx: bool,
    fetch_detail: bool,
    sort: i64,
    note_time: i64,
    note_type: i64,
) -> Result<(Value, Value), CtlError> {
    let sort = sort.clamp(0, 4);
    let note_time = note_time.clamp(0, 3);
    let note_type = note_type.clamp(0, 2);
    let params = SearchNoteParams {
        sort_type_choice: sort,
        note_time,
        note_type,
        ..SearchNoteParams::new(keyword)
    };
    let mut api = load_api()?;
    let collected = api.search_some_note(&params, max).await.map_err(api_err)?;
    ensure_collected(&collected)?;
    let truncated = collected.truncated;
    let items = dedupe_note_items(&collected.items);
    let root = Path::new(out);
    let (rows, csv_path, xlsx_path) = collect_items(
        &mut api,
        &items,
        root,
        with_media,
        fetch_detail,
        xlsx,
        "notes.csv",
        None,
    )
    .await?;
    let count = rows.len();
    Ok((
        json!({
            "kind": "search",
            "keyword": keyword,
            "filters": {"sort": sort, "note_time": note_time, "note_type": note_type},
            "out": root.display().to_string(),
            "csv": csv_path.display().to_string(),
            "xlsx": xlsx_path.map(|path| path.display().to_string()),
            "items": rows,
        }),
        json!({"count": count, "truncated": truncated}),
    ))
}

#[expect(
    clippy::too_many_lines,
    reason = "采集单条笔记的落盘流程集中在一处便于核对输出结构"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "采集选项（媒体/详情/表格/CSV 名/作者回退）集中传递"
)]
pub(crate) async fn collect_items(
    api: &mut PcApi,
    items: &[Value],
    root: &Path,
    with_media: bool,
    fetch_detail: bool,
    xlsx: bool,
    csv_name: &str,
    fallback: Option<(&str, &str)>,
) -> Result<(Vec<Value>, PathBuf, Option<PathBuf>), CtlError> {
    std::fs::create_dir_all(root)
        .map_err(|err| CtlError::failure(format!("创建输出目录失败: {err}")))?;
    let mut rows = Vec::new();
    let mut limiter = api.rate_limiter.clone();
    let budget = api.budget_store.clone();
    // 循环内每条笔记都可能回退查本地 token：数据库与索引只加载一次
    let mut token_cache = XsecTokenCache::new();
    for item in items {
        let note_id = note_item_id(item);
        let mut title = note_item_title(item);
        let (mut user_id, mut user_name) = note_item_user(item);
        if let Some((fallback_id, fallback_name)) = fallback {
            if user_id.is_empty() {
                user_id = fallback_id.to_owned();
            }
            if user_name.is_empty() {
                user_name = fallback_name.to_owned();
            }
        }
        let token = {
            let token = note_item_xsec_token(item);
            if token.is_empty() {
                token_cache.token(&note_id).unwrap_or_default()
            } else {
                token
            }
        };
        let mut detail_value = Value::Null;
        let mut detail_error: Option<String> = None;
        if fetch_detail && !note_id.is_empty() {
            match api.get_note_info(&note_id, &token, "pc_search").await {
                Ok(result) if result.success => detail_value = result.data().clone(),
                Ok(result) => detail_error = Some(result.msg),
                Err(err) => return Err(api_err(err)),
            }
        }
        let summary = extract_note_summary(&detail_value)
            .or_else(|| extract_note_summary(&json!({"items": [item]})));
        if let Some(detail) = &summary {
            if title.is_empty() {
                title.clone_from(&detail.title);
            }
            if user_id.is_empty() {
                user_id.clone_from(&detail.user_id);
            }
            if user_name.is_empty() {
                user_name.clone_from(&detail.user_name);
            }
        }
        let (liked, collected_count, comment, share) = summary
            .as_ref()
            .map_or((0, 0, 0, 0), |s| (s.liked, s.collected, s.comment, s.share));
        let user_dir = root.join(format!(
            "{}_{}",
            sanitize_segment(&user_name, "user", 40),
            sanitize_segment(&user_id, "id", 40)
        ));
        let note_dir = user_dir.join(format!(
            "{}_{}",
            sanitize_segment(&title, "note", 60),
            sanitize_segment(&note_id, "id", 40)
        ));
        std::fs::create_dir_all(&note_dir)
            .map_err(|err| CtlError::failure(format!("创建笔记目录失败: {err}")))?;
        let link = if note_id.is_empty() {
            String::new()
        } else if token.is_empty() {
            format!("https://www.xiaohongshu.com/explore/{note_id}")
        } else {
            format!(
                "https://www.xiaohongshu.com/explore/{note_id}?xsec_token={token}&xsec_source=pc_search"
            )
        };
        let media_urls = extract_xhscdn_urls(&detail_value);
        let mut media_saved: Vec<String> = Vec::new();
        if with_media && !media_urls.is_empty() {
            let media_dir = note_dir.join("media");
            let media: Vec<String> = media_urls
                .iter()
                .map(|url| {
                    if url.contains(".mp4") {
                        url.clone()
                    } else {
                        no_water_img_url(url)
                    }
                })
                .collect();
            match download_media_to_dir_with(
                &media,
                &media_dir,
                &DownloadLimits::default(),
                &mut limiter,
                budget.as_ref(),
            )
            .await
            {
                Ok(saved) => {
                    media_saved = saved.iter().map(|p| p.display().to_string()).collect();
                }
                Err(err) => detail_error = Some(format!("媒体下载失败: {err}")),
            }
        }
        let collected_at = now_ms();
        let info = json!({
            "collected_at": collected_at,
            "note_id": note_id,
            "title": title,
            "user_id": user_id,
            "user_name": user_name,
            "link": link,
            "item": item,
            "detail": detail_value,
            "detail_error": detail_error,
            "media_urls": media_urls,
            "media_saved": media_saved,
        });
        write_text_file(
            note_dir.join("info.json"),
            serde_json::to_string_pretty(&info).unwrap_or_default(),
            "写 info.json ",
        )?;
        let desc = detail_value
            .pointer("/items/0/note_card/desc")
            .or_else(|| item.pointer("/note_card/desc"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let tags: Vec<String> = detail_value
            .pointer("/items/0/note_card/tag_list")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|tag| tag.get("name").and_then(Value::as_str))
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let media_lines = if media_urls.is_empty() {
            "- (无)".to_owned()
        } else {
            media_urls
                .iter()
                .map(|url| format!("- {url}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let collected_text = datetime_from_ms(collected_at);
        let detail_txt = format!(
            "标题: {title}\n笔记ID: {note_id}\n作者: {user_name} ({user_id})\n链接: {link}\n采集时间: {collected_text} ({collected_at})\n互动: 点赞 {liked} / 收藏 {collected_count} / 评论 {comment} / 分享 {share}\n话题: {}\n媒体:\n{media_lines}\n正文:\n{desc}\n",
            tags.join(", ")
        );
        write_text_file(note_dir.join("detail.txt"), detail_txt, "写 detail.txt ")?;
        let display_title = if title.is_empty() {
            "(无标题)"
        } else {
            &title
        };
        let desc_text = if desc.is_empty() { "(无正文)" } else { desc };
        let tags_text = if tags.is_empty() {
            "(无)".to_owned()
        } else {
            tags.join(", ")
        };
        let archive_md = format!(
            "# {display_title}\n\n- 笔记ID: {note_id}\n- 作者: {user_name} ({user_id})\n- 链接: {link}\n- 采集时间: {collected_text}\n- 互动: 点赞 {liked} · 收藏 {collected_count} · 评论 {comment} · 分享 {share}\n- 话题: {tags_text}\n\n## 正文\n\n{desc_text}\n\n## 媒体\n\n{media_lines}\n"
        );
        write_text_file(note_dir.join("note.md"), archive_md, "写 note.md ")?;
        rows.push(json!({
            "note_id": note_id,
            "title": title,
            "user_id": user_id,
            "user_name": user_name,
            "liked": liked,
            "collected": collected_count,
            "comment": comment,
            "share": share,
            "link": link,
            "dir": note_dir.display().to_string(),
        }));
    }
    let csv_path = root.join(csv_name);
    let mut csv =
        String::from("note_id,title,user_id,user_name,liked,collected,comment,share,link,dir\n");
    for row in &rows {
        let _ = writeln!(
            csv,
            "{},{},{},{},{},{},{},{},{},{}",
            csv_field(row["note_id"].as_str().unwrap_or_default()),
            csv_field(row["title"].as_str().unwrap_or_default()),
            csv_field(row["user_id"].as_str().unwrap_or_default()),
            csv_field(row["user_name"].as_str().unwrap_or_default()),
            row["liked"].as_i64().unwrap_or(0),
            row["collected"].as_i64().unwrap_or(0),
            row["comment"].as_i64().unwrap_or(0),
            row["share"].as_i64().unwrap_or(0),
            csv_field(row["link"].as_str().unwrap_or_default()),
            csv_field(row["dir"].as_str().unwrap_or_default()),
        );
    }
    write_text_file(&csv_path, csv, "写 CSV ")?;
    let xlsx_path = if xlsx {
        let path = root.join(Path::new(csv_name).with_extension("xlsx"));
        let mut sheet = Sheet::new("Notes");
        sheet.push_row(vec![
            "note_id".into(),
            "title".into(),
            "user_id".into(),
            "user_name".into(),
            "liked".into(),
            "collected".into(),
            "comment".into(),
            "share".into(),
            "link".into(),
            "dir".into(),
        ]);
        for row in &rows {
            sheet.push_row(vec![
                Cell::from(row["note_id"].as_str().unwrap_or_default()),
                Cell::from(row["title"].as_str().unwrap_or_default()),
                Cell::from(row["user_id"].as_str().unwrap_or_default()),
                Cell::from(row["user_name"].as_str().unwrap_or_default()),
                Cell::Int(row["liked"].as_i64().unwrap_or(0)),
                Cell::Int(row["collected"].as_i64().unwrap_or(0)),
                Cell::Int(row["comment"].as_i64().unwrap_or(0)),
                Cell::Int(row["share"].as_i64().unwrap_or(0)),
                Cell::from(row["link"].as_str().unwrap_or_default()),
                Cell::from(row["dir"].as_str().unwrap_or_default()),
            ]);
        }
        write_text_file(
            &path,
            Workbook::new().with_sheet(sheet).to_bytes(),
            "写 XLSX ",
        )?;
        Some(path)
    } else {
        None
    };
    Ok((rows, csv_path, xlsx_path))
}

pub(crate) async fn cmd_download(
    url: &str,
    out: &str,
    xsec_token: Option<&str>,
    xsec_source: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let (note_id, token, source) = resolve_note_ref(url, xsec_token, xsec_source).await?;
    let mut api = load_api()?;
    let (xsec_token, xsec_source) = ensure_note_token(&mut api, &note_id, token, source).await?;
    let result = api
        .get_note_info(&note_id, &xsec_token, &xsec_source)
        .await
        .map_err(api_err)?;
    ensure_success(&result)?;
    let urls = extract_xhscdn_urls(result.data());
    let mut images: Vec<String> = Vec::new();
    let mut videos: Vec<String> = Vec::new();
    for url in urls {
        if url.contains(".mp4") {
            if !videos.contains(&url) {
                videos.push(url);
            }
        } else {
            let clean = no_water_img_url(&url);
            if !images.contains(&clean) {
                images.push(clean);
            }
        }
    }
    // 视频链接兜底：详情里没有 .mp4 但笔记类型是视频时，取笔记页 og:video
    let is_video_note = result
        .data()
        .pointer("/items/0/note_card/type")
        .and_then(Value::as_str)
        == Some("video")
        || result.data().pointer("/items/0/note_card/video").is_some();
    if videos.is_empty() && is_video_note {
        if let Err(err) = api.rate_limiter.acquire().await {
            return Err(CtlError::rate_limited(err.to_string()));
        }
        if let Some(store) = &api.budget_store {
            store.persist(&api.rate_limiter);
        }
        match xhsctl_core::api::fetch_note_video_url(&note_id).await {
            Ok(url) if !url.is_empty() => videos.push(url),
            Ok(_) => {}
            Err(err) => log(&format!("视频链接兜底（og:video）失败: {err}")),
        }
    }
    let mut media = images.clone();
    media.extend(videos.iter().cloned());
    // 下载复用 API 客户端的限流状态（含风控恢复后的减半）与预算持久化
    let mut limiter = api.rate_limiter.clone();
    let budget = api.budget_store.clone();
    let saved = download_media_to_dir_with(
        &media,
        Path::new(out),
        &DownloadLimits::default(),
        &mut limiter,
        budget.as_ref(),
    )
    .await
    .map_err(CtlError::failure)?;
    let saved_paths: Vec<String> = saved.iter().map(|p| p.display().to_string()).collect();
    Ok((
        json!({
            "note_id": note_id,
            "images": images.len(),
            "videos": videos.len(),
            "saved": saved_paths,
        }),
        json!({"count": saved.len()}),
    ))
}
