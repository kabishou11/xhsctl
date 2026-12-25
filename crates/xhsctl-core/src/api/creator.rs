//! 创作者平台（Creator）接口：`XHS_Creator_Apis` 的读接口子集（`docs/spec/07-api-creator.md`）。
//!
//! 已落地：`get_user_info`、`get_topic`、`get_location_info`、`get_posted_notes_page`、
//! `get_all_posted_notes`。登录链（二维码/手机号/from_pc_auth）与发布链
//! （上传/转码/`post_note`/XYW 签名）见 `docs/parity.md` 的待办项。
//!
//! `deviceTag != nop`（即 `security_ready` 为真、tier `0101`）时，按规格在 QuickJS 中
//! 执行服务端下发的 `_dsf` 程序（24 字节输入 → 16 字节，`DsSig::Provided`）；
//! `nop` 档走静态哈希（`DsSig::Static`）。

use std::collections::HashMap;

use indexmap::IndexMap;
use serde_json::{Value, json};

use crate::api::ApiError;
use crate::api::pc::{ApiResult, random_unit, risk_verify_error};
use crate::http::client::{REQUEST_TIMEOUT, WireClient, WireRequest, WireResponse};
use crate::http::cookies::{HostCookieStore, cookie_header, parse_cookie_kv};
use crate::http::{ACCEPT_ENCODING, ACCEPT_XHR, CREATOR_ORIGIN, ordered_wire_headers, tables};
use crate::policy::{
    FailureAction, RateLimitConfig, RateLimiter, RetryPolicy, StatusClass, classify_status,
    next_action,
};
use crate::profile::{CreatorReleaseProfile, Endpoints};
use crate::session::b1_runtime::CreatorB1RuntimeState;
use crate::session::context::creator_next_sign_context;
use crate::session::{CreatorMnsStages, CreatorSessionState, SessionRecovery, now_ms};
use crate::sign::b1::generate_b1;
use crate::sign::ids::{generate_x_b3_traceid, generate_xray_traceid};
use crate::sign::mns::{DsSig, Keystreams};
use crate::sign::xs::{Body, SignFullInput, SignProfile, sign_full};
use crate::store::BudgetStore;

/// 笔记管理页 referer。
pub const CREATOR_NOTE_MANAGER_REFERER: &str = "https://creator.xiaohongshu.com/new/note-manager";
/// 发布页 referer。
pub const CREATOR_PUBLISH_REFERER: &str =
    "https://creator.xiaohongshu.com/publish/publish?source=official&from=tab_switch";
/// Creator 业务默认 referer。
pub const CREATOR_HOME_REFERER: &str = "https://creator.xiaohongshu.com/";
/// Creator 新版首页 referer（账号资料 / 数据总览入口）。
pub const CREATOR_HOME_PAGE_REFERER: &str = "https://creator.xiaohongshu.com/new/home";
/// Creator 数据中心 referer。
pub const CREATOR_STATISTICS_REFERER: &str = "https://creator.xiaohongshu.com/statistics";
/// Creator 短语言表。
pub const CREATOR_ACCEPT_LANGUAGE: &str = "zh-CN,zh;q=0.9";
/// Creator 发布链路 Cookie 顺序（`CREATOR_PUBLISH_COOKIE_ORDER`）。
pub const CREATOR_PUBLISH_COOKIE_ORDER: &[&str] = &[
    "abRequestId",
    "ets",
    "a1",
    "webId",
    "gid",
    "x-rednote-datactry",
    "x-rednote-holderctry",
    "_gray_did",
    "id_token",
    "customer-sso-sid",
    "x-user-id-creator.xiaohongshu.com",
    "customerClientId",
    "access-token-creator.xiaohongshu.com",
    "galaxy_creator_session_id",
    "galaxy.creator.beaker.session.id",
    "web_session",
    "unread",
    "webBuild",
    "xsecappid",
    "acw_tc",
    "websectiga",
    "sec_poison_id",
    "loadts",
];

/// Creator 发布链路 Cookie 头：先按 [`CREATOR_PUBLISH_COOKIE_ORDER`]，再按到达顺序补余项。
#[must_use]
pub fn creator_publish_cookie_header(map: &IndexMap<String, String>) -> String {
    let mut ordered = IndexMap::new();
    for name in CREATOR_PUBLISH_COOKIE_ORDER {
        if let Some(value) = map.get(*name) {
            ordered.insert((*name).to_owned(), value.clone());
        }
    }
    for (name, value) in map {
        if !ordered.contains_key(name) {
            ordered.insert(name.clone(), value.clone());
        }
    }
    cookie_header(&ordered)
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
    bytes
}

/// Creator 设备档案（`CreatorDeviceProfile` 的读接口所需子集）。
pub struct CreatorProfile {
    /// Cookie 有序映射。
    pub cookies: IndexMap<String, String>,
    /// localStorage。
    pub local_storage: IndexMap<String, String>,
    /// sessionStorage。
    pub session_storage: IndexMap<String, String>,
    /// 会话状态机。
    pub session: CreatorSessionState,
    /// MNS 材料（bootstrap / ready）。
    pub stages: CreatorMnsStages,
    /// 版本组。
    pub release: CreatorReleaseProfile,
    /// 默认 b1 状态（`login` 档）。
    pub b1_state: CreatorB1RuntimeState,
    named_b1_states: HashMap<String, CreatorB1RuntimeState>,
    named_b1_values: HashMap<String, String>,
    /// DS 锚点（`getdss()` 值）。
    pub dsl: String,
    /// 服务端下发的 `_dsf` 程序（发布链用）。
    pub ds_program: String,
}

impl CreatorProfile {
    /// 由 Cookie 头串构造。
    ///
    /// # Errors
    /// 会话字段数值非法返回 [`SessionError`]。
    pub fn new(cookie_text: &str) -> Result<Self, crate::session::SessionError> {
        let cookies = parse_cookie_kv(cookie_text);
        let local_storage = IndexMap::new();
        let session_storage = IndexMap::new();
        let started = now_ms();
        let recovery = SessionRecovery {
            cookie: &cookies,
            local_storage: &local_storage,
            session_storage: &session_storage,
            started,
            has_websectiga: cookies
                .get("websectiga")
                .is_some_and(|value| !value.is_empty()),
            has_gid: cookies.get("gid").is_some_and(|value| !value.is_empty()),
            has_dsl: false,
        };
        let session = CreatorSessionState::recover(&recovery)?;
        let b1_state = CreatorB1RuntimeState::reference(Some(session.loadts), "login")
            .expect("login 档案名合法");
        Ok(Self {
            cookies,
            local_storage,
            session_storage,
            session,
            stages: CreatorMnsStages::reference(),
            release: CreatorReleaseProfile::current(),
            b1_state,
            named_b1_states: HashMap::new(),
            named_b1_values: HashMap::new(),
            dsl: String::new(),
            ds_program: String::new(),
        })
    }

    /// 当前 b1（`current_b1`）：具名分支按名缓存（永不过期），默认分支每次现算。
    pub fn current_b1(&mut self, timestamp_ms: Option<i64>, profile_name: Option<&str>) -> String {
        let Some(name) = profile_name else {
            let timestamp = timestamp_ms.filter(|ts| *ts != 0).unwrap_or_else(now_ms);
            return generate_b1(&self.b1_state.to_b1_options(timestamp));
        };
        if let Some(cached) = self.named_b1_values.get(name) {
            return cached.clone();
        }
        let loadts = self.session.loadts;
        let state = self
            .named_b1_states
            .entry(name.to_owned())
            .or_insert_with(|| {
                CreatorB1RuntimeState::reference(Some(loadts), name).unwrap_or_else(|_| {
                    CreatorB1RuntimeState::reference(Some(loadts), "login").expect("login 合法")
                })
            });
        let timestamp = match state.generated_at_offset_ms {
            Some(offset) => loadts + offset,
            None => timestamp_ms.filter(|ts| *ts != 0).unwrap_or_else(now_ms),
        };
        let value = generate_b1(&state.to_b1_options(timestamp));
        self.named_b1_values.insert(name.to_owned(), value.clone());
        value
    }

    /// `"dsllt;dsl"`（`dsl` 为空时后半是字面量 `undefined`）。
    pub fn dsl_pair(&mut self, timestamp_ms: Option<i64>) -> String {
        let timestamp = timestamp_ms.filter(|ts| *ts != 0).unwrap_or_else(now_ms);
        let dsllt = self.session.ensure_dsllt(timestamp, false);
        if self.dsl.is_empty() {
            format!("{dsllt};undefined")
        } else {
            format!("{dsllt};{}", self.dsl)
        }
    }

    /// 合并响应 Cookie：写入映射并联动会话状态（`update_cookies`）。
    pub fn update_cookies(&mut self, pairs: &[(String, String)]) {
        for (name, value) in pairs {
            self.cookies.insert(name.clone(), value.clone());
        }
        if let Some(loadts) = self.cookies.get("loadts").filter(|value| !value.is_empty())
            && let Ok(loadts) = loadts.trim().parse::<i64>()
        {
            self.session.loadts = loadts;
        }
        if let Some(ets) = self.cookies.get("ets").filter(|value| !value.is_empty())
            && let Ok(ets) = ets.trim().parse::<i64>()
        {
            self.session.ets = ets;
        }
        if self
            .cookies
            .get("websectiga")
            .is_some_and(|value| !value.is_empty())
            || self
                .cookies
                .get("gid")
                .is_some_and(|value| !value.is_empty())
        {
            self.session.security_ready = true;
        }
    }

    /// 合并响应 Cookie（`update_cookies` 的别名，保持既有调用）。
    pub fn merge_response_cookies(&mut self, pairs: &[(String, String)]) {
        self.update_cookies(pairs);
    }

    /// 指纹字段 `x57` 用的 document.cookie 视图（HttpOnly 登录凭证被剔除）。
    #[must_use]
    pub fn document_cookie(&self) -> String {
        crate::http::creator_document_cookie(&self.cookies)
    }

    /// 现算 Creator `profileData`（`profile_data_options` + `profile.js`）。
    ///
    /// # Errors
    /// 模板装配失败返回 [`crate::sign::profile::ProfileError`]。
    pub fn profile_data(
        &self,
        timestamp_ms: i64,
        location: &str,
        referer: &str,
    ) -> Result<String, crate::sign::profile::ProfileError> {
        use crate::sign::profile::{
            CreatorProfileOptions, ProfileTemplate, build_creator_profile_data,
        };
        let template = ProfileTemplate::embedded_creator();
        let cookie = self.document_cookie();
        let time_origin = crate::sign::b1::js_number(self.b1_state.time_origin_ms);
        build_creator_profile_data(
            &template,
            &CreatorProfileOptions {
                timestamp_ms,
                document_cookie: &cookie,
                time_origin: Some(&time_origin),
                location: Some(location),
                referer: Some(referer),
                fields_overrides: Vec::new(),
            },
        )
    }

    /// 签名用 Cookie 串：Creator 用**完整** cookie_map（与 PC 的 document_cookie 不同）。
    #[must_use]
    pub fn sign_cookie(&self) -> String {
        cookie_header(&self.cookies)
    }

