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
use crate::api::pc::ApiResult;
use crate::http::client::{REQUEST_TIMEOUT, WireClient, WireRequest, WireResponse};
use crate::http::cookies::{cookie_header, parse_cookie_kv};
use crate::http::{ACCEPT_ENCODING, ACCEPT_XHR, CREATOR_ORIGIN, ordered_wire_headers, tables};
use crate::profile::{CreatorReleaseProfile, Endpoints};
use crate::session::b1_runtime::CreatorB1RuntimeState;
use crate::session::context::creator_next_sign_context;
use crate::session::{CreatorMnsStages, CreatorSessionState, SessionRecovery, now_ms};
use crate::sign::b1::generate_b1;
use crate::sign::ids::{generate_x_b3_traceid, generate_xray_traceid};
use crate::sign::mns::{DsSig, Keystreams};
use crate::sign::xs::{Body, SignFullInput, SignProfile, sign_full};

/// 笔记管理页 referer。
pub const CREATOR_NOTE_MANAGER_REFERER: &str = "https://creator.xiaohongshu.com/new/note-manager";
/// 发布页 referer。
pub const CREATOR_PUBLISH_REFERER: &str =
    "https://creator.xiaohongshu.com/publish/publish?source=official&from=tab_switch";
/// Creator 业务默认 referer。
pub const CREATOR_HOME_REFERER: &str = "https://creator.xiaohongshu.com/";
/// Creator 短语言表。
pub const CREATOR_ACCEPT_LANGUAGE: &str = "zh-CN,zh;q=0.9";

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
}

impl CreatorApi {
    /// 新建客户端。
    ///
    /// # Errors
    /// 会话字段非法或传输层构造失败。
    pub fn new(profile: CreatorProfile) -> Result<Self, ApiError> {
        let http =
            WireClient::new("chrome150").map_err(|err| ApiError::Transport(err.to_string()))?;
        Ok(Self {
            profile,
            http,
            endpoints: Endpoints::default(),
        })
    }

    /// 由 Cookie 头串快捷构造。
    ///
    /// # Errors
    /// 同 [`CreatorApi::new`]。
    pub fn from_cookie_str(cookie_text: &str) -> Result<Self, ApiError> {
        let profile = CreatorProfile::new(cookie_text)?;
        Self::new(profile)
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
        let cookie_str = cookie_header(&self.profile.cookies);
        let ordered =
            ordered_wire_headers(&headers, order, &cookie_str, ACCEPT_ENCODING, true, &[])?;
        let request = WireRequest {
            method: method.to_ascii_uppercase(),
            url: target,
            headers: ordered,
            body: if body_text.is_empty() {
                None
            } else {
                Some(body_text.as_bytes().to_vec())
            },
            timeout: Some(REQUEST_TIMEOUT),
        };
        self.http
            .execute(&request)
            .await
            .map_err(|err| ApiError::Transport(err.to_string()))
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
        let pairs = response.set_cookie_pairs();
        self.profile.merge_response_cookies(&pairs);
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
        json: json!({"notes": notes}),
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
