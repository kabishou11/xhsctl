//! 创作者平台（Creator）：登录、资料、官方数据统计、发布、重试与素材库。

use std::path::Path;

use serde_json::{Value, json};

use xhsctl_core::api::{
    CreatorApi, CreatorLoginClient, CreatorLoginError, CreatorProfile, CreatorUserInfo,
    MAX_ITEMS_LIMIT, PostNoteInput, UploadMediaResult,
};
use xhsctl_core::creator_analytics::{
    normalize_creator_note_analytics, normalize_creator_note_detail, normalize_creator_profile,
    normalize_creator_stats, parse_creator_note_id,
};
use xhsctl_core::db::{Db, MetricPoint, NewPublish, TrackedNote};
use xhsctl_core::error::CtlError;
use xhsctl_core::http::HostCookieStore;
use xhsctl_core::http::cookies::cookie_header;
use xhsctl_core::model::sanitize_segment;
use xhsctl_core::publish_check::{ImageInfo, PublishCheckInput, VideoInfo, check_publish};
use xhsctl_core::session::now_ms;
use xhsctl_core::store::{BudgetStore, CreatorSessionStore, SavedCreatorSession};
use xhsctl_core::vm::WebsectigaVm;

use super::analytics::{asset_list_data, publish_history_data};
use super::args::{AssetAction, CreatorAction};
use super::auth::{
    api_err, check_risk_guard, ensure_success, log, read_code_from_stdin, render_qr_half_blocks,
    store_err, test_endpoints_override, write_audit, write_qr_image,
};
use super::browse::{db_err, ensure_data, open_db, write_text_file};
use crate::mcp_share_limiter;

pub(crate) fn creator_login_err(err: CreatorLoginError) -> CtlError {
    match err {
        CreatorLoginError::Core(api) => api_err(api),
        other => CtlError::failure(other.to_string()),
    }
}

/// 解析发布参数：`--from-topic` 带入选题关键词/结论，并推导关联 `topic_id`。
pub(crate) fn resolve_publish_topic(
    title: Option<String>,
    desc: String,
    topic_id: Option<i64>,
    from_topic: Option<i64>,
) -> Result<(String, String, Option<i64>), CtlError> {
    if let (Some(from_id), Some(topic_id)) = (from_topic, topic_id)
        && from_id != topic_id
    {
        return Err(CtlError::usage("--from-topic 与 --topic-id 指向不同选题"));
    }
    let mut title_value = title;
    let mut desc_value = desc;
    let mut effective_topic = topic_id;
    if let Some(from_id) = from_topic {
        let db = open_db()?;
        let Some(topic) = db.get_topic(from_id).map_err(db_err)? else {
            return Err(CtlError::not_found(format!("未找到选题 #{from_id}")));
        };
        if title_value.is_none() {
            title_value = Some(topic.keyword);
        }
        if desc_value.is_empty() {
            desc_value = topic.conclusion;
        }
        if effective_topic.is_none() {
            effective_topic = Some(from_id);
        }
    }
    let Some(title_value) = title_value else {
        return Err(CtlError::usage(
            "需要 --title，或用 --from-topic <id> 从选题库带入标题/正文",
        ));
    };
    Ok((title_value, desc_value, effective_topic))
}

/// Creator 账号资料（CLI 与 MCP 共用）。
pub(crate) async fn creator_profile_data() -> Result<Value, CtlError> {
    let mut api = load_creator_api()?;
    let result = api.get_personal_info().await.map_err(api_err)?;
    ensure_success(&result)?;
    Ok(normalize_creator_profile(result.data()))
}

/// Creator 数据总览（CLI 与 MCP 共用）。
pub(crate) async fn creator_stats_data(period: &str) -> Result<Value, CtlError> {
    let normalized_period = match period {
        "7" => "seven",
        "30" => "thirty",
        other => other,
    };
    let mut api = load_creator_api()?;
    let result = api.get_account_stats().await.map_err(api_err)?;
    ensure_success(&result)?;
    normalize_creator_stats(result.data(), normalized_period).map_err(CtlError::failure)
}

/// Creator 单篇笔记数据详情（CLI 与 MCP 共用）。
pub(crate) async fn creator_note_detail_data(note: &str) -> Result<Value, CtlError> {
    let note_id = parse_creator_note_id(note).ok_or_else(|| {
        CtlError::usage("无法解析 Creator 笔记 ID（传 note_id 或 Creator 笔记详情链接）")
    })?;
    let mut api = load_creator_api()?;
    let result = api
        .get_note_analytics_detail(&note_id)
        .await
        .map_err(api_err)?;
    ensure_success(&result)?;
    let data = result.data();
    Ok(normalize_creator_note_detail(
        &note_id,
        data.get("note_base").unwrap_or(&Value::Null),
        data.get("audience_trend").unwrap_or(&Value::Null),
        data.get("audience_source").unwrap_or(&Value::Null),
        data.get("audience_source_detail").unwrap_or(&Value::Null),
    ))
}