    /// deviceTag 非 nop 时执行服务端下发的 `_dsf` 程序（24 字节输入 → 16 字节）。
    fn ds_sig_bytes(
        &self,
        context: &crate::session::context::CreatorSignContext,
        api: &str,
    ) -> Result<Option<[u8; 16]>, ApiError> {
        if context.device_tag == "nop" {
            return Ok(None);
        }
        if self.ds_program.is_empty() {
            return Err(ApiError::Api(
                "Creator mns0101 requires the server-issued DS program for exact _dsf".to_owned(),
            ));
        }
        let mut input = [0u8; 24];
        input[..8].copy_from_slice(&u64::try_from(context.now).unwrap_or(0).to_le_bytes());
        let digest = crate::sign::hash::md5(api.as_bytes());
        input[8..].copy_from_slice(&digest);
        crate::vm::run_dsf_program(&self.ds_program, input)
            .map(Some)
            .map_err(|err| ApiError::Api(err.to_string()))
    }

    /// 签名请求头（`generate_request_params` 的 Creator 版本）。
    ///
    /// # Errors
    /// 缺 `a1`、会话状态非法、`_dsf` 程序缺失或执行失败、签名失败。
    #[expect(
        clippy::too_many_lines,
        reason = "签名输入与头模板逐项对应上游 generate_request_params"
    )]
    pub fn signed_request_headers(
        &mut self,
        options: &CreatorSignOptions<'_>,
    ) -> Result<Vec<(String, String)>, ApiError> {
        let a1 = self
            .cookies
            .get("a1")
            .filter(|value| !value.is_empty())
            .cloned()
            .ok_or_else(|| ApiError::Api("Creator profile Cookie must contain a1".to_owned()))?;
        let context = creator_next_sign_context(
            options.tier,
            options.mns_profile,
            None,
            None,
            &mut self.session,
            &self.stages,
            &self.release,
            None,
            if self.ds_program.is_empty() {
                None
            } else {
                Some(self.ds_program.as_str())
            },
        )?;
        let b1 = self.current_b1(Some(context.now), Some(options.b1_profile));
        let dsl_pair = match options.dsl_pair {
            Some(value) => value.to_owned(),
            None => self.dsl_pair(Some(context.now)),
        };
        let ds_sig_bytes = self.ds_sig_bytes(&context, options.api)?;
        let ds_sig = match &ds_sig_bytes {
            Some(bytes) => DsSig::Provided(bytes.as_slice()),
            None => DsSig::Static,
        };
        let body = if options.body_text.is_empty() {
            Body::None
        } else {
            Body::Object(options.body_text)
        };
        let output = sign_full(&SignFullInput {
            api: options.api,
            body,
            a1: &a1,
            loadts: u64::try_from(context.loadts).unwrap_or(0),
            now: u64::try_from(context.now).unwrap_or(0),
            xt: None,
            version: context.version,
            seq: u32::try_from(context.seq).unwrap_or(0),
            env_const: context.env_const,
            env_fp_tail: context.env_fp_tail,
            tier: context.tier,
            device_tag: &context.device_tag,
            ds_sig,
            b1: Some(&b1),
            dsl_pair: &dsl_pair,
            keystreams: Keystreams::embedded(),
            sign_count: u32::try_from(context.sign_count).unwrap_or(0),
            b1b1: Some(&context.b1b1),
            web_ssk: None,
            ssk_random: u32::from_le_bytes(random_bytes::<4>()),
            profile: SignProfile {
                sign_version: &context.sign_version,
                app_id: &context.app_id,
                platform: &context.platform,
                web_build: &context.web_build,
            },
        })
        .map_err(|err| ApiError::Api(format!("Creator signer failed: {err}")))?;
        let r16 = random_bytes::<16>();
        let x_b3 = generate_x_b3_traceid(&r16);
        let r8 = random_bytes::<8>();
        let xray = generate_xray_traceid(
            u64::try_from(context.now).unwrap_or(0),
            u32::try_from(context.seq).unwrap_or(0),
            u64::from_le_bytes(r8),
        );
        let is_get = options.method.eq_ignore_ascii_case("GET");
        let mut headers: Vec<(String, String)> = vec![
            ("user-agent".to_owned(), context.user_agent.clone()),
            ("accept".to_owned(), ACCEPT_XHR.to_owned()),
            (
                "accept-language".to_owned(),
                CREATOR_ACCEPT_LANGUAGE.to_owned(),
            ),
            ("sec-fetch-dest".to_owned(), "empty".to_owned()),
            ("sec-fetch-mode".to_owned(), "cors".to_owned()),
            (
                "sec-fetch-site".to_owned(),
                options.sec_fetch_site.to_owned(),
            ),
            ("referer".to_owned(), options.referer.to_owned()),
            ("priority".to_owned(), "u=1, i".to_owned()),
        ];
        if options.include_authorization {
            headers.push(("authorization".to_owned(), String::new()));
        }
        if options.include_trace {
            headers.push(("x-b3-traceid".to_owned(), x_b3));
            headers.push(("x-xray-traceid".to_owned(), xray));
        }
        if options.include_origin.unwrap_or(!is_get) {
            headers.push(("origin".to_owned(), CREATOR_ORIGIN.to_owned()));
        }
        if !is_get {
            headers.push(("content-type".to_owned(), "application/json".to_owned()));
        }
        headers.push(("x-s".to_owned(), output.xs));
        headers.push(("x-t".to_owned(), output.xt));
        if let Some(xs_common) = output.xs_common {
            headers.push(("x-s-common".to_owned(), xs_common));
        }
        Ok(headers)
    }

    /// 生成请求头与 body（`generate_request_params` 的 Creator 子集）。
    #[expect(clippy::too_many_arguments, reason = "请求装配参数与上游签名一一对应")]
    fn signed_headers(
        &mut self,
        api: &str,
        body_text: &str,
        method: &str,
        referer: &str,
        sec_fetch_site: &str,
        b1_profile: &str,
        mns_profile: Option<&str>,
        tier: Option<&str>,
        include_trace: bool,
    ) -> Result<Vec<(String, String)>, ApiError> {
        self.signed_request_headers(&CreatorSignOptions {
            api,
            body_text,
            method,
            referer,
            sec_fetch_site,
            b1_profile,
            mns_profile,
            tier,
            include_trace,
            include_authorization: true,
            include_origin: None,
            dsl_pair: None,
        })
    }

    /// Cookie 里的 `a1`。
    #[must_use]
    pub fn a1(&self) -> &str {
        self.cookies.get("a1").map_or("", String::as_str)
    }
}

/// Creator 签名请求的装配选项（`_signed` 的可调项）。
#[derive(Debug, Clone)]
pub struct CreatorSignOptions<'a> {
    /// API 路径（含查询串；签名的 `api` 输入）。
    pub api: &'a str,
    /// 请求体文本（JSON 紧凑串；空串表示无 body）。
    pub body_text: &'a str,
    /// HTTP 方法。
    pub method: &'a str,
    /// referer 头。
    pub referer: &'a str,
    /// `sec-fetch-site` 头。
    pub sec_fetch_site: &'a str,
    /// b1 档案名。
    pub b1_profile: &'a str,
    /// MNS 具名档案。
    pub mns_profile: Option<&'a str>,
    /// 显式 MNS 档位（缺省自动）。
    pub tier: Option<&'a str>,
    /// 是否带 `x-b3-traceid` / `x-xray-traceid`。
    pub include_trace: bool,
    /// 是否带空 `authorization` 头。
    pub include_authorization: bool,
    /// 是否带 `origin`；缺省非 GET 才带。
    pub include_origin: Option<bool>,
    /// 显式 `dsl_pair`（`redcaptcha` / DS 拉取用 `{loadts};undefined`）。
    pub dsl_pair: Option<&'a str>,
}

/// Creator 请求的装配选项。
#[derive(Debug, Clone)]
pub struct CreatorRequestOptions<'a> {
    /// referer（缺省 `https://creator.xiaohongshu.com/`）。
    pub referer: Option<&'a str>,
    /// `sec-fetch-site`（缺省 `same-site`）。
    pub sec_fetch_site: &'a str,
    /// b1 档案（缺省 `login`；笔记管理用 `note_manager`）。
    pub b1_profile: &'a str,
    /// MNS 具名档案。
    pub mns_profile: Option<&'a str>,
    /// 记录追踪头（x-b3 / x-xray）——Creator 的 `_request_params` 始终带这两个头。
    pub include_trace_headers: bool,
}

impl Default for CreatorRequestOptions<'_> {
    fn default() -> Self {
        Self {
            referer: None,
            sec_fetch_site: "same-site",
            b1_profile: "login",
            mns_profile: None,
            include_trace_headers: true,
        }
    }
}

/// 创作者平台客户端。
pub struct CreatorApi {
    /// 设备档案。
    pub profile: CreatorProfile,
    /// 传输层（chrome150 模拟）。
    pub http: WireClient,
    /// 站点基址。
    pub endpoints: Endpoints,
    /// 主机级 Cookie 存储（`acw_tc` 按 host 隔离）。
    pub cookie_store: HostCookieStore,
    /// 限流器（默认 1 rps / 突发 3 / 日预算 800，与 PC 域同规则）。
    pub rate_limiter: RateLimiter,
    /// 重试策略（429/5xx 退避最多 3 次；461/471 不重试）。
    pub retry_policy: RetryPolicy,
    /// 日预算持久化（`None` 表示不落盘）。
    pub budget_store: Option<BudgetStore>,
    /// 最近一次 `post_note` 过程中已成功上传的媒体结果（提交失败时供本地发布历史重试）。
    pub last_upload_results: Vec<UploadMediaResult>,
    /// Creator 会话持久化路径（设置后响应轮换的 Cookie 立即写回）。
    pub session_path: Option<std::path::PathBuf>,
}

impl CreatorApi {
    /// 新建客户端。
    ///
    /// # Errors
    /// 会话字段非法或传输层构造失败。
    pub fn new(profile: CreatorProfile) -> Result<Self, ApiError> {
        let http = WireClient::open("chrome150").map_err(ApiError::Transport)?;
        Ok(Self {
            profile,
            http,
            endpoints: Endpoints::default(),
            cookie_store: HostCookieStore::new(),
            rate_limiter: RateLimiter::new(RateLimitConfig::default()),
            retry_policy: RetryPolicy::default(),
            budget_store: None,
            last_upload_results: Vec::new(),
            session_path: None,
        })
    }

