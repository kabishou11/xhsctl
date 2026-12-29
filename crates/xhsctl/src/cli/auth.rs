//! 鉴权、登录、会话状态、风控守卫、自检与审计日志。

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use xhsctl_core::api::{
    ApiError, ApiResult, AuthError, MAX_ITEMS_LIMIT, PcApi, PcAuth, PcAuthInput, PcLoginClient,
};
use xhsctl_core::db::Db;
use xhsctl_core::error::{CtlError, ErrorKind};
use xhsctl_core::http::cookies::normalize_cookie_input;
use xhsctl_core::session::now_ms;
use xhsctl_core::store::{
    BudgetStore, CreatorSessionStore, RiskState, RiskStore, SavedSession, SearchSessionStore,
    SessionStore,
};
use xhsctl_core::vm::WebsectigaVm;

use super::args::{AuditAction, RiskAction};
use super::browse::{db_err, open_db};
use super::install::{home_dir, mcp_config_targets};
use crate::{mcp_share_limiter, selected_sign_format};

pub(crate) fn store_err(message: String) -> CtlError {
    CtlError::failure(message)
}

/// 写一条审计记录；失败时打印警告并返回错误（写操作会因此以非零退出）。
pub(crate) fn write_audit(
    action: &str,
    target: &str,
    args: &str,
    state: &str,
    detail: &str,
) -> Result<(), CtlError> {
    let db = Db::open_default().map_err(|err| {
        let message = format!("写入审计失败（{action}/{state}）: {err}");
        eprintln!("警告: {message}");
        CtlError::failure(message)
    })?;
    db.log_audit_state(now_ms(), action, target, args, state, detail)
        .map_err(|err| {
            eprintln!("警告: {err}");
            CtlError::failure(err)
        })
}

/// 写操作响应是否成功：优先看 `success` 布尔，其次看 `code == 0`，都没有时按成功处理。
pub(crate) fn response_ok(value: &Value) -> bool {
    if let Some(flag) = value.get("success").and_then(Value::as_bool) {
        return flag;
    }
    match value.get("code") {
        Some(Value::Number(code)) => code.as_i64() == Some(0),
        _ => true,
    }
}

pub(crate) fn audit_list_data(
    limit: Option<usize>,
    action: Option<&str>,
    days: i64,
) -> Result<Value, CtlError> {
    let db = open_db()?;
    let limit = limit.unwrap_or(50).clamp(1, MAX_ITEMS_LIMIT);
    let since = if days > 0 {
        Some(now_ms() - days * 86_400_000)
    } else {
        None
    };
    let entries = db.audit_query(since, action, None, limit).map_err(db_err)?;
    let items: Vec<Value> = entries
        .iter()
        .map(|entry| {
            json!({
                "id": entry.id,
                "ts": entry.ts,
                "action": entry.action,
                "target": entry.target,
                "args": entry.args,
                "state": entry.state,
                "ok": entry.ok,
                "detail": entry.detail,
            })
        })
        .collect();
    let count = items.len();
    Ok(json!({"items": items, "count": count, "limit": limit}))
}

pub(crate) fn tracked_list_data(limit: Option<usize>) -> Result<Value, CtlError> {
    let db = open_db()?;
    let notes = db.tracked_notes().map_err(db_err)?;
    let limit = limit.unwrap_or(100).clamp(1, MAX_ITEMS_LIMIT);
    let mut items = Vec::new();
    for note in notes.into_iter().take(limit) {
        let latest = db.latest_metrics(&note.note_id).map_err(db_err)?;
        items.push(json!({
            "note_id": note.note_id,
            "title": note.title,
            "user_id": note.user_id,
            "user_name": note.user_name,
            "updated_at": note.updated_at,
            "has_xsec_token": !note.xsec_token.is_empty(),
            "latest": latest.map(|point| json!({
                "ts": point.ts, "liked": point.liked, "collected": point.collected,
                "comment": point.comment, "share": point.share,
            })),
        }));
    }
    let count = items.len();
    Ok(json!({"items": items, "count": count}))
}

