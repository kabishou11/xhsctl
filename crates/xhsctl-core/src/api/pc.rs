//! PC 业务接口（`XHS_Apis`）：通用签名请求装配 + 首批读接口。
//!
//! 对应 `docs/spec/06-api-pc.md` §2（`_request_params` 的 12 个步骤）与
//! §4 的方法规格。当前落地：`bootstrap`（`user/me` 取 `user_id`）、
//! `get_user_me`、`search_note`；其余读接口随 M2 补齐。
//!
//! 返回语义：业务层 `success`/`msg`/`json` 放进 [`ApiResult`]（对应上游风格 A
//! 的正常分支）；传输、解析、签名等异常以 `Err(ApiError)` 返回（对应上游
//! 风格 A 的 `except` 分支，`msg` 即错误文案）。

use std::collections::HashMap;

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
use crate::sign::ids::{generate_search_id, generate_search_request_id};
use crate::sign::rap::{RapBody, RapInput, XRAP_SDK_VERSION, x_rap_param};
use crate::sign::xs::WebSsk;
use crate::store::{BudgetStore, SearchSessionStore};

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
    /// 触发风控验证（461 / 471）：附带响应头 `verifyuuid`/`verifytype` 与响应体摘要。
    #[error(
        "触发风控验证（HTTP {status}）：verifyuuid={verify_uuid:?}，verifytype={verify_type:?}，响应={body}"
    )]
    RiskVerify {
        /// HTTP 状态码（461 / 471）。
        status: u16,
        /// `verifyuuid` 响应头（人工验证时使用）。
        verify_uuid: Option<String>,
        /// `verifytype` 响应头。
        verify_type: Option<String>,
        /// 响应体前 160 字符摘要。
        body: String,
    },
    /// 业务失败（响应 `success` 为假等）。
    #[error("{0}")]
    Api(String),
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

/// 启用 `--sign-format xyw` 时会改用 XYW_ 签名的数据接口白名单。
#[must_use]
pub fn needs_xyw(api: &str) -> bool {
    let path = normalize_path(api);
    matches!(
        path,
        "api/sns/web/v1/user_posted"
            | "api/sns/web/v1/user/otherinfo"
            | "api/sns/web/v1/note/like/page"
            | "api/sns/web/v2/note/collect/page"
    )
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

/// 搜索会话缓存键：关键词 + 排序 + 类型 + 时间/范围/距离/地理筛选。
///
/// 平台把筛选条件绑定在 `search_id` 上：同一 `search_id` 换筛选会被忽略，
/// 所以筛选任一不同都必须开新会话。
fn search_session_key(params: &SearchNoteParams<'_>) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
        params.query.trim(),
        sort_label(params.sort_type_choice),
        params.note_type,
        params.note_time,
        params.note_range,
        params.pos_distance,
        geo_text(params.geo),
    )
}

/// 笔记页非 2xx / 非风控失败的文案：3xx 时结合重定向目标给出可操作提示。
fn note_page_failure_message(status: u16, location: &str) -> String {
    if (300..400).contains(&status) {
        let detail = if location.contains("/404/") || location.contains("300031") {
            "当前笔记暂时无法浏览：平台要求带 xsec_token 才能打开笔记页"
        } else {
            "笔记页发生重定向"
        };
        return format!(
            "note page request failed (HTTP {status}): {detail}；请改用带 xsec_token 的分享链接（或 xhslink 短链），本人笔记可先运行 `xhsctl user me --notes` 缓存 token 后再试"
        );
    }
    format!("note page request failed (HTTP {status})")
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
    map.insert("geo".to_owned(), json!(geo_text(params.geo)));
    map.insert("image_formats".to_owned(), json!(["jpg", "webp", "avif"]));
    Value::Object(map)
}

/// 聚合翻页上限（防止大账号 / 爆款笔记一次拉爆每日预算）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AggregateLimits {
    /// 单个聚合方法最多翻页数。
    pub max_pages: usize,
    /// 单个聚合方法最多返回条数。
    pub max_items: usize,
}

impl Default for AggregateLimits {
    fn default() -> Self {
        Self {
            max_pages: 30,
            max_items: 500,
        }
    }
}

/// 签名格式：默认 `Xys`（XYS_ 信封）；`Xyw` 仅对数据接口白名单生效（见 [`needs_xyw`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SignFormat {
    /// 默认 XYS_ 信封。
    #[default]
    Xys,
    /// XYW_（AES-128-CBC）；用于 `user_posted` / `otherinfo` 等数据接口。
    Xyw,
}

/// CLI / MCP 对外 `--limit` 的硬上限（聚合条数硬顶）。
pub const MAX_ITEMS_LIMIT: usize = 500;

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
    /// 日预算持久化（`None` 表示不落盘，测试默认如此）。
    pub budget_store: Option<BudgetStore>,
    /// 聚合翻页上限。
    pub aggregate_limits: AggregateLimits,
    /// 签名格式（默认 XYS_；可选 XYW_，仅白名单数据接口生效）。
    pub sign_format: SignFormat,
    /// 会话持久化路径（设置后，响应轮换的 Cookie 会立即写回该文件）。
    pub session_path: Option<std::path::PathBuf>,
    /// 搜索会话缓存（跨进程复用 `search_id`；`None` 时仅进程内缓存）。
    pub search_session_store: Option<SearchSessionStore>,
    search_session_cache: HashMap<String, (String, i64)>,
}