    /// 注入主机级 Cookie 状态（会话恢复用）。
    #[must_use]
    pub fn with_cookie_store(mut self, store: HostCookieStore) -> Self {
        self.cookie_store = store;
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

    /// 启用 Creator 会话持久化：响应设置 Cookie 时立即写回 `creator_session.json`。
    #[must_use]
    pub fn with_session_path(mut self, path: std::path::PathBuf) -> Self {
        self.session_path = Some(path);
        self
    }

    /// 把当前 Creator 会话（含响应轮换后的 Cookie）写回磁盘，保留原有昵称/小红书号。
    fn persist_session(&self) {
        if let Some(path) = &self.session_path {
            let store = crate::store::CreatorSessionStore::new(path.clone());
            let mut saved = store.load().ok().flatten().unwrap_or_default();
            saved.cookies = cookie_header(&self.profile.cookies);
            saved.host_cookies = self.cookie_store.host_cookies_snapshot();
            saved.host_cookie_order = self.cookie_store.order_state();
            saved.local_storage.clone_from(&self.profile.local_storage);
            saved
                .session_storage
                .clone_from(&self.profile.session_storage);
            saved.dsl.clone_from(&self.profile.dsl);
            saved.ds_program.clone_from(&self.profile.ds_program);
            if saved.login_source.is_empty() {
                "qrcode".clone_into(&mut saved.login_source);
            }
            let _ = store.save(&saved);
        }
    }

    /// 获取一个限流令牌并把 `(day, used)` 写回预算文件。
    async fn acquire_token(&mut self) -> Result<(), ApiError> {
        super::acquire_with_budget(&mut self.rate_limiter, self.budget_store.as_ref()).await
    }

    /// 合并响应 Cookie：host 专属进桶，其余进档案并联动会话状态。
    fn absorb_response(&mut self, url: &str, response: &WireResponse) {
        let pairs = response.set_cookie_pairs();
        self.cookie_store
            .merge_response(&mut self.profile.cookies, url, &pairs, &[]);
        self.profile.update_cookies(&[]);
        if !pairs.is_empty() {
            self.persist_session();
        }
    }

    /// 由 Cookie 头串快捷构造。
    ///
    /// # Errors
    /// 同 [`CreatorApi::new`]。
    pub fn from_cookie_str(cookie_text: &str) -> Result<Self, ApiError> {
        let profile = CreatorProfile::new(cookie_text)?;
        Self::new(profile)
    }

    /// `_request_params` 的 Creator 子集：装配、限流、状态分类与退避重试。
    ///
    /// - 429 / 5xx：按 `retry_policy` 指数退避重试（每次重新签名，最多 3 次）；
    /// - 461 / 471：立即返回 [`ApiError::RiskVerify`]（交人工，不重试）；
    /// - 写接口（`/web_api/sns/v2/note`）不自动重试，避免重复发布。
    #[expect(clippy::too_many_arguments, reason = "与上游装配步骤一一对应")]
    async fn request_full(
        &mut self,
        api: &str,
        body_text: &str,
        method: &str,
        opts: &CreatorRequestOptions<'_>,
        order: &'static [&'static str],
        extra_headers: &[(&str, &str)],
        target_origin: Option<&str>,
    ) -> Result<(WireResponse, Vec<(String, String)>), ApiError> {
        let allow_retry = api != "/web_api/sns/v2/note";
        let mut retries_done = 0u32;
        loop {
            let (response, headers) = self
                .request_full_once(
                    api,
                    body_text,
                    method,
                    opts,
                    order,
                    extra_headers,
                    target_origin,
                )
                .await?;
            match classify_status(response.status) {
                StatusClass::Ok => return Ok((response, headers)),
                StatusClass::RiskVerify => {
                    return Err(risk_verify_error(response.status, &response));
                }
                _ => {
                    let action = if allow_retry {
                        next_action(
                            &self.retry_policy,
                            response.status,
                            retries_done,
                            random_unit(),
                        )
                    } else {
                        FailureAction::Fail
                    };
                    match action {
                        FailureAction::Retry { delay_ms, .. } => {
                            retries_done += 1;
                            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                        }
                        FailureAction::HaltRiskVerify => {
                            return Err(risk_verify_error(response.status, &response));
                        }
                        FailureAction::Fail => return Ok((response, headers)),
                    }
                }
            }
        }
    }