pub(crate) fn cmd_audit(action: &AuditAction) -> Result<(Value, Value), CtlError> {
    match action {
        AuditAction::List {
            limit,
            action,
            days,
        } => {
            let data = audit_list_data(*limit, action.as_deref(), *days)?;
            let count = data["count"].as_u64().unwrap_or(0);
            let limit = data["limit"].as_u64().unwrap_or(0);
            Ok((data, json!({"count": count, "limit": limit})))
        }
    }
}

pub(crate) fn auth_kind(err: &AuthError) -> ErrorKind {
    match err {
        AuthError::MissingA1 | AuthError::MissingWebSession | AuthError::MissingUserId => {
            ErrorKind::NotLoggedIn
        }
        _ => ErrorKind::Failure,
    }
}

pub(crate) fn auth_err(err: &AuthError) -> CtlError {
    CtlError::new(auth_kind(err), err.to_string())
}

pub(crate) fn api_err(err: ApiError) -> CtlError {
    match err {
        ApiError::Auth(auth) => CtlError::new(auth_kind(&auth), auth.to_string()),
        ApiError::RateLimited(message) => CtlError::rate_limited(format!("限流: {message}")),
        ApiError::RiskVerify {
            status,
            verify_uuid,
            verify_type,
            body,
        } => {
            let message = format!(
                "触发风控验证（HTTP {status}）：verifyuuid={verify_uuid:?}，verifytype={verify_type:?}，响应={body}"
            );
            record_risk_event(status, verify_uuid, verify_type);
            CtlError::risk_verify(message)
        }
        ApiError::WireHeader(error) => CtlError::protocol_drift(error.to_string()),
        ApiError::MissingUserId => CtlError::not_logged_in("bootstrap: user/me 未返回 user_id"),
        other => CtlError::failure(other.to_string()),
    }
}

pub(crate) fn ensure_success(result: &ApiResult) -> Result<(), CtlError> {
    if result.success {
        return Ok(());
    }
    let message = if result.msg.is_empty() {
        "接口返回 success=false".to_owned()
    } else {
        result.msg.clone()
    };
    // 业务层会话失效：映射为退出码 3，提示重新登录
    let code = result.json.get("code").and_then(Value::as_i64);
    let login_expired = code == Some(-100)
        || ["登录已过期", "登录失效", "未登录", "请先登录"]
            .iter()
            .any(|needle| message.contains(needle));
    if login_expired {
        return Err(CtlError::not_logged_in(message)
            .with_hint("会话可能已过期：运行 xhsctl login 重新扫码登录"));
    }
    Err(CtlError::failure(message))
}

/// 测试 / 自托管代理用端点覆盖：`XHSCTL_TEST_ENDPOINTS` 为 JSON 对象（字段同 `Endpoints`）。
///
/// 仅在显式设置该环境变量时生效；未设置时一律使用线上默认域名。
pub(crate) fn test_endpoints_override() -> Option<xhsctl_core::profile::Endpoints> {
    let raw = std::env::var("XHSCTL_TEST_ENDPOINTS").ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(&raw).ok()?;
    let object = value.as_object()?;
    let mut endpoints = xhsctl_core::profile::Endpoints::default();
    let apply = |field: &str, target: &mut String| {
        if let Some(text) = object.get(field).and_then(Value::as_str)
            && !text.is_empty()
        {
            text.clone_into(target);
        }
    };
    apply("web", &mut endpoints.web);
    apply("api", &mut endpoints.api);
    apply("search", &mut endpoints.search);
    apply("login", &mut endpoints.login);
    apply("security", &mut endpoints.security);
    apply("captcha", &mut endpoints.captcha);
    apply("sem", &mut endpoints.sem);
    apply("creator_api", &mut endpoints.creator_api);
    apply("live", &mut endpoints.live);
    apply("pgy", &mut endpoints.pgy);
    apply("upload", &mut endpoints.upload);
    apply("push", &mut endpoints.push);
    Some(endpoints)
}

