//! PC 登录链客户端：冷启动 9 步、DS 拉取与签名请求编排。
//!
//! 对应上游 `apis/xhs_pc_login_apis.py` 的 `XHSLoginApi`（`docs/spec/04-login-pc.md`）。
//! 纯 HTTP 编排：状态在 [`PcDeviceProfile`]，签名在 [`crate::params`]，
//! 传输在 [`crate::http::client::WireClient`]，Cookie 按 host 隔离在
//! [`HostCookieStore`]。`websectiga` 需要执行服务端下发的程序，通过
//! [`WebsectigaRuntime`] 注入（rquickjs 实现随 M1 的 JS 引擎项落地）。

use indexmap::IndexMap;
use serde_json::Value;

use crate::http::client::{DS_TIMEOUT, WireClient, WireRequest, WireResponse};
use crate::http::cookies::{HostCookieStore, cookie_header};
use crate::http::{
    ACCEPT_LANGUAGE_LOGIN, ACCEPT_NAVIGATION, ACCEPT_XHR, CONTENT_TYPE_PC, PC_ORIGIN, PC_REFERER,
    PRIORITY_NAVIGATION, PRIORITY_XHR, SEC_CH_UA_MOBILE, SEC_CH_UA_PLATFORM, ordered_wire_headers,
    tables,
};
use crate::params::{Body, SignedRequestInput, generate_request_params};
use crate::session::{PcDeviceProfile, now_ms};

/// `websectiga` 程序的执行器（服务端下发的 JSVMP 程序）。
pub trait WebsectigaRuntime: Send + Sync {
    /// 执行下发的程序，返回 64 位十六进制 `websectiga`（原样，不转小写）。
    ///
    /// # Errors
    /// 程序执行失败或输出不合法由实现方报告。
    fn generate(
        &self,
        code: &str,
        user_agent: &str,
        page_url: &str,
    ) -> Result<String, PcLoginError>;
}

/// 登录链错误。
#[derive(Debug, thiserror::Error)]
pub enum PcLoginError {
    /// 首次导航没有下发 `abRequestId`。
    #[error("initial www navigation did not issue abRequestId")]
    MissingAbRequestId,
    /// scripting 响应缺失或不含 `getdss()`。
    #[error("DS scripting response is empty or missing getdss()")]
    MissingGetdss,
    /// seccallback 响应缺 `secPoisonId` 或程序数据。
    #[error("seccallback response is missing secPoisonId or program data")]
    MissingSecCallbackData,
    /// activate 没有下发访客 `web_session`。
    #[error("login/activate did not issue visitor web_session")]
    MissingVisitorSession,
    /// activate 没有下发加密 SSK。
    #[error("login/activate did not issue encrypted SSK")]
    MissingEncryptedSsk,
    /// webprofile 没有下发 gid。
    #[error("webprofile succeeded without issuing gid ({0})")]
    MissingGid(String),
    /// 登录链响应缺少正式 `web_session`。
    #[error(
        "二维码登录响应缺少正式 web_session（code_status={code_status}, login_info={has_login_info}, 已尝试 {attempts} 次）"
    )]
    MissingFormalSession {
        /// 最终响应的 `code_status`（响应不带该字段时为 `null`）。
        code_status: String,
        /// 最终响应是否带非空 `login_info`。
        has_login_info: bool,
        /// 实际尝试次数。
        attempts: u32,
    },
    /// 手机号登录响应缺少必需字段。
    #[error("{0}")]
    MissingField(String),
    /// 响应不是 JSON 或结构不符。
    #[error("响应解析失败: {0}")]
    BadResponse(String),
    /// 业务失败（`success` 为假时的 `msg`）。
    #[error("{0}")]
    Api(String),
    /// `websectiga` 执行失败。
    #[error("websectiga runtime failed: {0}")]
    Websectiga(String),
    /// 传输失败。
    #[error("传输失败: {0}")]
    Transport(String),
    /// 签名 / 状态错误。
    #[error(transparent)]
    Params(#[from] crate::params::ParamsError),
    /// 会话状态错误。
    #[error(transparent)]
    Session(#[from] crate::session::SessionError),
}

/// 二维码创建结果（§5.1）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrCode {
    /// 二维码标识。
    pub qr_id: String,
    /// 二维码校验码。
    pub code: String,
    /// 二维码内容（展示给用户扫描）。
    pub qr_url: String,
}

/// 二维码轮询状态（§5.2）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrCheck {
    /// `codeStatus` 原始值。
    pub status: i64,
    /// 是否已完成确认（`codeStatus == 2`）。
    pub done: bool,
    /// 状态文案。
    pub msg: String,
}

/// `user/me` 响应（§5.5）。
#[derive(Debug, Clone, PartialEq)]
pub struct UserInfo {
    /// 响应 `success`。
    pub success: bool,
    /// 响应 `data`。
    pub data: serde_json::Value,
}

impl UserInfo {
    /// 正式登录验收：`success` 为真且 `guest` 必须是布尔 `false`（§5.5）。
    #[must_use]
    pub fn verified(&self) -> bool {
        self.success && self.data.get("guest") == Some(&serde_json::Value::Bool(false))
    }
}

/// 请求头顺序表的种类（§2.5 `kind`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderKind {
    Navigation,
    Honeypot,
    Security,
    Sem,
    Post,
    Get,
    GetLoginMode,
}

impl HeaderKind {
    fn table(self) -> Vec<&'static str> {
        match self {
            Self::Navigation => tables::PC_NAVIGATION.to_vec(),
            Self::Honeypot => tables::PC_HONEYPOT.to_vec(),
            Self::Security => tables::PC_SECURITY.to_vec(),
            Self::Sem => tables::PC_SEM.to_vec(),
            Self::Post => tables::PC_SIGNED_POST.to_vec(),
            Self::Get => tables::PC_SIGNED_GET.to_vec(),
            Self::GetLoginMode => tables::pc_signed_get_login_mode(),
        }
    }
}

/// PC 登录客户端。
pub struct PcLoginClient {
    http: WireClient,
    cookie_store: HostCookieStore,
    profile: PcDeviceProfile,
    /// 登录会话缓存的 `login` 档 b1（整个登录会话只生成一次）。
    login_b1: String,
    /// webprofile 是否已上报（决定 b1 策略）。
    webprofile_reported: bool,
    /// 站点基址。
    endpoints: crate::profile::Endpoints,
    /// SSK 握手的服务器公钥（默认线上常量；回放 / 测试可注入）。
    ssk_server_public: [u8; 32],
    /// webprofile 的 `profileData`（首次生成后缓存）。
    profile_data: String,
    /// 登录端自己的 localStorage（上游 `XHSLoginApi.local_storage`，**不**进签名状态；
    /// 二维码链路解出的正式 SSK 只写这里）。
    pub local_storage: IndexMap<String, String>,
}