    /// 单次装配并发送（返回响应与线上头）。
    #[expect(clippy::too_many_arguments, reason = "与上游装配步骤一一对应")]
    async fn request_full_once(
        &mut self,
        api: &str,
        body_text: &str,
        method: &str,
        opts: &CreatorRequestOptions<'_>,
        order: &'static [&'static str],
        extra_headers: &[(&str, &str)],
        target_origin: Option<&str>,
    ) -> Result<(WireResponse, Vec<(String, String)>), ApiError> {
        let referer = opts.referer.unwrap_or(CREATOR_HOME_REFERER);
        let mut headers = self.profile.signed_headers(
            api,
            body_text,
            method,
            referer,
            opts.sec_fetch_site,
            opts.b1_profile,
            opts.mns_profile,
            None,
            opts.include_trace_headers,
        )?;
        for (name, value) in extra_headers {
            headers.push(((*name).to_owned(), (*value).to_owned()));
        }
        let origin = target_origin.unwrap_or(self.endpoints.creator_api.as_str());
        let target = format!("{origin}{api}");
        let combined = self
            .cookie_store
            .cookies_for_url(&target, &self.profile.cookies);
        let cookie_str = if origin == self.endpoints.creator_api {
            creator_publish_cookie_header(&combined)
        } else {
            cookie_header(&combined)
        };
        let ordered =
            ordered_wire_headers(&headers, order, &cookie_str, ACCEPT_ENCODING, true, &[])?;
        let request = WireRequest {
            method: method.to_ascii_uppercase(),
            url: target,
            headers: ordered.clone(),
            body: if body_text.is_empty() {
                None
            } else {
                Some(body_text.as_bytes().to_vec())
            },
            timeout: Some(REQUEST_TIMEOUT),
        };
        self.acquire_token().await?;
        let response = self
            .http
            .execute(&request)
            .await
            .map_err(|err| ApiError::Transport(err.to_string()))?;
        Ok((response, ordered))
    }

    /// `_request_params` 的 Creator 子集：装配并发送。
    #[expect(clippy::too_many_arguments, reason = "与上游装配步骤一一对应")]
    async fn request(
        &mut self,
        api: &str,
        body_text: &str,
        method: &str,
        opts: &CreatorRequestOptions<'_>,
        order: &'static [&'static str],
        extra_headers: &[(&str, &str)],
        target_origin: Option<&str>,
    ) -> Result<WireResponse, ApiError> {
        Ok(self
            .request_full(
                api,
                body_text,
                method,
                opts,
                order,
                extra_headers,
                target_origin,
            )
            .await?
            .0)
    }

    fn parse_result(response: &WireResponse) -> Result<ApiResult, ApiError> {
        let json: Value = serde_json::from_slice(&response.body)
            .map_err(|err| ApiError::BadResponse(err.to_string()))?;
        let success = json["success"].as_bool().unwrap_or(false);
        let msg = json["msg"]
            .as_str()
            .filter(|text| !text.is_empty())
            .map_or_else(
                || {
                    if success {
                        "成功".to_owned()
                    } else {
                        "登录态无效".to_owned()
                    }
                },
                ToOwned::to_owned,
            );
        Ok(ApiResult { success, msg, json })
    }

    /// §4.2 `get_user_info`：GET `{creator}/api/galaxy/user/info`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_info(&mut self) -> Result<ApiResult, ApiError> {
        let api = "/api/galaxy/user/info";
        let opts = CreatorRequestOptions {
            referer: Some(CREATOR_NOTE_MANAGER_REFERER),
            sec_fetch_site: "same-origin",
            b1_profile: "login",
            mns_profile: Some("publish_user_info"),
            include_trace_headers: true,
        };
        let response = self
            .request(
                api,
                "",
                "GET",
                &opts,
                tables::CREATOR_NOTE_MANAGER_USER_INFO,
                &[("cache-control", "no-cache"), ("pragma", "no-cache")],
                None,
            )
            .await?;
        let url = format!("{}{api}", self.endpoints.creator_api);
        self.absorb_response(&url, &response);
        Self::parse_result(&response)
    }

    /// §4.3 `get_topic`：POST `{edith}/web_api/sns/v1/search/topic`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_topic(&mut self, keyword: &str) -> Result<ApiResult, ApiError> {
        let body = json!({
            "keyword": keyword,
            "suggest_topic_request": {"title": "", "desc": format!("#{keyword}")},
            "page": {"page_size": 20, "page": 1},
        })
        .to_string();
        let opts = CreatorRequestOptions::default();
        let edith = self.endpoints.api.clone();
        let response = self
            .request(
                "/web_api/sns/v1/search/topic",
                &body,
                "POST",
                &opts,
                tables::CREATOR_SIGNED_POST,
                &[],
                Some(&edith),
            )
            .await?;
        Self::parse_result(&response)
    }

    /// §4.4 `get_location_info`：POST `{edith}/web_api/sns/v1/local/poi/creator/search`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_location_info(&mut self, keyword: &str) -> Result<ApiResult, ApiError> {
        let body = json!({
            "latitude": 31.161_327_166_987_615,
            "longitude": 121.453_018_093_526_32,
            "keyword": keyword,
            "page": 1,
            "size": 50,
            "source": "WEB",
            "type": 3,
        })
        .to_string();
        let opts = CreatorRequestOptions::default();
        let edith = self.endpoints.api.clone();
        let response = self
            .request(
                "/web_api/sns/v1/local/poi/creator/search",
                &body,
                "POST",
                &opts,
                tables::CREATOR_SIGNED_POST,
                &[],
                Some(&edith),
            )
            .await?;
        Self::parse_result(&response)
    }

    /// §4.12 `get_posted_notes_page`：GET `{creator}/api/galaxy/v2/creator/note/user/posted?tab=&page=`。
    ///
    /// 首次用 `note_manager` 档案，之后 `note_manager_steady`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_posted_notes_page(
        &mut self,
        page: i64,
        tab: i64,
    ) -> Result<ApiResult, ApiError> {
        let api = format!(
            "/api/galaxy/v2/creator/note/user/posted?{}",
            url_encode(&[("tab", tab.to_string()), ("page", page.to_string())])
        );
        let mns_profile = if self.profile.note_manager_signed() {
            "note_manager_steady"
        } else {
            "note_manager"
        };
        self.profile.mark_note_manager_signed();
        let opts = CreatorRequestOptions {
            referer: Some(CREATOR_NOTE_MANAGER_REFERER),
            sec_fetch_site: "same-origin",
            b1_profile: "note_manager",
            mns_profile: Some(mns_profile),
            include_trace_headers: true,
        };
        let response = self
            .request(
                &api,
                "",
                "GET",
                &opts,
                tables::CREATOR_NOTE_MANAGER,
                &[],
                None,
            )
            .await?;
        Self::parse_result(&response)
    }

    /// §4.14 `get_all_posted_notes`：按分页游标翻页聚合（`page == -1` 结束）。
    ///
    /// # Errors
    /// 传输 / 解析错误；业务失败或游标异常以 `success=false` 的 [`ApiResult`] 返回。
    pub async fn get_all_posted_notes(&mut self, tab: i64) -> Result<ApiResult, ApiError> {
        let mut page = 0i64;
        let mut notes: Vec<Value> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        loop {
            if !seen.insert(page) {
                return Ok(aggregate(
                    false,
                    format!("作品列表返回重复分页游标: {page}"),
                    notes,
                ));
            }
            let result = self.get_posted_notes_page(page, tab).await?;
            if !result.success {
                return Ok(aggregate(false, result.msg, notes));
            }
            let data = &result.json["data"];
            let Some(page_notes) = data.get("notes").and_then(Value::as_array) else {
                return Ok(aggregate(
                    false,
                    "作品列表 data.notes 不是数组".to_owned(),
                    notes,
                ));
            };
            notes.extend(page_notes.iter().cloned());
            let next = &data["page"];
            let Some(next_page) = next.as_i64() else {
                return Ok(aggregate(
                    false,
                    format!("作品列表分页游标无效: {next}"),
                    notes,
                ));
            };
            if next_page == -1 {
                break;
            }
            page = next_page;
        }
        Ok(aggregate(true, "成功".to_owned(), notes))
    }

    /// 下一条笔记管理/数据中心请求使用的 MNS 档案名（首次 `note_manager`，之后 steady）。
    fn analytics_mns_profile(&mut self) -> &'static str {
        if self.profile.note_manager_signed() {
            "note_manager_steady"
        } else {
            self.profile.mark_note_manager_signed();
            "note_manager"
        }
    }

    /// 数据中心 / 账号资料的签名 GET，并兼容 `{code:0,data}` 与 `{success:true}` 两种信封。
    async fn analytics_get(
        &mut self,
        api: &str,
        referer: &'static str,
    ) -> Result<ApiResult, ApiError> {
        let mns_profile = self.analytics_mns_profile();
        let opts = CreatorRequestOptions {
            referer: Some(referer),
            sec_fetch_site: "same-origin",
            b1_profile: "note_manager",
            mns_profile: Some(mns_profile),
            include_trace_headers: true,
        };
        let response = self
            .request(
                api,
                "",
                "GET",
                &opts,
                tables::CREATOR_NOTE_MANAGER,
                &[],
                None,
            )
            .await?;
        let url = format!("{}{api}", self.endpoints.creator_api);
        self.absorb_response(&url, &response);
        Self::parse_analytics_result(&response)
    }

    fn parse_analytics_result(response: &WireResponse) -> Result<ApiResult, ApiError> {
        let json: Value = serde_json::from_slice(&response.body)
            .map_err(|err| ApiError::BadResponse(err.to_string()))?;
        let code = json.get("code").and_then(Value::as_i64);
        let success = match json.get("success").and_then(Value::as_bool) {
            Some(flag) => flag,
            None => code.map_or_else(
                || json.get("data").is_some_and(|value| !value.is_null()),
                |value| value == 0,
            ),
        };
        let mut msg = json
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if msg.is_empty() {
            msg = if success {
                "成功".to_owned()
            } else {
                "Creator 接口返回失败".to_owned()
            };
        }
        Ok(ApiResult { success, msg, json })
    }

    /// Creator 账号资料：GET `/api/galaxy/creator/home/personal_info`。
    ///
    /// 返回粉丝/关注/获赞与成长等级等字段（原始 `data` 由归一化层转成稳定形状）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_personal_info(&mut self) -> Result<ApiResult, ApiError> {
        self.analytics_get(
            "/api/galaxy/creator/home/personal_info",
            CREATOR_HOME_PAGE_REFERER,
        )
        .await
    }

    /// Creator 数据总览：GET `/api/galaxy/v2/creator/datacenter/account/base`。
    ///
    /// 响应 `data` 同时包含 `set_seven` / `set_thirty` 两个周期桶。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_account_stats(&mut self) -> Result<ApiResult, ApiError> {
        self.analytics_get(
            "/api/galaxy/v2/creator/datacenter/account/base",
            CREATOR_HOME_PAGE_REFERER,
        )
        .await
    }

    /// 逐篇笔记指标单页：GET `/api/galaxy/creator/datacenter/note/analyze/list`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_note_analyze_page(
        &mut self,
        page_num: i64,
        page_size: i64,
    ) -> Result<ApiResult, ApiError> {
        let api = format!(
            "/api/galaxy/creator/datacenter/note/analyze/list?{}",
            url_encode(&[
                ("type", "0".to_owned()),
                ("page_size", page_size.to_string()),
                ("page_num", page_num.to_string()),
            ])
        );
        self.analytics_get(&api, CREATOR_STATISTICS_REFERER).await
    }

    /// 逐篇笔记指标聚合：最多取 `limit` 条（每页 10 条，最多 50 页）。
    ///
    /// # Errors
    /// 传输 / 解析错误。
    pub async fn get_all_note_analytics(&mut self, limit: usize) -> Result<ApiResult, ApiError> {
        const PAGE_SIZE: i64 = 10;
        const MAX_PAGES: i64 = 50;
        let limit = limit.max(1);
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut notes: Vec<Value> = Vec::new();
        let mut total: Option<i64> = None;
        let mut truncated = false;
        let mut page = 1i64;
        loop {
            let fetched = i64::try_from(notes.len()).unwrap_or(i64::MAX);
            if total.is_some_and(|total| fetched >= total) {
                break;
            }
            if fetched >= limit_i64 || page > MAX_PAGES {
                truncated = true;
                break;
            }
            let result = self.get_note_analyze_page(page, PAGE_SIZE).await?;
            if !result.success {
                return Ok(analytics_aggregate(
                    false, result.msg, notes, total, truncated,
                ));
            }
            let data = &result.json["data"];
            if let Some(value) = data.get("total").and_then(Value::as_i64) {
                total = Some(value);
            }
            let Some(infos) = data.get("note_infos").and_then(Value::as_array) else {
                return Ok(analytics_aggregate(
                    false,
                    "笔记分析列表 data.note_infos 不是数组".to_owned(),
                    notes,
                    total,
                    truncated,
                ));
            };
            if infos.is_empty() {
                break;
            }
            notes.extend(infos.iter().cloned());
            if infos.len() < usize::try_from(PAGE_SIZE).unwrap_or(10) {
                break;
            }
            page += 1;
        }
        if notes.len() > limit {
            notes.truncate(limit);
            truncated = true;
        }
        Ok(analytics_aggregate(
            true,
            "成功".to_owned(),
            notes,
            total,
            truncated,
        ))
    }

    /// 单篇笔记数据详情：聚合 `note/base`、观众趋势、观看来源与观众画像四个接口。
    ///
    /// # Errors
    /// 传输 / 解析错误；笔记录音不匹配或缺失时返回 `success=false` 的 [`ApiResult`]。
    pub async fn get_note_analytics_detail(
        &mut self,
        note_id: &str,
    ) -> Result<ApiResult, ApiError> {
        let query = url_encode(&[("note_id", note_id.to_owned())]);
        let base = self
            .analytics_get(
                &format!("/api/galaxy/creator/datacenter/note/base?{query}"),
                CREATOR_STATISTICS_REFERER,
            )
            .await?;
        if !base.success {
            return Ok(base);
        }
        let response_id = match base.data().pointer("/note_info/id") {
            Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
            Some(Value::Number(number)) => Some(number.to_string()),
            _ => None,
        };
        if let Some(response_id) = response_id {
            if response_id != note_id {
                return Ok(ApiResult {
                    success: false,
                    msg: format!(
                        "Creator 笔记详情返回的 note_id 不匹配: {response_id} != {note_id}"
                    ),
                    json: json!({"data": {}}),
                });
            }
        } else if base.data().get("note_info").is_some() {
            return Ok(ApiResult {
                success: false,
                msg: "Creator 笔记详情缺少 note_info.id".to_owned(),
                json: json!({"data": {}}),
            });
        }
        let trend = self
            .analytics_get(
                &format!("/api/galaxy/creator/datacenter/note/analyze/audience/trend?{query}"),
                CREATOR_STATISTICS_REFERER,
            )
            .await?;
        if !trend.success {
            return Ok(trend);
        }
        let source_detail = self
            .analytics_get(
                &format!("/api/galaxy/creator/datacenter/note/audience/source/detail?{query}"),
                CREATOR_STATISTICS_REFERER,
            )
            .await?;
        if !source_detail.success {
            return Ok(source_detail);
        }
        let source = self
            .analytics_get(
                &format!("/api/galaxy/creator/datacenter/note/audience/source?{query}"),
                CREATOR_STATISTICS_REFERER,
            )
            .await?;
        if !source.success {
            return Ok(source);
        }
        Ok(ApiResult {
            success: true,
            msg: "成功".to_owned(),
            json: json!({
                "data": {
                    "note_base": base.data(),
                    "audience_trend": trend.data(),
                    "audience_source": source.data(),
                    "audience_source_detail": source_detail.data(),
                }
            }),
        })
    }
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "调用点直接传入已聚合好的 notes"
)]
fn analytics_aggregate(
    success: bool,
    msg: String,
    notes: Vec<Value>,
    total: Option<i64>,
    truncated: bool,
) -> ApiResult {
    ApiResult {
        success,
        msg,
        json: json!({
            "data": {
                "note_infos": notes,
                "total": total,
                "truncated": truncated,
            }
        }),
    }
}