pub(crate) fn load_api() -> Result<PcApi, CtlError> {
    let store = SessionStore::default_location();
    let Some(saved) = store.load().map_err(store_err)? else {
        return Err(CtlError::not_logged_in("尚未登录：本地没有会话")
            .with_hint("运行 xhsctl login 扫码登录"));
    };
    let risk = check_risk_guard()?;
    let mut auth = PcAuth::new(&saved.to_input()).map_err(|err| auth_err(&err))?;
    if !saved.user_id.is_empty() {
        let _ = auth.set_user_id(&saved.user_id);
    }
    let session_path = SessionStore::default_location().path().to_path_buf();
    let mut api = PcApi::new(auth)
        .map_err(api_err)?
        .with_budget_store(BudgetStore::default_location())
        .with_search_session_store(SearchSessionStore::default_location())
        .with_sign_format(selected_sign_format())
        .with_session_path(session_path);
    if let Some(endpoints) = test_endpoints_override() {
        api.endpoints = endpoints;
    }
    if risk.rate_halved {
        api.rate_limiter.halve();
    }
    api.rate_limiter = mcp_share_limiter(api.rate_limiter.clone());
    Ok(api)
}

pub(crate) fn record_risk_event(
    status: u16,
    verify_uuid: Option<String>,
    verify_type: Option<String>,
) {
    let mut state = RiskStore::default_location()
        .load()
        .ok()
        .flatten()
        .unwrap_or_default();
    state.record(status, verify_uuid, verify_type, now_ms());
    let _ = RiskStore::default_location().save(&state);
}

/// 风控暂停守卫：处于暂停状态的账户拒绝发请求（退出码 6）。
pub(crate) fn check_risk_guard() -> Result<RiskState, CtlError> {
    let Ok(Some(state)) = RiskStore::default_location().load() else {
        return Ok(RiskState::default());
    };
    if state.active() {
        let status = state
            .status
            .map_or_else(|| "风控验证".to_owned(), |code| format!("HTTP {code}"));
        return Err(CtlError::risk_verify(format!("账户处于风控暂停状态（{status}）"),
        )
        .with_hint(
            "先在官方 App 人工完成安全验证；运行 xhsctl risk verify 查看步骤，完成后运行 xhsctl risk clear 恢复（限流减半）",
        ));
    }
    Ok(state)
}

/// 是否处于「风控恢复后限流减半」状态。
pub(crate) fn risk_rate_halved() -> bool {
    RiskStore::default_location()
        .load()
        .ok()
        .flatten()
        .is_some_and(|state| state.rate_halved)
}

pub(crate) fn risk_status_data() -> Result<Value, CtlError> {
    let store = RiskStore::default_location();
    let state = store.load().map_err(store_err)?.unwrap_or_default();
    let history: Vec<Value> = state
        .history
        .iter()
        .map(|event| {
            json!({
                "triggered_at": event.triggered_at,
                "status": event.status,
                "recovered_at": event.recovered_at,
            })
        })
        .collect();
    Ok(json!({
        "active": state.active(),
        "triggered_at": state.triggered_at,
        "status": state.status,
        "verify_uuid": state.verify_uuid,
        "verify_type": state.verify_type,
        "recovered_at": state.recovered_at,
        "rate_halved": state.rate_halved,
        "trigger_count": history.len(),
        "history": history,
        "risk_file": store.path().display().to_string(),
    }))
}