/// Creator 逐篇笔记指标列表（CLI 与 MCP 共用）。
pub(crate) async fn creator_notes_metrics_data(
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    let max_items = limit.unwrap_or(20).clamp(1, MAX_ITEMS_LIMIT);
    let mut api = load_creator_api()?;
    let result = api
        .get_all_note_analytics(max_items)
        .await
        .map_err(api_err)?;
    ensure_success(&result)?;
    let infos = result
        .data()
        .get("note_infos")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let rows = normalize_creator_note_analytics(&infos);
    let total = result.data().get("total").cloned().unwrap_or(Value::Null);
    let truncated = result
        .data()
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let count = rows.len();
    Ok((
        json!({"items": rows, "platform": "creator", "total": total}),
        json!({"count": count, "limit": max_items, "truncated": truncated}),
    ))
}

#[expect(
    clippy::too_many_lines,
    reason = "Creator 子命令集中分派（资料/统计/详情/发布/历史/重试）"
)]
pub(crate) async fn cmd_creator(action: CreatorAction) -> Result<(Value, Value), CtlError> {
    match action {
        CreatorAction::Login {
            phone,
            code,
            zone,
            qr_out,
        } => match phone.as_deref() {
            Some(phone) => {
                if qr_out.is_some() {
                    return Err(CtlError::usage("--qr-out 仅适用于扫码登录"));
                }
                cmd_creator_login_phone(phone, code.as_deref(), &zone).await
            }
            None => cmd_creator_login_qr(qr_out.as_deref()).await,
        },
        CreatorAction::Status => cmd_creator_status(),
        CreatorAction::Logout => {
            CreatorSessionStore::default_location()
                .clear()
                .map_err(store_err)?;
            write_audit(
                "creator_logout",
                "creator",
                "{}",
                "success",
                "creator session cleared",
            )?;
            Ok((json!({"cleared": true, "platform": "creator"}), json!({})))
        }
        CreatorAction::Me => {
            let mut api = load_creator_api()?;
            Ok((ensure_data(api.get_user_info().await)?, json!({})))
        }
        CreatorAction::Profile => Ok((creator_profile_data().await?, json!({}))),
        CreatorAction::Stats { period } => {
            let data = creator_stats_data(&period).await?;
            let count = data["metric_count"].as_u64().unwrap_or(0);
            Ok((data, json!({"count": count, "period": period})))
        }
        CreatorAction::NoteDetail { note } => {
            Ok((creator_note_detail_data(&note).await?, json!({})))
        }
        CreatorAction::Notes {
            tab,
            limit,
            with_metrics,
        } => {
            if with_metrics {
                if tab != 0 {
                    return Err(CtlError::usage("--with-metrics 仅支持 --tab 0（全部笔记）"));
                }
                return creator_notes_metrics_data(limit).await;
            }
            let mut api = load_creator_api()?;
            let result = api.get_all_posted_notes(tab).await.map_err(api_err)?;
            ensure_success(&result)?;
            let mut notes = result
                .data()
                .get("notes")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Some(limit) = limit {
                notes.truncate(limit);
            }
            let count = notes.len();
            Ok((
                json!({"items": notes, "platform": "creator"}),
                json!({"count": count}),
            ))
        }
        CreatorAction::Topics { keyword } => {
            let mut api = load_creator_api()?;
            let result = api.get_topic(&keyword).await.map_err(api_err)?;
            ensure_success(&result)?;
            // 与 MCP `xhs_get_creator_topics` 对齐：统一成 `items`，不再暴露上游 `topic_info_dtos`。
            let items = result
                .data()
                .get("topic_info_dtos")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let count = items.len();
            Ok((json!({"items": items}), json!({"count": count})))
        }
        CreatorAction::Publish {
            title,
            desc,
            topics,
            images,
            asset_ids,
            video,
            location,
            privacy,
            post_time,
            dry_run,
            yes,
            topic_id,
            from_topic,
        } => {
            let (title_value, desc_value, effective_topic) =
                resolve_publish_topic(title, desc, topic_id, from_topic)?;
            cmd_creator_publish(
                &title_value,
                &desc_value,
                topics.as_deref(),
                &images,
                &asset_ids,
                video.as_deref(),
                location.as_deref(),
                privacy,
                post_time.as_deref(),
                dry_run,
                yes,
                effective_topic,
            )
            .await
        }
        CreatorAction::History { limit } => publish_history_data(limit),
        CreatorAction::Retry { history_id, yes } => cmd_creator_retry(history_id, yes).await,
    }
}