impl PcApi {
    /// 新建客户端（`chrome146` 模拟档案）。
    ///
    /// # Errors
    /// TLS 档案名不合法返回 [`ApiError::Transport`]。
    pub fn new(auth: PcAuth) -> Result<Self, ApiError> {
        let http = WireClient::open("chrome146").map_err(ApiError::Transport)?;
        Ok(Self {
            auth,
            endpoints: Endpoints::default(),
            http,
            rate_limiter: RateLimiter::new(RateLimitConfig::default()),
            retry_policy: RetryPolicy::default(),
            budget_store: None,
            aggregate_limits: AggregateLimits::default(),
            sign_format: SignFormat::Xys,
            session_path: None,
            search_session_store: None,
            search_session_cache: HashMap::new(),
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

    /// 启用日预算跨进程持久化（启动时恢复已用次数，每次扣令牌后写回）。
    #[must_use]
    pub fn with_budget_store(mut self, store: BudgetStore) -> Self {
        store.restore_into(&mut self.rate_limiter);
        self.budget_store = Some(store);
        self
    }

    /// 覆盖聚合翻页上限。
    #[must_use]
    pub fn with_aggregate_limits(mut self, limits: AggregateLimits) -> Self {
        self.aggregate_limits = limits;
        self
    }

    /// 覆盖签名格式（`Xyw` 仅对数据接口白名单生效）。
    #[must_use]
    pub fn with_sign_format(mut self, format: SignFormat) -> Self {
        self.sign_format = format;
        self
    }

    /// 启用会话持久化：响应设置 Cookie 时立即写回 `session.json`（保持 0600）。
    #[must_use]
    pub fn with_session_path(mut self, path: std::path::PathBuf) -> Self {
        self.session_path = Some(path);
        self
    }

    /// 启用搜索会话缓存持久化（`search_sessions.json`，10 分钟内复用 `search_id`）。
    #[must_use]
    pub fn with_search_session_store(mut self, store: SearchSessionStore) -> Self {
        self.search_session_store = Some(store);
        self
    }

    /// 取得或创建搜索会话 `search_id`，返回 `(search_id, 是否新会话)`。
    ///
    /// `key` 由 [`search_session_key`] 生成：筛选条件不同必须换会话，
    /// 否则复用的 `search_id` 会让新筛选被平台忽略。
    fn acquire_search_session(
        &mut self,
        key: &str,
        timestamp_ms: u64,
    ) -> Result<(String, bool), ApiError> {
        let now_ms_i = i64::try_from(timestamp_ms).unwrap_or(i64::MAX);
        let new_id = generate_search_id(timestamp_ms, random_search_part());
        if let Some(store) = &self.search_session_store {
            return store.acquire(key, &new_id, now_ms_i).map_err(ApiError::Api);
        }
        self.search_session_cache
            .retain(|_, (_, last)| now_ms_i.saturating_sub(*last) <= SearchSessionStore::TTL_MS);
        if let Some((id, last)) = self.search_session_cache.get_mut(key) {
            *last = now_ms_i;
            return Ok((id.clone(), false));
        }
        while self.search_session_cache.len() >= SearchSessionStore::MAX_ENTRIES {
            let Some(oldest) = self
                .search_session_cache
                .iter()
                .min_by_key(|(_, (_, last))| *last)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.search_session_cache.remove(&oldest);
        }
        self.search_session_cache
            .insert(key.to_owned(), (new_id.clone(), now_ms_i));
        Ok((new_id, true))
    }

    /// 新搜索会话预热：onebox + filter（失败忽略，不阻断正式搜索）。
    async fn search_prewarm(&mut self, keyword: &str, search_id: &str) {
        let _ = self
            .search_onebox(keyword, Some(search_id), "web_search_user", None)
            .await;
        let _ = self.search_filter(keyword, search_id).await;
    }

    /// 把当前会话（含响应轮换后的 Cookie）写回磁盘。
    fn persist_session(&self) {
        if let Some(path) = &self.session_path {
            let store = crate::store::SessionStore::new(path.clone());
            let _ = store.save(&crate::store::SavedSession::from_auth(&self.auth));
        }
    }

    /// 获取一个限流令牌并把 `(day, used)` 写回预算文件。
    ///
    /// # Errors
    /// 预算耗尽或限流失败。
    pub(crate) async fn acquire_token(&mut self) -> Result<(), ApiError> {
        super::acquire_with_budget(&mut self.rate_limiter, self.budget_store.as_ref()).await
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
        // 异步递归（bootstrap → get_user_me → request → bootstrap）。
        // 但仍必须识别 461/471：绕过 request_response_with 不等于可以放行风控，
        // 否则 antiSpider 响应（`{"code":0,"success":true,"data":{}}`）会被当成成功结果。
        self.auth.validate(false)?;
        let response = self
            .request_signed(
                "/api/sns/web/v2/user/me",
                RequestBody::None,
                "GET",
                None,
                &[],
            )
            .await?;
        if matches!(classify_status(response.status), StatusClass::RiskVerify) {
            return Err(risk_verify_error(response.status, &response));
        }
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
        let (search_id, is_new_session) =
            if let Some(id) = params.search_id.filter(|id| !id.is_empty()) {
                (id.to_owned(), false)
            } else {
                self.acquire_search_session(&search_session_key(params), timestamp_ms)?
            };
        if is_new_session {
            self.search_prewarm(params.query, &search_id).await;
        }
        let page_params = SearchNoteParams {
            query: params.query,
            page: params.page,
            sort_type_choice: params.sort_type_choice,
            note_type: params.note_type,
            note_time: params.note_time,
            note_range: params.note_range,
            pos_distance: params.pos_distance,
            geo: params.geo,
            search_id: Some(&search_id),
        };
        let body = search_note_body(&page_params, timestamp_ms);
        let result = self
            .request(
                "/api/sns/web/v1/search/notes",
                RequestBody::Json(&body),
                "POST",
                None,
            )
            .await;
        if is_new_session && result.is_ok() {
            let _ = self.get_search_keyword(params.query).await;
        }
        result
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
        let response = self
            .request_response(api, body, method, target_origin)
            .await?;
        parse_result(&response)
    }

    /// 同 [`PcApi::request`]，但返回原始响应（需要读响应头 / 回写 Cookie 的调用用）。
    async fn request_response(
        &mut self,
        api: &str,
        body: RequestBody<'_>,
        method: &str,
        target_origin: Option<&str>,
    ) -> Result<WireResponse, ApiError> {
        self.request_response_with(api, body, method, target_origin, &[])
            .await
    }

    /// 带额外请求头的变体（`get_celestial_lt` 的 `c_device_id`）。
    async fn request_response_with(
        &mut self,
        api: &str,
        body: RequestBody<'_>,
        method: &str,
        target_origin: Option<&str>,
        extra_headers: &[(&str, &str)],
    ) -> Result<WireResponse, ApiError> {
        // 1) 鉴权校验
        self.auth.validate(false)?;
        // 2) xy 路径缺 user_id 时自动 bootstrap（bootstrap → get_user_me →
        //    request_signed，不走本函数，避免递归）
        if needs_xy(api) && self.auth.user_id.is_empty() {
            self.bootstrap().await?;
        }
        let mut retries_done: u32 = 0;
        loop {
            let response = match self
                .request_signed(api, body, method, target_origin, extra_headers)
                .await
            {
                Ok(response) => response,
                // GET 幂等：传输层失败（连接被拒 / 重置 / 超时）按重试策略有界重试。
                // 写操作不重试，避免重复提交；无状态码的失败也不会绕过 461 判定。
                Err(err)
                    if method.eq_ignore_ascii_case("GET")
                        && matches!(err, ApiError::Transport(_))
                        && retries_done < self.retry_policy.max_retries =>
                {
                    retries_done += 1;
                    let delay = self
                        .retry_policy
                        .backoff_with_jitter_ms(retries_done, random_unit());
                    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                    continue;
                }
                Err(err) => return Err(err),
            };
            let status = response.status;
            match classify_status(status) {
                StatusClass::Ok => return Ok(response),
                StatusClass::RiskVerify => return Err(risk_verify_error(status, &response)),
                _ => match next_action(&self.retry_policy, status, retries_done, random_unit()) {
                    FailureAction::Retry { delay_ms, .. } => {
                        retries_done += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    }
                    FailureAction::HaltRiskVerify => {
                        return Err(risk_verify_error(status, &response));
                    }
                    // 非 2xx 且不重试：交给调用方解析 JSON（上游 curl 不按状态码抛错）
                    FailureAction::Fail => return Ok(response),
                },
            }
        }
    }

    /// 为白名单数据接口生成 XYW_ 签名（GET 查询串按原顺序进内容串；POST 用 JSON body）。
    fn xyw_signature(&self, api: &str, method: &str, body_text: &str, timestamp_ms: u64) -> String {
        let (path, query) = api
            .split_once('?')
            .map_or((api, ""), |(path, query)| (path, query));
        let a1 = self.auth.a1();
        let app_id = self.auth.profile.release.app_id.as_str();
        if method.eq_ignore_ascii_case("GET") {
            if query.is_empty() {
                return crate::sign::creator::sign_xyw("GET", path, a1, app_id, None, timestamp_ms);
            }
            let mut map = Map::new();
            for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
                map.insert(key.into_owned(), Value::String(value.into_owned()));
            }
            let payload = Value::Object(map);
            return crate::sign::creator::sign_xyw(
                "GET",
                path,
                a1,
                app_id,
                Some(&payload),
                timestamp_ms,
            );
        }
        let payload: Value = serde_json::from_str(body_text).unwrap_or_else(|_| json!({}));
        crate::sign::creator::sign_xyw("POST", path, a1, app_id, Some(&payload), timestamp_ms)
    }

    /// 签名请求装配与发送（§2 第 3–11 步；重试时重新签名以获得新 `seq`/`x-t`）。
    #[expect(
        clippy::too_many_lines,
        reason = "§2 的 12 步装配按顺序集中展示，便于逐条对照规格"
    )]
    async fn request_signed(
        &mut self,
        api: &str,
        body: RequestBody<'_>,
        method: &str,
        target_origin: Option<&str>,
        extra_headers: &[(&str, &str)],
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
            with_xy_direction: false,
            user_id: &self.auth.user_id,
        };
        let signed = generate_request_params(&input)?;
        let mut headers = signed.headers;
        // 6) 浏览器不带 x-mns
        headers.retain(|(name, _)| name != "x-mns");
        for (name, value) in extra_headers {
            headers.retain(|(existing, _)| existing != *name);
            headers.push(((*name).to_owned(), (*value).to_owned()));
        }
        // 7) 配置类路径加缓存头
        if needs_no_cache(api) {
            headers.push(("cache-control".to_owned(), "no-cache".to_owned()));
            headers.push(("pragma".to_owned(), "no-cache".to_owned()));
        }
        // 8.5) 可选 XYW_ 签名：仅白名单数据接口替换 x-s，其余头保持不变
        if self.sign_format == SignFormat::Xyw && needs_xyw(api) {
            let xyw = self.xyw_signature(
                api,
                method,
                &body_text,
                u64::try_from(context.now).unwrap_or(0),
            );
            headers.retain(|(name, _)| name != "x-s");
            headers.push(("x-s".to_owned(), xyw));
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
        self.acquire_token().await?;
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

/// 循环聚合（风格 C）的结果。
#[derive(Debug, Clone)]
pub struct Collected {
    /// 是否全部成功。
    pub success: bool,
    /// 最后一条响应 / 异常的 `msg`。
    pub msg: String,
    /// 累计条目。
    pub items: Vec<Value>,
    /// 是否因翻页 / 条数上限提前截断（还有更多数据未拉取）。
    pub truncated: bool,
}

/// Python `urlencode` 语义的查询串（`quote_plus`：空格 → `+`，非 ASCII 按 UTF-8 编码）。
fn query(pairs: &[(&str, String)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

/// `_captured_json_body`：要求 mapping 且含全部必填键，原样返回（保留调用方键序）。
#[allow(dead_code, reason = "写门：仅库内保留（单测覆盖），CLI / MCP 不暴露")]
fn captured_json_body<'a>(
    data: &'a Value,
    required: &[&str],
    operation: &str,
) -> Result<&'a Value, ApiError> {
    let Some(map) = data.as_object() else {
        return Err(ApiError::Api(format!(
            "{operation} requires a mapping body"
        )));
    };
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|key| !map.contains_key(*key))
        .collect();
    if !missing.is_empty() {
        return Err(ApiError::Api(format!(
            "{operation} missing captured fields: {}",
            missing.join(",")
        )));
    }
    Ok(data)
}

/// 笔记链接 → `(note_id, xsec_token)`（路径末段 + query 最后一个 `xsec_token`）。
#[must_use]
pub fn parse_note_url(note_url: &str) -> (String, String) {
    parse_user_url(note_url)
}

/// 从文本（如小红书分享文案）中提取第一个 URL；找不到返回空串。
#[must_use]
pub fn extract_first_url(text: &str) -> String {
    let http = text.find("http://");
    let https = text.find("https://");
    let start = match (http, https) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => return String::new(),
    };
    let rest = &text[start..];
    let end = rest
        .find(|ch: char| !ch.is_ascii_graphic())
        .unwrap_or(rest.len());
    let mut candidate = &rest[..end];
    while let Some(last) = candidate.chars().last() {
        if matches!(
            last,
            '.' | ',' | ';' | '!' | ')' | ']' | '}' | '>' | '"' | '\'' | '`'
        ) {
            candidate = &candidate[..candidate.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    candidate.to_owned()
}

/// 是否为 `xhslink.com` 短链（仅接受 `http` / `https` 协议）。
#[must_use]
pub fn is_short_link(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    host == "xhslink.com" || host.ends_with(".xhslink.com")
}

/// 解析 `xhslink.com` 短链：跟随官方 302 跳转返回目标 URL（不携带 Cookie）。
///
/// 短链服务只返回跳转地址；调用方负责限流/风控守卫与解析目标链接。
pub async fn resolve_short_link(url: &str) -> Result<String, ApiError> {
    let parsed_input =
        url::Url::parse(url).map_err(|err| ApiError::Api(format!("短链格式非法: {err}")))?;
    if !matches!(parsed_input.scheme(), "http" | "https") || parsed_input.host_str().is_none() {
        return Err(ApiError::Api(format!("短链仅支持 http/https 协议: {url}")));
    }
    let release = crate::profile::PcReleaseProfile::v6_57_6();
    let http = WireClient::open(&release.tls_emulation).map_err(ApiError::Transport)?;
    let request = WireRequest {
        method: "GET".to_owned(),
        url: url.to_owned(),
        headers: vec![
            ("user-agent".to_owned(), release.user_agent.clone()),
            (
                "accept".to_owned(),
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8".to_owned(),
            ),
        ],
        body: None,
        timeout: Some(REQUEST_TIMEOUT),
    };
    let response = http
        .execute(&request)
        .await
        .map_err(|err| ApiError::Transport(err.to_string()))?;
    if (300..=399).contains(&response.status)
        && let Some(location) = response
            .header("location")
            .map(str::trim)
            .filter(|value| !value.is_empty())
    {
        if location.starts_with("http://") || location.starts_with("https://") {
            return Ok(location.to_owned());
        }
        if let Some(rest) = location.strip_prefix("//") {
            return Ok(format!("https:{rest}"));
        }
        if location.starts_with('/')
            && let Ok(parsed) = url::Url::parse(url)
        {
            let host = parsed.host_str().unwrap_or_default();
            return Ok(format!("{}://{host}{location}", parsed.scheme()));
        }
    }
    // 少数情况下短链返回 200 + HTML 内嵌目标地址：兜底提取含 explore / discovery 的链接
    let body = String::from_utf8_lossy(&response.body);
    for marker in [
        "xiaohongshu.com/explore/",
        "xiaohongshu.com/discovery/item/",
    ] {
        if body.contains(marker) {
            let candidate = extract_first_url(&body);
            if candidate.contains(marker) {
                return Ok(candidate);
            }
            // 页面里可能先出现静态资源 URL；从 marker 位置反推 http 前缀
            if let Some(position) = body.find(marker) {
                let head = &body[..position];
                if let Some(start) = head.rfind("http") {
                    let rest = &body[start..];
                    let end = rest
                        .find(|ch: char| !ch.is_ascii_graphic())
                        .unwrap_or(rest.len());
                    return Ok(rest[..end]
                        .trim_end_matches(['.', ',', ';', ')', ']', '>', '"', '\''])
                        .to_owned());
                }
            }
        }
    }
    Err(ApiError::Api(format!(
        "短链未返回跳转地址（HTTP {}）",
        response.status
    )))
}

/// 用户链接 → `(user_id, xsec_token)`：`user_id` 取路径末段，`xsec_token` 取 query 的
/// 最后一个同名值（对应上游 `urlparse` + `_get_query_params` 的语义）。
fn parse_user_url(user_url: &str) -> (String, String) {
    let parsed = url::Url::parse(user_url).ok();
    let user_id = parsed
        .as_ref()
        .map(|url| {
            url.path()
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_owned()
        })
        .unwrap_or_default();
    let xsec_token = parsed
        .as_ref()
        .map(|url| {
            url.query_pairs()
                .filter(|(key, _)| key == "xsec_token")
                .map(|(_, value)| value.into_owned())
                .last()
                .unwrap_or_default()
        })
        .unwrap_or_default();
    (user_id, xsec_token)
}

/// `get_note_no_water_img` 的纯字符串改写（§4.52）。
#[must_use]
pub fn no_water_img_url(img_url: &str) -> String {
    let cut = |text: &str| -> String {
        let text = text.split('!').next().unwrap_or(text);
        text.split('?').next().unwrap_or(text).to_owned()
    };
    let tail = |count: usize| -> String {
        let parts: Vec<&str> = img_url.split('/').collect();
        let start = parts.len().saturating_sub(count);
        parts[start..].join("/")
    };
    let token = if let Some(position) = img_url.find("notes_pre_post/") {
        let after = &img_url[position + "notes_pre_post/".len()..];
        format!("notes_pre_post/{}", cut(after))
    } else if img_url.contains("spectrum") {
        cut(&tail(2))
    } else if img_url.contains(".jpg") {
        cut(&tail(3))
    } else {
        cut(&tail(1))
    };
    format!("https://ci.xiaohongshu.com/{token}?imageView2/format/jpeg")
}

/// 从笔记页 HTML 提取 `xsec_token` 与 `xsec_source`（页面 SSR 元数据；找不到 token 返回 `None`）。
#[must_use]
pub fn extract_xsec_token_from_html(html: &str) -> Option<(String, String)> {
    fn valid_token(token: &str) -> bool {
        !token.is_empty()
            && token.len() <= 200
            && token
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '=' | '+' | '/'))
    }
    let token = html
        .find("\"xsec_token\":\"")
        .map(|start| &html[start + "\"xsec_token\":\"".len()..])
        .and_then(|rest| rest.split('"').next())
        .or_else(|| {
            html.find("xsec_token=")
                .map(|start| &html[start + "xsec_token=".len()..])
                .and_then(|rest| rest.split(['&', '"', '\'', '<']).next())
        })
        .map(str::trim)
        .filter(|token| valid_token(token))?
        .to_owned();
    let source = html
        .find("xsec_source=")
        .map(|start| &html[start + "xsec_source=".len()..])
        .and_then(|rest| rest.split(['&', '"', '\'', '<']).next())
        .map(str::trim)
        .filter(|source| !source.is_empty() && source.len() <= 50)
        .unwrap_or("pc_feed")
        .to_owned();
    Some((token, source))
}

/// 从笔记页 HTML 文本里取 `<meta name="og:video" content="...">`（非贪婪到首个 `">`）。
fn extract_og_video(html: &str) -> Option<String> {
    let marker = "<meta name=\"og:video\" content=\"";
    let start = html.find(marker)? + marker.len();
    let rest = &html[start..];
    let end = rest.find("\">")?;
    Some(rest[..end].to_owned())
}

impl PcApi {
    /// 该 API 的目标 URL。
    fn target_url(&self, api: &str, target_origin: Option<&str>) -> String {
        let origin = target_origin.unwrap_or(self.endpoints.api.as_str());
        format!("{origin}{api}")
    }