/// 官方 redcaptcha 二维码验证（人工用 App 扫码确认；成功后解除本地暂停并启用限流减半）。
#[expect(clippy::too_many_lines)]
pub(crate) async fn cmd_risk_verify_qr(qr_out: Option<&Path>) -> Result<(Value, Value), CtlError> {
    let store = RiskStore::default_location();
    let mut state = store.load().map_err(store_err)?.unwrap_or_default();
    let Some(verify_uuid) = state.verify_uuid.clone().filter(|value| !value.is_empty()) else {
        return Err(CtlError::usage("当前没有待验证的 461/471 记录")
            .with_hint("先运行 xhsctl risk status 查看状态；触发风控请求后会自动记录 verifyuuid"));
    };
    let verify_type = state
        .verify_type
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "124".to_owned());
    let verify_biz = state
        .status
        .map_or_else(|| "461".to_owned(), |status| status.to_string());
    let Some(session) = SessionStore::default_location().load().map_err(store_err)? else {
        return Err(CtlError::not_logged_in("尚未登录：本地没有会话")
            .with_hint("运行 xhsctl login 扫码登录后再验证"));
    };
    let vm = WebsectigaVm::new();
    let mut client = PcLoginClient::new().map_err(|err| login_err(&err))?;
    if let Some(endpoints) = test_endpoints_override() {
        client = client.with_endpoints(endpoints);
    }
    log("正在重新执行安全引导以生成官方风控验证二维码...");
    client
        .risk_verify_prepare(&session.cookies, &vm)
        .await
        .map_err(|err| login_err(&err))?;
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        if Instant::now() >= deadline {
            return Err(CtlError::failure(
                "风控二维码验证超时（180 秒），请重新运行 xhsctl risk verify --qr",
            ));
        }
        let rid = match client
            .risk_qr_init(&verify_uuid, &verify_type, &verify_biz)
            .await
        {
            Ok(rid) => rid,
            // 平台拒发验证码：多为新注册/低信任账号连自助验证通道都没有。
            Err(xhsctl_core::api::PcLoginError::BadResponse(msg)) if msg.contains("未返回 rid") =>
            {
                return Err(CtlError::failure(format!(
                    "生成验证二维码失败：平台拒绝为本会话签发验证码（{msg}）"
                ))
                .with_hint(
                    "这通常不是工具故障：浏览器与 me 接口均正常时，多为新注册账号/低信任环境被风控拒绝自助验证（App 内没有验证入口是同一原因）。建议先在官方 App 正常使用数天（完善资料、浏览、发布）后再 risk clear 重试；期间保持本地暂停与降速保护，不要反复触发请求",
                ));
            }
            Err(err) => return Err(login_err(&err)),
        };
        let qr_url = format!(
            "https://www.xiaohongshu.com/web-login/qrcode-transfer?rid={rid}&verifyUuid={verify_uuid}&verifyType={verify_type}"
        );
        log_qr(&qr_url, qr_out);
        loop {
            if Instant::now() >= deadline {
                return Err(CtlError::failure(
                    "风控二维码验证超时（180 秒），请重新运行 xhsctl risk verify --qr",
                ));
            }
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let status = client
                .risk_qr_poll(&verify_uuid, &verify_type, &verify_biz, &rid)
                .await
                .map_err(|err| login_err(&err))?;
            match status {
                2 => log("已扫码，等待手机确认..."),
                4 => {
                    log("风控验证通过");
                    state.recover(now_ms());
                    store.save(&state).map_err(store_err)?;
                    write_audit(
                        "risk_verify_qr",
                        "risk",
                        &json!({"status": verify_biz, "verify_type": verify_type}).to_string(),
                        "success",
                        "官方二维码验证通过，解除暂停并启用限流减半",
                    )?;
                    return Ok((
                        json!({
                            "verified": true,
                            "cleared": true,
                            "recovered_at": state.recovered_at,
                            "rate_halved": state.rate_halved,
                            "effective_requests_per_second": 0.5,
                        }),
                        json!({}),
                    ));
                }
                3 | 6 => {
                    log("验证已取消或失败，重新生成二维码...");
                    break;
                }
                5 => {
                    log("二维码已过期，重新生成...");
                    break;
                }
                _ => {}
            }
        }
    }
}

pub(crate) async fn cmd_risk(action: &RiskAction) -> Result<(Value, Value), CtlError> {
    let store = RiskStore::default_location();
    match action {
        RiskAction::Status => Ok((risk_status_data()?, json!({}))),
        RiskAction::Verify { qr, qr_out } => {
            if *qr || qr_out.is_some() {
                return cmd_risk_verify_qr(qr_out.as_deref()).await;
            }
            let state = store.load().map_err(store_err)?.unwrap_or_default();
            Ok((
                json!({
                    "active": state.active(),
                    "status": state.status,
                    "verify_uuid": state.verify_uuid,
                    "verify_type": state.verify_type,
                    "steps": [
                        "461/471 是 Web 接口 antiSpider 风控验证（verifytype 常见 124），不是账号封禁；App 通知中心可能没有任何消息提示，这是正常现象",
                        "可直接运行 xhsctl risk verify --qr 启动官方 redcaptcha 二维码验证（需人工用 App 扫码并在手机确认；不自动重试、不绕过）",
                        "也可用浏览器打开 https://www.xiaohongshu.com 并登录，在网页端搜索或访问触发安全验证，按页面提示用官方 App 扫码完成",
                        "验证完成后运行 xhsctl risk clear（--qr 成功后会自动解除）：后续请求限流降为默认的一半（0.5 rps）",
                        "随后用单条低频只读命令（如 xhsctl me）确认恢复；若再次触发 461/471 会重新进入暂停，不会自动重试",
                    ],
                }),
                json!({}),
            ))
        }
        RiskAction::Clear => {
            let mut state = store.load().map_err(store_err)?.unwrap_or_default();
            let previous_status = state.status;
            state.recover(now_ms());
            store.save(&state).map_err(store_err)?;
            write_audit(
                "risk_clear",
                "risk",
                &json!({"previous_status": previous_status}).to_string(),
                "success",
                "人工验证完成，解除暂停并启用限流减半",
            )?;
            Ok((
                json!({
                    "cleared": true,
                    "recovered_at": state.recovered_at,
                    "rate_halved": state.rate_halved,
                    "effective_requests_per_second": 0.5,
                }),
                json!({}),
            ))
        }
    }
}