/// 最终登录接口最多尝试次数：轮询接口已确认成功后，最终接口偶发仍返回
/// `code_status=1`（待确认阶段）的瞬时响应，短暂重试等待其翻转为终态。
const QR_FINAL_MAX_ATTEMPTS: u32 = 8;

fn qr_code_status(json: &serde_json::Value) -> Option<i64> {
    json.get("data")?.get("code_status").and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.parse::<i64>().ok()))
    })
}

/// 最终登录响应是否只是瞬时「待确认」（`success=true` 且 `code_status=1` 且无登录信息）。
fn qr_completion_pending(json: &serde_json::Value) -> bool {
    let success = json.get("success").and_then(Value::as_bool) == Some(true);
    let has_login_info = json
        .get("data")
        .and_then(|data| data.get("login_info"))
        .and_then(serde_json::Value::as_object)
        .is_some_and(|object| !object.is_empty());
    success && qr_code_status(json) == Some(1) && !has_login_info
}

fn validate_qr_completion(json: &serde_json::Value) -> Result<(), PcLoginError> {
    let success = json.get("success").and_then(Value::as_bool) == Some(true);
    let data = json.get("data").cloned().unwrap_or(serde_json::Value::Null);
    let code_status = qr_code_status(json);
    let has_login_info = data
        .get("login_info")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|object| !object.is_empty());
    // 新版响应偶发不带 code_status；只要 success=true 就交给后续正式会话校验兜底。
    if success && (code_status == Some(2) || has_login_info || code_status.is_none()) {
        return Ok(());
    }
    let base = json
        .get("msg")
        .and_then(serde_json::Value::as_str)
        .filter(|message| !message.is_empty())
        .unwrap_or("二维码最终登录状态无效");
    let status_text = code_status.map_or_else(|| "null".to_owned(), |value| value.to_string());
    Err(PcLoginError::Api(format!(
        "{base}（success={success}, code_status={status_text}）"
    )))
}

impl PcLoginClient {
    /// 新建客户端（`chrome146` 模拟档案）。
    ///
    /// # Errors
    /// TLS 档案名不合法返回 [`PcLoginError::Transport`]。
    pub fn new() -> Result<Self, PcLoginError> {
        Ok(Self {
            http: WireClient::open("chrome146").map_err(PcLoginError::Transport)?,
            cookie_store: HostCookieStore::new(),
            profile: PcDeviceProfile::cold_start(now_ms()),
            login_b1: String::new(),
            webprofile_reported: false,
            endpoints: crate::profile::Endpoints::default(),
            ssk_server_public: crate::sign::ssk::SERVER_PUBLIC_KEY,
            profile_data: String::new(),
            local_storage: IndexMap::new(),
        })
    }