pub(crate) fn persist_creator_session(
    client: &CreatorLoginClient,
    info: &CreatorUserInfo,
    login_source: &str,
) -> Result<(Value, Value), CtlError> {
    let profile = client.profile();
    let saved = SavedCreatorSession {
        cookies: cookie_header(&profile.cookies),
        host_cookies: client.cookie_store().host_cookies_snapshot(),
        host_cookie_order: client.cookie_store().order_state(),
        local_storage: profile.local_storage.clone(),
        session_storage: profile.session_storage.clone(),
        dsl: profile.dsl.clone(),
        ds_program: profile.ds_program.clone(),
        user_name: info
            .data
            .get("userName")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        red_id: info
            .data
            .get("redId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        login_source: login_source.to_owned(),
    };
    CreatorSessionStore::default_location()
        .save(&saved)
        .map_err(store_err)?;
    Ok((
        json!({
            "logged_in": true,
            "platform": "creator",
            "login_source": login_source,
            "user_name": saved.user_name,
            "red_id": saved.red_id,
        }),
        json!({}),
    ))
}

pub(crate) async fn cmd_creator_login_phone(
    phone: &str,
    code: Option<&str>,
    zone: &str,
) -> Result<(Value, Value), CtlError> {
    let mut client = CreatorLoginClient::new().map_err(creator_login_err)?;
    let vm = WebsectigaVm::new();
    log("[1/4] 正在初始化 Creator 匿名设备并完成安全引导...");
    client
        .prepare_login_session(&vm)
        .await
        .map_err(creator_login_err)?;
    client
        .complete_security(&vm)
        .await
        .map_err(creator_login_err)?;
    let code = if let Some(code) = code {
        code.to_owned()
    } else {
        log("[2/4] 正在发送手机验证码...");
        let (sent, message) = client
            .send_phone_code(phone, zone)
            .await
            .map_err(creator_login_err)?;
        if !sent {
            return Err(CtlError::failure(format!("发送验证码失败: {message}")));
        }
        read_code_from_stdin()?
    };
    log("[3/4] 正在校验验证码并换取会话...");
    let (ok, message) = client
        .login_by_phone(phone, &code, zone)
        .await
        .map_err(creator_login_err)?;
    if !ok {
        return Err(CtlError::failure(format!("手机号登录失败: {message}")));
    }
    log("[4/4] 正在验证 Creator 会话...");
    let info = client.get_user_info().await.map_err(creator_login_err)?;
    if !info.success {
        return Err(CtlError::failure(
            "Creator user/info 验收失败，不能判定为登录成功",
        ));
    }
    persist_creator_session(&client, &info, "phone")
}

pub(crate) async fn cmd_creator_login_qr(
    qr_out: Option<&Path>,
) -> Result<(Value, Value), CtlError> {
    let mut client = CreatorLoginClient::new().map_err(creator_login_err)?;
    let vm = WebsectigaVm::new();
    log("[1/5] 正在初始化 Creator 匿名设备并完成安全引导...");
    let cookies = client
        .qrcode_login(&vm, &mut |qr| {
            log("[3/5] 请使用小红书 App 扫描以下二维码：");
            // log_qr 内部还会打印同句提示，Creator 步骤行保留在前、其余复用同一实现；
            // 这里直接走 log_qr 的渲染/落盘部分，避免重复渲染两遍。
            if let Some(rendered) = render_qr_half_blocks(&qr.qr_url) {
                eprint!("{rendered}");
            }
            log(&qr.qr_url);
            if let Some(path) = qr_out {
                match write_qr_image(&qr.qr_url, path) {
                    Ok(()) => log(&format!("二维码图片已写入: {}", path.display())),
                    Err(err) => log(&format!(
                        "警告：二维码图片写入失败（{err}），请改用终端二维码或上方链接扫码"
                    )),
                }
            }
            log("[4/5] 等待扫码和手机确认...");
        })
        .await
        .map_err(creator_login_err)?;
    if cookies.is_none() {
        return Err(CtlError::failure(
            "Creator 登录未完成（二维码未确认或安全引导失败）",
        ));
    }
    log("[5/5] 正在验证 Creator 会话...");
    let info = client.get_user_info().await.map_err(creator_login_err)?;
    if !info.success {
        return Err(CtlError::failure(
            "Creator user/info 验收失败，不能判定为登录成功",
        ));
    }
    persist_creator_session(&client, &info, "qrcode")
}

pub(crate) fn cmd_creator_status() -> Result<(Value, Value), CtlError> {
    let store = CreatorSessionStore::default_location();
    let saved = store.load().map_err(store_err)?;
    match saved {
        Some(session) => Ok((
            json!({
                "logged_in": true,
                "platform": "creator",
                "user_name": session.user_name,
                "red_id": session.red_id,
                "login_source": session.login_source,
                "has_ds_program": !session.ds_program.is_empty(),
                "session_file": store.path().display().to_string(),
            }),
            json!({}),
        )),
        None => Ok((
            json!({
                "logged_in": false,
                "platform": "creator",
                "session_file": store.path().display().to_string(),
            }),
            json!({}),
        )),
    }
}

pub(crate) fn load_creator_api() -> Result<CreatorApi, CtlError> {
    let store = CreatorSessionStore::default_location();
    let Some(saved) = store.load().map_err(store_err)? else {
        return Err(
            CtlError::not_logged_in("尚未登录 Creator：本地没有 Creator 会话")
                .with_hint("运行 xhsctl creator login 扫码登录"),
        );
    };
    let risk = check_risk_guard()?;
    let mut profile =
        CreatorProfile::new(&saved.cookies).map_err(|err| CtlError::failure(err.to_string()))?;
    profile.dsl.clone_from(&saved.dsl);
    profile.ds_program.clone_from(&saved.ds_program);
    profile.local_storage.clone_from(&saved.local_storage);
    profile.session_storage.clone_from(&saved.session_storage);
    let cookie_store = HostCookieStore::from_state(&saved.host_cookies, &saved.host_cookie_order);
    let session_path = CreatorSessionStore::default_location().path().to_path_buf();
    let mut api = CreatorApi::new(profile)
        .map(|api| {
            api.with_cookie_store(cookie_store)
                .with_budget_store(BudgetStore::default_location())
                .with_session_path(session_path)
        })
        .map_err(api_err)?;
    if let Some(endpoints) = test_endpoints_override() {
        api.endpoints = endpoints;
    }
    if risk.rate_halved {
        api.rate_limiter.halve();
    }
    api.rate_limiter = mcp_share_limiter(api.rate_limiter.clone());
    Ok(api)
}

pub(crate) fn uploads_json(results: &[xhsctl_core::api::UploadMediaResult]) -> String {
    let items: Vec<Value> = results
        .iter()
        .map(|upload| {
            json!({
                "file_id": upload.file_id,
                "width": upload.width,
                "height": upload.height,
                "file_size": upload.file_size,
                "mime_type": upload.mime_type,
                "video_id": upload.video_id,
            })
        })
        .collect();
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_owned())
}