pub(crate) fn log(message: &str) {
    eprintln!("{message}");
}

/// 终端半块字符渲染二维码（兼容大多数终端；扫描失败时仍会打印 URL）。
pub(crate) fn render_qr_half_blocks(text: &str) -> Option<String> {
    let code =
        qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).ok()?;
    let width = code.width();
    let colors = code.to_colors();
    let border = 2usize;
    let total = width + border * 2;
    let is_dark = |x: usize, y: usize| -> bool {
        if x < border || y < border || x >= border + width || y >= border + width {
            return false;
        }
        colors[(y - border) * width + (x - border)] == qrcode::Color::Dark
    };
    let mut out = String::new();
    let mut y = 0usize;
    while y < total {
        let mut line = String::new();
        for x in 0..total {
            let top = is_dark(x, y);
            let bottom = y + 1 < total && is_dark(x, y + 1);
            line.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push_str(line.trim_end());
        out.push('\n');
        y += 2;
    }
    Some(out)
}

/// 把登录链接渲染为 SVG 二维码字符串（480×480，带 quiet zone 便于扫码识别）。
pub(crate) fn qr_svg_string(url: &str) -> Option<String> {
    let code =
        qrcode::QrCode::with_error_correction_level(url.as_bytes(), qrcode::EcLevel::M).ok()?;
    Some(
        code.render::<qrcode::render::svg::Color>()
            .min_dimensions(480, 480)
            .quiet_zone(true)
            .build(),
    )
}

/// 把二维码 SVG 写入文件（父目录不存在时创建）。
pub(crate) fn write_qr_image(url: &str, path: &Path) -> std::io::Result<()> {
    let svg = qr_svg_string(url)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "二维码生成失败"))?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, svg)
}

pub(crate) fn log_qr(url: &str, qr_out: Option<&Path>) {
    log("请使用小红书 App 扫描以下二维码：");
    if let Some(rendered) = render_qr_half_blocks(url) {
        eprint!("{rendered}");
    }
    log(url);
    if let Some(path) = qr_out {
        // 图片写入失败不中断登录：终端二维码与链接仍可扫码，只告警。
        match write_qr_image(url, path) {
            Ok(()) => log(&format!("二维码图片已写入: {}", path.display())),
            Err(err) => log(&format!(
                "警告：二维码图片写入失败（{err}），请改用终端二维码或上方链接扫码"
            )),
        }
    }
}

pub(crate) fn read_code_from_stdin() -> Result<String, CtlError> {
    eprintln!("请输入手机收到的验证码后回车：");
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|err| CtlError::failure(format!("读取验证码失败: {err}")))?;
    let code = line.trim().to_owned();
    if code.is_empty() {
        return Err(CtlError::usage("验证码为空"));
    }
    Ok(code)
}

pub(crate) async fn cmd_login(
    phone: Option<&str>,
    code: Option<&str>,
    zone: &str,
    cookie: Option<&str>,
    qr_out: Option<&Path>,
) -> Result<(Value, Value), CtlError> {
    if qr_out.is_some() && (phone.is_some() || cookie.is_some()) {
        return Err(CtlError::usage("--qr-out 仅适用于扫码登录"));
    }
    if let Some(cookie) = cookie {
        return cmd_login_cookie(cookie).await;
    }
    if let Some(phone) = phone {
        return cmd_login_phone(phone, code, zone).await;
    }
    cmd_login_qrcode(qr_out).await
}

