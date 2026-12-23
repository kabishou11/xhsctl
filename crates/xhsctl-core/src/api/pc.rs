//! PC 业务接口（`XHS_Apis`）：通用签名请求装配 + 首批读接口。
//!
//! 对应 `docs/spec/06-api-pc.md` §2（`_request_params` 的 12 个步骤）与
//! §4 的方法规格。当前落地：`bootstrap`（`user/me` 取 `user_id`）、
//! `get_user_me`、`search_note`；其余读接口随 M2 补齐。
//!
//! 返回语义：业务层 `success`/`msg`/`json` 放进 [`ApiResult`]（对应上游风格 A
//! 的正常分支）；传输、解析、签名等异常以 `Err(ApiError)` 返回（对应上游
//! 风格 A 的 `except` 分支，`msg` 即错误文案）。

use serde_json::{Map, Value, json};

use crate::http::client::{REQUEST_TIMEOUT, WireClient, WireRequest, WireResponse};
use crate::http::cookies::cookie_header;
use crate::http::{
    ACCEPT_ENCODING, ACCEPT_LANGUAGE_BUSINESS, ordered_wire_headers, select_pc_business_order,
};
use crate::params::{Body, SignedRequestInput, generate_request_params};
use crate::policy::{
    FailureAction, RateLimitConfig, RateLimiter, RetryPolicy, StatusClass, classify_status,
    next_action,
};
use crate::profile::Endpoints;
use crate::session::now_ms;
use crate::sign::ids::generate_search_id;
use crate::sign::rap::{RapBody, RapInput, XRAP_SDK_VERSION, x_rap_param};
use crate::sign::xs::WebSsk;

use super::fetch_dsl;
use super::pc_auth::{AuthError, PcAuth};