pub(crate) fn extract_note_id(json: &Value) -> String {
    const POINTERS: &[&str] = &[
        "/data/note_id",
        "/data/id",
        "/data/noteId",
        "/note_id",
        "/data/note/id",
    ];
    for pointer in POINTERS {
        if let Some(id) = json
            .pointer(pointer)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            return id.to_owned();
        }
    }
    String::new()
}

/// 可见范围是「仅自己可见」时的提醒：不会进入推荐/搜索，发布后需在 App 手动改公开。
pub(crate) fn privacy_warning(privacy: i64) -> Option<&'static str> {
    (privacy == 1)
        .then_some("仅自己可见：发布后不会进入推荐/搜索，需在 App 手动改为公开才会获得曝光")
}

#[expect(
    clippy::too_many_arguments,
    reason = "CLI 发布参数与上游 noteInfo 字段一一对应"
)]
#[expect(
    clippy::too_many_lines,
    reason = "发布预览/检查/历史/提交路径集中在一处"
)]
pub(crate) async fn cmd_creator_publish(
    title: &str,
    desc: &str,
    topics_csv: Option<&str>,
    images: &[String],
    asset_ids: &[i64],
    video: Option<&str>,
    location: Option<&str>,
    privacy: i64,
    post_time: Option<&str>,
    dry_run: bool,
    yes: bool,
    topic_id: Option<i64>,
) -> Result<(Value, Value), CtlError> {
    if !(0..=2).contains(&privacy) {
        return Err(CtlError::usage(
            "privacy 只能是 0（公开）/ 1（仅自己）/ 2（互关）",
        ));
    }
    if let Some(topic_id) = topic_id {
        let db = open_db()?;
        if db.get_topic(topic_id).map_err(db_err)?.is_none() {
            return Err(CtlError::not_found(format!("未找到选题 #{topic_id}")));
        }
    }
    let mut image_paths: Vec<String> = images.to_vec();
    let mut used_asset_ids: Vec<i64> = Vec::new();
    if !asset_ids.is_empty() {
        let db = open_db()?;
        for id in asset_ids {
            let Some(asset) = db.get_asset(*id).map_err(db_err)? else {
                return Err(CtlError::not_found(format!("未找到素材 #{id}")));
            };
            if asset.kind != "image" {
                return Err(CtlError::usage(format!(
                    "素材 #{id} 类型是 {}，只能作为图片复用；视频请用 --video",
                    asset.kind
                )));
            }
            image_paths.push(asset.path);
            used_asset_ids.push(*id);
        }
    }
    if video.is_none() && image_paths.is_empty() {
        return Err(CtlError::usage(
            "至少需要 --images（图文）或 --video（视频）之一",
        ));
    }
    if video.is_some() && !image_paths.is_empty() {
        return Err(CtlError::usage("--video 与 --images 不能同时使用"));
    }
    let topics: Vec<String> = topics_csv
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|topic| !topic.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let mut loaded = Vec::with_capacity(image_paths.len());
    let mut preview = Vec::with_capacity(image_paths.len());
    let mut image_infos = Vec::with_capacity(image_paths.len());
    for path in &image_paths {
        let bytes = std::fs::read(path)
            .map_err(|err| CtlError::failure(format!("读取图片失败 {path}: {err}")))?;
        let (width, height) =
            xhsctl_core::api::creator::image_dimensions(&bytes).ok_or_else(|| {
                CtlError::failure(format!(
                    "图片解析失败（支持 PNG/JPEG/GIF/WEBP/BMP/TIFF）: {path}"
                ))
            })?;
        preview.push(json!({
            "path": path,
            "bytes": bytes.len(),
            "width": width,
            "height": height,
            "mime_type": xhsctl_core::api::creator::image_mime_type(&bytes),
        }));
        image_infos.push(ImageInfo {
            bytes: bytes.len(),
            width,
            height,
        });
        loaded.push(bytes);
    }
    let mut video_bytes: Option<Vec<u8>> = None;
    let mut video_preview = Value::Null;
    let mut video_info: Option<VideoInfo> = None;
    if let Some(path) = video {
        let bytes = std::fs::read(path)
            .map_err(|err| CtlError::failure(format!("读取视频失败 {path}: {err}")))?;
        let (_cover, metadata) = xhsctl_core::api::video::extract_video_cover_and_metadata(&bytes)
            .map_err(|err| CtlError::failure(format!("视频解析失败 {path}: {err}")))?;
        let meta_video = &metadata["video"];
        video_info = Some(VideoInfo {
            bytes: bytes.len(),
            width: meta_video["width"]
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .unwrap_or(0),
            height: meta_video["height"]
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .unwrap_or(0),
            duration_ms: meta_video["duration"].as_i64().unwrap_or(0),
        });
        video_preview = json!({
            "path": path,
            "bytes": bytes.len(),
            "metadata": metadata,
        });
        video_bytes = Some(bytes);
    }
    let now = now_ms();
    let duplicate_info = match Db::open_default() {
        Ok(db) => db
            .find_publish_by_title(title)
            .map_err(db_err)?
            .map(|record| {
                format!(
                    "历史记录 #{}（状态 {}，note_id={}）",
                    record.id,
                    record.status,
                    if record.note_id.is_empty() {
                        "-"
                    } else {
                        &record.note_id
                    }
                )
            }),
        Err(err) => {
            eprintln!("警告: 无法打开本地发布历史做重复检查: {err}");
            None
        }
    };
    let report = check_publish(&PublishCheckInput {
        title,
        desc,
        topics: &topics,
        images: &image_infos,
        video: video_info,
        privacy_type: privacy,
        post_time,
        now_ms: now,
        duplicate: duplicate_info.as_deref(),
    });
    let check_json = report.to_json();
    if dry_run || !yes {
        let note = if yes {
            "dry-run：未发送任何请求，也未上传任何媒体"
        } else if report.ok {
            "预览：检查全部通过；加上 --yes 才会真正发布（写操作只执行一次）"
        } else {
            "预览：存在未通过的检查项（见 checklist）；修正后才能 --yes 发布"
        };
        return Ok((
            json!({
                "dry_run": true,
                "title": title,
                "desc": desc,
                "topics": topics,
                "images": preview,
                "asset_ids": used_asset_ids,
                "video": video_preview,
                "location": location,
                "privacy_type": privacy,
                "privacy_warning": privacy_warning(privacy),
                "post_time": post_time,
                "checklist_ok": report.ok,
                "checklist": check_json,
                "checks": check_json["checks"],
                "topic_id": topic_id,
                "note": note,
            }),
            json!({}),
        ));
    }
    let mut media_paths: Vec<String> = image_paths.clone();
    if let Some(path) = video {
        media_paths.push(path.to_owned());
    }
    let audit_args = json!({
        "title": title,
        "topics": topics,
        "images": image_paths.len(),
        "video": video.is_some(),
        "privacy_type": privacy,
        "asset_ids": used_asset_ids,
        "topic_id": topic_id,
    })
    .to_string();
    if !report.ok {
        let summary = report.failure_summary();
        let _ = write_audit(
            "creator_publish",
            title,
            &audit_args,
            "blocked",
            &format!("发布前检查未通过: {summary}"),
        );
        return Err(
            CtlError::write_blocked(format!("发布前检查未通过：{summary}"))
                .with_hint("按 checklist 修正参数后重新预览，再 --yes 发布"),
        );
    }
    // 写操作审计：先落 attempt（审计失败则不发送），再按结果落 success / failed
    write_audit("creator_publish", title, &audit_args, "attempt", "starting")?;
    let db = open_db()?;
    let topics_json = serde_json::to_string(&topics).unwrap_or_else(|_| "[]".to_owned());
    let media_paths_json = serde_json::to_string(&media_paths).unwrap_or_else(|_| "[]".to_owned());
    let options_json = json!({
        "privacy_type": privacy,
        "location": location,
        "post_time": post_time,
        "topic_id": topic_id,
    })
    .to_string();
    let history_id = db
        .insert_publish(&NewPublish {
            title,
            desc,
            topics: &topics_json,
            media_kind: if video.is_some() { "video" } else { "image" },
            media_count: i64::try_from(media_paths.len()).unwrap_or(0),
            media_paths: &media_paths_json,
            status: "attempt",
            note_id: "",
            error: "",
            uploads: "[]",
            options: &options_json,
            ts: now_ms(),
        })
        .map_err(db_err)?;
    let mut api = match load_creator_api() {
        Ok(api) => api,
        Err(err) => {
            let _ = db.update_publish(history_id, "failed", "", err.message(), "[]", now_ms());
            let _ = write_audit(
                "creator_publish",
                title,
                &audit_args,
                "blocked",
                err.message(),
            );
            return Err(err);
        }
    };
    let is_video = video_bytes.is_some();
    let input = PostNoteInput {
        title: title.to_owned(),
        desc: desc.to_owned(),
        post_time: post_time.map(ToOwned::to_owned),
        location: location.map(ToOwned::to_owned),
        privacy_type: privacy,
        topics: topics.clone(),
        images: if is_video { Vec::new() } else { loaded },
        media_type: if is_video { "video" } else { "image" }.to_owned(),
        video: video_bytes,
    };
    let result = match api.post_note(&input).await {
        Ok(result) => result,
        Err(err) => {
            let detail = err.to_string();
            let uploads = uploads_json(&api.last_upload_results);
            let _ = db.update_publish(history_id, "failed", "", &detail, &uploads, now_ms());
            let _ = write_audit("creator_publish", title, &audit_args, "failed", &detail);
            return Err(api_err(err));
        }
    };
    let uploads = uploads_json(&api.last_upload_results);
    let note_id = extract_note_id(&result.json);
    if result.success {
        db.update_publish(history_id, "success", &note_id, "", &uploads, now_ms())
            .map_err(db_err)?;
        record_publish_success_side_effects(&db, title, &note_id);
        if let Some(topic_id) = topic_id {
            mark_topic_published(&db, topic_id, title, &note_id);
        }
        for id in &used_asset_ids {
            let _ = db.mark_asset_used(*id, now_ms());
        }
    } else {
        db.update_publish(history_id, "failed", "", &result.msg, &uploads, now_ms())
            .map_err(db_err)?;
    }
    let state = if result.success { "success" } else { "failed" };
    write_audit("creator_publish", title, &audit_args, state, &result.msg)?;
    ensure_success(&result)?;
    Ok((
        json!({
            "success": result.success,
            "msg": result.msg,
            "data": result.data().clone(),
            "history_id": history_id,
            "note_id": note_id,
            "topic_id": topic_id,
            "privacy_warning": privacy_warning(privacy),
        }),
        json!({}),
    ))
}