pub(crate) async fn cmd_login_cookie(cookie_arg: &str) -> Result<(Value, Value), CtlError> {
    let raw = if Path::new(cookie_arg).is_file() {
        std::fs::read_to_string(cookie_arg)
            .map_err(|err| CtlError::failure(format!("读取 Cookie 文件失败: {err}")))?
    } else {
        cookie_arg.to_owned()
    };
    let cookie_text = normalize_cookie_input(&raw).map_err(|message| {
        CtlError::usage(format!(
            "{message}（传文件路径、Cookie 头字符串、JSON 导出或 Netscape cookies.txt）"
        ))
    })?;
    let input = PcAuthInput {
        cookies: cookie_text,
        login_source: "cookie".to_owned(),
        ..PcAuthInput::default()
    };
    let auth = PcAuth::new(&input).map_err(|err| auth_err(&err))?;
    let mut api = PcApi::new(auth).map_err(api_err)?;
    api.bootstrap().await.map_err(api_err)?;
    let saved = SavedSession::from_auth(&api.auth);
    let user_id = saved.user_id.clone();
    SessionStore::default_location()
        .save(&saved)
        .map_err(store_err)?;
    write_audit("login_cookie", "pc", "{}", "success", "cookie imported")?;
    Ok((
        json!({"logged_in": true, "user_id": user_id, "login_source": "cookie"}),
        json!({}),
    ))
}

pub(crate) async fn cmd_login_phone(
    phone: &str,
    code: Option<&str>,
    zone: &str,
) -> Result<(Value, Value), CtlError> {
    let mut client = PcLoginClient::new().map_err(|err| login_err(&err))?;
    let vm = WebsectigaVm::new();
    log("[1/4] 正在初始化匿名设备...");
    client
        .generate_init_cookies(&vm)
        .await
        .map_err(|err| login_err(&err))?;
    log("[2/4] 正在验证本地指纹环境...");
    client
        .ensure_webprofile()
        .await
        .map_err(|err| login_err(&err))?;
    let code = if let Some(code) = code {
        code.to_owned()
    } else {
        log("[3/4] 正在发送手机验证码...");
        let sent = client
            .send_phone_code(phone, zone)
            .await
            .map_err(|err| login_err(&err))?;
        if sent.get("success").and_then(Value::as_bool) != Some(true) {
            let msg = sent
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("未知错误");
            return Err(CtlError::failure(format!("发送验证码失败: {msg}")));
        }
        read_code_from_stdin()?
    };
    log("[4/4] 正在校验验证码并换取会话...");
    client
        .login_by_phone(phone, &code, zone)
        .await
        .map_err(|err| login_err(&err))?;
    let info = client
        .get_user_info()
        .await
        .map_err(|err| login_err(&err))?;
    if !info.verified() {
        return Err(CtlError::failure("正式会话验证失败，拒绝返回访客 Cookie"));
    }
    let user_id = save_pc_session(&client, "phone").await?;
    Ok((
        json!({
            "logged_in": true,
            "user_id": user_id,
            "login_source": "phone",
            "nickname": info.data.get("nickname").cloned().unwrap_or(Value::Null),
        }),
        json!({}),
    ))
}

/// 由登录客户端装配鉴权对象、bootstrap 取 user_id 并落盘会话。
pub(crate) async fn save_pc_session(
    client: &PcLoginClient,
    login_source: &str,
) -> Result<String, CtlError> {
    let profile = client.profile();
    let input = PcAuthInput {
        cookies: profile.cookie_header(),
        login_source: login_source.to_owned(),
        host_cookies: client.cookie_store().host_cookies_snapshot(),
        host_cookie_order: client.cookie_store().order_state(),
        cookie_source_url: String::new(),
        local_storage: profile.local_storage.clone(),
        session_storage: profile.session_storage.clone(),
        dsl: profile.dsl.clone(),
        fixed_b1: String::new(),
        web_build: profile.web_build.to_string(),
    };
    let auth = PcAuth::new(&input).map_err(|err| auth_err(&err))?;
    let mut api = PcApi::new(auth).map_err(api_err)?;
    api.bootstrap().await.map_err(api_err)?;
    let saved = SavedSession::from_auth(&api.auth);
    let user_id = saved.user_id.clone();
    SessionStore::default_location()
        .save(&saved)
        .map_err(store_err)?;
    Ok(user_id)
}