/// PC 业务接口错误。
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// 鉴权校验失败。
    #[error(transparent)]
    Auth(#[from] AuthError),
    /// 会话状态错误。
    #[error(transparent)]
    Session(#[from] crate::session::SessionError),
    /// 参数装配 / 签名失败。
    #[error(transparent)]
    Params(#[from] crate::params::ParamsError),
    /// 请求头契约漂移。
    #[error(transparent)]
    WireHeader(#[from] crate::http::WireHeaderError),
    /// 限流或预算耗尽。
    #[error("限流: {0}")]
    RateLimited(String),
    /// 传输失败。
    #[error("传输失败: {0}")]
    Transport(String),
    /// 响应解析失败。
    #[error("响应解析失败: {0}")]
    BadResponse(String),
    /// `bootstrap` 失败（`user/me` 未成功）。
    #[error("bootstrap user/me failed: {0}")]
    BootstrapFailed(String),
    /// `bootstrap` 的 `user/me` 没返回 `user_id`。
    #[error("bootstrap: user/me 未返回 user_id")]
    MissingUserId,
    /// 触发风控验证（461 / 471）。
    #[error("触发风控验证（HTTP {0}），请运行 xhsctl risk verify 交人工扫码")]
    RiskVerify(u16),
}

/// 风格 A 的返回结果。
#[derive(Debug, Clone)]
pub struct ApiResult {
    /// 响应 `success`。
    pub success: bool,
    /// 响应 `msg`。
    pub msg: String,
    /// 完整响应 JSON。
    pub json: Value,
}

impl ApiResult {
    /// 响应 `data` 字段（缺失时为 `Null`）。
    #[must_use]
    pub fn data(&self) -> &Value {
        &self.json["data"]
    }
}

/// 请求体。
#[derive(Debug, Clone, Copy)]
pub enum RequestBody<'a> {
    /// 无请求体。
    None,
    /// 原样字符串（不参与 JSON 序列化）。
    Raw(&'a str),
    /// JSON 值：按 `Value` 当前键序紧凑序列化（`serde_json` 开启 `preserve_order`）。
    Json(&'a Value),
}

impl RequestBody<'_> {
    /// 线上 body 文本。
    fn serialized(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::Raw(text) => (*text).to_owned(),
            Self::Json(value) => value.to_string(),
        }
    }

    /// 是否以 JSON 对象形态参与签名（`x4` = `object`）。
    fn is_json(&self) -> bool {
        matches!(self, Self::Json(_))
    }
}

/// `search_note` 的筛选参数（默认值对应「综合排序 / 不限」）。
#[derive(Debug, Clone)]
pub struct SearchNoteParams<'a> {
    /// 搜索关键词。
    pub query: &'a str,
    /// 页码（从 1 开始）。
    pub page: i64,
    /// 0 综合, 1 最新, 2 最多点赞, 3 最多评论, 4 最多收藏。
    pub sort_type_choice: i64,
    /// 0 不限, 1 视频笔记, 2 普通笔记。
    pub note_type: i64,
    /// 0 不限, 1 一天内, 2 一周内, 3 半年内。
    pub note_time: i64,
    /// 0 不限, 1 已看过, 2 未看过, 3 已关注。
    pub note_range: i64,
    /// 0 不限, 1 同城, 2 附近。
    pub pos_distance: i64,
    /// 地理范围（对象会被紧凑序列化；字符串原样；空值写 `""`）。
    pub geo: Option<&'a Value>,
    /// 分页时复用同一个 `search_id`；缺省新生成。
    pub search_id: Option<&'a str>,
}

impl<'a> SearchNoteParams<'a> {
    /// 只给关键词、其余默认。
    #[must_use]
    pub fn new(query: &'a str) -> Self {
        Self {
            query,
            page: 1,
            sort_type_choice: 0,
            note_type: 0,
            note_time: 0,
            note_range: 0,
            pos_distance: 0,
            geo: None,
            search_id: None,
        }
    }
}

/// 归一化路径：去 query、去尾部 `/`、去头部 `/`。
fn normalize_path(api: &str) -> &str {
    let path = api.split('?').next().unwrap_or(api);
    path.trim_end_matches('/').trim_start_matches('/')
}

/// 需要 `x-rap-param` 的路径（§2.2）。
#[must_use]
pub fn needs_rap(api: &str) -> bool {
    const EXACT: &[&str] = &[
        "api/sns/web/v1/homefeed",
        "api/sns/web/v1/search/notes",
        "api/sns/web/v2/search/notes",
        "api/sns/web/v1/feed",
        "api/sns/web/v1/comment/post",
    ];
    let path = normalize_path(api);
    path.contains("api/sns/web/v1/user_posted") || EXACT.contains(&path)
}

/// 需要 `xy-direction` 的路径（§2.3）。
#[must_use]
pub fn needs_xy(api: &str) -> bool {
    let path = normalize_path(api);
    path == "api/sns/web/v1/homefeed" || path == "api/sns/web/v1/feed"
}

/// 需要 `cache-control` / `pragma: no-cache` 的路径（§2 第 7 步）。
fn needs_no_cache(api: &str) -> bool {
    let path = api.split('?').next().unwrap_or(api);
    matches!(
        path,
        "/api/sns/web/v1/config" | "/api/sns/web/v1/system_config" | "/api/sns/web/v2/user/me"
    )
}

fn random_u8() -> u8 {
    let mut byte = [0u8; 1];
    getrandom::fill(&mut byte).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
    byte[0]
}

fn random_u32() -> u32 {
    let mut bytes = [0u8; 4];
    getrandom::fill(&mut bytes).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
    u32::from_le_bytes(bytes)
}

/// 32 位随机数（1..=0x7fff_fffe，`search_id` 的随机部分取值范围）。
fn random_search_part() -> u64 {
    let value = random_u32() % 0x7fff_fffd + 1;
    u64::from(value)
}

/// `[a-z0-9]` 随机 ASCII 串（xhshow 的 `generate_random_ascii` 字符集）。
fn random_ascii(length: usize) -> String {
    const CHARSET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut out = String::with_capacity(length);
    while out.len() < length {
        let mut buffer = [0u8; 32];
        getrandom::fill(&mut buffer).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
        for &byte in &buffer {
            if out.len() == length {
                break;
            }
            out.push(char::from(CHARSET[usize::from(byte) % CHARSET.len()]));
        }
    }
    out
}

/// 生成 `x-rap-param`（xhshow 的参数分布：16 字节随机会话密钥/加密密钥、
/// 4–6 字符盐、随机 nonce/mask、mtime=当前秒、enc_time 60–240）。
#[must_use]
pub fn build_x_rap_param(api: &str, body: &str, timestamp_ms: u64) -> String {
    let inner_key = random_ascii(16);
    let aes_key = random_ascii(16);
    let salt = random_ascii(4 + usize::from(random_u8() % 3));
    let inner_key_bytes: [u8; 16] = inner_key.as_bytes().try_into().expect("16 字节");
    let aes_key_bytes: [u8; 16] = aes_key.as_bytes().try_into().expect("16 字节");
    let input = RapInput {
        api,
        body: RapBody::Raw(body),
        timestamp_ms,
        nonce: random_u32(),
        mask: 1 + (random_u8() % 255),
        inner_key: &inner_key_bytes,
        aes_key: &aes_key_bytes,
        salt: &salt,
        gzip_mtime: u32::try_from(timestamp_ms / 1000).unwrap_or(u32::MAX),
        enc_time: 60 + u32::from(random_u8() % 181),
        sdk_version: XRAP_SDK_VERSION,
        interaction_trace: None,
        environment_snapshot: None,
    };
    x_rap_param(&input)
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// `geo` 参数取值（§4.34）。
fn geo_text(geo: Option<&Value>) -> String {
    match geo {
        Some(Value::String(text)) => text.clone(),
        Some(value) if is_truthy(value) => value.to_string(),
        None | Some(_) => String::new(),
    }
}

fn sort_label(choice: i64) -> &'static str {
    match choice {
        1 => "time_descending",
        2 => "popularity_descending",
        3 => "comment_descending",
        4 => "collect_descending",
        _ => "general",
    }
}

fn note_type_label(note_type: i64) -> &'static str {
    match note_type {
        1 => "视频笔记",
        2 => "普通笔记",
        _ => "不限",
    }
}