    /// 抓取笔记页 HTML（导航头 + 当前 Cookie）并从元数据解析 `xsec_token` / `xsec_source`。
    ///
    /// 仅在本地无 token 缓存、API 无法直接读取时使用；遇到 461/471 仍按风控验证直接返回错误。
    /// 新版笔记页要求带 `xsec_token` 才能打开：无 token 访问会 302 到 `/404`（`error_code=300031`），
    /// 此时返回带处置提示的错误，而不是裸的 HTTP 状态码。
    ///
    /// # Errors
    /// 传输失败、风控验证（461/471）、HTTP 4xx/5xx 或页面未暴露 `xsec_token`。
    pub async fn resolve_note_token_from_html(
        &mut self,
        note_id: &str,
    ) -> Result<(String, String), ApiError> {
        use crate::http::{
            ACCEPT_LANGUAGE_LOGIN, ACCEPT_NAVIGATION, PRIORITY_NAVIGATION, SEC_CH_UA_MOBILE,
            SEC_CH_UA_PLATFORM, tables,
        };
        let release = crate::profile::PcReleaseProfile::v6_57_6();
        let headers = vec![
            ("upgrade-insecure-requests".to_owned(), "1".to_owned()),
            ("user-agent".to_owned(), release.user_agent.clone()),
            ("sec-ch-ua".to_owned(), release.sec_ch_ua.clone()),
            ("sec-ch-ua-mobile".to_owned(), SEC_CH_UA_MOBILE.to_owned()),
            (
                "sec-ch-ua-platform".to_owned(),
                SEC_CH_UA_PLATFORM.to_owned(),
            ),
            ("accept".to_owned(), ACCEPT_NAVIGATION.to_owned()),
            (
                "accept-language".to_owned(),
                ACCEPT_LANGUAGE_LOGIN.to_owned(),
            ),
            ("priority".to_owned(), PRIORITY_NAVIGATION.to_owned()),
            ("sec-fetch-dest".to_owned(), "document".to_owned()),
            ("sec-fetch-mode".to_owned(), "navigate".to_owned()),
            ("sec-fetch-site".to_owned(), "none".to_owned()),
            ("sec-fetch-user".to_owned(), "?1".to_owned()),
        ];
        let origin = self.endpoints.web.clone();
        let target = format!("{origin}/explore/{note_id}");
        let combined = self
            .auth
            .cookie_store
            .cookies_for_url(&target, &self.auth.profile.cookie_map);
        let wire_cookie = cookie_header(&combined);
        let ordered = ordered_wire_headers(
            &headers,
            tables::PC_NAVIGATION,
            &wire_cookie,
            ACCEPT_ENCODING,
            true,
            &["cookie"],
        )?;
        self.acquire_token().await?;
        let request = WireRequest {
            method: "GET".to_owned(),
            url: target.clone(),
            headers: ordered,
            body: None,
            timeout: Some(REQUEST_TIMEOUT),
        };
        let response = self
            .http
            .execute(&request)
            .await
            .map_err(|err| ApiError::Transport(err.to_string()))?;
        match classify_status(response.status) {
            StatusClass::Ok => {}
            StatusClass::RiskVerify => return Err(risk_verify_error(response.status, &response)),
            _ => {
                return Err(ApiError::Api(note_page_failure_message(
                    response.status,
                    response.header("location").unwrap_or_default(),
                )));
            }
        }
        self.merge_response_cookies(&target, &response);
        let html = String::from_utf8_lossy(&response.body);
        extract_xsec_token_from_html(&html).ok_or_else(|| {
            ApiError::Api("note page did not expose xsec_token (HTML 元数据中未找到)".to_owned())
        })
    }

    /// 回写响应 Cookie（`_merge_response_cookies`）：非空时经
    /// `auth.update_cookies(updates, source_url=target)` 写回（`acw_tc` 按主机归档）。
    fn merge_response_cookies(&mut self, target: &str, response: &WireResponse) {
        let pairs = response.set_cookie_pairs();
        if pairs.is_empty() {
            return;
        }
        let text = pairs
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
        self.auth.update_cookies(&text, target);
        self.persist_session();
    }

    /// 原始响应请求入口（供 IM/直播等其它域复用；会回写响应 Cookie）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn request_raw(
        &mut self,
        api: &str,
        body: RequestBody<'_>,
        method: &str,
        target_origin: Option<&str>,
        extra_headers: &[(&str, &str)],
    ) -> Result<WireResponse, ApiError> {
        let response = self
            .request_response_with(api, body, method, target_origin, extra_headers)
            .await?;
        let target = self.target_url(api, target_origin);
        self.merge_response_cookies(&target, &response);
        Ok(response)
    }