/// 发布成功后把关联选题标记为 `published` 并记录 note_id / 标题。
pub(crate) fn mark_topic_published(db: &Db, topic_id: i64, title: &str, note_id: &str) {
    let note_id = (!note_id.is_empty()).then_some(note_id);
    let note_title = (!title.is_empty()).then_some(title);
    let _ = db.update_topic(
        topic_id,
        Some("published"),
        None,
        None,
        note_id,
        note_title,
        now_ms(),
    );
}

/// 发布成功后自动入指标库（后续可用 track <url> 补充 xsec_token 与数据）。
pub(crate) fn record_publish_success_side_effects(db: &Db, title: &str, note_id: &str) {
    if note_id.is_empty() {
        return;
    }
    let creator_name = CreatorSessionStore::default_location()
        .load()
        .ok()
        .flatten()
        .map(|session| session.user_name)
        .unwrap_or_default();
    let ts = now_ms();
    let _ = db.upsert_note(&TrackedNote {
        note_id: note_id.to_owned(),
        xsec_token: String::new(),
        title: title.to_owned(),
        user_id: String::new(),
        user_name: creator_name,
        updated_at: ts,
    });
    let _ = db.record_metrics(
        note_id,
        &MetricPoint {
            ts,
            liked: 0,
            collected: 0,
            comment: 0,
            share: 0,
        },
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "失败发布重试需要解析历史记录、校验产物、重新提交并更新审计与指标库"
)]
pub(crate) async fn cmd_creator_retry(
    history_id: i64,
    yes: bool,
) -> Result<(Value, Value), CtlError> {
    if !yes {
        return Err(CtlError::write_blocked(
            "重试发布是写操作：加上 --yes 才会用已上传的 fileIds 重新提交（单次执行并写入审计）",
        ));
    }
    let db = open_db()?;
    let Some(record) = db.get_publish(history_id).map_err(db_err)? else {
        return Err(CtlError::not_found(format!("未找到发布历史 #{history_id}")));
    };
    if record.status == "success" {
        return Err(CtlError::usage(format!(
            "发布历史 #{history_id} 已成功，无需重试"
        )));
    }
    let uploads: Vec<UploadMediaResult> = serde_json::from_str(&record.uploads)
        .map_err(|err| CtlError::failure(format!("解析上传产物失败: {err}")))?;
    if uploads.is_empty() {
        return Err(CtlError::failure(
            "该记录没有可复用的上传产物，请重新运行 creator publish --yes",
        )
        .with_hint("重新发布会重新上传媒体"));
    }
    let topics: Vec<String> = serde_json::from_str(&record.topics).unwrap_or_default();
    let media_paths: Vec<String> = serde_json::from_str(&record.media_paths).unwrap_or_default();
    let options: Value = serde_json::from_str(&record.options).unwrap_or_else(|_| json!({}));
    let privacy_type = options["privacy_type"].as_i64().unwrap_or(0);
    if !(0..=2).contains(&privacy_type) {
        return Err(CtlError::failure(format!(
            "发布历史 #{history_id} 的 privacy_type 非法: {privacy_type}（只能是 0 公开 / 1 仅自己 / 2 互关）"
        )));
    }
    let location = options["location"].as_str().map(ToOwned::to_owned);
    let post_time = options["post_time"].as_str().map(ToOwned::to_owned);
    let topic_id = options["topic_id"].as_i64();
    let is_video = record.media_kind == "video";
    let video_metadata = if is_video {
        let Some(path) = media_paths.first() else {
            return Err(CtlError::failure("视频重试缺少本地视频路径".to_owned()));
        };
        let bytes = std::fs::read(path)
            .map_err(|err| CtlError::failure(format!("读取视频失败 {path}: {err}")))?;
        let (_cover, metadata) = xhsctl_core::api::video::extract_video_cover_and_metadata(&bytes)
            .map_err(|err| CtlError::failure(format!("视频解析失败 {path}: {err}")))?;
        Some(metadata)
    } else {
        None
    };
    let audit_args = json!({
        "history_id": history_id,
        "title": record.title,
        "retry": true,
        "media_kind": record.media_kind,
        "uploads": uploads.len(),
        "privacy_type": privacy_type,
        "topic_id": topic_id,
    })
    .to_string();
    write_audit(
        "creator_publish_retry",
        &record.title,
        &audit_args,
        "attempt",
        "starting",
    )?;
    let mut api = match load_creator_api() {
        Ok(api) => api,
        Err(err) => {
            let _ = write_audit(
                "creator_publish_retry",
                &record.title,
                &audit_args,
                "blocked",
                err.message(),
            );
            return Err(err);
        }
    };
    let input = PostNoteInput {
        title: record.title.clone(),
        desc: record.desc.clone(),
        post_time,
        location,
        privacy_type,
        topics,
        images: Vec::new(),
        media_type: if is_video {
            "video".to_owned()
        } else {
            "image".to_owned()
        },
        video: None,
    };
    let result = match api
        .post_note_with_uploads(&input, &uploads, video_metadata.as_ref())
        .await
    {
        Ok(result) => result,
        Err(err) => {
            let detail = err.to_string();
            let uploads_now = uploads_json(&api.last_upload_results);
            let _ = db.update_publish(history_id, "failed", "", &detail, &uploads_now, now_ms());
            let _ = write_audit(
                "creator_publish_retry",
                &record.title,
                &audit_args,
                "failed",
                &detail,
            );
            return Err(api_err(err));
        }
    };
    let note_id = extract_note_id(&result.json);
    let uploads_now = uploads_json(&api.last_upload_results);
    if result.success {
        db.update_publish(history_id, "success", &note_id, "", &uploads_now, now_ms())
            .map_err(db_err)?;
        record_publish_success_side_effects(&db, &record.title, &note_id);
        if let Some(topic_id) = topic_id {
            mark_topic_published(&db, topic_id, &record.title, &note_id);
        }
    } else {
        db.update_publish(
            history_id,
            "failed",
            "",
            &result.msg,
            &uploads_now,
            now_ms(),
        )
        .map_err(db_err)?;
    }
    let state = if result.success { "success" } else { "failed" };
    write_audit(
        "creator_publish_retry",
        &record.title,
        &audit_args,
        state,
        &result.msg,
    )?;
    ensure_success(&result)?;
    Ok((
        json!({
            "retried": true,
            "history_id": history_id,
            "success": result.success,
            "msg": result.msg,
            "note_id": note_id,
            "topic_id": topic_id,
            "privacy_warning": privacy_warning(privacy_type),
            "data": result.data().clone(),
        }),
        json!({}),
    ))
}

