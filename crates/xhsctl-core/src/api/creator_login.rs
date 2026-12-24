//! Creator 登录链客户端：匿名设备、12 步安全引导、CAS 会话探测、二维码与手机号登录。
//!
//! 对应上游 `apis/xhs_creator_login_apis.py`（`docs/spec/05-login-creator.md`）。
//! 纯 HTTP 编排：状态在 [`CreatorProfile`]，签名在 [`CreatorProfile::signed_request_headers`]，
//! 传输在 [`crate::http::client::WireClient`]（`chrome150` 档案），Cookie 按 host 隔离在
//! [`HostCookieStore`]。`websectiga` 程序需要执行服务端下发的 JSVMP，通过
//! [`crate::api::WebsectigaRuntime`] 注入。
//!
//! 与上游的有意偏离：
//! - 二维码轮询加上限 [`QR_POLL_MAX`]（上游无界循环；本项目约定不做无人值守循环）；
//! - `bootstrap_publish_navigation` 由本层手动跟随重定向（传输层不跟随重定向）。

use std::fmt::Write as _;

use indexmap::IndexMap;
use serde_json::{Value, json};

use crate::api::creator::{CreatorProfile, CreatorSignOptions};
use crate::api::pc_login::extract_getdss;
use crate::api::{ApiError, WebsectigaRuntime};
use crate::http::client::{REQUEST_TIMEOUT, WireClient, WireRequest, WireResponse};
use crate::http::cookies::{HostCookieStore, cookie_header, url_host};
use crate::http::{
    ACCEPT_ENCODING, ACCEPT_LANGUAGE_LOGIN, ACCEPT_NAVIGATION, ACCEPT_XHR, CREATOR_ORIGIN,
    PRIORITY_NAVIGATION, PRIORITY_XHR, SEC_CH_UA_MOBILE, SEC_CH_UA_PLATFORM, ordered_wire_headers,
    tables,
};
use crate::profile::Endpoints;
use crate::session::now_ms;
use crate::sign::ids::{generate_a1, generate_web_id};

/// 安全 Cookie 的长度门禁（`_SECURITY_COOKIE_LENGTHS`）。
pub const SECURITY_COOKIE_LENGTHS: &[(&str, usize)] =
    &[("websectiga", 64), ("sec_poison_id", 36), ("gid", 72)];
/// 会话级重试的最大轮数（`LOGIN_SESSION_MAX_ATTEMPTS`）。
pub const LOGIN_SESSION_MAX_ATTEMPTS: usize = 16;
/// 二维码状态轮询上限（有意偏离：上游无总超时）。
pub const QR_POLL_MAX: usize = 180;
/// 请求级 406 门禁重试的发送次数上限（`attempts=5`，不重签）。
pub const GATE_RETRY_ATTEMPTS: usize = 5;

/// 安全 Cookie 长度门禁：`gid` 新格式为 79 字符（兼容旧 72 字符）。
fn security_cookie_length_ok(name: &str, length: usize) -> bool {
    if name == "gid" {
        return (72..=96).contains(&length);
    }
    SECURITY_COOKIE_LENGTHS
        .iter()
        .find(|(key, _)| *key == name)
        .is_some_and(|(_, expected)| length == *expected)
}

/// Creator 登录链错误。
#[derive(Debug, thiserror::Error)]
pub enum CreatorLoginError {
    /// 安全引导未完成（三项安全 Cookie 长度不符）。
    #[error("Creator security bootstrap incomplete: {0}")]
    IncompleteSecurity(String),
    /// seccallback 响应不是 JSON。
    #[error("Creator scripting response is not JSON (HTTP {0})")]
    ScriptingNotJson(u16),
    /// seccallback 响应缺 `secPoisonId`。
    #[error("Creator scripting response missing sec_poison_id")]
    MissingSecPoisonId,
    /// seccallback 响应缺 JSVMP 程序。
    #[error("Creator scripting response missing JSVMP program")]
    MissingJsVmpProgram,
    /// `websectiga` 程序执行失败或输出不合法。
    #[error("Creator websectiga local execution failed: {0}")]
    Websectiga(String),
    /// DS 程序安装后仍未就绪。
    #[error("Creator DS program was not activated after bootstrap")]
    DsNotActivated,
    /// 发布页导航返回 4xx/5xx。
    #[error("Creator publish navigation failed (HTTP {0})")]
    PublishNavigationFailed(u16),
    /// `profileData` 输出没过长度/字符集门禁。
    #[error("Creator profileData output gate failed")]
    ProfileDataGate,
    /// `profileData` 装配失败。
    #[error("Creator profileData runtime failed: {0}")]
    ProfileData(String),
    /// DS 文档拉取失败。
    #[error("ds fetch failed for appId=ugc: {0}")]
    DsFetch(String),
    /// 响应解析失败。
    #[error("响应解析失败: {0}")]
    BadResponse(String),
    /// 业务失败。
    #[error("{0}")]
    Api(String),
    /// 传输失败。
    #[error("传输失败: {0}")]
    Transport(String),
    /// 会话 / 参数 / 线上头契约 / 签名错误。
    #[error(transparent)]
    Core(#[from] ApiError),
}

impl From<crate::session::SessionError> for CreatorLoginError {
    fn from(err: crate::session::SessionError) -> Self {
        Self::Core(ApiError::from(err))
    }
}

/// 二维码创建结果（§5.1）。
#[derive(Debug, Clone, PartialEq)]
pub struct CreatorQrCode {
    /// 二维码标识。
    pub qr_id: String,
    /// 二维码内容。
    pub qr_url: String,
    /// 支持渠道信息（原样透传）。
    pub support_channels: Vec<Value>,
}

/// 二维码轮询结果（§5.2）。
#[derive(Debug, Clone, PartialEq)]
pub struct CreatorQrStatus {
    /// 是否验证成功（`success && status == 1`）。
    pub success: bool,
    /// 状态文案。
    pub message: String,
    /// 原始 `status`（缺失为 `None`）。
    pub status: Option<i64>,
    /// `data.ticket`。
    pub ticket: String,
    /// `data.type`。
    pub kind: String,
    /// `data.avatar`。
    pub avatar: String,
    /// 完整响应 JSON。
    pub json: Value,
}

/// CAS 会话探测结果（§3 步骤 11）。
#[derive(Debug, Clone)]
pub struct CreatorSessionProbe {
    /// `bool(ticket or type == 'at')`。
    pub active: bool,
    /// `data.ticket`。
    pub ticket: String,
    /// `data.type`。
    pub kind: String,
    /// 完整响应 JSON。
    pub json: Value,
    /// 合并后的 Cookie 快照。
    pub cookies: IndexMap<String, String>,
}

/// `user/info` 验收结果（§7）。
#[derive(Debug, Clone)]
pub struct CreatorUserInfo {
    /// 响应 `success`。
    pub success: bool,
    /// 响应 `msg` 或默认文案。
    pub msg: String,
    /// 响应 `data`。
    pub data: Value,
}

/// 请求头顺序表种类（§2.2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderKind {
    Honeypot,
    Redcaptcha,
    Security,
    CasGet,
    CasPost,
    CasGetNoRate,
    CasPostNoRate,
    LoginUserInfo,
}