    /// 需要回写响应 Cookie 的请求（§4.21–4.33）。
    async fn request_writeback(
        &mut self,
        api: &str,
        body: RequestBody<'_>,
        method: &str,
        target_origin: Option<&str>,
    ) -> Result<ApiResult, ApiError> {
        let response = self
            .request_response(api, body, method, target_origin)
            .await?;
        let target = self.target_url(api, target_origin);
        self.merge_response_cookies(&target, &response);
        parse_result(&response)
    }

    /// 把 `success == false` 视作失败（循环聚合用）。
    fn require_success(result: &ApiResult) -> Result<(), ApiError> {
        if result.success {
            Ok(())
        } else if result.msg.is_empty() {
            Err(ApiError::Api("success=false".to_owned()))
        } else {
            Err(ApiError::Api(result.msg.clone()))
        }
    }

    // ---------- §4.2 homefeed ----------

    /// §4.2 `get_homefeed_all_channel`：GET `/api/sns/web/v1/homefeed/category`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_homefeed_all_channel(&mut self) -> Result<ApiResult, ApiError> {
        self.request(
            "/api/sns/web/v1/homefeed/category",
            RequestBody::None,
            "GET",
            None,
        )
        .await
    }

    /// §4.3 `get_homefeed_recommend`：POST `/api/sns/web/v1/homefeed`（RAP + xy）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_homefeed_recommend(
        &mut self,
        params: &HomefeedParams<'_>,
    ) -> Result<ApiResult, ApiError> {
        let body = json!({
            "cursor_score": params.cursor_score,
            "num": params.num,
            "refresh_type": params.refresh_type,
            "note_index": params.note_index,
            "unread_begin_note_id": "",
            "unread_end_note_id": "",
            "unread_note_count": 0,
            "category": params.category,
            "search_key": "",
            "need_num": params.need_num,
            "image_scenes": ["FD_PRV_WEBP", "FD_WM_WEBP"],
        });
        self.request(
            "/api/sns/web/v1/homefeed",
            RequestBody::Json(&body),
            "POST",
            None,
        )
        .await
    }

    /// §4.4 `get_homefeed_recommend_by_num`：循环聚合主页推荐（每页 20）。
    ///
    /// # Errors
    /// 传输 / 解析类错误；业务失败返回 `success=false` 的 [`Collected`]。
    pub async fn get_homefeed_recommend_by_num(
        &mut self,
        category: &str,
        require_num: usize,
    ) -> Result<Collected, ApiError> {
        let limits = self.aggregate_limits;
        let requested = require_num;
        let require_num = requested.min(limits.max_items);
        let mut truncated = require_num < requested;
        let mut pages = 0usize;
        let mut cursor_score = Value::String(String::new());
        let mut refresh_type = 1i64;
        let mut note_index = 0i64;
        let mut items: Vec<Value> = Vec::new();
        let mut msg = String::new();
        loop {
            if pages >= limits.max_pages {
                truncated = true;
                break;
            }
            let params = HomefeedParams {
                category,
                cursor_score: &cursor_score,
                refresh_type,
                note_index,
                num: 20,
                need_num: 10,
            };
            let mut result = self.get_homefeed_recommend(&params).await?;
            msg = result.msg;
            if !result.success {
                return Ok(Collected {
                    success: false,
                    msg,
                    items,
                    truncated,
                });
            }
            pages += 1;
            let Some(data) = result.json.get_mut("data") else {
                break;
            };
            let Some(notes) = take_array(data, &["items"]) else {
                break;
            };
            items.extend(notes);
            cursor_score = data
                .get("cursor_score")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new()));
            refresh_type = 3;
            note_index += 20;
            if items.len() >= require_num {
                break;
            }
        }
        if items.len() > require_num {
            items.truncate(require_num);
        }
        Ok(Collected {
            success: true,
            msg,
            items,
            truncated,
        })
    }

    // ---------- §4.5 user ----------

    /// §4.5 `get_user_info`：GET `/api/sns/web/v1/user/otherinfo?target_user_id=...`。
    ///
    /// 上游在此方法里遇到 461/471 会走 `risk_qr_verify` 自动扫码；按合规边界
    /// （AGENTS.md）不自动验证，直接以 [`ApiError::RiskVerify`] 交人工。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_info(&mut self, user_id: &str) -> Result<ApiResult, ApiError> {
        let api = format!(
            "/api/sns/web/v1/user/otherinfo?{}",
            query(&[("target_user_id", user_id.to_owned())])
        );
        self.request(&api, RequestBody::None, "GET", None).await
    }

    /// §4.7 `get_user_note_info`：GET `/api/sns/web/v1/user_posted`（RAP）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_note_info(
        &mut self,
        user_id: &str,
        cursor: &str,
        _xsec_token: &str,
        _xsec_source: &str,
    ) -> Result<ApiResult, ApiError> {
        // 2026-12 线上参数：image_scenes；旧 xsec_token/xsec_source 已移除
        let api = format!(
            "/api/sns/web/v1/user_posted?{}",
            query(&[
                ("num", "30".to_owned()),
                ("cursor", cursor.to_owned()),
                ("user_id", user_id.to_owned()),
                ("image_scenes", "FD_WM_WEBP".to_owned()),
            ])
        );
        self.request(&api, RequestBody::None, "GET", None).await
    }

    /// §4.8 `get_user_all_notes`：从用户链接解析并翻页拉全（每页 30）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_all_notes(&mut self, user_url: &str) -> Result<Collected, ApiError> {
        let (user_id, xsec_token) = parse_user_url(user_url);
        self.collect_user_notes(&user_id, &xsec_token, "pc_search", UserNotesKind::Posted)
            .await
    }

    /// §4.9 `get_user_like_note_info`：GET `/api/sns/web/v1/note/like/page`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_like_note_info(
        &mut self,
        user_id: &str,
        cursor: &str,
        _xsec_token: &str,
        _xsec_source: &str,
    ) -> Result<ApiResult, ApiError> {
        let api = format!(
            "/api/sns/web/v1/note/like/page?{}",
            query(&[
                ("user_id", user_id.to_owned()),
                ("cursor", cursor.to_owned()),
                ("num", "30".to_owned()),
            ])
        );
        self.request(&api, RequestBody::None, "GET", None).await
    }

    /// §4.10 `get_user_all_like_note_info`（`xsec_source` 缺省 `pc_user`）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_all_like_note_info(
        &mut self,
        user_url: &str,
    ) -> Result<Collected, ApiError> {
        let (user_id, xsec_token) = parse_user_url(user_url);
        self.collect_user_notes(&user_id, &xsec_token, "pc_user", UserNotesKind::Liked)
            .await
    }

    /// §4.11 `get_user_collect_note_info`：GET `/api/sns/web/v2/note/collect/page`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_collect_note_info(
        &mut self,
        user_id: &str,
        cursor: &str,
        _xsec_token: &str,
        _xsec_source: &str,
    ) -> Result<ApiResult, ApiError> {
        let api = format!(
            "/api/sns/web/v2/note/collect/page?{}",
            query(&[
                ("user_id", user_id.to_owned()),
                ("cursor", cursor.to_owned()),
                ("num", "30".to_owned()),
            ])
        );
        self.request(&api, RequestBody::None, "GET", None).await
    }

    /// §4.12 `get_user_all_collect_note_info`（`xsec_source` 缺省 `pc_search`）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_all_collect_note_info(
        &mut self,
        user_url: &str,
    ) -> Result<Collected, ApiError> {
        let (user_id, xsec_token) = parse_user_url(user_url);
        self.collect_user_notes(&user_id, &xsec_token, "pc_search", UserNotesKind::Collected)
            .await
    }

    /// 用户笔记 / 点赞 / 收藏的翻页聚合（§4.8/4.10/4.12 共用）。
    async fn collect_user_notes(
        &mut self,
        user_id: &str,
        xsec_token: &str,
        xsec_source: &str,
        kind: UserNotesKind,
    ) -> Result<Collected, ApiError> {
        let limits = self.aggregate_limits;
        let mut truncated = false;
        let mut pages = 0usize;
        let mut cursor = String::new();
        let mut items: Vec<Value> = Vec::new();
        let mut msg = String::new();
        loop {
            if pages >= limits.max_pages {
                truncated = true;
                break;
            }
            let mut result = match kind {
                UserNotesKind::Posted => {
                    self.get_user_note_info(user_id, &cursor, xsec_token, xsec_source)
                        .await?
                }
                UserNotesKind::Liked => {
                    self.get_user_like_note_info(user_id, &cursor, xsec_token, xsec_source)
                        .await?
                }
                UserNotesKind::Collected => {
                    self.get_user_collect_note_info(user_id, &cursor, xsec_token, xsec_source)
                        .await?
                }
            };
            msg = result.msg;
            if !result.success {
                return Ok(Collected {
                    success: false,
                    msg,
                    items,
                    truncated,
                });
            }
            pages += 1;
            let Some(data) = result.json.get_mut("data") else {
                break;
            };
            let Some(next_cursor) = data.get("cursor") else {
                break; // 没有 cursor 键 → 直接结束且本页不追加
            };
            cursor = value_to_string(next_cursor);
            if let Some(notes) = take_array(data, &["notes"]) {
                items.extend(notes);
            }
            if items.len() >= limits.max_items {
                items.truncate(limits.max_items);
                truncated = true;
                break;
            }
            if items.is_empty() || !data["has_more"].as_bool().unwrap_or(false) {
                break;
            }
        }
        Ok(Collected {
            success: true,
            msg,
            items,
            truncated,
        })
    }

    // ---------- §4.13 note ----------

    /// §4.13 `get_note_info`：POST `/api/sns/web/v1/feed`（RAP + xy）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_note_info(
        &mut self,
        note_id: &str,
        xsec_token: &str,
        xsec_source: &str,
    ) -> Result<ApiResult, ApiError> {
        let body = json!({
            "source_note_id": note_id,
            "image_formats": ["jpg", "webp", "avif"],
            "extra": {"need_body_topic": "1"},
            "xsec_source": xsec_source,
            "xsec_token": xsec_token,
        });
        self.request(
            "/api/sns/web/v1/feed",
            RequestBody::Json(&body),
            "POST",
            None,
        )
        .await
    }

    // ---------- §4.15–4.19 misc captures ----------

    /// §4.15 `share_code`：POST `/api/sns/web/share/code`（风格 B，不回写 Cookie）。
    ///
    /// # Errors
    /// `note_id` 为空或传输失败。
    pub async fn share_code(&mut self, note_id: &str) -> Result<ApiResult, ApiError> {
        if note_id.is_empty() {
            return Err(ApiError::Api(
                "share_code requires captured note_id".to_owned(),
            ));
        }
        let body = json!({"share_code": {"id": note_id}});
        self.request(
            "/api/sns/web/share/code",
            RequestBody::Json(&body),
            "POST",
            None,
        )
        .await
    }

    /// §4.16 `get_widgets`：POST `/api/sns/web/v2/widgets`（风格 B）。
    ///
    /// # Errors
    /// `note_id` 为空或传输失败。
    pub async fn get_widgets(
        &mut self,
        note_id: &str,
        source: &str,
        mode: i64,
        exp_flags: Option<&Value>,
    ) -> Result<ApiResult, ApiError> {
        if note_id.is_empty() {
            return Err(ApiError::Api(
                "get_widgets requires captured note_id".to_owned(),
            ));
        }
        let default_flags = json!({"web_support_related_search": true});
        let exp_flags = exp_flags.unwrap_or(&default_flags);
        let body = json!({
            "note_id": note_id,
            "scene": "web",
            "mode": mode,
            "source": source,
            "exp_flags": exp_flags,
        });
        self.request(
            "/api/sns/web/v2/widgets",
            RequestBody::Json(&body),
            "POST",
            None,
        )
        .await
    }

    /// §4.17 `worldcup_note_seo`：POST `/api/sns/web/worldcup/note/seo`（风格 B）。
    ///
    /// # Errors
    /// `note_ids` 为空或传输失败。
    pub async fn worldcup_note_seo(&mut self, note_ids: &[String]) -> Result<ApiResult, ApiError> {
        if note_ids.is_empty() {
            return Err(ApiError::Api(
                "worldcup_note_seo requires captured note_ids".to_owned(),
            ));
        }
        let body = json!({"note_ids": note_ids});
        self.request(
            "/api/sns/web/worldcup/note/seo",
            RequestBody::Json(&body),
            "POST",
            None,
        )
        .await
    }

    /// §4.18 `report_note_metrics`：POST `/api/sns/web/v1/note/metrics_report`（风格 B）。
    ///
    /// 写操作（上报浏览埋点）：仅库内保留，CLI / MCP 不暴露。
    ///
    /// # Errors
    /// 缺必填键或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn report_note_metrics(
        &mut self,
        data: &Value,
    ) -> Result<ApiResult, ApiError> {
        const REQUIRED: &[&str] = &[
            "note_id",
            "note_type",
            "report_type",
            "stress_test",
            "trace",
            "viewer",
            "author",
            "interaction",
            "note",
            "other",
        ];
        let body = captured_json_body(data, REQUIRED, "report_note_metrics")?;
        self.request(
            "/api/sns/web/v1/note/metrics_report",
            RequestBody::Json(body),
            "POST",
            None,
        )
        .await
    }

    /// §4.19 `report_history_web`：POST `/api/sns/v1/history/report_web`（`content-type: application/json`）。
    ///
    /// 写操作（上报浏览历史）：仅库内保留，CLI / MCP 不暴露。
    ///
    /// # Errors
    /// 缺必填键或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn report_history_web(&mut self, data: &Value) -> Result<ApiResult, ApiError> {
        const REQUIRED: &[&str] = &["events", "extra_map"];
        let body = captured_json_body(data, REQUIRED, "report_history_web")?;
        let response = self
            .request_response_with(
                "/api/sns/v1/history/report_web",
                RequestBody::Json(body),
                "POST",
                None,
                &[("content-type", "application/json")],
            )
            .await?;
        parse_result(&response)
    }

    // ---------- §4.20–4.33 search & config ----------

    /// §4.20 `get_search_keyword`：GET `/api/sns/web/v1/search/recommend?keyword=...`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_search_keyword(&mut self, word: &str) -> Result<ApiResult, ApiError> {
        let api = format!(
            "/api/sns/web/v1/search/recommend?{}",
            query(&[("keyword", word.to_owned())])
        );
        self.request(&api, RequestBody::None, "GET", None).await
    }

    /// §4.21 `get_web_config`：POST `/api/sns/web/v1/config`（空 body、无 content-type、回写 Cookie）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_web_config(&mut self) -> Result<ApiResult, ApiError> {
        self.request_writeback("/api/sns/web/v1/config", RequestBody::None, "POST", None)
            .await
    }

    /// §4.22 `get_system_config`：GET `/api/sns/web/v1/system/config`（缓存头、回写 Cookie）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_system_config(&mut self) -> Result<ApiResult, ApiError> {
        self.request_writeback(
            "/api/sns/web/v1/system/config",
            RequestBody::None,
            "GET",
            None,
        )
        .await
    }

    /// §4.23 `get_trending_queries`：GET `/api/sns/web/v1/search/trending/query`（回写 Cookie）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_trending_queries(
        &mut self,
        params: &TrendingQueriesParams<'_>,
    ) -> Result<ApiResult, ApiError> {
        let api = format!(
            "/api/sns/web/v1/search/trending/query?{}",
            query(&[
                ("source", params.source.to_owned()),
                ("search_type", params.search_type.to_owned()),
                ("last_query", params.last_query.to_owned()),
                ("last_query_time", params.last_query_time.to_string()),
                (
                    "word_request_situation",
                    params.word_request_situation.to_owned(),
                ),
                ("hint_word", params.hint_word.to_owned()),
                ("hint_word_type", params.hint_word_type.to_owned()),
                (
                    "hint_word_request_id",
                    params.hint_word_request_id.to_owned()
                ),
            ])
        );
        self.request_writeback(&api, RequestBody::None, "GET", None)
            .await
    }

    /// §4.24 `get_celestial_lt`：GET `/api/sns/web/v1/celestial/lt`（带 `c_device_id`，回写 Cookie）。
    ///
    /// # Errors
    /// `device_id` 为空或传输失败。
    pub async fn get_celestial_lt(&mut self, device_id: &str) -> Result<ApiResult, ApiError> {
        if device_id.is_empty() {
            return Err(ApiError::Api(
                "device_id must come from browser session storage".to_owned(),
            ));
        }
        let api = "/api/sns/web/v1/celestial/lt";
        let response = self
            .request_response_with(
                api,
                RequestBody::None,
                "GET",
                None,
                &[("c_device_id", device_id)],
            )
            .await?;
        let target = self.target_url(api, None);
        self.merge_response_cookies(&target, &response);
        parse_result(&response)
    }

    /// §4.25 `get_user_board`：GET `/api/sns/web/v1/board/user`（回写 Cookie）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_board(
        &mut self,
        user_id: &str,
        num: i64,
        page: i64,
    ) -> Result<ApiResult, ApiError> {
        let api = format!(
            "/api/sns/web/v1/board/user?{}",
            query(&[
                ("user_id", user_id.to_owned()),
                ("num", num.to_string()),
                ("page", page.to_string()),
            ])
        );
        self.request_writeback(&api, RequestBody::None, "GET", None)
            .await
    }

    /// §4.26 `get_dqa_recommend`：GET `{so}/api/sns/web/v1/dqa/recommend/query?source=...`（回写 Cookie）。
    ///
    /// # Errors
    /// `source` 为空或传输失败。
    pub async fn get_dqa_recommend(&mut self, source: &str) -> Result<ApiResult, ApiError> {
        if source.is_empty() {
            return Err(ApiError::Api(
                "source must match the captured browser query".to_owned(),
            ));
        }
        let api = format!(
            "/api/sns/web/v1/dqa/recommend/query?{}",
            query(&[("source", source.to_owned())])
        );
        let so = self.endpoints.search.clone();
        self.request_writeback(&api, RequestBody::None, "GET", Some(&so))
            .await
    }

    /// §4.27 `get_global_config`：GET `/api/sns/web/global/config`（回写 Cookie）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_global_config(&mut self) -> Result<ApiResult, ApiError> {
        self.request_writeback("/api/sns/web/global/config", RequestBody::None, "GET", None)
            .await
    }

    /// §4.28 `get_worldcup_display_period`：GET `/api/sns/web/worldcup/dots/display_period`（回写 Cookie）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_worldcup_display_period(&mut self) -> Result<ApiResult, ApiError> {
        self.request_writeback(
            "/api/sns/web/worldcup/dots/display_period",
            RequestBody::None,
            "GET",
            None,
        )
        .await
    }

    /// §4.29 `get_worldcup_live_bar`：GET `/api/sns/web/worldcup/live_bar`（回写 Cookie）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_worldcup_live_bar(&mut self) -> Result<ApiResult, ApiError> {
        self.request_writeback(
            "/api/sns/web/worldcup/live_bar",
            RequestBody::None,
            "GET",
            None,
        )
        .await
    }

    /// §4.30 `sync_search_history`：POST `{so}/api/sns/web/search/history/sync`（回写 Cookie）。
    ///
    /// 写操作（同步搜索历史）：仅库内保留，CLI / MCP 不暴露。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn sync_search_history(
        &mut self,
        query_text: &str,
        client_time: Option<i64>,
    ) -> Result<ApiResult, ApiError> {
        let timestamp = client_time.unwrap_or_else(now_ms);
        let body = json!({
            "client_time": timestamp,
            "ops": [{"act": "search", "q": query_text, "ct": timestamp}],
        });
        let so = self.endpoints.search.clone();
        self.request_writeback(
            "/api/sns/web/search/history/sync",
            RequestBody::Json(&body),
            "POST",
            Some(&so),
        )
        .await
    }

    /// §4.31 `sync_search_history_captured`：同接口的捕获体（`ops` 原样传入）。
    ///
    /// 写操作：仅库内保留，CLI / MCP 不暴露。
    ///
    /// # Errors
    /// `ops` 不是数组或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn sync_search_history_captured(
        &mut self,
        client_time: i64,
        ops: &Value,
    ) -> Result<ApiResult, ApiError> {
        if !ops.is_array() {
            return Err(ApiError::Api(
                "captured search-history ops must be a list".to_owned(),
            ));
        }
        let body = json!({"client_time": client_time, "ops": ops});
        let so = self.endpoints.search.clone();
        self.request_writeback(
            "/api/sns/web/search/history/sync",
            RequestBody::Json(&body),
            "POST",
            Some(&so),
        )
        .await
    }

    /// §4.32 `search_onebox`：POST `/api/sns/web/v1/search/onebox`（回写 Cookie）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn search_onebox(
        &mut self,
        query_text: &str,
        search_id: Option<&str>,
        biz_type: &str,
        request_id: Option<&str>,
    ) -> Result<ApiResult, ApiError> {
        let now = u64::try_from(now_ms()).unwrap_or(0);
        let search_id = search_id.filter(|value| !value.is_empty()).map_or_else(
            || generate_search_id(now, random_search_part()),
            ToOwned::to_owned,
        );
        let request_id = request_id.filter(|value| !value.is_empty()).map_or_else(
            || generate_search_request_id(random_search_part(), now),
            ToOwned::to_owned,
        );
        let body = json!({
            "keyword": query_text,
            "search_id": search_id,
            "biz_type": biz_type,
            "request_id": request_id,
        });
        self.request_writeback(
            "/api/sns/web/v1/search/onebox",
            RequestBody::Json(&body),
            "POST",
            None,
        )
        .await
    }

    /// §4.33 `search_filter`：GET `/api/sns/web/v1/search/filter`（回写 Cookie）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn search_filter(
        &mut self,
        keyword: &str,
        search_id: &str,
    ) -> Result<ApiResult, ApiError> {
        let api = format!(
            "/api/sns/web/v1/search/filter?{}",
            query(&[
                ("keyword", keyword.to_owned()),
                ("search_id", search_id.to_owned()),
            ])
        );
        self.request_writeback(&api, RequestBody::None, "GET", None)
            .await
    }

    // ---------- §4.36–4.37 search users ----------

    /// §4.36 `search_user`：POST `/api/sns/web/v1/search/usersearch`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn search_user(
        &mut self,
        query_text: &str,
        page: i64,
    ) -> Result<ApiResult, ApiError> {
        let now = now_ms();
        let body = json!({
            "keyword": query_text,
            "search_id": now.to_string(),
            "page": {"page_size": 20, "page": page},
        });
        self.request(
            "/web_api/sns/v1/search/user_info",
            RequestBody::Json(&body),
            "POST",
            None,
        )
        .await
    }

    /// §4.37 `search_some_user`：翻页拉用户（每页 15，`request_id` 每页新生成）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn search_some_user(
        &mut self,
        query_text: &str,
        require_num: usize,
    ) -> Result<Collected, ApiError> {
        let limits = self.aggregate_limits;
        let requested = require_num;
        let require_num = requested.min(limits.max_items);
        let mut truncated = require_num < requested;
        let mut pages = 0usize;
        let mut page = 1i64;
        let mut users: Vec<Value> = Vec::new();
        let mut msg = String::new();
        loop {
            if pages >= limits.max_pages {
                truncated = true;
                break;
            }
            let mut result = self.search_user(query_text, page).await?;
            msg = result.msg;
            if !result.success {
                return Ok(Collected {
                    success: false,
                    msg,
                    items: users,
                    truncated,
                });
            }
            pages += 1;
            let Some(data) = result.json.get_mut("data") else {
                break;
            };
            let Some(batch) = take_array(data, &["users", "user_info_dtos"]) else {
                break;
            };
            users.extend(batch);
            page += 1;
            if users.len() >= require_num || !data["has_more"].as_bool().unwrap_or(false) {
                break;
            }
        }
        if users.len() > require_num {
            users.truncate(require_num);
        }
        Ok(Collected {
            success: true,
            msg,
            items: users,
            truncated,
        })
    }

    /// §4.35 `search_some_note`：翻页搜索笔记（每页 20，共用同一个 `search_id`）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn search_some_note(
        &mut self,
        params: &SearchNoteParams<'_>,
        require_num: usize,
    ) -> Result<Collected, ApiError> {
        let limits = self.aggregate_limits;
        let requested = require_num;
        let require_num = requested.min(limits.max_items);
        let mut truncated = require_num < requested;
        let mut pages = 0usize;
        let now = u64::try_from(now_ms()).unwrap_or(0);
        let (search_id, is_new_session) =
            self.acquire_search_session(&search_session_key(params), now)?;
        if is_new_session {
            self.search_prewarm(params.query, &search_id).await;
        }
        let mut page = 1i64;
        let mut items: Vec<Value> = Vec::new();
        let mut msg = String::new();
        loop {
            if pages >= limits.max_pages {
                truncated = true;
                break;
            }
            let page_params = SearchNoteParams {
                query: params.query,
                page,
                sort_type_choice: params.sort_type_choice,
                note_type: params.note_type,
                note_time: params.note_time,
                note_range: params.note_range,
                pos_distance: params.pos_distance,
                geo: params.geo,
                search_id: Some(&search_id),
            };
            let mut result = self.search_note(&page_params).await?;
            msg = result.msg;
            if !result.success {
                return Ok(Collected {
                    success: false,
                    msg,
                    items,
                    truncated,
                });
            }
            pages += 1;
            let Some(data) = result.json.get_mut("data") else {
                break;
            };
            let Some(batch) = take_array(data, &["items"]) else {
                break;
            };
            items.extend(batch);
            page += 1;
            if items.len() >= require_num || !data["has_more"].as_bool().unwrap_or(false) {
                break;
            }
        }
        if items.len() > require_num {
            items.truncate(require_num);
        }
        if is_new_session {
            let _ = self.get_search_keyword(params.query).await;
        }
        Ok(Collected {
            success: true,
            msg,
            items,
            truncated,
        })
    }

    // ---------- §4.39–4.43 comments ----------

    /// §4.39 `get_note_out_comment`：GET `/api/sns/web/v2/comment/page`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_note_out_comment(
        &mut self,
        note_id: &str,
        cursor: &str,
        xsec_token: &str,
    ) -> Result<ApiResult, ApiError> {
        let api = format!(
            "/api/sns/web/v2/comment/page?{}",
            query(&[
                ("note_id", note_id.to_owned()),
                ("cursor", cursor.to_owned()),
                ("top_comment_id", String::new()),
                ("image_formats", "jpg,webp,avif".to_owned()),
                ("xsec_token", xsec_token.to_owned()),
            ])
        );
        self.request(&api, RequestBody::None, "GET", None).await
    }

    /// §4.40 `get_note_all_out_comment`：翻页拉一级评论。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_note_all_out_comment(
        &mut self,
        note_id: &str,
        xsec_token: &str,
    ) -> Result<Collected, ApiError> {
        let limits = self.aggregate_limits;
        let mut truncated = false;
        let mut pages = 0usize;
        let mut cursor = String::new();
        let mut items: Vec<Value> = Vec::new();
        let mut msg = String::new();
        loop {
            if pages >= limits.max_pages {
                truncated = true;
                break;
            }
            let mut result = self
                .get_note_out_comment(note_id, &cursor, xsec_token)
                .await?;
            msg = result.msg;
            if !result.success {
                return Ok(Collected {
                    success: false,
                    msg,
                    items,
                    truncated,
                });
            }
            pages += 1;
            let Some(data) = result.json.get_mut("data") else {
                break;
            };
            let comments = take_array(data, &["comments"]).unwrap_or_default();
            let has_more = data["has_more"].as_bool().unwrap_or(false);
            if comments.is_empty() && !has_more {
                break;
            }
            let Some(next_cursor) = data.get("cursor") else {
                break;
            };
            cursor = value_to_string(next_cursor);
            items.extend(comments);
            if items.len() >= limits.max_items {
                items.truncate(limits.max_items);
                truncated = true;
                break;
            }
            if items.is_empty() || !has_more {
                break;
            }
        }
        Ok(Collected {
            success: true,
            msg,
            items,
            truncated,
        })
    }

    /// §4.41 `get_note_inner_comment`：GET `/api/sns/web/v2/comment/sub/page`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_note_inner_comment(
        &mut self,
        note_id: &str,
        root_comment_id: &str,
        cursor: &str,
        _xsec_token: &str,
    ) -> Result<ApiResult, ApiError> {
        let api = format!(
            "/api/sns/web/v2/comment/sub/page?{}",
            query(&[
                ("note_id", note_id.to_owned()),
                ("root_comment_id", root_comment_id.to_owned()),
                ("num", "30".to_owned()),
                ("cursor", cursor.to_owned()),
            ])
        );
        self.request(&api, RequestBody::None, "GET", None).await
    }

    /// §4.42 `get_note_all_inner_comment`：原地把二级评论补进 `comment["sub_comments"]`。
    ///
    /// 单条评论最多翻 `aggregate_limits.max_pages` 页（超出即停）。
    ///
    /// # Errors
    /// `comment` 缺 `id`/`note_id` 或传输失败。
    pub async fn get_note_all_inner_comment(
        &mut self,
        comment: &mut Value,
        xsec_token: &str,
    ) -> Result<(), ApiError> {
        let mut pages_left = self.aggregate_limits.max_pages;
        let _truncated = self
            .fetch_inner_comments(comment, xsec_token, &mut pages_left)
            .await?;
        Ok(())
    }

    /// 拉取一条一级评论的全部二级评论；返回是否因页数上限被截断。
    async fn fetch_inner_comments(
        &mut self,
        comment: &mut Value,
        xsec_token: &str,
        pages_left: &mut usize,
    ) -> Result<bool, ApiError> {
        if comment["sub_comment_has_more"].as_bool() != Some(true) {
            return Ok(false);
        }
        let note_id = comment["note_id"].as_str().unwrap_or_default().to_owned();
        let root_id = comment["id"].as_str().unwrap_or_default().to_owned();
        let mut cursor = value_to_string(&comment["sub_comment_cursor"]);
        let mut truncated = false;
        loop {
            if *pages_left == 0 {
                truncated = true;
                break;
            }
            *pages_left -= 1;
            let mut result = self
                .get_note_inner_comment(&note_id, &root_id, &cursor, xsec_token)
                .await?;
            Self::require_success(&result)?;
            let Some(data) = result.json.get_mut("data") else {
                break;
            };
            let sub = take_array(data, &["comments"]).unwrap_or_default();
            if let Some(list) = comment
                .get_mut("sub_comments")
                .and_then(Value::as_array_mut)
            {
                list.extend(sub);
            }
            if !data["has_more"].as_bool().unwrap_or(false) {
                break;
            }
            cursor = value_to_string(&data["cursor"]);
            if cursor.is_empty() {
                break;
            }
        }
        Ok(truncated)
    }

    /// §4.43 `get_note_all_comment`：一级评论 + 每条的子评论（原地补 `sub_comments`）。
    ///
    /// 受 `aggregate_limits` 约束：一级评论条数 ≤ `max_items`，全部二级评论翻页请求
    /// 合计 ≤ `max_pages`（防止爆款笔记产生数百次请求）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_note_all_comment(
        &mut self,
        note_id: &str,
        xsec_token: &str,
    ) -> Result<Collected, ApiError> {
        let limits = self.aggregate_limits;
        let out = self.get_note_all_out_comment(note_id, xsec_token).await?;
        if !out.success {
            return Ok(out);
        }
        let Collected {
            success,
            msg,
            mut items,
            mut truncated,
        } = out;
        if items.len() > limits.max_items {
            items.truncate(limits.max_items);
            truncated = true;
        }
        let mut inner_pages_left = limits.max_pages;
        for comment in &mut items {
            if inner_pages_left == 0 {
                if comment["sub_comment_has_more"].as_bool() == Some(true) {
                    truncated = true;
                }
                continue;
            }
            if self
                .fetch_inner_comments(comment, xsec_token, &mut inner_pages_left)
                .await?
            {
                truncated = true;
            }
        }
        Ok(Collected {
            success,
            msg,
            items,
            truncated,
        })
    }

    // ---------- §4.44–4.50 notifications ----------

    /// §4.44 `get_unread_message`：GET `/api/sns/web/unread_count`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_unread_message(&mut self) -> Result<ApiResult, ApiError> {
        self.request("/api/sns/web/unread_count", RequestBody::None, "GET", None)
            .await
    }

    /// §4.45 `get_metions`：GET `/api/sns/web/v1/you/mentions`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_metions(&mut self, cursor: &str) -> Result<ApiResult, ApiError> {
        self.you_list("/api/sns/web/v1/you/mentions", cursor).await
    }

    /// §4.46 `get_all_metions`：翻页拉全部 @ 我（每页 20）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_all_metions(&mut self) -> Result<Collected, ApiError> {
        self.collect_you_list("/api/sns/web/v1/you/mentions").await
    }

    /// §4.47 `get_likesAndcollects`：GET `/api/sns/web/v1/you/likes`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_likes_and_collects(&mut self, cursor: &str) -> Result<ApiResult, ApiError> {
        self.you_list("/api/sns/web/v1/you/likes", cursor).await
    }

    /// §4.48 `get_all_likesAndcollects`：翻页拉全部（每页 20）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_all_likes_and_collects(&mut self) -> Result<Collected, ApiError> {
        self.collect_you_list("/api/sns/web/v1/you/likes").await
    }

    /// §4.49 `get_new_connections`：GET `/api/sns/web/v1/you/connections`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_new_connections(&mut self, cursor: &str) -> Result<ApiResult, ApiError> {
        self.you_list("/api/sns/web/v1/you/connections", cursor)
            .await
    }

    /// §4.50 `get_all_new_connections`：翻页拉全部（每页 20）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_all_new_connections(&mut self) -> Result<Collected, ApiError> {
        self.collect_you_list("/api/sns/web/v1/you/connections")
            .await
    }

    async fn you_list(&mut self, path: &str, cursor: &str) -> Result<ApiResult, ApiError> {
        let api = format!(
            "{path}?{}",
            query(&[("num", "20".to_owned()), ("cursor", cursor.to_owned())])
        );
        self.request(&api, RequestBody::None, "GET", None).await
    }

    async fn collect_you_list(&mut self, path: &str) -> Result<Collected, ApiError> {
        let limits = self.aggregate_limits;
        let mut truncated = false;
        let mut pages = 0usize;
        let mut cursor = String::new();
        let mut items: Vec<Value> = Vec::new();
        let mut msg = String::new();
        loop {
            if pages >= limits.max_pages {
                truncated = true;
                break;
            }
            let mut result = self.you_list(path, &cursor).await?;
            msg = result.msg;
            if !result.success {
                return Ok(Collected {
                    success: false,
                    msg,
                    items,
                    truncated,
                });
            }
            pages += 1;
            let Some(data) = result.json.get_mut("data") else {
                break;
            };
            let batch = take_array(data, &["message_list"]).unwrap_or_default();
            let Some(next_cursor) = data.get("cursor") else {
                break;
            };
            cursor = value_to_string(next_cursor);
            items.extend(batch);
            if items.len() >= limits.max_items {
                items.truncate(limits.max_items);
                truncated = true;
                break;
            }
            if !data["has_more"].as_bool().unwrap_or(false) {
                break;
            }
        }
        Ok(Collected {
            success: true,
            msg,
            items,
            truncated,
        })
    }
}