fn note_time_label(note_time: i64) -> &'static str {
    match note_time {
        1 => "一天内",
        2 => "一周内",
        3 => "半年内",
        _ => "不限",
    }
}

fn note_range_label(note_range: i64) -> &'static str {
    match note_range {
        1 => "已看过",
        2 => "未看过",
        3 => "已关注",
        _ => "不限",
    }
}

fn pos_distance_label(pos_distance: i64) -> &'static str {
    match pos_distance {
        1 => "同城",
        2 => "附近",
        _ => "不限",
    }
}

/// 组装 `search_note` 的请求体（键序逐字对应 §4.34）。
#[must_use]
pub fn search_note_body(params: &SearchNoteParams<'_>, timestamp_ms: u64) -> Value {
    let search_id = match params.search_id {
        Some(id) => id.to_owned(),
        None => generate_search_id(timestamp_ms, random_search_part()),
    };
    let sort = sort_label(params.sort_type_choice);
    let body_note_type = if matches!(params.note_type, 0..=2) {
        params.note_type
    } else {
        0
    };
    let mut map = Map::new();
    map.insert("keyword".to_owned(), json!(params.query));
    map.insert("page".to_owned(), json!(params.page));
    map.insert("page_size".to_owned(), json!(20));
    map.insert("search_id".to_owned(), json!(search_id));
    map.insert("sort".to_owned(), json!(sort));
    map.insert("note_type".to_owned(), json!(body_note_type));
    map.insert("ext_flags".to_owned(), json!([]));
    map.insert("geo".to_owned(), json!(geo_text(params.geo)));
    map.insert("image_formats".to_owned(), json!(["jpg", "webp", "avif"]));
    map.insert(
        "session_id".to_owned(),
        json!(uuid::Uuid::new_v4().to_string()),
    );
    if params.note_time != 0 || params.note_range != 0 || params.pos_distance != 0 {
        map.insert(
            "filters".to_owned(),
            json!([
                {"tags": [sort], "type": "sort_type"},
                {"tags": [note_type_label(params.note_type)], "type": "filter_note_type"},
                {"tags": [note_time_label(params.note_time)], "type": "filter_note_time"},
                {"tags": [note_range_label(params.note_range)], "type": "filter_note_range"},
                {"tags": [pos_distance_label(params.pos_distance)], "type": "filter_pos_distance"},
            ]),
        );
    }
    Value::Object(map)
}