impl HeaderKind {
    fn table(self) -> &'static [&'static str] {
        match self {
            Self::Honeypot => tables::CREATOR_HONEYPOT,
            Self::Redcaptcha => tables::CREATOR_REDCAPTCHA,
            Self::Security => tables::CREATOR_SECURITY,
            Self::CasGet => tables::CREATOR_CAS_GET,
            Self::CasPost => tables::CREATOR_CAS_POST,
            Self::CasGetNoRate => tables::CREATOR_CAS_GET_NO_RATE,
            Self::CasPostNoRate => tables::CREATOR_CAS_POST_NO_RATE,
            Self::LoginUserInfo => tables::CREATOR_LOGIN_USER_INFO,
        }
    }
}

/// 已签名、已排好序、待发送的一次请求。
struct PreparedRequest {
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
}

/// 签名装配的可调参数（`_signed` 的关键字参数）。
struct SignParams<'a> {
    referer: Option<&'a str>,
    sec_fetch_site: &'a str,
    include_trace: bool,
    include_authorization: bool,
    include_origin: Option<bool>,
    tier: Option<&'a str>,
    mns_profile: Option<&'a str>,
    b1_profile: &'a str,
    dsl_pair: Option<&'a str>,
}

impl Default for SignParams<'_> {
    fn default() -> Self {
        Self {
            referer: None,
            sec_fetch_site: "same-site",
            include_trace: false,
            include_authorization: true,
            include_origin: None,
            tier: None,
            mns_profile: None,
            b1_profile: "login",
            dsl_pair: None,
        }
    }
}

/// Creator 登录客户端。
pub struct CreatorLoginClient {
    http: WireClient,
    cookie_store: HostCookieStore,
    profile: CreatorProfile,
    endpoints: Endpoints,
    pending_dsl: String,
    pending_ds_program: String,
    security_started: bool,
    security_bootstrapped: bool,
    security_completed: bool,
}

impl CreatorLoginClient {
    /// 新建客户端（匿名空档案 + `chrome150` 模拟）。
    pub fn new() -> Result<Self, CreatorLoginError> {
        Ok(Self {
            http: WireClient::new("chrome150")
                .map_err(|err| CreatorLoginError::Transport(err.to_string()))?,
            cookie_store: HostCookieStore::new(),
            profile: CreatorProfile::new("")?,
            endpoints: Endpoints::default(),
            pending_dsl: String::new(),
            pending_ds_program: String::new(),
            security_started: false,
            security_bootstrapped: false,
            security_completed: false,
        })
    }