    /// 站点基址（测试注入用）。
    #[must_use]
    pub fn with_endpoints(mut self, endpoints: crate::profile::Endpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    /// 覆盖 SSK 握手的服务器公钥（回放对拍 / mock 服务端用）。
    #[must_use]
    pub fn with_ssk_server_public(mut self, public: [u8; 32]) -> Self {
        self.ssk_server_public = public;
        self
    }

    /// 设备档案的只读视图。
    #[must_use]
    pub fn profile(&self) -> &PcDeviceProfile {
        &self.profile
    }

    /// 主机级 Cookie 存储的只读视图。
    #[must_use]
    pub fn cookie_store(&self) -> &HostCookieStore {
        &self.cookie_store
    }

    /// 冷启动链（§3）：本地匿名设备 → 安全初始化 → 访客会话与 SSK。
    ///
    /// # Errors
    /// 任一步失败按 §3.1 的失败行为上抛。
    pub async fn generate_init_cookies(
        &mut self,
        websectiga: &dyn WebsectigaRuntime,
    ) -> Result<(), PcLoginError> {
        // 步骤 1：导航换取 abRequestId（其余导航 Cookie 丢弃）
        let ab_request_id = self.initialize_navigation().await?;
        // 步骤 2：本地 Cookie（loadts = ts + [50,200]）
        let ts = now_ms();
        let a1 =
            crate::sign::ids::generate_a1(u64::try_from(ts).expect("时间戳非负"), &random_30());
        let web_id = crate::sign::ids::generate_web_id(&a1);
        let loadts = ts + 50 + i64::from(random_u32() % 151);
        let initial = format!(
            "abRequestId={ab_request_id}; ets={ets}; webBuild={web_build}; \
             xsecappid=xhs-pc-web; loadts={loadts}; a1={a1}; webId={web_id}",
            ets = crate::session::normalize_ets_timestamp(ts),
            web_build = self.profile.release.web_build,
        );
        self.profile = PcDeviceProfile::cold_start(loadts);
        self.profile.update_cookies(&initial);
        self.login_b1.clear();
        self.webprofile_reported = false;
        // 步骤 3-8：安全初始化
        self.initialize_security(websectiga).await?;
        // 步骤 9：activate
        self.activate().await?;
        Ok(())
    }

    /// 步骤 1：导航（1a `/`、1b `/explore`），只要 `abRequestId`。
    async fn initialize_navigation(&mut self) -> Result<String, PcLoginError> {
        let web = self.endpoints.web.clone();
        // 1a：不带 Cookie
        self.send_navigation(&format!("{web}/"), "").await?;
        // 1b：www 主机视角
        let cookies = self.wire_cookies(&format!("{web}/explore"));
        self.send_navigation(&format!("{web}/explore"), &cookies)
            .await?;
        let ab_request_id = self
            .profile
            .cookie_map
            .get("abRequestId")
            .cloned()
            .ok_or(PcLoginError::MissingAbRequestId)?;
        Ok(ab_request_id)
    }

    /// 一次导航请求（不跟随重定向、不解析响应）。
    async fn send_navigation(&mut self, url: &str, cookies: &str) -> Result<(), PcLoginError> {
        let headers = vec![
            ("upgrade-insecure-requests".to_owned(), "1".to_owned()),
            (
                "user-agent".to_owned(),
                self.profile.release.user_agent.clone(),
            ),
            (
                "sec-ch-ua".to_owned(),
                self.profile.release.sec_ch_ua.clone(),
            ),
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
            &HeaderKind::Navigation.table(),
            cookies,
            crate::http::ACCEPT_ENCODING,
            true,
            &["cookie"],
        )
        .map_err(|err| PcLoginError::Transport(err.to_string()))?;
        let response = self
            .execute(url, ordered, None, "GET", HeaderKind::Navigation)
            .await?;
        self.merge_response_cookies(url, &response, &[]);
        Ok(())
    }

    /// 步骤 3-8：honeypot → redcaptcha → sem → DS scripting → sbtsource → seccallback。
    async fn initialize_security(
        &mut self,
        websectiga: &dyn WebsectigaRuntime,
    ) -> Result<(), PcLoginError> {
        // 步骤 3：honeypot（不签名、不检查）
        let as_url = self.endpoints.security.clone();
        self.post_unsigned(
            &format!("{as_url}/api/p/pj"),
            r#"{"callFrom":"xhs-pc-web"}"#,
            HeaderKind::Honeypot,
        )
        .await?;
        // 步骤 4：redcaptcha
        let api = "/api/redcaptcha/v2/getconfig";
        self.signed_request(
            api,
            Body::Object("{}"),
            "POST",
            Some("0201"),
            Some("security_initial"),
            None,
            true,
            HeaderKind::Post,
        )
        .await?;
        // 步骤 5：sem_sdk（GET、无 Cookie）
        let sem_url = self.endpoints.sem.clone();
        self.signed_request_absolute(
            &format!("{sem_url}/data/sem_sdk"),
            "",
            "GET",
            Some("0201"),
            Some("security_initial"),
            None,
            false,
            HeaderKind::Sem,
        )
        .await?;
        // 步骤 6：DS scripting（确保 dsl，再取 getdss）
        let scripting = r#"{"callFrom":"web","callback":"","type":"ds","appId":"xhs-pc-web"}"#;
        let api = "/api/sec/v1/scripting";
        let response = self
            .signed_request(
                api,
                Body::Object(scripting),
                "POST",
                Some("0201"),
                Some("security_initial"),
                None,
                false,
                HeaderKind::Security,
            )
            .await?;
        let json = Self::parse_json(&response)?;
        let data = json["data"]["data"]
            .as_str()
            .ok_or_else(|| PcLoginError::BadResponse("scripting 缺 data.data".to_owned()))?;
        let dsl = extract_getdss(data).ok_or(PcLoginError::MissingGetdss)?;
        self.profile.set_dsl(&dsl);
        // 步骤 7：sbtsource
        let api = "/api/sec/v1/sbtsource";
        self.signed_request(
            api,
            Body::Object(r#"{"callFrom":"web","appId":"xhs-pc-web"}"#),
            "POST",
            Some("0201"),
            Some("security_initial"),
            None,
            false,
            HeaderKind::Security,
        )
        .await?;
        // 步骤 8：seccallback → websectiga
        let api = "/api/sec/v1/scripting";
        let response = self
            .signed_request(
                api,
                Body::Object(r#"{"callFrom":"web","callback":"seccallback"}"#),
                "POST",
                Some("0101"),
                Some("security_callback"),
                None,
                false,
                HeaderKind::Security,
            )
            .await?;
        let json = Self::parse_json(&response)?;
        let data = json["data"].clone();
        let sec_poison_id = data["secPoisonId"].as_str().unwrap_or_default();
        let scripting_code = data["data"].as_str().unwrap_or_default();
        if sec_poison_id.is_empty() || scripting_code.len() < 1000 {
            return Err(PcLoginError::MissingSecCallbackData);
        }
        let websectiga_value = websectiga.generate(
            scripting_code,
            &self.profile.release.user_agent,
            "https://www.xiaohongshu.com/explore",
        )?;
        self.profile.update_cookies(&format!(
            "websectiga={websectiga_value}; sec_poison_id={sec_poison_id}"
        ));
        // tiga 时间与 dsllt 对齐（同一毫秒）
        let tiga_time = now_ms();
        self.profile.session.mark_tiga_updated(Some(tiga_time));
        self.profile.session.dsllt = tiga_time;
        Ok(())
    }

    /// 步骤 9：activate（X25519 握手换访客会话与 SSK）。
    async fn activate(&mut self) -> Result<(), PcLoginError> {
        use crate::sign::ssk;
        let mut private_key_bytes = [0u8; 32];
        getrandom::fill(&mut private_key_bytes)
            .map_err(|err| PcLoginError::Transport(err.to_string()))?;
        let public_b64 = ssk::public_key_base64(&private_key_bytes);
        let payload = format!(r#"{{"client_public_key_base64":"{public_b64}"}}"#);
        let api = "/api/sns/web/v1/login/activate";
        let response = self
            .signed_request(
                api,
                Body::Object(&payload),
                "POST",
                Some("0101"),
                Some("activate"),
                None,
                true,
                HeaderKind::Post,
            )
            .await?;
        let json = Self::parse_json(&response)?;
        let data = json["data"].clone();
        let session = data["session"].as_str().unwrap_or_default();
        if !session.is_empty() {
            self.profile
                .update_cookies(&format!("web_session={session}"));
        }
        if self
            .profile
            .cookie_map
            .get("web_session")
            .is_none_or(String::is_empty)
        {
            return Err(PcLoginError::MissingVisitorSession);
        }
        let encrypted = data["ssk"].as_str().unwrap_or_default();
        if encrypted.is_empty() {
            return Err(PcLoginError::MissingEncryptedSsk);
        }
        let ssk_value =
            ssk::decrypt_ssk_base64(&private_key_bytes, encrypted, &self.ssk_server_public)
                .map_err(|err| PcLoginError::Api(format!("SSK 解密失败: {err}")))?;
        let ssk_json = format!("{{\"xhs-pc-web\":\"{ssk_value}\"}}");
        self.profile
            .local_storage
            .insert("webSsk".to_owned(), ssk_json);
        self.profile.mark_fingerprint_ready(true);
        Ok(())
    }

    /// webprofile 上报（§4 `ensure_webprofile`）：换 `gid` 并置指纹就绪。
    ///
    /// # Errors
    /// 响应未下发 `gid` 返回 [`PcLoginError::MissingGid`]。
    pub async fn ensure_webprofile(&mut self) -> Result<String, PcLoginError> {
        if self.webprofile_reported
            && let Some(gid) = self
                .profile
                .cookie_map
                .get("gid")
                .filter(|value| !value.is_empty())
        {
            return Ok(gid.clone());
        }
        match self.fetch_gid().await {
            Ok(Some(gid)) => {
                self.profile
                    .cookie_map
                    .insert("gid".to_owned(), gid.clone());
                self.profile.session.mark_profile_reported();
                self.webprofile_reported = true;
                Ok(gid)
            }
            Ok(None) => Err(PcLoginError::MissingGid("响应未携带 gid".to_owned())),
            Err(err) => Err(PcLoginError::MissingGid(err.to_string())),
        }
    }

    /// `_fetch_gid`：上报 profileData；成功且合并后 Cookie 里有 `gid` 才返回。
    async fn fetch_gid(&mut self) -> Result<Option<String>, PcLoginError> {
        if self.profile_data.is_empty() {
            self.profile_data = self.build_profile_data()?;
        }
        let sdk_version = self.profile.release.web_profile_sdk_version.clone();
        let body = format!(
            r#"{{"platform":"Windows","sdkVersion":"{sdk_version}","svn":"2","profileData":"{}"}}"#,
            self.profile_data
        );
        let api = "/api/sec/v1/shield/webprofile";
        let response = self
            .signed_request(
                api,
                Body::Object(&body),
                "POST",
                Some("0301"),
                Some("webprofile"),
                Some(true),
                false,
                HeaderKind::Security,
            )
            .await?;
        let json = Self::parse_json(&response)?;
        let ok = json["success"].as_bool() == Some(true) || json["code"].as_i64() == Some(0);
        if !ok {
            return Ok(None);
        }
        Ok(self
            .profile
            .cookie_map
            .get("gid")
            .filter(|value| !value.is_empty())
            .cloned())
    }

    /// 生成 `profileData`（§4 第 2 步 / `profile_data_options`）。
    fn build_profile_data(&self) -> Result<String, PcLoginError> {
        use crate::sign::b1::js_number;
        use crate::sign::profile::{
            ProfileOptions, ProfileTemplate, build_profile_fields, encode_profile_data,
        };

        let template = ProfileTemplate::embedded_pc();
        let timestamp_ms = now_ms();
        #[expect(clippy::cast_precision_loss, reason = "毫秒时间戳 < 2^53，转换无损")]
        let loadts_f = self.profile.session.loadts as f64;
        let time_origin = js_number(loadts_f + template.time_origin_offset_ms);
        let document_cookie = self.profile.document_cookie();
        let options = ProfileOptions {
            timestamp_ms: Some(timestamp_ms),
            ets: Some(self.profile.session.ets),
            i12_seed: None,
            telemetry_fi: None,
            document_cookie: Some(&document_cookie),
            time_origin: Some(&time_origin),
            fields_overrides: Vec::new(),
            exact_fields: None,
        };
        let fields = build_profile_fields(&template, &options)
            .map_err(|err| PcLoginError::BadResponse(format!("profileData 装配失败: {err}")))?;
        Ok(encode_profile_data(&fields))
    }

    /// 步骤 5.1：创建二维码（POST `login/qrcode/create`，`qrcode_create` 档，显式不带 b1）。
    ///
    /// # Errors
    /// 业务失败或响应缺字段返回 [`PcLoginError::Api`]。
    pub async fn generate_qrcode(&mut self) -> Result<QrCode, PcLoginError> {
        let api = "/api/sns/web/v1/login/qrcode/create";
        let response = self
            .signed_request(
                api,
                Body::Object(r#"{"qr_type":1}"#),
                "POST",
                Some("0301"),
                Some("qrcode_create"),
                Some(false),
                true,
                HeaderKind::Post,
            )
            .await?;
        let json = Self::parse_json(&response)?;
        if json["success"].as_bool() != Some(true) {
            return Err(PcLoginError::Api(
                json["msg"].as_str().unwrap_or("未知错误").to_owned(),
            ));
        }
        let data = &json["data"];
        let (Some(qr_id), Some(code), Some(url)) = (
            data["qr_id"].as_str(),
            data["code"].as_str(),
            data["url"].as_str(),
        ) else {
            return Err(PcLoginError::Api(
                json["msg"]
                    .as_str()
                    .unwrap_or("二维码响应缺少必要字段")
                    .to_owned(),
            ));
        };
        Ok(QrCode {
            qr_id: qr_id.to_owned(),
            code: code.to_owned(),
            qr_url: url.to_owned(),
        })
    }

    /// 步骤 5.2：轮询二维码状态（POST `api/qrcode/userinfo`，`qrcode_poll` 档）。
    ///
    /// # Errors
    /// 响应缺 `codeStatus` 时返回 [`PcLoginError::Api`]。
    pub async fn check_qrcode_status(
        &mut self,
        qr_id: &str,
        code: &str,
    ) -> Result<QrCheck, PcLoginError> {
        let api = "/api/qrcode/userinfo";
        let body = format!(r#"{{"qrId":"{qr_id}","code":"{code}"}}"#);
        let response = self
            .signed_request(
                api,
                Body::Object(&body),
                "POST",
                Some("0301"),
                Some("qrcode_poll"),
                None,
                true,
                HeaderKind::Post,
            )
            .await?;
        let json = Self::parse_json(&response)?;
        let Some(status) = json["data"]["codeStatus"].as_i64() else {
            return Err(PcLoginError::Api(
                json["msg"]
                    .as_str()
                    .unwrap_or("二维码状态响应缺少 codeStatus")
                    .to_owned(),
            ));
        };
        let (done, msg) = match status {
            0 => (false, "请扫描二维码".to_owned()),
            1 => (false, "请确认登录".to_owned()),
            2 => (true, "验证成功".to_owned()),
            3 => (false, "二维码已过期".to_owned()),
            other => (false, format!("未知状态: {other}")),
        };
        Ok(QrCheck { status, done, msg })
    }

    /// 步骤 5.3：二维码确认后的最终登录（GET `login/qrcode/status`，`get-login-mode` 表，
    /// `x-login-mode: ""`，查询串第三个参数为新的 X25519 公钥）。
    ///
    /// # Errors
    /// 状态无效、缺正式会话等返回 [`PcLoginError`]。
    pub async fn login_by_qrcode_status(
        &mut self,
        qr_id: &str,
        code: &str,
    ) -> Result<(), PcLoginError> {
        use crate::sign::ssk;
        // 访客会话快照（重试期间不变，供步骤 7 判断 Cookie 是否已被正式会话替换）
        let visitor_session = self
            .profile
            .cookie_map
            .get("web_session")
            .cloned()
            .unwrap_or_default();
        // 1-6) 新 X25519 密钥对 + 签名 GET + 合并响应 + 校验最终状态。
        // 轮询接口（userinfo）已返回 codeStatus=2 后，最终接口偶发仍返回
        // code_status=1 的瞬时响应，此时以新密钥重试有界次数（每次尝试的私钥
        // 必须与该次请求的公钥对应，最终 SSK 用最后一次尝试的私钥解密）。
        // 终态响应也可能暂时不带正式会话（2026-12-28 实测：轮询已确认、最终接口
        // success=true，但既无 login_info.session 也没换掉访客 cookie），同样按瞬时处理。
        let mut private_key = [0u8; 32];
        let mut json = serde_json::Value::Null;
        let mut attempts = 0u32;
        for attempt in 0..QR_FINAL_MAX_ATTEMPTS {
            attempts = attempt + 1;
            getrandom::fill(&mut private_key)
                .map_err(|err| PcLoginError::Transport(err.to_string()))?;
            let public_b64 = ssk::public_key_base64(&private_key);
            // 查询参数按插入序（urlencode 默认引号语义）
            let query = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("qr_id", qr_id)
                .append_pair("code", code)
                .append_pair("client_public_key_base64", &public_b64)
                .finish();
            let api = format!("/api/sns/web/v1/login/qrcode/status?{query}");
            let url = format!("{}{api}", self.endpoints.api);
            // 签名 GET + 合并响应（append_shared 四项移到末尾）
            let response = self
                .signed_request_absolute(
                    &url,
                    "",
                    "GET",
                    Some("0301"),
                    Some("qrcode_poll"),
                    None,
                    true,
                    HeaderKind::GetLoginMode,
                )
                .await?;
            self.move_shared_to_end(&[
                "web_session",
                "id_token",
                "x-rednote-datactry",
                "x-rednote-holderctry",
            ]);
            let attempt_json = Self::parse_json(&response)?;
            let last_attempt = attempt + 1 >= QR_FINAL_MAX_ATTEMPTS;
            if qr_completion_pending(&attempt_json) && !last_attempt {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
            // 校验最终状态（兼容新版响应：成功且带 login_info 时不再强制 code_status=2）
            validate_qr_completion(&attempt_json)?;
            if !last_attempt && !self.has_formal_session(&attempt_json, &visitor_session) {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
            json = attempt_json;
            break;
        }
        // 7) 正式会话
        let login_info = json["data"]["login_info"].clone();
        let session = login_info["session"].as_str().unwrap_or_default();
        if session.is_empty() {
            let current = self
                .profile
                .cookie_map
                .get("web_session")
                .cloned()
                .unwrap_or_default();
            if current.is_empty() || current == visitor_session {
                return Err(PcLoginError::MissingFormalSession {
                    code_status: qr_code_status(&json)
                        .map_or_else(|| "null".to_owned(), |value| value.to_string()),
                    has_login_info: login_info
                        .as_object()
                        .is_some_and(|object| !object.is_empty()),
                    attempts,
                });
            }
        } else {
            self.profile.set_cookie("web_session", session);
        }
        // 7.5) 安全会话 Cookie：部分数据接口要求 web_session_sec（登录响应 secure_session）
        let secure_session = json["data"]["secure_session"]
            .as_str()
            .or_else(|| login_info["secure_session"].as_str())
            .unwrap_or_default();
        if !secure_session.is_empty() {
            self.profile.set_cookie("web_session_sec", secure_session);
        }
        // 8) 正式 SSK：只写登录端 local_storage（上游不写 profile，签名态仍用访客 SSK）
        let encrypted_ssk = login_info["ssk"].as_str().unwrap_or_default();
        if !encrypted_ssk.is_empty()
            && let Ok(ssk_value) =
                ssk::decrypt_ssk_base64(&private_key, encrypted_ssk, &self.ssk_server_public)
        {
            self.local_storage.insert(
                "webSsk".to_owned(),
                format!("{{\"xhs-pc-web\": \"{ssk_value}\"}}"),
            );
        }
        Ok(())
    }

    /// 最终登录响应是否已给出正式会话：`login_info.session` 非空，
    /// 或响应 Cookie 已把访客 `web_session` 换掉。
    fn has_formal_session(&self, json: &serde_json::Value, visitor_session: &str) -> bool {
        let session = json["data"]["login_info"]["session"]
            .as_str()
            .unwrap_or_default();
        if !session.is_empty() {
            return true;
        }
        let current = self
            .profile
            .cookie_map
            .get("web_session")
            .cloned()
            .unwrap_or_default();
        !current.is_empty() && current != visitor_session
    }

    /// 步骤 5.5：`user/me` 验收（GET `/api/sns/web/v2/user/me`，默认策略：`0301` 稳态档 + 缓存 b1）。
    ///
    /// # Errors
    /// 响应不是 JSON 返回 [`PcLoginError::BadResponse`]。
    pub async fn get_user_info(&mut self) -> Result<UserInfo, PcLoginError> {
        let api = "/api/sns/web/v2/user/me";
        let response = self
            .signed_request(
                api,
                Body::None,
                "GET",
                None,
                None,
                None,
                true,
                HeaderKind::Get,
            )
            .await?;
        let json = Self::parse_json(&response)?;
        Ok(UserInfo {
            success: json["success"].as_bool().unwrap_or(false),
            data: json.get("data").cloned().unwrap_or(serde_json::Value::Null),
        })
    }

    /// 461/471 风控二维码验证前的安全引导（重跑 honeypot/redcaptcha/scripting/activate/webprofile）。
    ///
    /// 使用当前会话 Cookie 副本建立新的登录端档案；不会写回已保存会话。
    ///
    /// # Errors
    /// 任一引导步骤失败返回 [`PcLoginError`]。
    pub async fn risk_verify_prepare(
        &mut self,
        cookie_text: &str,
        websectiga: &dyn WebsectigaRuntime,
    ) -> Result<(), PcLoginError> {
        self.profile.update_cookies(cookie_text);
        self.initialize_security(websectiga).await?;
        self.activate().await?;
        self.ensure_webprofile().await?;
        self.profile.set_cookie("xsecappid", "fe-login");
        Ok(())
    }

    async fn redcaptcha_post(
        &mut self,
        path: &str,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value, PcLoginError> {
        let body = serde_json::to_string(payload)
            .map_err(|err| PcLoginError::Transport(err.to_string()))?;
        let response = self
            .signed_request(
                path,
                Body::Object(&body),
                "POST",
                Some("0201"),
                Some("security_initial"),
                None,
                true,
                HeaderKind::Post,
            )
            .await?;
        Self::parse_json(&response)
    }

    /// `POST /api/redcaptcha/v2/qr/init`：获取 461/471 人工扫码验证二维码的 `rid`。
    ///
    /// # Errors
    /// 引导态失效（如 40001）或响应缺 `data.rid` 返回错误。
    pub async fn risk_qr_init(
        &mut self,
        verify_uuid: &str,
        verify_type: &str,
        verify_biz: &str,
    ) -> Result<String, PcLoginError> {
        let payload = serde_json::json!({
            "verifyType": verify_type,
            "verifyUuid": verify_uuid,
            "verifyBiz": verify_biz,
            "sourceSite": "/",
        });
        let json = self
            .redcaptcha_post("/api/redcaptcha/v2/qr/init", &payload)
            .await?;
        let rid = json["data"]["rid"].as_str().unwrap_or_default().to_owned();
        if rid.is_empty() {
            return Err(PcLoginError::BadResponse(format!(
                "redcaptcha qr/init 未返回 rid: {}",
                json["msg"].as_str().unwrap_or_default()
            )));
        }
        Ok(rid)
    }

    /// `POST /api/redcaptcha/v2/qr/status/query`：查询验证状态（1 init / 2 scan / 3 cancel / 4 confirm / 5 expire / 6 fail）。
    ///
    /// # Errors
    /// 传输或 JSON 解析失败。
    pub async fn risk_qr_poll(
        &mut self,
        verify_uuid: &str,
        verify_type: &str,
        verify_biz: &str,
        rid: &str,
    ) -> Result<i64, PcLoginError> {
        let payload = serde_json::json!({
            "verifyType": verify_type,
            "verifyUuid": verify_uuid,
            "verifyBiz": verify_biz,
            "sourceSite": "/",
            "rid": rid,
        });
        let json = self
            .redcaptcha_post("/api/redcaptcha/v2/qr/status/query", &payload)
            .await?;
        Ok(json["data"]["status"].as_i64().unwrap_or(0))
    }

    /// 步骤 6.1：发送手机验证码（GET `login/send_code`，默认策略）。
    ///
    /// # Errors
    /// 响应不是 JSON 返回 [`PcLoginError::BadResponse`]。
    pub async fn send_phone_code(
        &mut self,
        phone: &str,
        zone: &str,
    ) -> Result<serde_json::Value, PcLoginError> {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("phone", phone)
            .append_pair("zone", zone)
            .append_pair("type", "login")
            .finish();
        let api = format!("/api/sns/web/v2/login/send_code?{query}");
        let url = format!("{}{api}", self.endpoints.api);
        let response = self
            .signed_request_absolute(&url, "", "GET", None, None, None, true, HeaderKind::Get)
            .await?;
        Self::parse_json(&response)
    }

    /// 步骤 6.2：校验验证码并换取正式会话（GET `login/check_code` → POST `login/code`）。
    ///
    /// # Errors
    /// 业务失败返回 [`PcLoginError::Api`]，缺字段返回 [`PcLoginError::MissingField`]。
    pub async fn login_by_phone(
        &mut self,
        phone: &str,
        code: &str,
        zone: &str,
    ) -> Result<serde_json::Value, PcLoginError> {
        use crate::sign::ssk;
        // 1) 校验验证码
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("phone", phone)
            .append_pair("zone", zone)
            .append_pair("code", code)
            .finish();
        let api = format!("/api/sns/web/v1/login/check_code?{query}");
        let url = format!("{}{api}", self.endpoints.api);
        let check_response = self
            .signed_request_absolute(&url, "", "GET", None, None, None, true, HeaderKind::Get)
            .await?;
        let check_json = Self::parse_json(&check_response)?;
        if check_json["success"].as_bool() != Some(true) {
            return Err(PcLoginError::Api(
                check_json["msg"]
                    .as_str()
                    .unwrap_or("验证码验证失败")
                    .to_owned(),
            ));
        }
        let mobile_token = check_json["data"]["mobile_token"]
            .as_str()
            .unwrap_or_default();
        if mobile_token.is_empty() {
            return Err(PcLoginError::MissingField(
                check_json["msg"]
                    .as_str()
                    .unwrap_or("验证码响应缺少 mobile_token")
                    .to_owned(),
            ));
        }
        // 2) 换取会话
        let mut private_key = [0u8; 32];
        getrandom::fill(&mut private_key)
            .map_err(|err| PcLoginError::Transport(err.to_string()))?;
        let public_b64 = ssk::public_key_base64(&private_key);
        let body = format!(
            r#"{{"mobile_token":"{mobile_token}","zone":"{zone}","phone":"{phone}","client_public_key_base64":"{public_b64}"}}"#
        );
        let api = "/api/sns/web/v2/login/code";
        let response = self
            .signed_request(
                api,
                Body::Object(&body),
                "POST",
                None,
                None,
                None,
                true,
                HeaderKind::Post,
            )
            .await?;
        self.move_shared_to_end(&[
            "web_session",
            "id_token",
            "x-rednote-datactry",
            "x-rednote-holderctry",
        ]);
        let json = Self::parse_json(&response)?;
        if json["success"].as_bool() != Some(true) {
            return Err(PcLoginError::Api(
                json["msg"].as_str().unwrap_or("登录失败").to_owned(),
            ));
        }
        let session = json["data"]["session"].as_str().unwrap_or_default();
        if session.is_empty() {
            return Err(PcLoginError::MissingField(
                json["msg"]
                    .as_str()
                    .unwrap_or("登录响应缺少 session")
                    .to_owned(),
            ));
        }
        self.profile.set_cookie("web_session", session);
        let secure_session = json["data"]["secure_session"].as_str().unwrap_or_default();
        if !secure_session.is_empty() {
            self.profile.set_cookie("web_session_sec", secure_session);
        }
        Ok(json)
    }

    /// 把共享 Cookie 里的指定名字移到末尾（`append_shared` 语义）。
    fn move_shared_to_end(&mut self, names: &[&str]) {
        for name in names {
            self.profile.move_cookie_to_end(name);
        }
    }

    /// 签名请求（`_signed_request_params` 的等价物，相对 api 路径）。
    #[allow(clippy::too_many_arguments)]
    async fn signed_request(
        &mut self,
        api: &str,
        body: Body<'_>,
        method: &str,
        tier: Option<&str>,
        mns_profile: Option<&str>,
        include_b1: Option<bool>,
        trace_headers: bool,
        kind: HeaderKind,
    ) -> Result<WireResponse, PcLoginError> {
        // 安全域接口（scripting / sbtsource / webprofile）挂在 as 域名下
        let base = if api.starts_with("/api/sec/v1") {
            self.endpoints.security.clone()
        } else {
            self.endpoints.api.clone()
        };
        let url = format!("{base}{api}");
        self.signed_request_absolute(
            &url,
            body.as_str(),
            method,
            tier,
            mns_profile,
            include_b1,
            trace_headers,
            kind,
        )
        .await
    }

    /// 签名请求（绝对 URL；sem 域用）。
    #[allow(clippy::too_many_arguments)]
    async fn signed_request_absolute(
        &mut self,
        url: &str,
        body: &str,
        method: &str,
        tier: Option<&str>,
        mns_profile: Option<&str>,
        include_b1: Option<bool>,
        trace_headers: bool,
        kind: HeaderKind,
    ) -> Result<WireResponse, PcLoginError> {
        // 1) 签名上下文
        let api_path = api_path_of(url);
        let context = self
            .profile
            .next_sign_context(&api_path, tier, mns_profile, None, None)?;
        // 2) b1 策略
        let include = include_b1.unwrap_or(!self.login_b1.is_empty() || self.webprofile_reported);
        if include && self.login_b1.is_empty() {
            self.login_b1 = self.profile.current_b1(Some(context.now), Some("login"));
        }
        let b1 = if include {
            self.login_b1.clone()
        } else {
            String::new()
        };
        // 3) dsl 懒取（§2.2 第 4 步：为空先 GET DS）
        if self.profile.dsl.is_empty() {
            let dsl = self.fetch_ds().await?;
            self.profile.set_dsl(&dsl);
        }
        let dsl_pair = if self.profile.session.last_tiga_update_time != 0 {
            self.profile.dsl_pair(Some(context.now), false)?
        } else {
            format!("null;{}", self.profile.dsl)
        };
        // 4) 参数装配（登录短语言表）
        let body_enum = if body.is_empty() {
            Body::None
        } else {
            Body::Object(body)
        };
        let cookies = self.wire_cookies(url);
        let doc_cookie = self.profile.document_cookie();
        let web_ssk = self
            .profile
            .local_storage
            .get("webSsk")
            .and_then(|text| crate::sign::xs::WebSsk::from_storage_json(text, "xhs-pc-web"));
        let input = SignedRequestInput {
            cookies: &cookies,
            api: &api_path,
            body: body_enum,
            b1: Some(&b1),
            dsl_pair: &dsl_pair,
            doc_cookie: &doc_cookie,
            context: &context,
            sign_count: u32::try_from(self.profile.session.sign_count).unwrap_or_default(),
            web_ssk: web_ssk.as_ref(),
            trace_headers,
            client_hints: true,
            accept_language: ACCEPT_LANGUAGE_LOGIN,
            with_xy_direction: false,
            user_id: "",
        };
        let signed = generate_request_params(&input)?;
        // 5) sec_domain：只留签名头（+追踪头），其余走安全域模板
        let headers = if matches!(kind, HeaderKind::Security | HeaderKind::Sem) {
            security_domain_headers(
                &signed.headers,
                &self.profile.release,
                trace_headers,
                !body.is_empty() && method != "GET",
            )
        } else {
            signed.headers
        };
        // 6) 按表排序并发送（无 content-type 时从表里去掉）
        let mut headers = headers;
        if matches!(kind, HeaderKind::GetLoginMode) {
            headers.push(("x-login-mode".to_owned(), String::new()));
        }
        let mut table: Vec<&'static str> = kind.table();
        if !headers.iter().any(|(name, _)| name == "content-type") {
            table.retain(|name| *name != "content-type");
        }
        let cookie_param = if kind == HeaderKind::Sem {
            String::new()
        } else {
            cookies.clone()
        };
        let ordered = ordered_wire_headers(
            &headers,
            &table,
            &cookie_param,
            crate::http::ACCEPT_ENCODING,
            true,
            &[],
        )
        .map_err(|err| PcLoginError::Transport(err.to_string()))?;
        let wire_body = if signed.body.is_empty() {
            None
        } else {
            Some(signed.body.into_owned().into_bytes())
        };
        let response = self.execute(url, ordered, wire_body, method, kind).await?;
        if matches!(kind, HeaderKind::Sem) {
            self.absorb_sem_cookies(url, &response);
        } else {
            self.merge_response_cookies(url, &response, &[]);
        }
        Ok(response)
    }

    /// 不签名的 POST（honeypot）。
    async fn post_unsigned(
        &mut self,
        url: &str,
        body: &str,
        kind: HeaderKind,
    ) -> Result<WireResponse, PcLoginError> {
        let headers = vec![
            (
                "sec-ch-ua-platform".to_owned(),
                SEC_CH_UA_PLATFORM.to_owned(),
            ),
            ("referer".to_owned(), PC_REFERER.to_owned()),
            (
                "user-agent".to_owned(),
                self.profile.release.user_agent.clone(),
            ),
            ("accept".to_owned(), ACCEPT_XHR.to_owned()),
            (
                "sec-ch-ua".to_owned(),
                self.profile.release.sec_ch_ua.clone(),
            ),
            ("content-type".to_owned(), CONTENT_TYPE_PC.to_owned()),
            ("sec-ch-ua-mobile".to_owned(), SEC_CH_UA_MOBILE.to_owned()),
            (
                "accept-language".to_owned(),
                ACCEPT_LANGUAGE_LOGIN.to_owned(),
            ),
            ("origin".to_owned(), PC_ORIGIN.to_owned()),
            ("priority".to_owned(), PRIORITY_XHR.to_owned()),
            ("sec-fetch-dest".to_owned(), "empty".to_owned()),
            ("sec-fetch-mode".to_owned(), "cors".to_owned()),
            ("sec-fetch-site".to_owned(), "same-site".to_owned()),
        ];
        let cookies = self.wire_cookies(url);
        let ordered = ordered_wire_headers(
            &headers,
            &kind.table(),
            &cookies,
            crate::http::ACCEPT_ENCODING,
            true,
            &[],
        )
        .map_err(|err| PcLoginError::Transport(err.to_string()))?;
        let response = self
            .execute(url, ordered, Some(body.as_bytes().to_vec()), "POST", kind)
            .await?;
        self.merge_response_cookies(url, &response, &[]);
        Ok(response)
    }

    /// 拉取 DS 锚点（GET `{security}/api/sec/v1/ds?appId=xhs-pc-web`，8 秒超时，无 Cookie）。
    async fn fetch_ds(&mut self) -> Result<String, PcLoginError> {
        crate::api::fetch_dsl(
            &self.http,
            &self.endpoints.security,
            &self.profile.release.user_agent,
        )
        .await
        .map_err(|_| PcLoginError::MissingGetdss)
    }

    /// 组装某个 URL 的线上 Cookie 头（共享 + host 专属，登记序穿插）。
    fn wire_cookies(&mut self, url: &str) -> String {
        let combined = self
            .cookie_store
            .cookies_for_url(url, &self.profile.cookie_map);
        cookie_header(&combined)
    }

    /// sem 域的响应 Cookie 全部归对应主机（不进共享表）。
    fn absorb_sem_cookies(&mut self, url: &str, response: &WireResponse) {
        let host = crate::http::cookies::url_host(url);
        let raw = response
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, value)| value.clone())
            .collect::<Vec<_>>()
            .join("; ");
        if !raw.is_empty() && !host.is_empty() {
            let _ = self.cookie_store.update(&host, &raw);
        }
    }

    /// 合并响应 Cookie：host 专属进桶，其余进档案并触发联动。
    fn merge_response_cookies(
        &mut self,
        url: &str,
        response: &WireResponse,
        append_shared: &[&str],
    ) {
        let host = crate::http::cookies::url_host(url);
        let pairs = response.set_cookie_pairs();
        let shared: Vec<(String, String)> = pairs
            .iter()
            .filter(|(name, _)| {
                !crate::http::cookies::HOST_ONLY_COOKIE_NAMES.contains(&name.as_str())
            })
            .cloned()
            .collect();
        if !shared.is_empty() {
            let text = shared
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect::<Vec<_>>()
                .join("; ");
            self.profile.update_cookies(&text);
        }
        let host_raw = pairs
            .iter()
            .filter(|(name, _)| {
                crate::http::cookies::HOST_ONLY_COOKIE_NAMES.contains(&name.as_str())
            })
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
        if !host_raw.is_empty() && !host.is_empty() {
            let _ = self.cookie_store.update(&host, &host_raw);
        }
        // append_shared：移到共享表末尾
        for name in append_shared {
            self.profile.move_cookie_to_end(name);
        }
    }

    /// 执行请求（统一带业务超时）。
    async fn execute(
        &self,
        url: &str,
        headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
        method: &str,
        _kind: HeaderKind,
    ) -> Result<WireResponse, PcLoginError> {
        let request = WireRequest {
            method: method.to_owned(),
            url: url.to_owned(),
            headers,
            body,
            timeout: Some(DS_TIMEOUT.max(crate::http::client::REQUEST_TIMEOUT)),
        };
        let response = self
            .http
            .execute(&request)
            .await
            .map_err(|err| PcLoginError::Transport(err.to_string()))?;
        Ok(response)
    }

    /// 解析 JSON 响应并检查 `success`（步骤 6/8/9 的公共检查）。
    fn parse_json(response: &WireResponse) -> Result<serde_json::Value, PcLoginError> {
        serde_json::from_slice::<serde_json::Value>(&response.body)
            .map_err(|err| PcLoginError::BadResponse(err.to_string()))
    }
}

/// 绝对 URL → 含查询串的路径（签名输入）。
fn api_path_of(url: &str) -> String {
    url.split_once("://")
        .and_then(|(_, rest)| rest.split_once('/'))
        .map_or_else(|| url.to_owned(), |(_, path)| format!("/{path}"))
}

/// 安全域头模板（§2.4）：只保留签名头与追踪头，其余取固定值。
fn security_domain_headers(
    signed: &[(String, String)],
    release: &crate::profile::PcReleaseProfile,
    trace_headers: bool,
    has_content_type: bool,
) -> Vec<(String, String)> {
    let keep = |name: &str| {
        name == "x-s"
            || name == "x-t"
            || name == "x-s-common"
            || (trace_headers && (name == "x-b3-traceid" || name == "x-xray-traceid"))
    };
    let mut security: Vec<(String, String)> = signed
        .iter()
        .filter(|(name, _)| keep(name))
        .cloned()
        .collect();
    security.extend([
        (
            "sec-ch-ua-platform".to_owned(),
            SEC_CH_UA_PLATFORM.to_owned(),
        ),
        ("referer".to_owned(), PC_REFERER.to_owned()),
        ("sec-ch-ua".to_owned(), release.sec_ch_ua.clone()),
        ("sec-ch-ua-mobile".to_owned(), SEC_CH_UA_MOBILE.to_owned()),
        ("user-agent".to_owned(), release.user_agent.clone()),
        ("accept".to_owned(), ACCEPT_XHR.to_owned()),
        (
            "accept-language".to_owned(),
            ACCEPT_LANGUAGE_LOGIN.to_owned(),
        ),
        ("origin".to_owned(), PC_ORIGIN.to_owned()),
        ("priority".to_owned(), PRIORITY_XHR.to_owned()),
        ("sec-fetch-dest".to_owned(), "empty".to_owned()),
        ("sec-fetch-mode".to_owned(), "cors".to_owned()),
        ("sec-fetch-site".to_owned(), "same-site".to_owned()),
    ]);
    if has_content_type {
        security.push(("content-type".to_owned(), CONTENT_TYPE_PC.to_owned()));
    }
    security
}

/// `function getdss() { return '123' }` 的第一处匹配（`_GETDSS_RE`）。
pub(crate) fn extract_getdss(code: &str) -> Option<String> {
    let start = code.find("function")?;
    let rest = &code[start..];
    let getdss_pos = rest.find("getdss")?;
    let after = &rest[getdss_pos + "getdss".len()..];
    let return_pos = after.find("return")?;
    let quotes = &after[return_pos + "return".len()..];
    let first_quote = quotes.find('\'')?;
    let value = &quotes[first_quote + 1..];
    let end = value.find('\'')?;
    let digits = &value[..end];
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| digits.to_owned())
}

/// 30 字符随机串（`a1` 的字符表）。
fn random_30() -> [u8; 30] {
    const CHARSET: &[u8] = b"abcdefghijklmnopqrstuvwxyz1234567890";
    let mut random = [0u8; 30];
    getrandom::fill(&mut random).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
    let mut out = [0u8; 30];
    for (slot, byte) in out.iter_mut().zip(random) {
        *slot = CHARSET[usize::from(byte) % CHARSET.len()];
    }
    out
}

fn random_u32() -> u32 {
    let mut bytes = [0u8; 4];
    getrandom::fill(&mut bytes).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
    u32::from_le_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn getdss_extraction_matches_first_occurrence() {
        let code =
            "var x=1;function getdss(){return '1792000000123'};function getdss(){return '2'}";
        assert_eq!(extract_getdss(code), Some("1792000000123".to_owned()));
        // 带空白变体
        let code = "function  getdss ( ) { return '42' }";
        assert_eq!(extract_getdss(code), Some("42".to_owned()));
        assert_eq!(extract_getdss("no match"), None);
        assert_eq!(extract_getdss("function getdss(){return ''}"), None);
    }

    #[test]
    fn qr_completion_accepts_login_info_without_code_status() {
        let ok = serde_json::json!({
            "success": true,
            "msg": "成功",
            "data": {"code_status": 0, "login_info": {"session": "formal-session"}}
        });
        validate_qr_completion(&ok).expect("成功响应带 login_info 应放行（后续 user/me 验收）");
        let missing = serde_json::json!({
            "success": true,
            "msg": "成功",
            "data": {"code_status": 0}
        });
        let error =
            validate_qr_completion(&missing).expect_err("无 login_info 且 code_status != 2 应拒绝");
        assert!(
            error.to_string().contains("code_status=0"),
            "错误应带诊断信息: {error}"
        );
        let bad = serde_json::json!({
            "success": false,
            "msg": "二维码已过期",
            "data": {"login_info": {"session": "s"}}
        });
        assert!(validate_qr_completion(&bad).is_err());
    }

    #[test]
    fn qr_completion_pending_only_for_transient_code_status_1() {
        // 复现 2026-12-26 真实响应：轮询已成功，最终接口首调返回 code_status=1
        let pending = serde_json::json!({
            "success": true,
            "msg": "成功",
            "data": {"code_status": 1}
        });
        assert!(
            qr_completion_pending(&pending),
            "瞬时待确认应判为 pending 以触发重试"
        );
        assert!(validate_qr_completion(&pending).is_err());

        let done = serde_json::json!({
            "success": true,
            "msg": "成功",
            "data": {"code_status": 2}
        });
        assert!(!qr_completion_pending(&done));

        let with_login_info = serde_json::json!({
            "success": true,
            "msg": "成功",
            "data": {"code_status": 1, "login_info": {"session": "s"}}
        });
        assert!(
            !qr_completion_pending(&with_login_info),
            "已带 login_info 不是瞬时态"
        );

        let failed = serde_json::json!({
            "success": false,
            "msg": "成功",
            "data": {"code_status": 1}
        });
        assert!(!qr_completion_pending(&failed), "success=false 不重试");
    }

    #[test]
    fn a1_generation_shape() {
        let a1 = crate::sign::ids::generate_a1(1_792_000_000_000, &random_30());
        assert_eq!(a1.len(), 52, "a1 截断到 52 字符");
        assert!(
            a1.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
    }
}