fn url_encode(pairs: &[(&str, String)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

#[expect(clippy::needless_pass_by_value, reason = "调用点直接 move 传入 notes")]
fn aggregate(success: bool, msg: String, notes: Vec<Value>) -> ApiResult {
    ApiResult {
        success,
        msg,
        // 与其它接口一致放在 `data` 下：CLI/MCP 统一用 `result.data()` 取 `notes`
        json: json!({"data": {"notes": notes}}),
    }
}

/// 上传许可结果（§4.5 `get_fileIds`）。
#[derive(Debug, Clone)]
pub struct FileIdsResult {
    /// 是否取得许可。
    pub success: bool,
    /// 文案。
    pub msg: String,
    /// 完整响应 JSON。
    pub json: Value,
    /// 本次请求的 `x-t`（用于上传签名的 `message`）。
    pub x_t: String,
}

/// 媒体上传结果（§4.6 `upload_media` 的 `res`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UploadMediaResult {
    /// 上传后的 `fileIds` 末段。
    pub file_id: String,
    /// 图片宽（非图片为 0）。
    #[serde(default)]
    pub width: u32,
    /// 图片高（非图片为 0）。
    #[serde(default)]
    pub height: u32,
    /// 字节数。
    #[serde(default)]
    pub file_size: usize,
    /// MIME（按文件头识别，如 `image/png` / `image/jpeg` / `image/webp`）。
    #[serde(default)]
    pub mime_type: String,
    /// 视频 ID（`X-Ros-Video-Id`，仅视频）。
    #[serde(default)]
    pub video_id: Option<String>,
}

/// 发布输入（`noteInfo`）。
#[derive(Debug, Clone)]
pub struct PostNoteInput {
    /// 标题。
    pub title: String,
    /// 正文。
    pub desc: String,
    /// 定时发布时间（非空走 `bizType=13`）。
    pub post_time: Option<String>,
    /// 地点关键字（非空先查 POI）。
    pub location: Option<String>,
    /// 可见范围（0 公开 / 1 仅自己 / 2 互关；上游默认 1）。
    pub privacy_type: i64,
    /// 话题列表。
    pub topics: Vec<String>,
    /// 图片字节列表（图文分支）。
    pub images: Vec<Vec<u8>>,
    /// 媒体类型（`image` / `video`）。
    pub media_type: String,
    /// 视频字节（视频分支）。
    pub video: Option<Vec<u8>>,
}

impl Default for PostNoteInput {
    fn default() -> Self {
        Self {
            title: String::new(),
            desc: String::new(),
            post_time: None,
            location: None,
            privacy_type: 1,
            topics: Vec::new(),
            images: Vec::new(),
            media_type: "image".to_owned(),
            video: None,
        }
    }
}

/// 业务绑定串（`business_binds`，两种形态）。
fn business_binds_value(post_time: Option<&str>, video: bool) -> String {
    let value = match post_time {
        Some(time) => json!({
            "version": 1,
            "noteId": 0,
            "bizType": 13,
            "noteOrderBind": {},
            "notePostTiming": {"postTime": time},
            "noteCollectionBind": {"id": ""},
        }),
        None => json!({
            "version": 1,
            "noteId": 0,
            "bizType": 0,
            "noteOrderBind": {},
            "notePostTiming": {},
            "noteCollectionBind": {"id": ""},
            "noteSketchCollectionBind": {"id": ""},
            "noteCopyBind": {"copyable": video},
            "interactionPermissionBind": {"commentPermission": 0},
            "optionRelationList": [],
        }),
    };
    value.to_string()
}

/// `source` 字符串（两层转义）。
fn post_source_value() -> String {
    let extra = json!({"subType": "official", "systemId": "web"}).to_string();
    json!({"type": "web", "ids": "", "extraInfo": extra}).to_string()
}

/// `contextJson` 字符串。
fn post_context_json() -> String {
    json!({
        "recommend_title": {"recommend_title_id": "", "is_use": 3, "used_index": -1},
        "recommendTitle": [],
        "recommend_topics": {"used": []},
    })
    .to_string()
}

/// 公共 `common` 节点（§5.6.1）。
fn post_common(
    note_type: &str,
    title: &str,
    desc: &str,
    post_time: Option<&str>,
    post_loc: &Value,
    privacy_type: i64,
    video: bool,
) -> Value {
    json!({
        "type": note_type,
        "title": title,
        "note_id": "",
        "desc": desc,
        "source": post_source_value(),
        "business_binds": business_binds_value(post_time, video),
        "ats": [],
        "hash_tag": [],
        "post_loc": post_loc.clone(),
        "privacy_info": {"op_type": 1, "type": privacy_type, "user_ids": []},
        "goods_info": {},
        "biz_relations": [],
        "capa_trace_info": {"contextJson": post_context_json()},
    })
}

/// 图文 body（§5.6.2 `get_post_note_image_data`）。
#[must_use]
pub fn build_post_note_image_data(
    title: &str,
    desc: &str,
    post_time: Option<&str>,
    post_loc: &Value,
    privacy_type: i64,
    file_infos: &[UploadMediaResult],
) -> Value {
    let images: Vec<Value> = file_infos
        .iter()
        .map(|info| {
            #[expect(clippy::cast_precision_loss, reason = "文件字节数 < 2^53，转换无损")]
            let origin_size = info.file_size as f64 / 1024.0;
            let extra = json!({
                "mimeType": info.mime_type,
                "image_metadata": {"bg_color": "", "origin_size": origin_size},
            })
            .to_string();
            json!({
                "file_id": format!("spectrum/{}", info.file_id),
                "width": info.width,
                "height": info.height,
                "metadata": {"source": -1},
                "extra_info_json": extra,
            })
        })
        .collect();
    json!({
        "common": post_common("normal", title, desc, post_time, post_loc, privacy_type, false),
        "image_info": {"images": images},
        "video_info": null,
    })
}

fn truthy_u32(value: Option<&Value>) -> Option<u32> {
    match value? {
        Value::Number(number) => number
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0),
        Value::String(text) => text.parse::<u32>().ok().filter(|value| *value > 0),
        _ => None,
    }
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

/// 视频 body（§5.6.3 `get_post_note_video_data`）。
#[expect(
    clippy::too_many_arguments,
    reason = "与上游 get_post_note_video_data 参数一一对应"
)]
#[expect(clippy::too_many_lines, reason = "视频 body 嵌套结构逐字对应上游模板")]
#[must_use]
pub fn build_post_note_video_data(
    title: &str,
    desc: &str,
    post_time: Option<&str>,
    post_loc: &Value,
    privacy_type: i64,
    file_info: &UploadMediaResult,
    cover_info: &UploadMediaResult,
    metadata: Option<&Value>,
) -> Value {
    let default_video = json!({
        "bitrate": null,
        "colour_primaries": "BT.709",
        "duration": 0,
        "format": "AVC",
        "frame_rate": 0,
        "height": file_info.height,
        "matrix_coefficients": "BT.709",
        "rotation": 0,
        "transfer_characteristics": "BT.709",
        "width": file_info.width,
    });
    let video_meta = metadata
        .and_then(|value| value.get("video"))
        .cloned()
        .unwrap_or(default_video);
    let default_audio = json!({
        "bitrate": null,
        "channels": 2,
        "duration": video_meta.get("duration").and_then(Value::as_i64).unwrap_or(0),
        "format": "AAC",
        "sampling_rate": 48000,
    });
    let audio_meta = metadata
        .and_then(|value| value.get("audio"))
        .cloned()
        .unwrap_or(default_audio);
    let format_width = truthy_u32(video_meta.get("width"))
        .or_else(|| (file_info.width > 0).then_some(file_info.width))
        .unwrap_or(0);
    let format_height = truthy_u32(video_meta.get("height"))
        .or_else(|| (file_info.height > 0).then_some(file_info.height))
        .unwrap_or(0);
    let cover_height = (cover_info.height > 0)
        .then_some(cover_info.height)
        .or_else(|| truthy_u32(video_meta.get("height")))
        .unwrap_or(0);
    let cover_width = (cover_info.width > 0)
        .then_some(cover_info.width)
        .or_else(|| truthy_u32(video_meta.get("width")))
        .unwrap_or(0);
    let duration_ms = video_meta
        .get("duration")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let seconds = (duration_ms / 1000.0 * 1000.0).round() / 1000.0;
    #[expect(clippy::cast_possible_truncation, reason = "整秒时长转整数")]
    let duration = if seconds.fract() == 0.0 {
        json!(seconds as i64)
    } else {
        json!(seconds)
    };
    let metadata_object = json!({"video": video_meta, "audio": audio_meta});
    let spectrum = format!("spectrum/{}", file_info.file_id);
    let cover_spectrum = format!("spectrum/{}", cover_info.file_id);
    json!({
        "common": post_common(
            "video",
            title,
            desc,
            post_time,
            post_loc,
            privacy_type,
            true,
        ),
        "image_info": null,
        "video_info": {
            "fileid": spectrum,
            "file_id": spectrum,
            "format_width": format_width,
            "format_height": format_height,
            "video_preview_type": "",
            "composite_metadata": metadata_object.clone(),
            "timelines": [],
            "cover": {
                "fileid": cover_spectrum,
                "file_id": cover_spectrum,
                "height": cover_height,
                "width": cover_width,
                "frame": {"ts": 0, "is_user_select": false, "is_upload": false},
                "stickers": {"version": 2, "neptune": []},
                "fonts": [],
                "extra_info_json": r#"{"cover_recommend":{"isUseRecommend":false,"isAiCover":false}}"#,
            },
            "chapters": [],
            "summary": "",
            "chapter_sync_text": false,
            "segments": {
                "count": 1,
                "need_slice": false,
                "items": [{
                    "mute": 0,
                    "speed": 1,
                    "start": 0,
                    "duration": duration,
                    "transcoded": 0,
                    "media_source": 1,
                    "original_metadata": metadata_object,
                }],
            },
            "entrance": "web",
            "pk_cover_biz_relations": [],
        },
    })
}

/// 从图片字节解析宽高（PNG / JPEG / GIF / WEBP）。
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "PNG/GIF/WEBP/JPEG/BMP/TIFF 文件头解析集中在一处"
)]
pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return Some((width, height));
    }
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let width = u32::from(u16::from_le_bytes(bytes[6..8].try_into().ok()?));
        let height = u32::from(u16::from_le_bytes(bytes[8..10].try_into().ok()?));
        return Some((width, height));
    }
    if bytes.len() >= 30 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        let chunk = &bytes[12..16];
        if chunk == b"VP8 " && bytes.len() >= 30 && bytes[23..26] == [0x9D, 0x01, 0x2A] {
            let width = u32::from(u16::from_le_bytes(bytes[26..28].try_into().ok()?)) & 0x3FFF;
            let height = u32::from(u16::from_le_bytes(bytes[28..30].try_into().ok()?)) & 0x3FFF;
            return Some((width, height));
        }
        if chunk == b"VP8L" && bytes.len() >= 25 && bytes[20] == 0x2F {
            let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            return Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1));
        }
        if chunk == b"VP8X" && bytes.len() >= 30 {
            let width = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]) + 1;
            let height = u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]) + 1;
            return Some((width, height));
        }
    }
    if bytes.len() >= 4 && bytes.starts_with(&[0xFF, 0xD8]) {
        let mut index = 2;
        while index + 9 < bytes.len() {
            if bytes[index] != 0xFF {
                index += 1;
                continue;
            }
            let mut marker = bytes[index + 1];
            while marker == 0xFF && index + 2 < bytes.len() {
                index += 1;
                marker = bytes[index + 1];
            }
            if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
                index += 2;
                continue;
            }
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            let length = usize::from(u16::from_be_bytes(
                bytes[index + 2..index + 4].try_into().ok()?,
            ));
            let is_sof = matches!(
                marker,
                0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
            );
            if is_sof && index + 9 < bytes.len() {
                let height = u32::from(u16::from_be_bytes(
                    bytes[index + 5..index + 7].try_into().ok()?,
                ));
                let width = u32::from(u16::from_be_bytes(
                    bytes[index + 7..index + 9].try_into().ok()?,
                ));
                return Some((width, height));
            }
            index += 2 + length;
        }
    }
    // BMP：`BM` + 文件头，宽高在 DIB 头偏移 18/22（有符号小端，高度可为负）。
    if bytes.len() >= 26 && bytes.starts_with(b"BM") {
        let width = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
        let height = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
        let width = u32::try_from(width).ok()?;
        let height = height.unsigned_abs();
        if width > 0 && height > 0 {
            return Some((width, height));
        }
    }
    // TIFF：`II*\0`（小端）或 `MM\0*`（大端），读 IFD 的 ImageWidth(256) / ImageLength(257)。
    if bytes.len() >= 8 && (&bytes[0..4] == b"II*\0" || &bytes[0..4] == b"MM\0*") {
        let little = &bytes[0..4] == b"II*\0";
        let read_u16 = |offset: usize| -> Option<u16> {
            let slice: [u8; 2] = bytes.get(offset..offset + 2)?.try_into().ok()?;
            Some(if little {
                u16::from_le_bytes(slice)
            } else {
                u16::from_be_bytes(slice)
            })
        };
        let read_u32 = |offset: usize| -> Option<u32> {
            let slice: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
            Some(if little {
                u32::from_le_bytes(slice)
            } else {
                u32::from_be_bytes(slice)
            })
        };
        let ifd = usize::try_from(read_u32(4)?).ok()?;
        let count = usize::from(read_u16(ifd)?);
        let mut width = None;
        let mut height = None;
        for index in 0..count {
            let entry = ifd.checked_add(2 + index * 12)?;
            let tag = read_u16(entry)?;
            if tag != 256 && tag != 257 {
                continue;
            }
            let kind = read_u16(entry + 2)?;
            let value = match kind {
                3 => u32::from(read_u16(entry + 8)?),
                4 => read_u32(entry + 8)?,
                _ => continue,
            };
            if tag == 256 {
                width = Some(value);
            } else {
                height = Some(value);
            }
        }
        if let (Some(width), Some(height)) = (width, height)
            && width > 0
            && height > 0
        {
            return Some((width, height));
        }
    }
    None
}