/// 从响应 `data` 中取出数组字段（移动而非克隆），没有匹配键返回 `None`。
fn take_array(value: &mut Value, keys: &[&str]) -> Option<Vec<Value>> {
    for key in keys {
        if let Some(slot) = value.get_mut(key) {
            let taken = slot.take();
            if let Value::Array(items) = taken {
                return Some(items);
            }
        }
    }
    None
}

/// 用户笔记列表的六键查询串（§4.7/4.9/4.11 同序）。
fn value_to_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `get_homefeed_recommend` 的参数（`cursor_score` 保持响应原类型）。
#[derive(Debug, Clone)]
pub struct HomefeedParams<'a> {
    /// 频道名（如 `homefeed_recommend`）。
    pub category: &'a str,
    /// 上一页响应的 `cursor_score`（原样回填）。
    pub cursor_score: &'a Value,
    /// 首屏 1，翻页 3。
    pub refresh_type: i64,
    /// 已拉取的笔记数（每页 +20）。
    pub note_index: i64,
    /// 每页请求数量（默认 20）。
    pub num: i64,
    /// 期望返回数量（默认 10）。
    pub need_num: i64,
}

/// `get_trending_queries` 的参数（默认值与上游一致）。
#[derive(Debug, Clone)]
pub struct TrendingQueriesParams<'a> {
    /// 来源（默认 `UserPage`）。
    pub source: &'a str,
    /// 类型（默认 `trend`）。
    pub search_type: &'a str,
    /// 上一次搜索词（默认空）。
    pub last_query: &'a str,
    /// 上一次搜索时间（默认 0）。
    pub last_query_time: i64,
    /// 请求场景（默认 `FIRST_ENTER`）。
    pub word_request_situation: &'a str,
    /// 提示词（默认空）。
    pub hint_word: &'a str,
    /// 提示词类型（默认空）。
    pub hint_word_type: &'a str,
    /// 提示词请求 ID（默认空）。
    pub hint_word_request_id: &'a str,
}