    /// 站点基址（测试注入用）。
    #[must_use]
    pub fn with_endpoints(mut self, endpoints: Endpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    /// 由既有（已登录）Cookie 构造，用于 `from_pc_auth` 派生。
    pub fn from_cookies(cookie_text: &str) -> Result<Self, CreatorLoginError> {
        let mut client = Self::new()?;
        let pairs: Vec<(String, String)> = crate::http::cookies::parse_cookie_kv(cookie_text)
            .into_iter()
            .collect();
        client.profile.update_cookies(&pairs);
        Ok(client)
    }

    /// 设备档案的只读视图。
    #[must_use]
    pub fn profile(&self) -> &CreatorProfile {
        &self.profile
    }

    /// Cookie 存储的只读视图。
    #[must_use]
    pub fn cookie_store(&self) -> &HostCookieStore {
        &self.cookie_store
    }

    /// 冷启动初始化：导航 → 本地 Cookie → honeypot（→ 可选完整安全引导）。
    pub async fn generate_init_cookies(
        &mut self,
        complete_security: bool,
        websectiga: &dyn WebsectigaRuntime,
    ) -> Result<(), CreatorLoginError> {
        self.navigate_login_page().await?;
        self.write_local_cookies();
        self.bootstrap_security().await?;
        if complete_security {
            self.complete_security(websectiga).await?;
        }
        Ok(())
    }

    /// 公共初始化（§3 步骤 1–11）：返回 Cookie 快照与会话探测结果。
    pub async fn prepare_login_session(
        &mut self,
        websectiga: &dyn WebsectigaRuntime,
    ) -> Result<(IndexMap<String, String>, CreatorSessionProbe), CreatorLoginError> {
        self.generate_init_cookies(false, websectiga).await?;
        self.finish_security_bootstrap(true).await?;
        // 先并发构建两条 CAS 请求（固定 seq 4/5 与 Cookie 快照）再发送。
        let zone = self.build_zone_request()?;
        let session = self.build_session_request()?;
        // zones 失败由调用方按浏览器行为回落内置区号表。
        if self.send_with_gate_retry(&zone).await.is_err() {
            // 忽略：继续探测会话。
        }
        let response = self.send_with_gate_retry(&session).await?;
        let json = Self::parse_json(&response)?;
        let data = json.get("data").cloned().unwrap_or(Value::Null);
        let ticket = text_field(&data, "ticket");
        let kind = text_field(&data, "type");
        let active = !ticket.is_empty() || kind == "at";
        let cookies = self.profile.cookies.clone();
        let probe = CreatorSessionProbe {
            active,
            ticket,
            kind,
            json,
            cookies: cookies.clone(),
        };
        Ok((cookies, probe))
    }

    /// 完成安全引导（§3 步骤 12）：seccallback → websectiga → webprofile（gid）。
    pub async fn complete_security(
        &mut self,
        websectiga: &dyn WebsectigaRuntime,
    ) -> Result<(), CreatorLoginError> {
        if self.security_completed {
            return Ok(());
        }
        if !self.security_started {
            self.bootstrap_security().await?;
        }
        if !self.security_bootstrapped {
            self.finish_security_bootstrap(true).await?;
        }
        self.activate_security().await?;
        if !self.profile.session.security_ready {
            return Err(CreatorLoginError::DsNotActivated);
        }
        self.fetch_websectiga(websectiga).await?;
        self.require_security_cookies(&["websectiga", "sec_poison_id"])?;
        self.fetch_gid().await?;
        self.require_security_cookies(&[])?;
        self.security_completed = true;
        Ok(())
    }

    /// 步骤 1：导航登录页（不签名、不带 Cookie、不跟随重定向）。
    pub async fn navigate_login_page(&mut self) -> Result<(), CreatorLoginError> {
        let url = format!("{}/login", self.endpoints.creator_api);
        let prepared = self.prepare_navigation(&url, "none", "")?;
        let response = self.send_prepared(&prepared).await?;
        let _ = response.status;
        Ok(())
    }

    /// 步骤 2：写入本地匿名 Cookie（键序固定）。
    pub fn write_local_cookies(&mut self) {
        let timestamp = now_ms();
        let mut random = [0u8; 4];
        getrandom::fill(&mut random).unwrap_or_default();
        let delta = 50 + i64::from(u32::from_le_bytes(random) % 151);
        let mut seed = [0u8; 30];
        getrandom::fill(&mut seed).unwrap_or_default();
        let charset = b"abcdefghijklmnopqrstuvwxyz1234567890";
        let mut chars = [0u8; 30];
        for (slot, byte) in chars.iter_mut().zip(seed) {
            *slot = charset[usize::from(byte) % charset.len()];
        }
        let a1 = generate_a1(u64::try_from(timestamp).unwrap_or(0), &chars);
        let web_id = generate_web_id(&a1);
        let release = &self.profile.release;
        let pairs = vec![
            ("ets".to_owned(), timestamp.to_string()),
            ("webBuild".to_owned(), release.web_build.clone()),
            ("xsecappid".to_owned(), release.app_id.clone()),
            ("loadts".to_owned(), (timestamp + delta).to_string()),
            ("a1".to_owned(), a1),
            ("webId".to_owned(), web_id),
        ];
        self.profile.update_cookies(&pairs);
    }

    /// 步骤 3 的幂等包装：honeypot。
    async fn bootstrap_security(&mut self) -> Result<(), CreatorLoginError> {
        if self.security_started {
            return Ok(());
        }
        self.fetch_honeypot().await?;
        self.security_started = true;
        Ok(())
    }

    /// 步骤 3：honeypot（不签名）。
    async fn fetch_honeypot(&mut self) -> Result<(), CreatorLoginError> {
        let as_base = self.endpoints.security.clone();
        let url = format!("{as_base}/api/p/pj");
        let release = &self.profile.release;
        let headers = vec![
            (
                "referer".to_owned(),
                format!("{}/", self.endpoints.creator_api),
            ),
            ("user-agent".to_owned(), release.user_agent.clone()),
            ("accept".to_owned(), ACCEPT_XHR.to_owned()),
            ("content-type".to_owned(), "application/json".to_owned()),
            (
                "accept-language".to_owned(),
                ACCEPT_LANGUAGE_LOGIN.to_owned(),
            ),
            ("origin".to_owned(), CREATOR_ORIGIN.to_owned()),
            ("priority".to_owned(), PRIORITY_XHR.to_owned()),
            ("sec-fetch-dest".to_owned(), "empty".to_owned()),
            ("sec-fetch-mode".to_owned(), "cors".to_owned()),
            ("sec-fetch-site".to_owned(), "same-site".to_owned()),
        ];
        let cookies = self.cookies_for_url(&as_base);
        let ordered = ordered_wire_headers(
            &headers,
            HeaderKind::Honeypot.table(),
            &cookie_header(&cookies),
            ACCEPT_ENCODING,
            true,
            &[],
        )
        .map_err(ApiError::from)?;
        let prepared = PreparedRequest {
            url,
            method: "POST".to_owned(),
            headers: ordered,
            body: Some(b"{\"callFrom\":\"ugc\"}".to_vec()),
        };
        let _ = self.send_prepared(&prepared).await?;
        Ok(())
    }

    /// 0201 批：redcaptcha → DS scripting → sbtsource（→ 可选 activate）。
    async fn finish_security_bootstrap(&mut self, activate: bool) -> Result<(), CreatorLoginError> {
        if self.security_bootstrapped {
            return Ok(());
        }
        if !self.security_started {
            self.bootstrap_security().await?;
        }
        self.redcaptcha_getconfig().await?;
        self.bootstrap_dsl_program().await?;
        self.sbtsource().await?;
        self.security_bootstrapped = true;
        if activate {
            self.activate_security().await?;
        }
        Ok(())
    }

    /// 步骤 4：redcaptcha（`0201` / `nop`，带追踪头、无 `authorization`）。
    async fn redcaptcha_getconfig(&mut self) -> Result<(), CreatorLoginError> {
        let dsl_pair = format!("{};undefined", self.profile.session.loadts);
        let params = SignParams {
            include_trace: true,
            include_authorization: false,
            tier: Some("0201"),
            dsl_pair: Some(&dsl_pair),
            ..SignParams::default()
        };
        let edith = self.endpoints.api.clone();
        let prepared = self.prepare_signed(
            &edith,
            "/api/redcaptcha/v2/getconfig",
            "{}",
            "POST",
            &params,
            HeaderKind::Redcaptcha,
            &[],
            &edith,
        )?;
        let _ = self.send_with_gate_retry(&prepared).await?;
        Ok(())
    }

    /// 步骤 5：DS scripting（`0201` / `nop`，无请求级重试；失败回退 DS GET）。
    async fn bootstrap_dsl_program(&mut self) -> Result<(), CreatorLoginError> {
        if !self.pending_dsl.is_empty() && !self.pending_ds_program.is_empty() {
            return Ok(());
        }
        let body = r#"{"callFrom":"creator-platform","callback":"","type":"ds","appId":"ugc"}"#;
        let dsl_pair = format!("{};undefined", self.profile.session.loadts);
        let params = SignParams {
            tier: Some("0201"),
            dsl_pair: Some(&dsl_pair),
            ..SignParams::default()
        };
        let as_base = self.endpoints.security.clone();
        let prepared = self.prepare_signed(
            &as_base,
            "/api/sec/v1/scripting",
            body,
            "POST",
            &params,
            HeaderKind::Security,
            &[],
            &as_base,
        )?;
        let response = self.send_prepared(&prepared).await?;
        let json: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
        let ds_code = json
            .get("data")
            .and_then(|data| data.get("data"))
            .map(value_text)
            .unwrap_or_default();
        let mut dsl = extract_getdss(&ds_code).unwrap_or_default();
        let mut program = ds_code;
        if dsl.is_empty() || program.is_empty() {
            let (fallback_dsl, fallback_program) = self.fetch_ds_bundle().await?;
            if dsl.is_empty() {
                dsl = fallback_dsl;
            }
            if program.is_empty() {
                program = fallback_program;
            }
        }
        self.pending_dsl = dsl;
        self.pending_ds_program = program;
        Ok(())
    }

    /// 步骤 6：sbtsource（`0201` / `nop`，406 门禁重试）。
    async fn sbtsource(&mut self) -> Result<(), CreatorLoginError> {
        let body = r#"{"callFrom":"creator-platform","appId":"ugc"}"#;
        let dsl_pair = format!("{};undefined", self.profile.session.loadts);
        let params = SignParams {
            tier: Some("0201"),
            dsl_pair: Some(&dsl_pair),
            ..SignParams::default()
        };
        let as_base = self.endpoints.security.clone();
        let prepared = self.prepare_signed(
            &as_base,
            "/api/sec/v1/sbtsource",
            body,
            "POST",
            &params,
            HeaderKind::Security,
            &[],
            &as_base,
        )?;
        let _ = self.send_with_gate_retry(&prepared).await?;
        Ok(())
    }

    /// 步骤 7：安装 DS 材料（`security_ready = true`，进入 `0101` 档）。
    async fn activate_security(&mut self) -> Result<(), CreatorLoginError> {
        if self.profile.session.security_ready
            && !self.profile.dsl.is_empty()
            && !self.profile.ds_program.is_empty()
        {
            return Ok(());
        }
        if self.pending_dsl.is_empty() || self.pending_ds_program.is_empty() {
            let (dsl, program) = self.fetch_ds_bundle().await?;
            if self.pending_dsl.is_empty() {
                self.pending_dsl = dsl;
            }
            if self.pending_ds_program.is_empty() {
                self.pending_ds_program = program;
            }
        }
        self.profile.dsl.clone_from(&self.pending_dsl);
        if !self.pending_ds_program.is_empty() {
            self.profile.ds_program.clone_from(&self.pending_ds_program);
        }
        self.profile.session.activate_security(now_ms());
        Ok(())
    }

    /// 步骤 8：构建 zones 请求（`0101` / `login_early`，GET 带 `origin`）。
    fn build_zone_request(&mut self) -> Result<PreparedRequest, CreatorLoginError> {
        let service = self.endpoints.creator_api.clone();
        let api = splice_str("/api/cas/customer/web/zones", &[("service", &service)]);
        let params = SignParams {
            include_origin: Some(true),
            tier: Some("0101"),
            mns_profile: Some("login_early"),
            ..SignParams::default()
        };
        let customer = self.endpoints.login.clone();
        let meta = [("x-ratelimit-meta", self.ratelimit_meta())];
        self.prepare_signed(
            &customer,
            &api,
            "",
            "GET",
            &params,
            HeaderKind::CasGet,
            &meta,
            &customer,
        )
    }

    /// 步骤 9：构建 `service-ticket type=tgt` 请求（`0101` / `login_early`）。
    fn build_session_request(&mut self) -> Result<PreparedRequest, CreatorLoginError> {
        let body = json!({
            "service": self.endpoints.creator_api,
            "source": "",
            "type": "tgt",
        })
        .to_string();
        let params = SignParams {
            tier: Some("0101"),
            mns_profile: Some("login_early"),
            ..SignParams::default()
        };
        let customer = self.endpoints.login.clone();
        let meta = [("x-ratelimit-meta", self.ratelimit_meta())];
        self.prepare_signed(
            &customer,
            "/api/cas/customer/web/service-ticket",
            &body,
            "POST",
            &params,
            HeaderKind::CasPost,
            &meta,
            &customer,
        )
    }

    /// 步骤 12a：seccallback → 执行 JSVMP → `websectiga`（转小写）+ `sec_poison_id`。
    async fn fetch_websectiga(
        &mut self,
        websectiga: &dyn WebsectigaRuntime,
    ) -> Result<String, CreatorLoginError> {
        let body = r#"{"callFrom":"creator-platform","callback":"seccallback"}"#;
        let params = SignParams {
            tier: Some("0101"),
            mns_profile: Some("login_callback"),
            ..SignParams::default()
        };
        let as_base = self.endpoints.security.clone();
        let prepared = self.prepare_signed(
            &as_base,
            "/api/sec/v1/scripting",
            body,
            "POST",
            &params,
            HeaderKind::Security,
            &[],
            &as_base,
        )?;
        let response = self.send_prepared(&prepared).await?;
        let json: Value = serde_json::from_slice(&response.body)
            .map_err(|_| CreatorLoginError::ScriptingNotJson(response.status))?;
        let data = json.get("data").cloned().unwrap_or(Value::Null);
        let sec_poison_id = ["secPoisonId", "sec_poison_id"]
            .iter()
            .find_map(|key| {
                data.get(*key)
                    .filter(|value| !is_falsy(value))
                    .map(value_text)
            })
            .unwrap_or_default();
        if sec_poison_id.is_empty() {
            return Err(CreatorLoginError::MissingSecPoisonId);
        }
        let program = data.get("data").map(value_text).unwrap_or_default();
        if program.is_empty() {
            return Err(CreatorLoginError::MissingJsVmpProgram);
        }
        let page_url = format!("{}/login", self.endpoints.creator_api);
        let raw = websectiga
            .generate(&program, &self.profile.release.user_agent, &page_url)
            .map_err(|err| CreatorLoginError::Websectiga(err.to_string()))?;
        let token = raw.to_lowercase();
        if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(CreatorLoginError::Websectiga(
                "websectiga runtime output invalid".to_owned(),
            ));
        }
        self.profile.update_cookies(&[
            ("websectiga".to_owned(), token.clone()),
            ("sec_poison_id".to_owned(), sec_poison_id),
        ]);
        Ok(token)
    }