/// PC 业务接口客户端。
pub struct PcApi {
    /// 鉴权对象（Cookie、设备档案、`user_id`）。
    pub auth: PcAuth,
    /// 站点基址。
    pub endpoints: Endpoints,
    /// 传输层（chrome146 模拟档案）。
    pub http: WireClient,
    /// 限流器（默认 1 rps / 突发 3 / 日预算 800）。
    pub rate_limiter: RateLimiter,
    /// 重试策略（429/5xx 退避最多 3 次）。
    pub retry_policy: RetryPolicy,
}

impl PcApi {
    /// 新建客户端（`chrome146` 模拟档案）。
    ///
    /// # Errors
    /// TLS 档案名不合法返回 [`ApiError::Transport`]。
    pub fn new(auth: PcAuth) -> Result<Self, ApiError> {
        let http =
            WireClient::new("chrome146").map_err(|err| ApiError::Transport(err.to_string()))?;
        Ok(Self {
            auth,
            endpoints: Endpoints::default(),
            http,
            rate_limiter: RateLimiter::new(RateLimitConfig::default()),
            retry_policy: RetryPolicy::default(),
        })
    }

    /// 覆盖站点基址（测试注入用）。
    #[must_use]
    pub fn with_endpoints(mut self, endpoints: Endpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    /// 覆盖限流配置（测试可用高突发避免等待）。
    #[must_use]
    pub fn with_rate_limit(mut self, config: RateLimitConfig) -> Self {
        self.rate_limiter = RateLimiter::new(config);
        self
    }

    /// `bootstrap`：调 `user/me` 取 `user_id` 并写入 `auth`（§4.1）。
    ///
    /// # Errors
    /// `user/me` 失败返回 [`ApiError::BootstrapFailed`]；没有 `user_id` 返回
    /// [`ApiError::MissingUserId`]。
    pub async fn bootstrap(&mut self) -> Result<(), ApiError> {
        let result = self
            .get_user_me()
            .await
            .map_err(|err| ApiError::BootstrapFailed(err.to_string()))?;
        if !result.success {
            let msg = if result.msg.is_empty() {
                "user/me 返回 success=false".to_owned()
            } else {
                result.msg
            };
            return Err(ApiError::BootstrapFailed(msg));
        }
        let uid = result.json["data"]["user_id"].as_str().unwrap_or_default();
        if uid.is_empty() {
            return Err(ApiError::MissingUserId);
        }
        self.auth.set_user_id(uid)?;
        Ok(())
    }

    /// `get_user_me`：GET `/api/sns/web/v2/user/me`（带 `cache-control`/`pragma`，§4.6）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_me(&mut self) -> Result<ApiResult, ApiError> {
        // 直接走 request_signed：user/me 不命中 xy / RAP，也避免与 bootstrap 形成
        // 异步递归（bootstrap → get_user_me → request → bootstrap）
        self.auth.validate(false)?;
        let response = self
            .request_signed("/api/sns/web/v2/user/me", RequestBody::None, "GET", None)
            .await?;
        parse_result(&response)
    }