pub(crate) fn inspect_asset_file(
    db: &Db,
    path: &str,
    tags: &str,
    ts: i64,
) -> Result<Value, CtlError> {
    let bytes = std::fs::read(path)
        .map_err(|err| CtlError::failure(format!("读取素材失败 {path}: {err}")))?;
    let cover_dir = xhsctl_core::store::app_dir().join("covers");
    let (kind, width, height, cover_path) =
        if let Some((w, h)) = xhsctl_core::api::creator::image_dimensions(&bytes) {
            ("image", u64::from(w), u64::from(h), String::new())
        } else if let Ok((cover, metadata)) =
            xhsctl_core::api::video::extract_video_cover_and_metadata(&bytes)
        {
            std::fs::create_dir_all(&cover_dir)
                .map_err(|err| CtlError::failure(format!("创建封面缓存目录失败: {err}")))?;
            let stem = Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("video");
            let cover_file = cover_dir.join(format!(
                "{}-{}.jpg",
                sanitize_segment(stem, "video", 40),
                ts
            ));
            write_text_file(&cover_file, &cover, "写入封面缓存")?;
            let meta_video = &metadata["video"];
            (
                "video",
                meta_video["width"].as_u64().unwrap_or(0),
                meta_video["height"].as_u64().unwrap_or(0),
                cover_file.display().to_string(),
            )
        } else {
            return Err(CtlError::failure(format!(
                "无法识别素材格式（支持图片 PNG/JPEG/GIF/WEBP/BMP/TIFF 与 MP4 视频）: {path}"
            )));
        };
    let absolute =
        std::fs::canonicalize(path).map_or_else(|_| path.to_owned(), |p| p.display().to_string());
    let id = db
        .upsert_asset(
            &absolute,
            kind,
            i64::try_from(width).unwrap_or(0),
            i64::try_from(height).unwrap_or(0),
            i64::try_from(bytes.len()).unwrap_or(0),
            tags,
            &cover_path,
            ts,
        )
        .map_err(db_err)?;
    Ok(json!({
        "id": id,
        "path": absolute,
        "kind": kind,
        "width": width,
        "height": height,
        "bytes": bytes.len(),
        "tags": tags,
        "cover_path": cover_path,
    }))
}