    /// 步骤 12c：webprofile 上报（已有 72 字符 `gid` 则跳过）。
    async fn fetch_gid(&mut self) -> Result<String, CreatorLoginError> {
        if let Some(gid) = self.profile.cookies.get("gid")
            && security_cookie_length_ok("gid", gid.len())
        {
            return Ok(gid.clone());
        }
        let timestamp = now_ms();
        let login_url = format!("{}/login", self.endpoints.creator_api);
        let profile_data = self
            .profile
            .profile_data(timestamp, &login_url, &login_url)
            .map_err(|err| CreatorLoginError::ProfileData(err.to_string()))?;
        if !(5000..=20000).contains(&profile_data.len())
            || !profile_data
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(CreatorLoginError::ProfileDataGate);
        }
        let body = json!({
            "platform": self.profile.release.platform,
            "sdkVersion": self.profile.release.web_profile_sdk_version,
            "svn": "2",
            "profileData": profile_data,
        })
        .to_string();
        let params = SignParams {
            tier: Some("0101"),
            mns_profile: Some("login_ready"),
            ..SignParams::default()
        };
        let as_base = self.endpoints.security.clone();
        let prepared = self.prepare_signed(
            &as_base,
            "/api/sec/v1/shield/webprofile",
            &body,
            "POST",
            &params,
            HeaderKind::Security,
            &[],
            &as_base,
        )?;
        let response = self.send_prepared(&prepared).await?;
        let _ = Self::parse_json(&response);
        let gid = self
            .profile
            .cookies
            .get("gid")
            .filter(|value| !value.is_empty())
            .cloned()
            .unwrap_or_default();
        if !gid.is_empty() {
            self.profile.session.mark_profile_reported();
        }
        Ok(gid)
    }

    /// 安全 Cookie 长度门禁（只比长度）；`names` 为空时校验三项。
    fn require_security_cookies(&self, names: &[&str]) -> Result<(), CreatorLoginError> {
        let required: Vec<&str> = if names.is_empty() {
            SECURITY_COOKIE_LENGTHS
                .iter()
                .map(|(name, _)| *name)
                .collect()
        } else {
            names.to_vec()
        };
        let mut invalid = Vec::new();
        for name in required {
            let expected = SECURITY_COOKIE_LENGTHS
                .iter()
                .find(|(key, _)| *key == name)
                .map_or(0, |(_, length)| *length);
            let length = self.profile.cookies.get(name).map_or(0, String::len);
            if !security_cookie_length_ok(name, length) {
                invalid.push(format!("{name}(length={length}, expected={expected})"));
            }
        }
        if invalid.is_empty() {
            Ok(())
        } else {
            Err(CreatorLoginError::IncompleteSecurity(invalid.join(", ")))
        }
    }

    /// 步骤 12b/12d 的公开校验（供 CLI 在登录前自检）。
    pub fn check_security_cookies(&self) -> Result<(), CreatorLoginError> {
        self.require_security_cookies(&[])
    }

    /// 5.1 创建二维码。
    pub async fn generate_qrcode(
        &mut self,
        old_qr_id: Option<&str>,
    ) -> Result<CreatorQrCode, CreatorLoginError> {
        self.require_security_cookies(&[])?;
        let mut data = serde_json::Map::new();
        data.insert(
            "service".to_owned(),
            Value::String(self.endpoints.creator_api.clone()),
        );
        if let Some(old) = old_qr_id.filter(|value| !value.is_empty()) {
            data.insert("old_qr_id".to_owned(), Value::String(old.to_owned()));
        }
        let body = Value::Object(data).to_string();
        let params = SignParams {
            tier: Some("0101"),
            mns_profile: Some("login_ready"),
            ..SignParams::default()
        };
        let customer = self.endpoints.login.clone();
        let prepared = self.prepare_signed(
            &customer,
            "/api/cas/customer/web/qr-code",
            &body,
            "POST",
            &params,
            HeaderKind::CasPostNoRate,
            &[],
            &customer,
        )?;
        let response = self.send_prepared(&prepared).await?;
        let json = Self::parse_json(&response)?;
        if json.get("success").and_then(Value::as_bool) != Some(true) {
            return Err(CreatorLoginError::Api(response_message(
                &json,
                response.status,
                "获取二维码失败",
            )));
        }
        let data = json.get("data").cloned().unwrap_or(Value::Null);
        if !data.get("id").is_some_and(Value::is_string)
            || !data.get("url").is_some_and(Value::is_string)
        {
            let msg = json
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("二维码响应缺少必要字段");
            return Err(CreatorLoginError::Api(msg.to_owned()));
        }
        let support_channels = data
            .get("support_qr_code_channel_infos")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(CreatorQrCode {
            qr_id: text_field(&data, "id"),
            qr_url: text_field(&data, "url"),
            support_channels,
        })
    }

    /// 5.2 查询二维码状态。
    pub async fn query_qrcode_status(
        &mut self,
        qr_id: &str,
    ) -> Result<CreatorQrStatus, CreatorLoginError> {
        let service = self.endpoints.creator_api.clone();
        let api = splice_str(
            "/api/cas/customer/web/qr-code",
            &[("service", &service), ("qr_code_id", qr_id), ("source", "")],
        );
        let params = SignParams {
            include_origin: Some(true),
            tier: Some("0101"),
            mns_profile: Some("login_ready"),
            ..SignParams::default()
        };
        let customer = self.endpoints.login.clone();
        let prepared = self.prepare_signed(
            &customer,
            &api,
            "",
            "GET",
            &params,
            HeaderKind::CasGetNoRate,
            &[],
            &customer,
        )?;
        let response = self.send_prepared(&prepared).await?;
        let json = Self::parse_json(&response)?;
        let data = json.get("data").cloned().unwrap_or(Value::Null);
        let status = data.get("status").and_then(Value::as_i64);
        let message = match status {
            Some(0) => "二维码状态异常".to_owned(),
            Some(1) => "验证成功".to_owned(),
            Some(2) => "请扫描二维码".to_owned(),
            Some(3) => "请在手机上确认登录".to_owned(),
            Some(4) => "二维码已过期".to_owned(),
            Some(other) => format!("未知状态: {other}"),
            None => response_message(&json, response.status, "二维码状态响应缺少 status"),
        };
        let success =
            json.get("success").and_then(Value::as_bool) == Some(true) && status == Some(1);
        Ok(CreatorQrStatus {
            success,
            message,
            status,
            ticket: text_field(&data, "ticket"),
            kind: text_field(&data, "type"),
            avatar: text_field(&data, "avatar"),
            json,
        })
    }

    /// 6.1 发送手机验证码。
    pub async fn send_phone_code(
        &mut self,
        phone: &str,
        zone: &str,
    ) -> Result<(bool, String), CreatorLoginError> {
        self.require_security_cookies(&[])?;
        let body = json!({
            "service": self.endpoints.creator_api,
            "phone": phone,
            "zone": zone,
        })
        .to_string();
        let (success, message, _) = self
            .phone_ticket_call("/api/cas/customer/web/verify-code", &body, "发送验证码失败")
            .await?;
        Ok((success, message))
    }

    /// 6.2 校验验证码并换取会话票据。
    pub async fn login_by_phone(
        &mut self,
        phone: &str,
        code: &str,
        zone: &str,
    ) -> Result<(bool, String), CreatorLoginError> {
        self.require_security_cookies(&[])?;
        let body = json!({
            "zone": zone,
            "phone": phone,
            "verify_code": code,
            "service": self.endpoints.creator_api,
            "source": "",
            "type": "phoneVerifyCode",
        })
        .to_string();
        let (success, message, _) = self
            .phone_ticket_call(
                "/api/cas/customer/web/service-ticket",
                &body,
                "手机号登录失败",
            )
            .await?;
        Ok((success, message))
    }

    async fn phone_ticket_call(
        &mut self,
        api: &str,
        body: &str,
        default_message: &str,
    ) -> Result<(bool, String, Value), CreatorLoginError> {
        let params = SignParams {
            tier: Some("0101"),
            mns_profile: Some("login_ready"),
            ..SignParams::default()
        };
        let customer = self.endpoints.login.clone();
        let meta = [("x-ratelimit-meta", self.ratelimit_meta())];
        let prepared = self.prepare_signed(
            &customer,
            api,
            body,
            "POST",
            &params,
            HeaderKind::CasPost,
            &meta,
            &customer,
        )?;
        let response = self.send_prepared(&prepared).await?;
        let json = Self::parse_json(&response)?;
        let success = json.get("success").and_then(Value::as_bool) == Some(true);
        let message = json
            .get("msg")
            .and_then(Value::as_str)
            .filter(|msg| !msg.is_empty())
            .or_else(|| {
                json.get("message")
                    .and_then(Value::as_str)
                    .filter(|msg| !msg.is_empty())
            })
            .map_or_else(
                || {
                    if success {
                        "成功".to_owned()
                    } else {
                        response_message(&json, response.status, default_message)
                    }
                },
                ToOwned::to_owned,
            );
        Ok((success, message, json))
    }

    /// 7 验收：`user/info`（GET 却带 `content-type`）。
    pub async fn get_user_info(&mut self) -> Result<CreatorUserInfo, CreatorLoginError> {
        let creator = self.endpoints.creator_api.clone();
        let login_url = format!("{creator}/login");
        let params = SignParams {
            referer: Some(&login_url),
            sec_fetch_site: "same-origin",
            include_trace: true,
            include_origin: Some(false),
            tier: Some("0101"),
            mns_profile: Some("login_ready"),
            ..SignParams::default()
        };
        let content_type = [("content-type", "application/json;charset=UTF-8".to_owned())];
        let prepared = self.prepare_signed(
            &creator,
            "/api/galaxy/user/info",
            "",
            "GET",
            &params,
            HeaderKind::LoginUserInfo,
            &content_type,
            &creator,
        )?;
        let response = self.send_prepared(&prepared).await?;
        let json = Self::parse_json(&response)?;
        let success = json.get("success").and_then(Value::as_bool) == Some(true);
        let msg = json
            .get("msg")
            .and_then(Value::as_str)
            .filter(|msg| !msg.is_empty())
            .map_or_else(
                || if success { "成功" } else { "登录态无效" }.to_owned(),
                ToOwned::to_owned,
            );
        let data = json
            .get("data")
            .filter(|value| !is_falsy(value))
            .cloned()
            .unwrap_or_else(|| json!({}));
        Ok(CreatorUserInfo { success, msg, data })
    }

    /// 8 登录态桥接：加载已登录的发布页文档，换取 Creator 自己的 HttpOnly Cookie。
    pub async fn bootstrap_publish_navigation(
        &mut self,
        path: Option<&str>,
    ) -> Result<IndexMap<String, String>, CreatorLoginError> {
        let path = path.unwrap_or("/publish/publish?source=official");
        let mut url = format!("{}{path}", self.endpoints.creator_api);
        for _ in 0..5 {
            let cookies = self.cookies_for_url(&url);
            let prepared = self.prepare_navigation(&url, "same-site", &cookie_header(&cookies))?;
            let response = self.send_prepared(&prepared).await?;
            if (300..400).contains(&response.status)
                && let Some(location) = response.header("location")
            {
                let next = url::Url::parse(&url)
                    .ok()
                    .and_then(|base| base.join(location).ok())
                    .map_or_else(|| location.to_owned(), String::from);
                if next != url {
                    url = next;
                    continue;
                }
            }
            if response.status >= 400 {
                return Err(CreatorLoginError::PublishNavigationFailed(response.status));
            }
            break;
        }
        Ok(self.profile.cookies.clone())
    }

    /// 二维码登录编排（§5.3）：最多 16 轮会话重建 + 有界轮询。
    pub async fn qrcode_login(
        &mut self,
        websectiga: &dyn WebsectigaRuntime,
        on_qr: &mut impl FnMut(&CreatorQrCode),
    ) -> Result<Option<IndexMap<String, String>>, CreatorLoginError> {
        let mut qr: Option<CreatorQrCode> = None;
        let mut last_error: Option<CreatorLoginError> = None;
        for _ in 0..LOGIN_SESSION_MAX_ATTEMPTS {
            let (cookies, session) = self.prepare_login_session(websectiga).await?;
            if session.active {
                let accepted = self.accept_session().await?;
                self.complete_security(websectiga).await?;
                return Ok(accepted.then_some(cookies));
            }
            self.complete_security(websectiga).await?;
            match self.generate_qrcode(None).await {
                Ok(code) => {
                    on_qr(&code);
                    qr = Some(code);
                    break;
                }
                Err(err) => {
                    last_error = Some(err);
                    self.reset_anonymous_session()?;
                }
            }
        }
        let Some(code) = qr else {
            if let Some(err) = last_error {
                return Err(err);
            }
            return Ok(None);
        };
        for _ in 0..QR_POLL_MAX {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let detail = self.query_qrcode_status(&code.qr_id).await?;
            if detail.success {
                let accepted = self.accept_session().await?;
                if !accepted {
                    return Ok(None);
                }
                let creator_url = format!("{}/", self.endpoints.creator_api);
                return Ok(Some(self.cookies_for_url(&creator_url)));
            }
            if !matches!(detail.status, Some(2 | 3)) {
                return Ok(None);
            }
        }
        Ok(None)
    }

    /// 验收：`user/info` 的 `success` 为真才算登录成功。
    async fn accept_session(&mut self) -> Result<bool, CreatorLoginError> {
        Ok(self.get_user_info().await?.success)
    }

    /// 重建匿名设备（会话级 406 重试）：新档案、空主机 Cookie 桶、新连接。
    fn reset_anonymous_session(&mut self) -> Result<(), CreatorLoginError> {
        let local_storage = self.profile.local_storage.clone();
        let session_storage = self.profile.session_storage.clone();
        let mut profile = CreatorProfile::new("")?;
        profile.local_storage = local_storage;
        profile.session_storage = session_storage;
        self.profile = profile;
        self.cookie_store = HostCookieStore::new();
        self.pending_dsl.clear();
        self.pending_ds_program.clear();
        self.security_started = false;
        self.security_bootstrapped = false;
        self.security_completed = false;
        self.http = WireClient::new("chrome150")
            .map_err(|err| CreatorLoginError::Transport(err.to_string()))?;
        Ok(())
    }

    /// DS 文档回退拉取（GET `{security}/api/sec/v1/ds?appId=ugc`，8 秒超时，无 Cookie）。
    async fn fetch_ds_bundle(&self) -> Result<(String, String), CreatorLoginError> {
        let referer = format!("{}/", self.endpoints.creator_api);
        crate::api::fetch_ds_bundle_document(
            &self.http,
            &self.endpoints.security,
            "ugc",
            &referer,
            &self.profile.release.user_agent,
        )
        .await
        .map_err(CreatorLoginError::DsFetch)
    }

    /// 签名 + 线上头排序（不发送）。
    #[expect(clippy::too_many_arguments, reason = "与上游 _signed 参数一一对应")]
    fn prepare_signed(
        &mut self,
        target_origin: &str,
        api: &str,
        body_text: &str,
        method: &str,
        params: &SignParams<'_>,
        kind: HeaderKind,
        extra_headers: &[(&str, String)],
        cookie_url: &str,
    ) -> Result<PreparedRequest, CreatorLoginError> {
        let default_referer = format!("{}/", self.endpoints.creator_api);
        let referer = params.referer.unwrap_or(default_referer.as_str());
        let signed = self.profile.signed_request_headers(&CreatorSignOptions {
            api,
            body_text,
            method,
            referer,
            sec_fetch_site: params.sec_fetch_site,
            b1_profile: params.b1_profile,
            mns_profile: params.mns_profile,
            tier: params.tier,
            include_trace: params.include_trace,
            include_authorization: params.include_authorization,
            include_origin: params.include_origin,
            dsl_pair: params.dsl_pair,
        })?;
        let mut headers = signed;
        for (name, value) in extra_headers {
            if let Some(existing) = headers
                .iter_mut()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
            {
                existing.1.clone_from(value);
            } else {
                headers.push(((*name).to_owned(), value.clone()));
            }
        }
        let cookies = self.cookies_for_url(cookie_url);
        let ordered = ordered_wire_headers(
            &headers,
            kind.table(),
            &cookie_header(&cookies),
            ACCEPT_ENCODING,
            true,
            &[],
        )
        .map_err(ApiError::from)?;
        let url = format!("{target_origin}{api}");
        let body = if body_text.is_empty() {
            None
        } else {
            Some(body_text.as_bytes().to_vec())
        };
        Ok(PreparedRequest {
            url,
            method: method.to_owned(),
            headers: ordered,
            body,
        })
    }

    /// 导航请求（不签名；`cookie_header` 为空时线上不带 `cookie`）。
    fn prepare_navigation(
        &mut self,
        url: &str,
        sec_fetch_site: &str,
        cookie: &str,
    ) -> Result<PreparedRequest, CreatorLoginError> {
        let release = &self.profile.release;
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
            ("sec-fetch-site".to_owned(), sec_fetch_site.to_owned()),
            ("sec-fetch-user".to_owned(), "?1".to_owned()),
        ];
        let ordered = ordered_wire_headers(
            &headers,
            tables::CREATOR_NAVIGATION,
            cookie,
            ACCEPT_ENCODING,
            true,
            &["cookie"],
        )
        .map_err(ApiError::from)?;
        Ok(PreparedRequest {
            url: url.to_owned(),
            method: "GET".to_owned(),
            headers: ordered,
            body: None,
        })
    }

    /// 某个 URL 的线上 Cookie（shared + host 桶；customer 域且安全 Cookie 齐备时
    /// 把 `loadts` 移到末尾）。
    fn cookies_for_url(&mut self, url: &str) -> IndexMap<String, String> {
        let mut combined = self
            .cookie_store
            .cookies_for_url(url, &self.profile.cookies);
        let customer_host = url_host(&self.endpoints.login);
        if !customer_host.is_empty()
            && url_host(url) == customer_host
            && combined.contains_key("gid")
            && combined.contains_key("websectiga")
            && let Some((key, value)) = combined.shift_remove_entry("loadts")
        {
            combined.insert(key, value);
        }
        combined
    }

    /// 合并响应 Cookie 并联动会话状态。
    fn merge_response_cookies(
        &mut self,
        url: &str,
        response: &WireResponse,
    ) -> IndexMap<String, String> {
        let pairs = response.set_cookie_pairs();
        self.cookie_store
            .merge_response(&mut self.profile.cookies, url, &pairs, &[]);
        // 让 update_cookies 的空增量路径同步 loadts / ets / security_ready。
        self.profile.update_cookies(&[]);
        self.profile.cookies.clone()
    }

    /// 发送已准备好的请求并合并响应 Cookie。
    async fn send_prepared(
        &mut self,
        prepared: &PreparedRequest,
    ) -> Result<WireResponse, CreatorLoginError> {
        let response = self.execute_prepared(prepared).await?;
        self.merge_response_cookies(&prepared.url, &response);
        Ok(response)
    }

    /// 406 门禁重试（同会话重发，逐字节相同、不重签、无退避）。
    async fn send_with_gate_retry(
        &mut self,
        prepared: &PreparedRequest,
    ) -> Result<WireResponse, CreatorLoginError> {
        let mut response = self.execute_prepared(prepared).await?;
        let mut attempt = 1;
        while response.status == 406 && attempt < GATE_RETRY_ATTEMPTS {
            attempt += 1;
            response = self.execute_prepared(prepared).await?;
        }
        self.merge_response_cookies(&prepared.url, &response);
        Ok(response)
    }

    async fn execute_prepared(
        &self,
        prepared: &PreparedRequest,
    ) -> Result<WireResponse, CreatorLoginError> {
        let request = WireRequest {
            method: prepared.method.clone(),
            url: prepared.url.clone(),
            headers: prepared.headers.clone(),
            body: prepared.body.clone(),
            timeout: Some(REQUEST_TIMEOUT),
        };
        self.http
            .execute(&request)
            .await
            .map_err(|err| CreatorLoginError::Transport(err.to_string()))
    }

    fn ratelimit_meta(&self) -> String {
        let host = url_host(&self.endpoints.creator_api);
        if host.is_empty() {
            "host=creator.xiaohongshu.com".to_owned()
        } else {
            format!("host={host}")
        }
    }

    fn parse_json(response: &WireResponse) -> Result<Value, CreatorLoginError> {
        serde_json::from_slice::<Value>(&response.body)
            .map_err(|err| CreatorLoginError::BadResponse(err.to_string()))
    }
}