    /// `search_note`：POST `{so}/api/sns/web/v2/search/notes`（RAP 签名，§4.34）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn search_note(
        &mut self,
        params: &SearchNoteParams<'_>,
    ) -> Result<ApiResult, ApiError> {
        let timestamp_ms = u64::try_from(now_ms()).unwrap_or(0);
        let body = search_note_body(params, timestamp_ms);
        let so = self.endpoints.search.clone();
        self.request(
            "/api/sns/web/v2/search/notes",
            RequestBody::Json(&body),
            "POST",
            Some(&so),
        )
        .await
    }

    /// 通用入口（§2 的 1–12 步 + 重试策略）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn request(
        &mut self,
        api: &str,
        body: RequestBody<'_>,
        method: &str,
        target_origin: Option<&str>,
    ) -> Result<ApiResult, ApiError> {
        // 1) 鉴权校验
        self.auth.validate(false)?;
        // 2) xy 路径缺 user_id 时自动 bootstrap（bootstrap → get_user_me →
        //    request_signed，不走本函数，避免递归）
        if needs_xy(api) && self.auth.user_id.is_empty() {
            self.bootstrap().await?;
        }
        let mut retries_done: u32 = 0;
        loop {
            let response = self
                .request_signed(api, body, method, target_origin)
                .await?;
            let status = response.status;
            match classify_status(status) {
                StatusClass::Ok => return parse_result(&response),
                StatusClass::RiskVerify => return Err(ApiError::RiskVerify(status)),
                _ => match next_action(&self.retry_policy, status, retries_done, random_unit()) {
                    FailureAction::Retry { delay_ms, .. } => {
                        retries_done += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    }
                    FailureAction::HaltRiskVerify => return Err(ApiError::RiskVerify(status)),
                    FailureAction::Fail => return parse_result(&response),
                },
            }
        }
    }

    /// 签名请求装配与发送（§2 第 3–11 步；重试时重新签名以获得新 `seq`/`x-t`）。
    async fn request_signed(
        &mut self,
        api: &str,
        body: RequestBody<'_>,
        method: &str,
        target_origin: Option<&str>,
    ) -> Result<WireResponse, ApiError> {
        let body_text = body.serialized();
        let body_enum = if body_text.is_empty() {
            Body::None
        } else if body.is_json() {
            Body::Object(&body_text)
        } else {
            Body::Raw(&body_text)
        };

        // 3) 签名上下文（tier 自动：指纹就绪 → 0301）
        let context = self
            .auth
            .profile
            .next_sign_context(api, None, None, None, None)?;
        // 4) b1（默认分支每次现算）
        let b1 = self.auth.profile.current_b1(Some(context.now), None);
        // 4.5) dsl 懒取（为空先 GET DS）
        if self.auth.profile.dsl.is_empty() {
            let dsl = fetch_dsl(
                &self.http,
                &self.endpoints.security,
                &self.auth.profile.release.user_agent,
            )
            .await
            .map_err(ApiError::Transport)?;
            self.auth.profile.set_dsl(&dsl);
            self.auth.dsl.clone_from(&self.auth.profile.dsl);
        }
        let dsl_pair = self.auth.dsl_pair(Some(context.now))?;
        // 5) 参数装配（业务：无 client hints、业务语言表、可选 xy-direction）
        let cookies = self.auth.cookies.clone();
        let doc_cookie = self.auth.sign_cookie();
        let web_ssk = self
            .auth
            .profile
            .local_storage
            .get("webSsk")
            .filter(|value| !value.is_empty())
            .and_then(|text| WebSsk::from_storage_json(text, "xhs-pc-web"));
        let xy = needs_xy(api);
        let input = SignedRequestInput {
            cookies: &cookies,
            api,
            body: body_enum,
            b1: Some(&b1),
            dsl_pair: &dsl_pair,
            doc_cookie: &doc_cookie,
            context: &context,
            sign_count: u32::try_from(self.auth.profile.session.sign_count).unwrap_or_default(),
            web_ssk: web_ssk.as_ref(),
            trace_headers: true,
            client_hints: false,
            accept_language: ACCEPT_LANGUAGE_BUSINESS,
            with_xy_direction: xy,
            user_id: &self.auth.user_id,
        };
        let signed = generate_request_params(&input)?;
        let mut headers = signed.headers;
        // 6) 浏览器不带 x-mns
        headers.retain(|(name, _)| name != "x-mns");
        // 7) 配置类路径加缓存头
        if needs_no_cache(api) {
            headers.push(("cache-control".to_owned(), "no-cache".to_owned()));
            headers.push(("pragma".to_owned(), "no-cache".to_owned()));
        }
        // 8) RAP
        if needs_rap(api) {
            let rap = build_x_rap_param(api, &body_text, u64::try_from(context.now).unwrap_or(0));
            headers.push(("x-rap-param".to_owned(), rap));
        }
        // 9) 目标 URL 与该主机视角的 Cookie
        let origin = target_origin.unwrap_or(self.endpoints.api.as_str());
        let target = format!("{origin}{api}");
        let combined = self
            .auth
            .cookie_store
            .cookies_for_url(&target, &self.auth.profile.cookie_map);
        let wire_cookie = cookie_header(&combined);
        // 10) 头顺序契约：选表 + 排序（严格模式）+ 注入 cookie / accept-encoding
        let names: Vec<&str> = headers.iter().map(|(name, _)| name.as_str()).collect();
        let has_content_type = names.contains(&"content-type");
        let order = select_pc_business_order(&names, method, has_content_type);
        let ordered =
            ordered_wire_headers(&headers, &order, &wire_cookie, ACCEPT_ENCODING, true, &[])?;
        // 11) 限流 + 发送
        self.rate_limiter
            .acquire()
            .await
            .map_err(|err| ApiError::RateLimited(err.to_string()))?;
        let request = WireRequest {
            method: method.to_ascii_uppercase(),
            url: target,
            headers: ordered,
            body: if body_text.is_empty() {
                None
            } else {
                Some(body_text.into_bytes())
            },
            timeout: Some(REQUEST_TIMEOUT),
        };
        self.http
            .execute(&request)
            .await
            .map_err(|err| ApiError::Transport(err.to_string()))
    }
}