impl Default for TrendingQueriesParams<'_> {
    fn default() -> Self {
        Self {
            source: "UserPage",
            search_type: "trend",
            last_query: "",
            last_query_time: 0,
            word_request_situation: "FIRST_ENTER",
            hint_word: "",
            hint_word_type: "",
            hint_word_request_id: "",
        }
    }
}

/// 用户笔记列表的种类（翻页聚合用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UserNotesKind {
    Posted,
    Liked,
    Collected,
}

/// §4.51 `get_note_no_water_video` 的静态文档请求（无 Cookie、导航头）：
/// 取笔记页的 `<meta name="og:video" content="...">`。
///
/// # Errors
/// 传输失败或页面无 `og:video`。
pub async fn fetch_note_video_url(note_id: &str) -> Result<String, ApiError> {
    use crate::http::{
        ACCEPT_LANGUAGE_LOGIN, ACCEPT_NAVIGATION, PRIORITY_NAVIGATION, SEC_CH_UA_MOBILE,
        SEC_CH_UA_PLATFORM, tables,
    };
    let http = WireClient::open("chrome146").map_err(ApiError::Transport)?;
    let release = crate::profile::PcReleaseProfile::v6_57_6();
    let headers = vec![
        ("upgrade-insecure-requests".to_owned(), "1".to_owned()),
        ("user-agent".to_owned(), release.user_agent.clone()),
        ("sec-ch-ua".to_owned(), release.sec_ch_ua.clone()),
        ("sec-ch-ua-mobile".to_owned(), SEC_CH_UA_MOBILE.to_owned()),
        (
            "sec-ch-ua-platform".to_owned(),
            SEC_CH_UA_PLATFORM.to_owned(),
        ),
        ("accept".to_owned(), ACCEPT_NAVIGATION.to_owned()),
        (
            "accept-language".to_owned(),
            ACCEPT_LANGUAGE_LOGIN.to_owned(),
        ),
        ("priority".to_owned(), PRIORITY_NAVIGATION.to_owned()),
        ("sec-fetch-dest".to_owned(), "document".to_owned()),
        ("sec-fetch-mode".to_owned(), "navigate".to_owned()),
        ("sec-fetch-site".to_owned(), "none".to_owned()),
        ("sec-fetch-user".to_owned(), "?1".to_owned()),
    ];
    let ordered = ordered_wire_headers(
        &headers,
        tables::PC_NAVIGATION,
        "",
        ACCEPT_ENCODING,
        true,
        &["cookie"],
    )?;
    let request = WireRequest {
        method: "GET".to_owned(),
        url: format!("https://www.xiaohongshu.com/explore/{note_id}"),
        headers: ordered,
        body: None,
        timeout: Some(REQUEST_TIMEOUT),
    };
    let response = http
        .execute(&request)
        .await
        .map_err(|err| ApiError::Transport(err.to_string()))?;
    let html = String::from_utf8_lossy(&response.body);
    extract_og_video(&html)
        .ok_or_else(|| ApiError::Api("og:video meta not found in note page".to_owned()))
}