pub(crate) async fn cmd_login_qrcode(qr_out: Option<&Path>) -> Result<(Value, Value), CtlError> {
    let mut client = PcLoginClient::new().map_err(|err| login_err(&err))?;
    let vm = WebsectigaVm::new();
    log("[1/5] 正在初始化匿名设备...");
    client
        .generate_init_cookies(&vm)
        .await
        .map_err(|err| login_err(&err))?;
    log("[2/5] 正在获取二维码...");
    let qr = client
        .generate_qrcode()
        .await
        .map_err(|err| login_err(&err))?;
    // 展示前预检查：必须是「请扫描二维码」
    let pre = client
        .check_qrcode_status(&qr.qr_id, &qr.code)
        .await
        .map_err(|err| login_err(&err))?;
    if pre.done {
        return Err(CtlError::failure(
            "二维码在展示前已被确认，拒绝复用异常登录状态",
        ));
    }
    if pre.msg != "请扫描二维码" {
        return Err(CtlError::failure(format!(
            "二维码预检查状态异常: {}",
            pre.msg
        )));
    }
    log("[3/5] 正在验证本地指纹环境...");
    client
        .ensure_webprofile()
        .await
        .map_err(|err| login_err(&err))?;
    log_qr(&qr.qr_url, qr_out);
    log("[4/5] 等待扫码和手机确认...");
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        if Instant::now() >= deadline {
            return Err(CtlError::failure("等待扫码超时，请重新生成二维码"));
        }
        let check = client
            .check_qrcode_status(&qr.qr_id, &qr.code)
            .await
            .map_err(|err| login_err(&err))?;
        if check.done {
            break;
        }
        if check.msg == "二维码已过期" {
            return Err(CtlError::failure("二维码已过期"));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    log("[5/5] 正在验证正式登录状态...");
    client
        .login_by_qrcode_status(&qr.qr_id, &qr.code)
        .await
        .map_err(|err| login_err(&err))?;
    let info = client
        .get_user_info()
        .await
        .map_err(|err| login_err(&err))?;
    if !info.verified() {
        return Err(CtlError::failure("正式会话验证失败，拒绝返回访客 Cookie"));
    }
    let user_id = save_pc_session(&client, "qrcode").await?;
    Ok((
        json!({
            "logged_in": true,
            "user_id": user_id,
            "login_source": "qrcode",
            "nickname": info.data.get("nickname").cloned().unwrap_or(Value::Null),
        }),
        json!({}),
    ))
}

pub(crate) fn login_err(err: &xhsctl_core::api::PcLoginError) -> CtlError {
    CtlError::failure(err.to_string())
}

pub(crate) fn cmd_status() -> Result<(Value, Value), CtlError> {
    let store = SessionStore::default_location();
    let saved = store.load().map_err(store_err)?;
    match saved {
        Some(session) => Ok((
            json!({
                "logged_in": true,
                "user_id": session.user_id,
                "login_source": session.login_source,
                "session_file": store.path().display().to_string(),
            }),
            json!({}),
        )),
        None => Ok((
            json!({"logged_in": false, "session_file": store.path().display().to_string()}),
            json!({}),
        )),
    }
}

/// 今日预算快照（只读本地 `budget.json`，不联网；供 MCP status 资源使用）。
pub(crate) fn budget_status_data() -> Value {
    let store = BudgetStore::default_location();
    let today = xhsctl_core::policy::unix_day_from_ms(now_ms());
    let used_today = store
        .load()
        .ok()
        .flatten()
        .filter(|state| state.day == today)
        .map_or(0, |state| state.used);
    json!({
        "used_today": used_today,
        "daily_limit": xhsctl_core::policy::DEFAULT_DAILY_BUDGET,
        "remaining_today": xhsctl_core::policy::DEFAULT_DAILY_BUDGET.saturating_sub(used_today),
    })
}

pub(crate) fn cmd_doctor() -> Result<(Value, Value), CtlError> {
    let store = SessionStore::default_location();
    let session = store.load().map_err(store_err)?;
    let mut report = serde_json::Map::new();
    report.insert("version".to_owned(), json!(env!("CARGO_PKG_VERSION")));
    report.insert(
        "home".to_owned(),
        json!(xhsctl_core::store::app_dir().display().to_string()),
    );
    report.insert(
        "session_file".to_owned(),
        json!(store.path().display().to_string()),
    );
    report.insert("session_present".to_owned(), json!(session.is_some()));
    let db_path = xhsctl_core::store::app_dir().join("xhsctl.db");
    report.insert("db_path".to_owned(), json!(db_path.display().to_string()));
    report.insert("db_present".to_owned(), json!(db_path.exists()));
    if let Some(saved) = &session {
        report.insert("user_id".to_owned(), json!(saved.user_id));
        report.insert("login_source".to_owned(), json!(saved.login_source));
        report.insert("has_a1".to_owned(), json!(saved.cookies.contains("a1=")));
        report.insert(
            "has_web_session".to_owned(),
            json!(saved.cookies.contains("web_session=")),
        );
        report.insert(
            "has_web_ssk".to_owned(),
            json!(saved.local_storage.contains_key("webSsk")),
        );
    }
    let creator_store = CreatorSessionStore::default_location();
    let creator_present = creator_store
        .load()
        .ok()
        .flatten()
        .is_some_and(|saved| !saved.cookies.is_empty());
    report.insert("creator_session_present".to_owned(), json!(creator_present));
    let risk_store = RiskStore::default_location();
    let risk = risk_store.load().ok().flatten().unwrap_or_default();
    report.insert(
        "risk_file".to_owned(),
        json!(risk_store.path().display().to_string()),
    );
    report.insert("risk_active".to_owned(), json!(risk.active()));
    report.insert("risk_status".to_owned(), json!(risk.status));
    report.insert("risk_triggered_at".to_owned(), json!(risk.triggered_at));
    report.insert("risk_recovered_at".to_owned(), json!(risk.recovered_at));
    report.insert("risk_rate_halved".to_owned(), json!(risk.rate_halved));
    let budget_store = BudgetStore::default_location();
    let today = xhsctl_core::policy::unix_day_from_ms(now_ms());
    let used_today = budget_store
        .load()
        .ok()
        .flatten()
        .filter(|state| state.day == today)
        .map_or(0, |state| state.used);
    report.insert(
        "budget_file".to_owned(),
        json!(budget_store.path().display().to_string()),
    );
    report.insert("budget_used_today".to_owned(), json!(used_today));
    report.insert(
        "budget_remaining_today".to_owned(),
        json!(xhsctl_core::policy::DEFAULT_DAILY_BUDGET.saturating_sub(used_today)),
    );
    let mut audit_count = None;
    let mut tracked_notes = None;
    let mut db_integrity_ok = None;
    if db_path.exists()
        && let Ok(db) = Db::open(&db_path)
    {
        audit_count = db.audit_count().ok();
        tracked_notes = db.tracked_notes().ok().map(|notes| notes.len());
        db_integrity_ok = db.integrity_check().ok();
    }
    report.insert("audit_count".to_owned(), json!(audit_count));
    report.insert("tracked_notes".to_owned(), json!(tracked_notes));
    report.insert("db_integrity_ok".to_owned(), json!(db_integrity_ok));
    report.insert(
        "db_bytes".to_owned(),
        json!(std::fs::metadata(&db_path).map_or(0, |meta| meta.len())),
    );
    let skill_path = home_dir().join(".agents/skills/xhsctl/SKILL.md");
    report.insert("skill_installed".to_owned(), json!(skill_path.exists()));
    let mcp_targets = mcp_config_targets("auto");
    let mcp_clients: Vec<Value> = mcp_targets
        .iter()
        .map(|(name, path)| {
            let installed = std::fs::read_to_string(path).is_ok_and(|text| {
                if path.extension().is_some_and(|ext| ext == "toml") {
                    text.contains("[mcp_servers.xhsctl]")
                } else {
                    text.contains("\"xhsctl\"")
                }
            });
            json!({"client": name, "config": path.display().to_string(), "installed": installed})
        })
        .collect();
    report.insert("mcp_clients".to_owned(), json!(mcp_clients));
    Ok((Value::Object(report), json!({})))
}