/// 按文件头识别图片 MIME（上传请求头与发布预览用；未知类型返回 `application/octet-stream`）。
#[must_use]
pub fn image_mime_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"BM") {
        "image/bmp"
    } else if bytes.len() >= 4 && (&bytes[0..4] == b"II*\0" || &bytes[0..4] == b"MM\0*") {
        "image/tiff"
    } else {
        "application/octet-stream"
    }
}

fn json_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

fn header_value(headers: &[(String, String)], name: &str) -> String {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
        .unwrap_or_default()
}

fn hex_decode(hex: &str) -> Result<Vec<u8>, ApiError> {
    if !hex.len().is_multiple_of(2) {
        return Err(ApiError::Api("invalid hex string".to_owned()));
    }
    hex.as_bytes()
        .chunks(2)
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|text| u8::from_str_radix(text, 16).ok())
                .ok_or_else(|| ApiError::Api("invalid hex string".to_owned()))
        })
        .collect()
}

impl CreatorApi {
    /// §4.5 `get_fileIds`：GET `{creator}/api/media/v1/upload/creator/permit`（最多 3 次，每次重签）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_file_ids(&mut self, media_type: &str) -> Result<FileIdsResult, ApiError> {
        let api = format!(
            "/api/media/v1/upload/creator/permit?biz_name=spectrum&scene={media_type}&file_count=1&version=1&source=web"
        );
        let mns_profile = if media_type.eq_ignore_ascii_case("video") {
            "publish_permit_video"
        } else {
            "publish_permit_image"
        };
        let opts = CreatorRequestOptions {
            referer: Some(CREATOR_PUBLISH_REFERER),
            sec_fetch_site: "same-origin",
            b1_profile: "login",
            mns_profile: Some(mns_profile),
            include_trace_headers: true,
        };
        let mut last = json!({});
        let mut last_xt = String::new();
        for attempt in 0..3 {
            let (response, headers) = self
                .request_full(
                    &api,
                    "",
                    "GET",
                    &opts,
                    tables::CREATOR_SIGNED_GET,
                    &[],
                    None,
                )
                .await?;
            last_xt = header_value(&headers, "x-t");
            let url = format!("{}{api}", self.endpoints.creator_api);
            self.absorb_response(&url, &response);
            let json: Value = serde_json::from_slice(&response.body)
                .map_err(|err| ApiError::BadResponse(err.to_string()))?;
            last = json;
            let data = last.get("data").cloned().unwrap_or(Value::Null);
            let result = data.get("result").cloned().unwrap_or(Value::Null);
            let permits = data
                .get("uploadTempPermits")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let success = last.get("success").and_then(Value::as_bool) == Some(true)
                || result.get("success").and_then(Value::as_bool) == Some(true);
            if success && !permits.is_empty() {
                return Ok(FileIdsResult {
                    success: true,
                    msg: "获取fileIds成功".to_owned(),
                    json: last,
                    x_t: last_xt,
                });
            }
            let code = last
                .get("code")
                .or_else(|| result.get("code"))
                .cloned()
                .unwrap_or(Value::Null);
            let retryable = response.status == 406 || code.as_i64() == Some(-1);
            if retryable && attempt < 2 {
                continue;
            }
            let message = [
                last.get("msg"),
                last.get("message"),
                result.get("msg"),
                result.get("message"),
            ]
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|text| !text.is_empty())
            .map_or_else(
                || {
                    format!(
                        "获取上传许可失败 (HTTP {}, code={})",
                        response.status,
                        if code.is_null() {
                            "unknown".to_owned()
                        } else {
                            json_text(&code)
                        }
                    )
                },
                ToOwned::to_owned,
            );
            return Ok(FileIdsResult {
                success: false,
                msg: message,
                json: last,
                x_t: last_xt,
            });
        }
        Ok(FileIdsResult {
            success: false,
            msg: "获取上传许可失败".to_owned(),
            json: last,
            x_t: last_xt,
        })
    }

    /// §4.6 `upload_media`：申请许可 → 计算 `q-signature` → PUT 到上传域（不带 Cookie）。
    ///
    /// 图片走宽高解析；视频要求响应头带 `X-Ros-Video-Id`。PUT 同样受限流、
    /// 429/5xx 退避重试与 461/471 风控识别约束。
    ///
    /// # Errors
    /// 许可失败、图片解码失败或上传返回 4xx/5xx。
    #[expect(
        clippy::too_many_lines,
        reason = "上传流程与上游 upload_media 步骤一一对应"
    )]
    pub async fn upload_media(
        &mut self,
        bytes: &[u8],
        media_type: &str,
    ) -> Result<UploadMediaResult, ApiError> {
        let is_video = media_type.eq_ignore_ascii_case("video");
        let permit = self.get_file_ids(media_type).await?;
        if !permit.success {
            return Err(ApiError::Api(permit.msg));
        }
        let first_permit = permit
            .json
            .pointer("/data/uploadTempPermits/0")
            .cloned()
            .ok_or_else(|| ApiError::Api("uploadTempPermits 为空".to_owned()))?;
        let upload_addr = first_permit
            .get("uploadAddr")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let upload_host = if upload_addr.is_empty() {
            self.endpoints
                .upload
                .trim_start_matches("https://")
                .to_owned()
        } else {
            upload_addr.to_owned()
        };
        let upload_url = if upload_host.starts_with("http") {
            upload_host.clone()
        } else {
            format!("https://{upload_host}")
        };
        let file_ids = first_permit
            .pointer("/fileIds/0")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let file_id = file_ids.rsplit('/').next().unwrap_or(file_ids).to_owned();
        let token = first_permit
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let expire_time = first_permit
            .get("expireTime")
            .map(json_text)
            .unwrap_or_default();
        let xt_short: String = permit.x_t.chars().take(10).collect();
        let expire_short: String = expire_time.chars().take(10).collect();
        let message = format!("{xt_short};{expire_short}");

        let (width, height, mime_type) = if is_video {
            (0u32, 0u32, String::new())
        } else {
            let (width, height) = image_dimensions(bytes)
                .ok_or_else(|| ApiError::Api("image decode failed".to_owned()))?;
            let height = if width > 2 * height {
                width / 2
            } else {
                height
            };
            (width, height, image_mime_type(bytes).to_owned())
        };
        let file_size = bytes.len();

        let signature = crate::sign::creator::upload_media_signature(
            &message,
            &file_id,
            file_size,
            &upload_host,
        );
        let headers = crate::sign::creator::upload_media_headers(
            &message,
            &signature,
            token,
            &self.profile.release.user_agent,
            &upload_host,
        );
        let request = WireRequest {
            method: "PUT".to_owned(),
            url: format!("{upload_url}/spectrum/{file_id}"),
            headers,
            body: Some(bytes.to_vec()),
            timeout: Some(REQUEST_TIMEOUT),
        };
        let mut retries_done = 0u32;
        let response = loop {
            self.acquire_token().await?;
            let response = self
                .http
                .execute(&request)
                .await
                .map_err(|err| ApiError::Transport(err.to_string()))?;
            match classify_status(response.status) {
                StatusClass::Ok => break response,
                StatusClass::RiskVerify => {
                    return Err(risk_verify_error(response.status, &response));
                }
                _ => match next_action(
                    &self.retry_policy,
                    response.status,
                    retries_done,
                    random_unit(),
                ) {
                    FailureAction::Retry { delay_ms, .. } => {
                        retries_done += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    }
                    FailureAction::HaltRiskVerify => {
                        return Err(risk_verify_error(response.status, &response));
                    }
                    FailureAction::Fail => break response,
                },
            }
        };
        if response.status >= 400 {
            return Err(ApiError::Api(format!(
                "upload failed (HTTP {})",
                response.status
            )));
        }
        let video_id = response.header("x-ros-video-id").map(ToOwned::to_owned);
        if is_video && video_id.as_deref().is_none_or(str::is_empty) {
            return Err(ApiError::Api(
                "upload response missing X-Ros-Video-Id".to_owned(),
            ));
        }
        let result = UploadMediaResult {
            file_id,
            width,
            height,
            file_size,
            mime_type,
            video_id,
        };
        self.last_upload_results.push(result.clone());
        Ok(result)
    }

    /// §4.7 `query_transcode`：GET `{edith}/web_api/sns/capa/postgw/query_transcode`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn query_transcode(&mut self, video_id: &str) -> Result<ApiResult, ApiError> {
        let api = format!(
            "/web_api/sns/capa/postgw/query_transcode?video_id={video_id}&need_transcode=false&resource_type=0"
        );
        let opts = CreatorRequestOptions {
            mns_profile: Some("publish_permit"),
            ..CreatorRequestOptions::default()
        };
        let edith = self.endpoints.api.clone();
        let response = self
            .request(
                &api,
                "",
                "GET",
                &opts,
                tables::CREATOR_SIGNED_GET,
                &[],
                Some(&edith),
            )
            .await?;
        let json: Value = serde_json::from_slice(&response.body)
            .map_err(|err| ApiError::BadResponse(err.to_string()))?;
        let success = json
            .get("success")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let msg = json
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok(ApiResult { success, msg, json })
    }

    /// §4.8 `encryption`：GET `{web}/web_api/sns/v5/creator/file/encryption`（上游无调用点）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn encryption(&mut self, file_id: &str) -> Result<ApiResult, ApiError> {
        let timestamp = now_ms();
        let sign = crate::sign::creator::url_sign(file_id, Some(timestamp));
        let api = format!(
            "/web_api/sns/v5/creator/file/encryption?file_id={file_id}&type=image&ts={timestamp}&sign={sign}"
        );
        let opts = CreatorRequestOptions::default();
        let web = self.endpoints.web.clone();
        let response = self
            .request(
                &api,
                "",
                "GET",
                &opts,
                tables::CREATOR_SIGNED_GET,
                &[],
                Some(&web),
            )
            .await?;
        let json: Value = serde_json::from_slice(&response.body)
            .map_err(|err| ApiError::BadResponse(err.to_string()))?;
        let success = json
            .get("success")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let msg = json
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok(ApiResult { success, msg, json })
    }

    /// §4.9 `post_note`：图文（上传图片）或视频（抽帧封面 + 上传 + 转码轮询）。
    ///
    /// 写操作只发送一次（不自动重发 `code=-1`，符合本项目写操作防护约定）。
    ///
    /// # Errors
    /// 上传、话题/地点查询、视频解码或响应解析失败。
    pub async fn post_note(&mut self, input: &PostNoteInput) -> Result<ApiResult, ApiError> {
        self.last_upload_results.clear();
        let is_video = input.media_type.eq_ignore_ascii_case("video") || input.video.is_some();
        if !is_video && input.images.is_empty() {
            return Err(ApiError::Api(
                "image media requires noteInfo[\"images\"]".to_owned(),
            ));
        }
        let post_loc = self
            .prepare_post_location(input.location.as_deref())
            .await?;
        let data = if is_video {
            self.build_video_post_body(input, &post_loc).await?
        } else {
            self.build_image_post_body(input, &post_loc).await?
        };
        self.submit_post_body(data, input).await
    }

    /// 复用已上传的媒体结果（`publish_history.uploads`）只执行提交步骤，避免重复上传。
    ///
    /// - 图文：`uploads` 为每张图片的 [`UploadMediaResult`]；
    /// - 视频：`uploads[0]` 为视频（需含 `video_id`）、`uploads[1]` 为封面，`video_metadata` 为抽帧元数据；
    ///   重试前会再执行转码就绪轮询。
    ///
    /// 写操作只发送一次（不自动重发 `code=-1`，符合本项目写操作防护约定）。
    ///
    /// # Errors
    /// 上传结果不完整、转码未就绪、话题/地点查询或响应解析失败。
    pub async fn post_note_with_uploads(
        &mut self,
        input: &PostNoteInput,
        uploads: &[UploadMediaResult],
        video_metadata: Option<&Value>,
    ) -> Result<ApiResult, ApiError> {
        let is_video = input.media_type.eq_ignore_ascii_case("video");
        self.last_upload_results = uploads.to_vec();
        let post_loc = self
            .prepare_post_location(input.location.as_deref())
            .await?;
        let data = if is_video {
            if uploads.len() < 2 {
                return Err(ApiError::Api(
                    "video retry requires uploaded video and cover results".to_owned(),
                ));
            }
            let video_id = uploads[0]
                .video_id
                .clone()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    ApiError::Api("uploaded video result missing video_id".to_owned())
                })?;
            self.wait_transcode_ready(&video_id).await?;
            build_post_note_video_data(
                &input.title,
                &input.desc,
                input.post_time.as_deref(),
                &post_loc,
                input.privacy_type,
                &uploads[0],
                &uploads[1],
                video_metadata,
            )
        } else {
            if uploads.is_empty() {
                return Err(ApiError::Api(
                    "image retry requires uploaded file results".to_owned(),
                ));
            }
            build_post_note_image_data(
                &input.title,
                &input.desc,
                input.post_time.as_deref(),
                &post_loc,
                input.privacy_type,
                uploads,
            )
        };
        self.submit_post_body(data, input).await
    }

    /// 地点查询（未给地点返回空对象）。
    async fn prepare_post_location(&mut self, location: Option<&str>) -> Result<Value, ApiError> {
        let Some(location) = location else {
            return Ok(json!({}));
        };
        let info = self.get_location_info(location).await?;
        if !info.success {
            return Err(ApiError::Api(info.msg));
        }
        let poi = info
            .data()
            .get("poi_list")
            .and_then(Value::as_array)
            .and_then(|list| list.first())
            .cloned()
            .ok_or_else(|| ApiError::Api("未找到该地点".to_owned()))?;
        Ok(json!({
            "name": poi.get("name").cloned().unwrap_or(Value::Null),
            "subname": poi.get("full_address").cloned().unwrap_or(Value::Null),
            "poi_id": poi.get("poi_id").cloned().unwrap_or(Value::Null),
            "poi_type": poi.get("poi_type").cloned().unwrap_or(Value::Null),
        }))
    }

    async fn build_image_post_body(
        &mut self,
        input: &PostNoteInput,
        post_loc: &Value,
    ) -> Result<Value, ApiError> {
        let mut file_infos = Vec::with_capacity(input.images.len());
        for image in &input.images {
            file_infos.push(self.upload_media(image, "image").await?);
        }
        Ok(build_post_note_image_data(
            &input.title,
            &input.desc,
            input.post_time.as_deref(),
            post_loc,
            input.privacy_type,
            &file_infos,
        ))
    }

    async fn build_video_post_body(
        &mut self,
        input: &PostNoteInput,
        post_loc: &Value,
    ) -> Result<Value, ApiError> {
        let Some(video) = input.video.as_deref().filter(|bytes| !bytes.is_empty()) else {
            return Err(ApiError::Api(
                "video media requires noteInfo[\"video\"]".to_owned(),
            ));
        };
        let (cover, metadata) =
            crate::api::video::extract_video_cover_and_metadata(video).map_err(ApiError::Api)?;
        let file_info = self.upload_media(video, "video").await?;
        let video_id = file_info
            .video_id
            .clone()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ApiError::Api("upload response missing X-Ros-Video-Id".to_owned()))?;
        let cover_info = self.upload_media(&cover, "image").await?;
        self.wait_transcode_ready(&video_id).await?;
        Ok(build_post_note_video_data(
            &input.title,
            &input.desc,
            input.post_time.as_deref(),
            post_loc,
            input.privacy_type,
            &file_info,
            &cover_info,
            Some(&metadata),
        ))
    }

    /// 转码轮询（最多 20 次、间隔 3 秒；`success=false` 时静默跳过等待）。
    async fn wait_transcode_ready(&mut self, video_id: &str) -> Result<(), ApiError> {
        use crate::api::video::{TRANSCODE_MAX_RETRIES, TRANSCODE_RETRY_DELAY_SECS};
        for attempt in 0..TRANSCODE_MAX_RETRIES {
            let result = self.query_transcode(video_id).await?;
            if !result.success {
                // 上游注释：纯 Creator 会话下 query_transcode 可能 401，直接跳过等待
                return Ok(());
            }
            let ready = match result.json.get("data") {
                Some(Value::Object(map)) if !map.is_empty() => {
                    let data_info = Value::Object(map.clone());
                    data_info.get("hasFirstFrame").and_then(Value::as_bool) == Some(true)
                        || data_info.get("has_first_frame").and_then(Value::as_bool) == Some(true)
                        || data_info.get("firstFrameFileId").is_some_and(is_truthy)
                        || data_info.get("first_frame_file_id").is_some_and(is_truthy)
                        || data_info.get("status").is_some_and(|status| {
                            status.as_i64() == Some(2)
                                || matches!(status.as_str(), Some("success" | "SUCCESS"))
                        })
                }
                _ => true,
            };
            if ready {
                return Ok(());
            }
            if attempt + 1 < TRANSCODE_MAX_RETRIES {
                tokio::time::sleep(std::time::Duration::from_secs(TRANSCODE_RETRY_DELAY_SECS))
                    .await;
            }
        }
        Err(ApiError::Api(
            "video transcode not ready after polling".to_owned(),
        ))
    }

    #[expect(clippy::too_many_lines, reason = "话题/发布请求步骤与上游一一对应")]
    async fn submit_post_body(
        &mut self,
        mut data: Value,
        input: &PostNoteInput,
    ) -> Result<ApiResult, ApiError> {
        let post_loc_empty = data
            .get("common")
            .and_then(|common| common.get("post_loc"))
            .and_then(Value::as_object)
            .is_some_and(serde_json::Map::is_empty);
        if post_loc_empty
            && let Some(common) = data.get_mut("common").and_then(Value::as_object_mut)
        {
            // `Map::remove` 在 preserve_order 下是 swap_remove，会打乱键序；用 `shift_remove`。
            common.shift_remove("post_loc");
        }
        for topic in &input.topics {
            let res = self.get_topic(topic).await?;
            if !res.success {
                return Err(ApiError::Api(res.msg));
            }
            let first = res
                .data()
                .get("topic_info_dtos")
                .and_then(Value::as_array)
                .and_then(|list| list.first())
                .cloned()
                .ok_or_else(|| ApiError::Api(format!("未找到话题{topic}")))?;
            let name = first.get("name").and_then(Value::as_str).unwrap_or(topic);
            let insert = json!({
                "id": first.get("id").cloned().unwrap_or(Value::Null),
                "link": first.get("link").cloned().unwrap_or(Value::Null),
                "name": name,
                "type": "topic",
            });
            let common = data
                .get_mut("common")
                .and_then(Value::as_object_mut)
                .ok_or_else(|| ApiError::Api("post body 缺少 common".to_owned()))?;
            if let Some(tags) = common.get_mut("hash_tag").and_then(Value::as_array_mut) {
                tags.push(insert);
            }
            let suffix = format!(" #{name}[话题]# ");
            let desc = common
                .entry("desc".to_owned())
                .or_insert_with(|| Value::String(String::new()));
            if let Some(text) = desc.as_str().map(ToOwned::to_owned) {
                *desc = Value::String(format!("{text}{suffix}"));
            }
        }
        let body = data.to_string();
        let creator = self.endpoints.creator_api.clone();
        let referer = format!("{creator}/");
        let mut headers = self.profile.signed_request_headers(&CreatorSignOptions {
            api: "/web_api/sns/v2/note",
            body_text: &body,
            method: "POST",
            referer: &referer,
            sec_fetch_site: "same-site",
            b1_profile: "login",
            mns_profile: None,
            tier: None,
            include_trace: true,
            include_authorization: true,
            include_origin: None,
            dsl_pair: None,
        })?;
        let fingerprint_hex =
            crate::sign::rap::load_creator_rap_fingerprint_hex().map_err(ApiError::Api)?;
        let fingerprint = hex_decode(&fingerprint_hex)?;
        let rap = crate::sign::rap::build_rap_pure("/web_api/sns/v2/note", &body, &fingerprint);
        headers.push(("x-rap-param".to_owned(), rap));
        let edith = self.endpoints.api.clone();
        let target = format!("{edith}/web_api/sns/v2/note");
        let combined = self
            .cookie_store
            .cookies_for_url(&target, &self.profile.cookies);
        headers.push(("cookie".to_owned(), cookie_header(&combined)));
        headers.push(("accept-encoding".to_owned(), ACCEPT_ENCODING.to_owned()));
        let request = WireRequest {
            method: "POST".to_owned(),
            url: target.clone(),
            headers,
            body: Some(body.into_bytes()),
            timeout: Some(REQUEST_TIMEOUT),
        };
        self.acquire_token().await?;
        let response = self
            .http
            .execute(&request)
            .await
            .map_err(|err| ApiError::Transport(err.to_string()))?;
        if classify_status(response.status) == StatusClass::RiskVerify {
            return Err(risk_verify_error(response.status, &response));
        }
        self.absorb_response(&target, &response);
        let json: Value = serde_json::from_slice(&response.body)
            .map_err(|err| ApiError::BadResponse(err.to_string()))?;
        let success = json
            .get("success")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let msg = json
            .get("msg")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .or_else(|| {
                json.get("message")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
            })
            .map_or_else(
                || if success { "成功" } else { "发布失败" }.to_owned(),
                ToOwned::to_owned,
            );
        Ok(ApiResult { success, msg, json })
    }
}