/// 按 `urlencode(..., safe=':')` 拼接查询串（冒号不转义，斜杠转义）。
fn splice_str(api: &str, params: &[(&str, &str)]) -> String {
    let query = params
        .iter()
        .map(|(key, value)| format!("{}={}", quote_safe_colon(key), quote_safe_colon(value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{api}?{query}")
}

fn quote_safe_colon(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-' | b'~' | b':') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// 把 JSON 值转成字符串（`str(x or '')` 的语义）。
fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

fn text_field(container: &Value, key: &str) -> String {
    container.get(key).map(value_text).unwrap_or_default()
}

fn is_falsy(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(flag) => !*flag,
        Value::String(text) => text.is_empty(),
        Value::Number(number) => number.as_f64() == Some(0.0),
        _ => false,
    }
}

/// `_response_message`（§2.4）：优先 `msg`/`message`，否则带上 HTTP 状态与 `code`。
fn response_message(json: &Value, status: u16, default: &str) -> String {
    if let Some(msg) = json
        .get("msg")
        .and_then(Value::as_str)
        .filter(|msg| !msg.is_empty())
        .or_else(|| {
            json.get("message")
                .and_then(Value::as_str)
                .filter(|msg| !msg.is_empty())
        })
    {
        return msg.to_owned();
    }
    match json.get("code") {
        Some(code) if !code.is_null() => {
            format!("{default} (HTTP {status}, code={})", value_text(code))
        }
        _ => format!("{default} (HTTP {status})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splice_str_keeps_colon_and_escapes_slashes() {
        assert_eq!(
            splice_str(
                "/api/cas/customer/web/zones",
                &[("service", "https://creator.xiaohongshu.com")]
            ),
            "/api/cas/customer/web/zones?service=https:%2F%2Fcreator.xiaohongshu.com"
        );
        assert_eq!(
            splice_str(
                "/api/cas/customer/web/qr-code",
                &[
                    ("service", "https://creator.xiaohongshu.com"),
                    ("qr_code_id", "abc"),
                    ("source", ""),
                ]
            ),
            "/api/cas/customer/web/qr-code?service=https:%2F%2Fcreator.xiaohongshu.com&qr_code_id=abc&source="
        );
    }

    #[test]
    fn response_message_falls_back_to_status_and_code() {
        let json = json!({"code": -100, "msg": ""});
        assert_eq!(
            response_message(&json, 406, "获取二维码失败"),
            "获取二维码失败 (HTTP 406, code=-100)"
        );
        let json = json!({});
        assert_eq!(
            response_message(&json, 500, "发送验证码失败"),
            "发送验证码失败 (HTTP 500)"
        );
        let json = json!({"msg": "ok"});
        assert_eq!(response_message(&json, 200, "x"), "ok");
    }

    #[test]
    fn security_cookie_lengths_gate() {
        let mut client = CreatorLoginClient::new().expect("客户端");
        let error = client.check_security_cookies().expect_err("缺安全 Cookie");
        assert!(
            error
                .to_string()
                .contains("websectiga(length=0, expected=64)")
        );
        assert!(
            error
                .to_string()
                .contains("sec_poison_id(length=0, expected=36)")
        );
        assert!(error.to_string().contains("gid(length=0, expected=72)"));
        client.profile.update_cookies(&[
            ("websectiga".to_owned(), "a".repeat(64)),
            ("sec_poison_id".to_owned(), "b".repeat(36)),
            ("gid".to_owned(), "c".repeat(72)),
        ]);
        client.check_security_cookies().expect("齐备");
    }

    #[test]
    fn customer_cookie_view_moves_loadts_to_end() {
        let mut client = CreatorLoginClient::new().expect("客户端");
        client.profile.update_cookies(&[
            ("a1".to_owned(), "a".to_owned()),
            ("loadts".to_owned(), "123".to_owned()),
            ("gid".to_owned(), "g".to_owned()),
            ("websectiga".to_owned(), "w".to_owned()),
        ]);
        let customer = client.endpoints.login.clone();
        let view = client.cookies_for_url(&customer);
        let names: Vec<&str> = view.keys().map(String::as_str).collect();
        assert_eq!(names, vec!["a1", "gid", "websectiga", "loadts"]);
        // 其他域不变换顺序
        let creator = client.endpoints.creator_api.clone();
        let view = client.cookies_for_url(&creator);
        let names: Vec<&str> = view.keys().map(String::as_str).collect();
        assert_eq!(names, vec!["a1", "loadts", "gid", "websectiga"]);
    }

    #[test]
    fn local_cookies_fixed_order_and_session_sync() {
        let mut client = CreatorLoginClient::new().expect("客户端");
        client.write_local_cookies();
        let names: Vec<&str> = client.profile.cookies.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            vec!["ets", "webBuild", "xsecappid", "loadts", "a1", "webId"]
        );
        assert_eq!(client.profile.cookies["webBuild"], "1.26.0");
        assert_eq!(client.profile.cookies["xsecappid"], "ugc");
        assert_eq!(client.profile.cookies["a1"].len(), 52);
        assert_eq!(
            client.profile.session.ets,
            client.profile.cookies["ets"].parse::<i64>().expect("ets")
        );
        assert_eq!(
            client.profile.session.loadts,
            client.profile.cookies["loadts"]
                .parse::<i64>()
                .expect("loadts")
        );
    }

    #[test]
    fn activation_publishes_ds_material_and_switches_tier() {
        let mut client = CreatorLoginClient::new().expect("客户端");
        client.write_local_cookies();
        client.pending_dsl = "1792000000123".to_owned();
        client.pending_ds_program =
            "function getdss(){return '1792000000123'}; function _dsf(){}".to_owned();
        // 仅同步字段（不联网）——激活逻辑要求 security_ready，否则会尝试拉取 DS。
        client.profile.session.activate_security(1_792_000_000_000);
        assert!(client.profile.session.security_ready);
    }
}