fn random_unit() -> f64 {
    f64::from(random_u32()) / 4_294_967_296.0
}

fn parse_result(response: &WireResponse) -> Result<ApiResult, ApiError> {
    let json: Value = serde_json::from_slice(&response.body)
        .map_err(|err| ApiError::BadResponse(err.to_string()))?;
    let success = json["success"].as_bool().unwrap_or(false);
    let msg = json["msg"].as_str().unwrap_or("").to_owned();
    Ok(ApiResult { success, msg, json })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_normalization_and_markers() {
        assert_eq!(
            normalize_path("/api/sns/web/v1/feed?x=1"),
            "api/sns/web/v1/feed"
        );
        assert_eq!(
            normalize_path("/api/sns/web/v1/user_posted/"),
            "api/sns/web/v1/user_posted"
        );
        assert!(needs_rap("/api/sns/web/v2/search/notes"));
        assert!(needs_rap("/api/sns/web/v2/search/notes?keyword=x"));
        assert!(needs_rap("/api/sns/web/v1/user_posted?num=30&cursor="));
        assert!(needs_rap("/api/sns/web/v1/feed"));
        assert!(needs_rap("/api/sns/web/v1/homefeed"));
        assert!(!needs_rap("/api/sns/web/v1/homefeed/category"));
        assert!(!needs_rap("/api/sns/web/v2/user/me"));
        assert!(needs_xy("/api/sns/web/v1/homefeed"));
        assert!(needs_xy("/api/sns/web/v1/feed?x=1"));
        assert!(!needs_xy("/api/sns/web/v1/homefeed/category"));
        assert!(!needs_xy("/api/sns/web/v2/search/notes"));
        assert!(needs_no_cache("/api/sns/web/v2/user/me"));
        assert!(needs_no_cache("/api/sns/web/v1/config?x=1"));
        assert!(!needs_no_cache("/api/sns/web/v1/config2"));
    }

    #[test]
    fn search_note_body_matches_spec() {
        let params = SearchNoteParams::new("穿搭");
        let body = search_note_body(&params, 1_760_000_000_000);
        let keys: Vec<&str> = body
            .as_object()
            .expect("对象")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "keyword",
                "page",
                "page_size",
                "search_id",
                "sort",
                "note_type",
                "ext_flags",
                "geo",
                "image_formats",
                "session_id"
            ],
            "无筛选时不追加 filters"
        );
        assert_eq!(body["keyword"], "穿搭");
        assert_eq!(body["page"], 1);
        assert_eq!(body["page_size"], 20);
        assert_eq!(body["sort"], "general");
        assert_eq!(body["note_type"], 0);
        assert_eq!(body["ext_flags"], json!([]));
        assert_eq!(body["geo"], "");
        assert_eq!(body["image_formats"], json!(["jpg", "webp", "avif"]));
        assert_ne!(body["search_id"].as_str().expect("search_id"), "");
        let session = body["session_id"].as_str().expect("session_id");
        assert_eq!(session.len(), 36, "UUIDv4: {session}");
        assert!(body.get("filters").is_none());
    }

    #[test]
    fn search_note_filters_appended_only_with_time_range_or_distance() {
        let mut params = SearchNoteParams::new("穿搭");
        params.sort_type_choice = 2;
        params.note_type = 1;
        // 只改 sort/note_type 不追加 filters
        let body = search_note_body(&params, 0);
        assert!(body.get("filters").is_none());
        assert_eq!(body["sort"], "popularity_descending");
        assert_eq!(body["note_type"], 1);

        params.note_time = 1;
        params.note_range = 3;
        params.pos_distance = 2;
        let body = search_note_body(&params, 0);
        let filters = body["filters"].as_array().expect("filters");
        assert_eq!(filters.len(), 5);
        assert_eq!(
            filters[0],
            json!({"tags": ["popularity_descending"], "type": "sort_type"})
        );
        assert_eq!(
            filters[1],
            json!({"tags": ["视频笔记"], "type": "filter_note_type"})
        );
        assert_eq!(
            filters[2],
            json!({"tags": ["一天内"], "type": "filter_note_time"})
        );
        assert_eq!(
            filters[3],
            json!({"tags": ["已关注"], "type": "filter_note_range"})
        );
        assert_eq!(
            filters[4],
            json!({"tags": ["附近"], "type": "filter_pos_distance"})
        );
        // 键序：tags 在 type 之前
        let first: Vec<&str> = filters[0]
            .as_object()
            .expect("对象")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(first, ["tags", "type"]);
    }

    #[test]
    fn out_of_range_choices_fall_back_to_defaults() {
        let mut params = SearchNoteParams::new("x");
        params.sort_type_choice = 9;
        params.note_type = 7;
        params.note_time = 9;
        params.note_range = 9;
        params.pos_distance = 9;
        let body = search_note_body(&params, 0);
        assert_eq!(body["sort"], "general");
        assert_eq!(body["note_type"], 0);
        let filters = body["filters"].as_array().expect("filters");
        assert_eq!(filters[0]["tags"], json!(["general"]));
        assert_eq!(filters[1]["tags"], json!(["不限"]));
        assert_eq!(filters[2]["tags"], json!(["不限"]));
        assert_eq!(filters[3]["tags"], json!(["不限"]));
        assert_eq!(filters[4]["tags"], json!(["不限"]));
    }

    #[test]
    fn geo_handling() {
        assert_eq!(geo_text(None), "");
        assert_eq!(geo_text(Some(&json!(""))), "");
        assert_eq!(geo_text(Some(&json!(null))), "");
        assert_eq!(geo_text(Some(&json!({}))), "");
        assert_eq!(geo_text(Some(&json!([1, 2]))), "[1,2]");
        assert_eq!(
            geo_text(Some(&json!({"lat": 31.2, "lng": 121.4}))),
            r#"{"lat":31.2,"lng":121.4}"#
        );
        assert_eq!(geo_text(Some(&json!("上海市"))), "上海市");
    }

    #[test]
    fn search_id_reused_when_given() {
        let mut params = SearchNoteParams::new("x");
        params.search_id = Some("fixed-search-id");
        let body = search_note_body(&params, 0);
        assert_eq!(body["search_id"], "fixed-search-id");
    }

    #[test]
    fn rap_param_shape() {
        let rap = build_x_rap_param(
            "/api/sns/web/v2/search/notes",
            r#"{"keyword":"test"}"#,
            1_760_000_000_000,
        );
        assert!(!rap.is_empty(), "非空");
        // 长度合理（gzip + 信封 + base64）
        assert!(rap.len() > 100, "rap 长度 {}", rap.len());
        assert!(
            rap.bytes()
                .all(|b| b.is_ascii_graphic() || b == b'+' || b == b'/' || b == b'=')
        );
        assert_ne!(
            rap,
            build_x_rap_param(
                "/api/sns/web/v2/search/notes",
                "{\"keyword\":\"test\"}",
                1_760_000_000_000
            ),
            "随机参数使每次结果不同"
        );
    }

    #[test]
    fn random_ascii_charset() {
        let text = random_ascii(32);
        assert_eq!(text.len(), 32);
        assert!(
            text.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        );
        assert_ne!(random_ascii(32), text);
    }

    #[test]
    fn request_body_serialization() {
        assert_eq!(RequestBody::None.serialized(), "");
        assert!(!RequestBody::None.is_json());
        assert_eq!(RequestBody::Raw("abc").serialized(), "abc");
        assert!(!RequestBody::Raw("abc").is_json());
        let value = json!({"a": 1, "b": "中文"});
        assert_eq!(
            RequestBody::Json(&value).serialized(),
            r#"{"a":1,"b":"中文"}"#
        );
        assert!(RequestBody::Json(&value).is_json());
    }
}