impl CreatorProfile {
    fn note_manager_signed(&self) -> bool {
        self.local_storage
            .get("__note_manager_signed")
            .is_some_and(|value| value == "1")
    }

    fn mark_note_manager_signed(&mut self) {
        self.local_storage
            .insert("__note_manager_signed".to_owned(), "1".to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_from_cookie_and_session_recovery() {
        let profile = CreatorProfile::new(
            "a1=abc; web_session=s; gid=g; webBuild=1.26.0; loadts=1760000000000",
        )
        .expect("构造");
        assert_eq!(profile.a1(), "abc");
        assert!(profile.session.security_ready, "gid 存在 → ready");
        assert_eq!(profile.release.web_build, "1.26.0");
        assert_eq!(profile.release.app_id, "ugc");
    }

    #[test]
    fn dsl_pair_uses_undefined_when_empty() {
        let mut profile = CreatorProfile::new("a1=abc; loadts=1760000000000").expect("构造");
        let pair = profile.dsl_pair(Some(1_760_000_000_000));
        assert!(pair.ends_with(";undefined"), "{pair}");
        profile.dsl = "1792000000123".to_owned();
        let pair = profile.dsl_pair(Some(1_760_000_000_000));
        assert!(pair.ends_with(";1792000000123"), "{pair}");
    }

    #[test]
    fn b1_named_cache_is_stable() {
        let mut profile = CreatorProfile::new("a1=abc; loadts=1760000000000").expect("构造");
        let first = profile.current_b1(Some(1_000), Some("login"));
        let second = profile.current_b1(Some(2_000), Some("login"));
        assert_eq!(first, second);
        assert_ne!(first, "");
        assert_eq!(first.len() % 4, 0);
    }

    #[tokio::test]
    async fn get_user_info_request_shape() {
        let mut api = CreatorApi::from_cookie_str(
            "a1=abc; web_session=s; loadts=1760000000000; gid=g; websectiga=w",
        )
        .expect("客户端");
        api.profile.ds_program =
            "function _dsf(u, input){ return [0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0]; }".to_owned();
        // 不联网：只检查 headers 构建（通过 signed_headers 直接构造，走完整装配路径）
        let headers = api
            .profile
            .signed_headers(
                "/api/galaxy/user/info",
                "",
                "GET",
                CREATOR_NOTE_MANAGER_REFERER,
                "same-origin",
                "login",
                Some("publish_user_info"),
                None,
                true,
            )
            .expect("装配");
        let mut headers = headers;
        headers.push(("cache-control".to_owned(), "no-cache".to_owned()));
        headers.push(("pragma".to_owned(), "no-cache".to_owned()));
        let cookie = cookie_header(&api.profile.cookies);
        let ordered = ordered_wire_headers(
            &headers,
            tables::CREATOR_NOTE_MANAGER_USER_INFO,
            &cookie,
            ACCEPT_ENCODING,
            true,
            &[],
        )
        .expect("头契约成立");
        let names: Vec<&str> = ordered.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, tables::CREATOR_NOTE_MANAGER_USER_INFO);
        let xs = ordered
            .iter()
            .find(|(name, _)| name == "x-s")
            .map(|(_, value)| value.clone())
            .expect("x-s");
        assert!(xs.starts_with("XYS_"), "{xs}");
        // deviceTag: 可能 nop（security_ready 由 gid 决定 → ready → a1 → 0101）
        let x3 = ordered
            .iter()
            .find(|(name, _)| name == "x-s-common")
            .map(|(_, value)| value.clone())
            .expect("x-s-common");
        assert_ne!(x3, "");
        assert_eq!(api.profile.a1(), "abc");
    }

    #[test]
    fn image_format_parsing_includes_bmp_and_tiff() {
        // BMP 2x3
        let mut bmp = vec![0u8; 26];
        bmp[0] = b'B';
        bmp[1] = b'M';
        bmp[18..22].copy_from_slice(&2i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&3i32.to_le_bytes());
        assert_eq!(image_dimensions(&bmp), Some((2, 3)));
        assert_eq!(image_mime_type(&bmp), "image/bmp");

        // TIFF 小端：II*\0 + IFD 偏移 8，宽 SHORT 640、高 LONG 480
        let mut tiff = vec![b'I', b'I', 42, 0, 8, 0, 0, 0];
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&256u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&640u16.to_le_bytes());
        tiff.extend_from_slice(&0u16.to_le_bytes());
        tiff.extend_from_slice(&257u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&480u32.to_le_bytes());
        assert_eq!(image_dimensions(&tiff), Some((640, 480)));
        assert_eq!(image_mime_type(&tiff), "image/tiff");

        assert_eq!(image_dimensions(&[0x89, b'P', b'N', b'G']), None);
        assert_eq!(
            image_mime_type(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
            "image/png"
        );
        assert_eq!(image_mime_type(&[0xFF, 0xD8, 0xFF]), "image/jpeg");
        assert_eq!(image_mime_type(b"GIF89a"), "image/gif");
        assert_eq!(image_mime_type(b"not-an-image"), "application/octet-stream");
    }
}

#[cfg(test)]
mod ds_tests {
    use super::*;