pub(crate) fn collect_asset_files(
    dir: &Path,
    recursive: bool,
    out: &mut Vec<String>,
) -> Result<(), CtlError> {
    const EXTENSIONS: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "webp", "bmp", "tif", "tiff", "mp4",
    ];
    let entries = std::fs::read_dir(dir)
        .map_err(|err| CtlError::failure(format!("读取目录失败 {}: {err}", dir.display())))?;
    for entry in entries {
        let entry = entry.map_err(|err| CtlError::failure(format!("读取目录项失败: {err}")))?;
        let path = entry.path();
        if path.is_dir() {
            if recursive {
                collect_asset_files(&path, recursive, out)?;
            }
            continue;
        }
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if EXTENSIONS.contains(&ext.as_str()) {
            out.push(path.display().to_string());
        }
    }
    Ok(())
}

pub(crate) fn cmd_asset(action: &AssetAction) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let ts = now_ms();
    match action {
        AssetAction::Add { paths, tags } => {
            let mut items = Vec::new();
            for path in paths {
                items.push(inspect_asset_file(&db, path, tags, ts)?);
            }
            let count = items.len();
            Ok((json!({"items": items}), json!({"count": count})))
        }
        AssetAction::Scan {
            dir,
            tags,
            recursive,
        } => {
            let root = Path::new(dir);
            if !root.is_dir() {
                return Err(CtlError::usage(format!("不是目录: {dir}")));
            }
            let mut files = Vec::new();
            collect_asset_files(root, *recursive, &mut files)?;
            files.sort();
            let mut items = Vec::new();
            let mut skipped = Vec::new();
            for path in &files {
                match inspect_asset_file(&db, path, tags, ts) {
                    Ok(item) => items.push(item),
                    Err(err) => skipped.push(json!({"path": path, "error": err.message()})),
                }
            }
            let count = items.len();
            let skipped_count = skipped.len();
            Ok((
                json!({"items": items, "skipped": skipped}),
                json!({"count": count, "skipped": skipped_count}),
            ))
        }
        AssetAction::List { kind, tag, limit } => {
            asset_list_data(kind.as_deref(), tag.as_deref(), *limit)
        }
        AssetAction::Remove { id } => {
            let deleted = db.delete_asset(*id).map_err(db_err)?;
            if !deleted {
                return Err(CtlError::not_found(format!("未找到素材 #{id}")));
            }
            Ok((json!({"removed": true, "id": id}), json!({})))
        }
    }
}
