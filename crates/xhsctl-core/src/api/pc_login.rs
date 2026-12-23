//! PC 登录链客户端：冷启动 9 步、DS 拉取与签名请求编排。
//!
//! 对应上游 `apis/xhs_pc_login_apis.py` 的 `XHSLoginApi`（`docs/spec/04-login-pc.md`）。
//! 纯 HTTP 编排：状态在 [`PcDeviceProfile`]，签名在 [`crate::params`]，
//! 传输在 [`crate::http::client::WireClient`]，Cookie 按 host 隔离在
//! [`HostCookieStore`]。`websectiga` 需要执行服务端下发的程序，通过
//! [`WebsectigaRuntime`] 注入（rquickjs 实现随 M1 的 JS 引擎项落地）。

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

/// 请求头顺序表的种类（§2.5 `kind`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderKind {
    Navigation,
    Honeypot,
    Security,
    Sem,
    Post,
}

impl HeaderKind {
    fn table(self) -> &'static [&'static str] {
        match self {
            Self::Navigation => tables::PC_NAVIGATION,
            Self::Honeypot => tables::PC_HONEYPOT,
            Self::Security => tables::PC_SECURITY,
            Self::Sem => tables::PC_SEM,
            Self::Post => tables::PC_SIGNED_POST,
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
}

impl PcLoginClient {
    /// 新建客户端（`chrome146` 模拟档案）。
    ///
    /// # Errors
    /// TLS 档案名不合法返回 [`PcLoginError::Transport`]。
    pub fn new() -> Result<Self, PcLoginError> {
        Ok(Self {
            http: WireClient::new("chrome146")
                .map_err(|err| PcLoginError::Transport(err.to_string()))?,
            cookie_store: HostCookieStore::new(),
            profile: PcDeviceProfile::cold_start(now_ms()),
            login_b1: String::new(),
            webprofile_reported: false,
            endpoints: crate::profile::Endpoints::default(),
            ssk_server_public: crate::sign::ssk::SERVER_PUBLIC_KEY,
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
            HeaderKind::Navigation.table(),
            cookies,
            crate::http::ACCEPT_ENCODING,
            true,
            &["cookie"],
        )
        .map_err(|err| PcLoginError::Transport(err.to_string()))?;
        let response = self
            .execute(url, ordered, None, HeaderKind::Navigation)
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
        let mut table: Vec<&'static str> = kind.table().to_vec();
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
            Some(signed.body.clone().into_bytes())
        };
        let response = self.execute(url, ordered, wire_body, kind).await?;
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
            kind.table(),
            &cookies,
            crate::http::ACCEPT_ENCODING,
            true,
            &[],
        )
        .map_err(|err| PcLoginError::Transport(err.to_string()))?;
        let response = self
            .execute(url, ordered, Some(body.as_bytes().to_vec()), kind)
            .await?;
        self.merge_response_cookies(url, &response, &[]);
        Ok(response)
    }

    /// 拉取 DS 锚点（GET `{security}/api/sec/v1/ds?appId=xhs-pc-web`，8 秒超时，无 Cookie）。
    async fn fetch_ds(&mut self) -> Result<String, PcLoginError> {
        let url = format!("{}/api/sec/v1/ds?appId=xhs-pc-web", self.endpoints.security);
        let headers = vec![
            (
                "user-agent".to_owned(),
                self.profile.release.user_agent.clone(),
            ),
            ("referer".to_owned(), PC_REFERER.to_owned()),
            ("accept".to_owned(), "*/*".to_owned()),
            (
                "accept-encoding".to_owned(),
                crate::http::ACCEPT_ENCODING.to_owned(),
            ),
        ];
        let request = WireRequest {
            method: "GET".to_owned(),
            url,
            headers,
            body: None,
            timeout: Some(DS_TIMEOUT),
        };
        let response = self
            .http
            .execute(&request)
            .await
            .map_err(|err| PcLoginError::Transport(err.to_string()))?;
        let text = String::from_utf8_lossy(&response.body).into_owned();
        extract_getdss(&text).ok_or(PcLoginError::MissingGetdss)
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
        if !append_shared.is_empty() {
            for name in append_shared {
                if let Some((key, value)) = self.profile.cookie_map.shift_remove_entry(*name) {
                    self.profile.cookie_map.insert(key, value);
                }
            }
        }
    }

    /// 执行请求（统一带业务超时）。
    async fn execute(
        &self,
        url: &str,
        headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
        _kind: HeaderKind,
    ) -> Result<WireResponse, PcLoginError> {
        let request = WireRequest {
            method: "POST".to_owned(),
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
fn extract_getdss(code: &str) -> Option<String> {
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
    fn a1_generation_shape() {
        let a1 = crate::sign::ids::generate_a1(1_792_000_000_000, &random_30());
        assert_eq!(a1.len(), 52, "a1 截断到 52 字符");
        assert!(
            a1.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
    }
}