    const DS_PROGRAM: &str = "function _dsf(u, input){ var out=[]; for(var i=0;i<16;i++) out.push(input[i]); return out; }";

    fn build(
        profile: &mut CreatorProfile,
        mns_profile: Option<&str>,
    ) -> Result<Vec<(String, String)>, ApiError> {
        profile.signed_headers(
            "/api/galaxy/user/info",
            "",
            "GET",
            CREATOR_NOTE_MANAGER_REFERER,
            "same-origin",
            "login",
            mns_profile,
            None,
            true,
        )
    }

    #[test]
    fn ready_profile_requires_ds_program() {
        let mut profile = CreatorProfile::new("a1=abc; gid=g; loadts=1760000000000").expect("构造");
        assert!(profile.session.security_ready);
        let error = build(&mut profile, Some("publish_user_info")).expect_err("缺 _dsf 程序");
        assert!(
            error
                .to_string()
                .contains("requires the server-issued DS program"),
            "{error}"
        );
        profile.ds_program = DS_PROGRAM.to_owned();
        let headers = build(&mut profile, Some("publish_user_info")).expect("装配");
        assert!(headers.iter().any(|(name, _)| name == "x-s-common"));
    }

    #[test]
    fn cold_profile_uses_static_ds_sig() {
        let mut profile = CreatorProfile::new("a1=abc; loadts=1760000000000").expect("构造");
        assert!(!profile.session.security_ready);
        let headers = build(&mut profile, None).expect("装配（nop 档无需 _dsf 程序）");
        let xs = headers
            .iter()
            .find(|(name, _)| name == "x-t")
            .map(|(_, value)| value.clone())
            .expect("x-t");
        assert_ne!(xs, "");
    }
}

#[cfg(test)]
mod publish_tests {
    use super::*;

    fn sample_png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
        ];
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        bytes
    }

    #[test]
    fn image_dimensions_supports_common_formats() {
        assert_eq!(
            image_dimensions(&sample_png(1080, 1440)),
            Some((1080, 1440))
        );
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&320u16.to_le_bytes());
        gif.extend_from_slice(&200u16.to_le_bytes());
        gif.extend_from_slice(&[0u8; 8]);
        assert_eq!(image_dimensions(&gif), Some((320, 200)));
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08];
        jpeg.extend_from_slice(&480u16.to_be_bytes());
        jpeg.extend_from_slice(&640u16.to_be_bytes());
        jpeg.extend_from_slice(&[0u8; 12]);
        assert_eq!(image_dimensions(&jpeg), Some((640, 480)));
        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&0u32.to_le_bytes());
        webp.extend_from_slice(b"WEBP");
        webp.extend_from_slice(b"VP8L");
        webp.extend_from_slice(&[0u8; 4]);
        webp.push(0x2F);
        let bits: u32 = 0x63 | (0x31 << 14);
        webp.extend_from_slice(&bits.to_le_bytes());
        webp.extend_from_slice(&[0u8; 8]);
        assert_eq!(image_dimensions(&webp), Some((100, 50)));
        assert_eq!(image_dimensions(b"not an image"), None);
    }

    #[test]
    fn post_note_image_body_matches_spec_shape() {
        let file_infos = vec![UploadMediaResult {
            file_id: "fid-1".to_owned(),
            width: 1080,
            height: 1440,
            file_size: 13975,
            mime_type: "image/png".to_owned(),
            video_id: None,
        }];
        let body = build_post_note_image_data("标题", "正文", None, &json!({}), 1, &file_infos);
        let text = body.to_string();
        assert!(
            text.starts_with(r#"{"common":{"type":"normal","title":"标题","note_id":"","desc":"正文","source":"{\"type\":\"web\",\"ids\":\"\",\"extraInfo\":\"{\\\"subType\\\":\\\"official\\\",\\\"systemId\\\":\\\"web\\\"}\"}"#),
            "{text}"
        );
        assert!(
            text.contains(r#""business_binds":"{\"version\":1,\"noteId\":0,\"bizType\":0,\"noteOrderBind\":{},\"notePostTiming\":{},\"noteCollectionBind\":{\"id\":\"\"},\"noteSketchCollectionBind\":{\"id\":\"\"},\"noteCopyBind\":{\"copyable\":false},\"interactionPermissionBind\":{\"commentPermission\":0},\"optionRelationList\":[]}""#),
            "{text}"
        );
        assert!(text.contains(r#""privacy_info":{"op_type":1,"type":1,"user_ids":[]}"#));
        assert!(
            text.contains(r#""capa_trace_info":{"contextJson":"{\"recommend_title\":{\"recommend_title_id\":\"\",\"is_use\":3,\"used_index\":-1},\"recommendTitle\":[],\"recommend_topics\":{\"used\":[]}}"}"#),
            "{text}"
        );
        assert!(
            text.contains(r#""image_info":{"images":[{"file_id":"spectrum/fid-1","width":1080,"height":1440,"metadata":{"source":-1},"extra_info_json":"{\"mimeType\":\"image/png\",\"image_metadata\":{\"bg_color\":\"\",\"origin_size\":13.6474609375}}"}]}"#),
            "{text}"
        );
        assert!(text.ends_with(r#""video_info":null}"#));
    }

    #[test]
    fn post_note_scheduled_body_uses_biz_type_13() {
        let body = build_post_note_image_data("t", "d", Some("1760000000000"), &json!({}), 0, &[]);
        let common = body["common"].to_string();
        assert!(
            common.contains(r#""business_binds":"{\"version\":1,\"noteId\":0,\"bizType\":13,\"noteOrderBind\":{},\"notePostTiming\":{\"postTime\":\"1760000000000\"},\"noteCollectionBind\":{\"id\":\"\"}}""#),
            "{common}"
        );
    }

    #[test]
    fn publish_cookie_order_puts_missing_fields_last() {
        let mut map = IndexMap::new();
        map.insert("custom".to_owned(), "1".to_owned());
        map.insert("loadts".to_owned(), "2".to_owned());
        map.insert("a1".to_owned(), "3".to_owned());
        map.insert("acw_tc".to_owned(), "4".to_owned());
        assert_eq!(
            creator_publish_cookie_header(&map),
            "a1=3; acw_tc=4; loadts=2; custom=1"
        );
    }
}