pub(crate) fn random_unit() -> f64 {
    f64::from(random_u32()) / 4_294_967_296.0
}

/// 把 461 / 471 响应转成带诊断信息的 [`ApiError::RiskVerify`]。
pub(crate) fn risk_verify_error(status: u16, response: &WireResponse) -> ApiError {
    let header = |name: &str| response.header(name).map(ToOwned::to_owned);
    let body: String = String::from_utf8_lossy(&response.body)
        .chars()
        .take(160)
        .collect();
    ApiError::RiskVerify {
        status,
        verify_uuid: header("verifyuuid"),
        verify_type: header("verifytype"),
        body,
    }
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
        assert!(needs_xyw("/api/sns/web/v1/user_posted?num=30"));
        assert!(needs_xyw(
            "/api/sns/web/v1/user/otherinfo?target_user_id=u1"
        ));
        assert!(needs_xyw("/api/sns/web/v1/note/like/page"));
        assert!(needs_xyw("/api/sns/web/v2/note/collect/page"));
        assert!(!needs_xyw("/api/sns/web/v2/user/me"));
        assert!(!needs_xyw("/api/sns/web/v2/search/notes"));
        // HTML 元数据 xsec_token 提取
        let html =
            r#"<script>window.__INITIAL_STATE__={"note":{"xsec_token":"AB12cd_-="}}</script>"#;
        assert_eq!(
            extract_xsec_token_from_html(html),
            Some(("AB12cd_-=".to_owned(), "pc_feed".to_owned()))
        );
        let link = r#"<link href="/explore/n1?xsec_token=tok123&xsec_source=pc_search">"#;
        assert_eq!(
            extract_xsec_token_from_html(link),
            Some(("tok123".to_owned(), "pc_search".to_owned()))
        );
        assert!(extract_xsec_token_from_html("<html>no token</html>").is_none());
        assert!(extract_xsec_token_from_html(r#"{"xsec_token":"bad token!"}"#).is_none());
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
                "filters",
                "geo",
                "image_formats"
            ],
            "v1 搜索始终带默认 filters，无 session_id"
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
        assert!(body.get("session_id").is_none());
        let default_filters = body["filters"].as_array().expect("filters");
        assert_eq!(default_filters.len(), 5);
        assert_eq!(
            default_filters[0],
            json!({"tags": ["general"], "type": "sort_type"})
        );
        assert_eq!(
            default_filters[1],
            json!({"tags": ["不限"], "type": "filter_note_type"})
        );
    }

    #[test]
    fn search_note_filters_reflect_sort_type_and_extended_filters() {
        let mut params = SearchNoteParams::new("穿搭");
        params.sort_type_choice = 2;
        params.note_type = 1;
        let body = search_note_body(&params, 0);
        assert_eq!(body["sort"], "popularity_descending");
        assert_eq!(body["note_type"], 1);
        let filters = body["filters"].as_array().expect("filters");
        assert_eq!(filters[0]["tags"], json!(["popularity_descending"]));
        assert_eq!(filters[1]["tags"], json!(["视频笔记"]));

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
    fn note_page_failure_message_explains_redirect_to_token_required() {
        for location in [
            "https://www.xiaohongshu.com/404/sec_x?redirectPath=%2Fexplore%2Fabc",
            "https://www.xiaohongshu.com/somewhere?error_code=300031",
        ] {
            let message = note_page_failure_message(302, location);
            assert!(message.contains("HTTP 302"), "{message}");
            assert!(message.contains("xsec_token"), "{message}");
            assert!(message.contains("user me --notes"), "{message}");
            assert!(message.contains("暂时无法浏览"), "{message}");
        }

        let generic = note_page_failure_message(302, "https://example.com/other");
        assert!(generic.contains("重定向"), "{generic}");

        assert_eq!(
            note_page_failure_message(500, ""),
            "note page request failed (HTTP 500)"
        );
    }

    #[test]
    fn search_session_key_includes_every_filter_dimension() {
        let base = SearchNoteParams::new("咖啡");
        let base_key = search_session_key(&base);
        // 相同筛选（含首尾空白）得到同一个键
        assert_eq!(
            base_key,
            search_session_key(&SearchNoteParams::new(" 咖啡 "))
        );

        let mut params = SearchNoteParams::new("咖啡");
        params.sort_type_choice = 1;
        assert_ne!(base_key, search_session_key(&params), "排序不同必须换会话");
        params.sort_type_choice = 0;

        params.note_type = 1;
        assert_ne!(
            base_key,
            search_session_key(&params),
            "笔记类型不同必须换会话"
        );
        params.note_type = 0;

        params.note_time = 1;
        assert_ne!(
            base_key,
            search_session_key(&params),
            "时间筛选不同必须换会话，否则平台会忽略新筛选"
        );
        params.note_time = 0;

        params.note_range = 2;
        assert_ne!(base_key, search_session_key(&params));
        params.note_range = 0;

        params.pos_distance = 1;
        assert_ne!(base_key, search_session_key(&params));
        params.pos_distance = 0;

        let geo = json!({"lat": 31.2, "lng": 121.4});
        params.geo = Some(&geo);
        assert_ne!(base_key, search_session_key(&params));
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

#[cfg(test)]
mod extra_tests {
    use super::*;

    #[test]
    fn query_encoding_matches_python() {
        let encoded = query(&[
            ("keyword", "穿搭 test".to_owned()),
            ("num", "30".to_owned()),
            ("empty", String::new()),
        ]);
        assert_eq!(encoded, "keyword=%E7%A9%BF%E6%90%AD+test&num=30&empty=");
    }

    #[test]
    fn no_water_img_rules() {
        assert_eq!(
            no_water_img_url(
                "https://sns-webpic-qc.xhscdn.com/2024/abc/notes_pre_post/1040g2sg31abc!nd_dft_wlteh_webp_3"
            ),
            "https://ci.xiaohongshu.com/notes_pre_post/1040g2sg31abc?imageView2/format/jpeg"
        );
        assert_eq!(
            no_water_img_url("https://sns-webpic-qc.xhscdn.com/a/b/spectrum/xyz!nd?foo=1"),
            "https://ci.xiaohongshu.com/spectrum/xyz?imageView2/format/jpeg"
        );
        assert_eq!(
            no_water_img_url("https://sns-webpic-qc.xhscdn.com/2024/abc/def.jpg!nd"),
            "https://ci.xiaohongshu.com/2024/abc/def.jpg?imageView2/format/jpeg"
        );
        assert_eq!(
            no_water_img_url("https://sns-webpic-qc.xhscdn.com/2024/abc/token"),
            "https://ci.xiaohongshu.com/token?imageView2/format/jpeg"
        );
    }

    #[test]
    fn user_url_parsing() {
        let (uid, token) = parse_user_url(
            "https://www.xiaohongshu.com/user/profile/5f3c1234?xsec_token=FIRST&xsec_source=pc_search&xsec_token=LAST",
        );
        assert_eq!(uid, "5f3c1234");
        assert_eq!(token, "LAST", "同名参数取最后一个");
        let (uid, token) = parse_user_url("https://www.xiaohongshu.com/user/profile/5f3c1234");
        assert_eq!(uid, "5f3c1234");
        assert_eq!(token, "");
    }

    #[test]
    fn og_video_extraction() {
        let html = r#"<html><meta name="og:video" content="https://sns-video.xhscdn.com/abc.mp4"><meta name="og:title" content="t"></html>"#;
        assert_eq!(
            extract_og_video(html).as_deref(),
            Some("https://sns-video.xhscdn.com/abc.mp4")
        );
        assert_eq!(extract_og_video("<html></html>"), None);
    }

    #[test]
    fn share_text_url_and_short_link_detection() {
        assert_eq!(
            extract_first_url(
                "74 咖啡探店指南 http://xhslink.com/a/short，复制本条信息，打开【小红书】App查看精彩内容！"
            ),
            "http://xhslink.com/a/short"
        );
        assert_eq!(
            extract_first_url("看看这个 <https://www.xiaohongshu.com/explore/n1?xsec_token=tok>。"),
            "https://www.xiaohongshu.com/explore/n1?xsec_token=tok"
        );
        assert_eq!(
            extract_first_url("plain text https://example.com/a?b=1, next"),
            "https://example.com/a?b=1"
        );
        assert_eq!(extract_first_url("没有链接"), "");
        assert!(is_short_link("http://xhslink.com/a/short"));
        assert!(is_short_link("https://www.xhslink.com/a/short"));
        assert!(!is_short_link("ftp://xhslink.com/a/short"));
        assert!(!is_short_link("javascript://xhslink.com/%0aalert(1)"));
        assert!(!is_short_link(
            "https://www.xiaohongshu.com/explore/n1?xsec_token=tok"
        ));
        assert!(!is_short_link("not a url"));
    }

    #[test]
    fn captured_body_validation() {
        let ok = json!({"events": [], "extra_map": {}});
        assert!(captured_json_body(&ok, &["events", "extra_map"], "report_history_web").is_ok());
        let err = captured_json_body(
            &json!({"events": []}),
            &["events", "extra_map"],
            "report_history_web",
        )
        .expect_err("缺键");
        assert!(
            matches!(err, ApiError::Api(ref message) if message.contains("missing captured fields: extra_map"))
        );
        let err = captured_json_body(&json!([1, 2]), &["events"], "report_note_metrics")
            .expect_err("非 mapping");
        assert!(
            matches!(err, ApiError::Api(ref message) if message.contains("requires a mapping body"))
        );
    }
}
