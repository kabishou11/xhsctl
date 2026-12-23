//! 直播域与消息域 HTTP 客户端（`XHSLiveAPI` 的 Rust 版）。
//!
//! 对应 `docs/spec/08-api-live-im.md` §3.6–§3.10：
//! - 直播域（`live-room.xiaohongshu.com`）：自管签名装配（无 trace 头、`xy-common-params`、
//!   直播头顺序表），限流后在 `[PC_LIVE_GET]` / `[PC_LIVE_POST]` 契约下发送；
//! - 消息域（`edith.xiaohongshu.com`）：复用 [`PcApi::request_raw`] 的 PC 业务装配；
//! - 返回原样 JSON（不检查 `success`），响应 Cookie 回写 [`PcAuth`]。

use std::fmt::Write as _;

use serde_json::{Map, Value, json};

use crate::api::pc::{ApiError, PcApi, RequestBody, random_unit, risk_verify_error};
use crate::api::pc_auth::PcAuth;
use crate::http::client::{REQUEST_TIMEOUT, WireRequest, WireResponse};
use crate::http::cookies::cookie_header;
use crate::http::{
    ACCEPT_ENCODING, ACCEPT_LANGUAGE_BUSINESS, PC_REFERER, ordered_wire_headers, tables,
};
use crate::params::{Body, SignedRequestInput, generate_request_params};
use crate::policy::{FailureAction, RateLimitConfig, StatusClass, classify_status, next_action};
use crate::profile::Endpoints;
use crate::session::now_ms;
use crate::sign::xs::WebSsk;

/// 捕获参数型消息域接口的路径常量（12 个具名封装共用）。
pub mod im_paths {
    /// `voice_convert`（GET）
    pub const VOICE_CONVERT: &str = "/api/im/web/voice_convert";
    /// `get_all_offline_messages`（GET）
    pub const ALL_OFFLINE_MESSAGES: &str = "/api/im/web/v2/messages/offline";
    /// `get_group_message_history`（GET）
    pub const GROUP_MESSAGE_HISTORY: &str = "/api/im/web/red/group/messages/history";
    /// `get_message_location_list`（GET）
    pub const MESSAGE_LOCATION_LIST: &str = "/api/im/web/v2/messages/location/list";
    /// `get_stick_top_messages`（GET）
    pub const STICK_TOP_MESSAGES: &str = "/api/im/web/v1/group/stick_top/messages";
    /// `delete_message`（GET）
    pub const DELETE_MESSAGE: &str = "/api/sns/v6/message/web/delete_msg";
    /// `report_offline_message_ack`（POST）
    pub const REPORT_OFFLINE_MESSAGE_ACK: &str = "/api/im/web/v2/messages/ack";
    /// `revoke_message`（POST）
    pub const REVOKE_MESSAGE: &str = "/api/im/web/messages/revoke";
    /// `revoke_group_all_message`（POST）
    pub const REVOKE_GROUP_ALL_MESSAGE: &str = "/api/im/web/v1/group/remove_all_message";
    /// `report_total_unread`（POST）
    pub const REPORT_TOTAL_UNREAD: &str = "/api/im/web/v2/messages/total_unread";
    /// `report_message_location_read`（POST）
    pub const REPORT_MESSAGE_LOCATION_READ: &str = "/api/im/web/v2/messages/location/read";
    /// `delete_personal_emoji`（POST）
    pub const DELETE_PERSONAL_EMOJI: &str = "/api/im/web/v1/smiles/delete";
}

/// 直播/私信 HTTP 客户端。
pub struct LiveApi {
    /// 复用的 PC 客户端（消息域请求、限流、传输、鉴权）。
    pub pc: PcApi,
}

fn quote_safe(value: &str, safe: &[u8]) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'_' | b'.' | b'-' | b'~')
            || safe.contains(&byte)
        {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn urlencode(pairs: &[(&str, String)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

/// `splice_str`：始终输出 `path?query`（参数为空也带 `?`）。
fn splice(api: &str, pairs: &[(&str, String)]) -> String {
    format!("{api}?{}", urlencode(pairs))
}

fn splice_owned(api: &str, pairs: &[(String, String)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    format!("{api}?{}", serializer.finish())
}

fn set_header(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
    headers.push((name.to_owned(), value.to_owned()));
}

fn require(value: Option<&str>, name: &str) -> Result<String, ApiError> {
    match value.filter(|text| !text.is_empty()) {
        Some(text) => Ok(text.to_owned()),
        None => Err(ApiError::Api(format!("{name} is required"))),
    }
}

fn value_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

fn captured_pairs(value: &Value) -> Result<Vec<(String, String)>, ApiError> {
    let Some(map) = value.as_object().filter(|map| !map.is_empty()) else {
        return Err(ApiError::Api(
            "captured params must be a non-empty mapping".to_owned(),
        ));
    };
    Ok(map
        .iter()
        .map(|(key, value)| (key.clone(), value_string(value)))
        .collect())
}

impl LiveApi {
    /// 新建客户端（复用 `PcApi::new` 的 `chrome146` 传输与限流）。
    ///
    /// # Errors
    /// 同 [`PcApi::new`]。
    pub fn new(auth: PcAuth) -> Result<Self, ApiError> {
        Ok(Self {
            pc: PcApi::new(auth)?,
        })
    }

    /// 覆盖站点基址（测试注入用）。
    #[must_use]
    pub fn with_endpoints(mut self, endpoints: Endpoints) -> Self {
        self.pc.endpoints = endpoints;
        self
    }

    /// 覆盖限流配置（测试可用高突发避免等待）。
    #[must_use]
    pub fn with_rate_limit(mut self, config: RateLimitConfig) -> Self {
        self.pc = self.pc.with_rate_limit(config);
        self
    }

    /// 启用日预算跨进程持久化。
    #[must_use]
    pub fn with_budget_store(mut self, store: crate::store::BudgetStore) -> Self {
        self.pc = self.pc.with_budget_store(store);
        self
    }

    /// 鉴权对象的只读视图。
    #[must_use]
    pub fn auth(&self) -> &PcAuth {
        &self.pc.auth
    }

    fn merge_live_cookies(&mut self, target: &str, response: &WireResponse) {
        let pairs = response.set_cookie_pairs();
        if pairs.is_empty() {
            return;
        }
        let text = pairs
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
        self.pc.auth.update_cookies(&text, target);
    }

    /// 直播域请求：状态分类 +（仅 GET）429/5xx 退避重试 + 461/471 风控识别。
    async fn live_request(
        &mut self,
        api: &str,
        method: &str,
        body: Option<&Value>,
        extra_headers: &[(&str, &str)],
    ) -> Result<Value, ApiError> {
        let allow_retry = method.eq_ignore_ascii_case("GET");
        let mut retries_done = 0u32;
        let response = loop {
            let response = self
                .live_request_once(api, method, body, extra_headers)
                .await?;
            match classify_status(response.status) {
                StatusClass::Ok => break response,
                StatusClass::RiskVerify => {
                    return Err(risk_verify_error(response.status, &response));
                }
                _ => {
                    let action = if allow_retry {
                        next_action(
                            &self.pc.retry_policy,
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
                        FailureAction::Fail => break response,
                    }
                }
            }
        };
        serde_json::from_slice(&response.body).map_err(|err| ApiError::BadResponse(err.to_string()))
    }

    /// 直播域单次签名请求（无 trace 头、`xy-common-params`、直播头顺序表）。
    #[expect(
        clippy::too_many_lines,
        reason = "直播域签名装配与上游 _request 步骤一一对应"
    )]
    async fn live_request_once(
        &mut self,
        api: &str,
        method: &str,
        body: Option<&Value>,
        extra_headers: &[(&str, &str)],
    ) -> Result<WireResponse, ApiError> {
        self.pc.auth.validate(false)?;
        let body_text = body.map(Value::to_string).unwrap_or_default();
        let body_enum = if body_text.is_empty() {
            Body::None
        } else {
            Body::Object(&body_text)
        };
        let context = self
            .pc
            .auth
            .profile
            .next_sign_context(api, None, None, None, None)?;
        let b1 = self.pc.auth.profile.current_b1(Some(context.now), None);
        if self.pc.auth.profile.dsl.is_empty() {
            let dsl = crate::api::fetch_dsl(
                &self.pc.http,
                &self.pc.endpoints.security,
                &self.pc.auth.profile.release.user_agent,
            )
            .await
            .map_err(ApiError::Transport)?;
            self.pc.auth.profile.set_dsl(&dsl);
            self.pc.auth.dsl.clone_from(&self.pc.auth.profile.dsl);
        }
        let dsl_pair = self.pc.auth.dsl_pair(Some(context.now))?;
        let cookies = self.pc.auth.cookies.clone();
        let doc_cookie = self.pc.auth.sign_cookie();
        let web_ssk = self
            .pc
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
            sign_count: u32::try_from(self.pc.auth.profile.session.sign_count).unwrap_or_default(),
            web_ssk: web_ssk.as_ref(),
            trace_headers: false,
            client_hints: false,
            accept_language: ACCEPT_LANGUAGE_BUSINESS,
            with_xy_direction: false,
            user_id: &self.pc.auth.user_id,
        };
        let signed = generate_request_params(&input)?;
        let mut headers = signed.headers;
        headers.retain(|(name, _)| name != "x-mns");
        set_header(&mut headers, "referer", PC_REFERER);
        set_header(&mut headers, "user-agent", super::im::BROWSER_UA);
        headers.push(("xy-common-params".to_owned(), "platform=web".to_owned()));
        for (name, value) in extra_headers {
            set_header(&mut headers, name, value);
        }
        let live_origin = self.pc.endpoints.live.clone();
        let target = format!("{live_origin}{api}");
        let combined = self
            .pc
            .auth
            .cookie_store
            .cookies_for_url(&target, &self.pc.auth.profile.cookie_map);
        let wire_cookie = cookie_header(&combined);
        let base_table = if method.eq_ignore_ascii_case("GET") {
            tables::PC_LIVE_GET
        } else {
            tables::PC_LIVE_POST
        };
        let mut order: Vec<&'static str> = base_table.to_vec();
        if !headers.iter().any(|(name, _)| name == "content-type") {
            order.retain(|name| *name != "content-type");
        }
        let ordered = ordered_wire_headers(
            &headers,
            &order,
            &wire_cookie,
            ACCEPT_ENCODING,
            true,
            &["xy-common-params", "x-ratelimit-meta"],
        )?;
        self.pc.acquire_token().await?;
        let request = WireRequest {
            method: method.to_ascii_uppercase(),
            url: target.clone(),
            headers: ordered,
            body: if body_text.is_empty() {
                None
            } else {
                Some(body_text.into_bytes())
            },
            timeout: Some(REQUEST_TIMEOUT),
        };
        let response = self
            .pc
            .http
            .execute(&request)
            .await
            .map_err(|err| ApiError::Transport(err.to_string()))?;
        self.merge_live_cookies(&target, &response);
        Ok(response)
    }

    /// 消息域请求（edith 域，复用 PC 业务装配；返回原样 JSON）。
    async fn im_request(
        &mut self,
        api: &str,
        body: RequestBody<'_>,
        method: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<Value, ApiError> {
        let response = self
            .pc
            .request_raw(api, body, method, None, extra_headers)
            .await?;
        serde_json::from_slice(&response.body).map_err(|err| ApiError::BadResponse(err.to_string()))
    }

    async fn im_get(&mut self, api: &str) -> Result<Value, ApiError> {
        self.im_request(api, RequestBody::None, "GET", &[]).await
    }

    // ---------- §3.7 直播域 ----------

    /// `list_categories`：GET `/api/sns/red/live/web/feed/category?`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn list_categories(&mut self) -> Result<Value, ApiError> {
        self.live_request("/api/sns/red/live/web/feed/category?", "GET", None, &[])
            .await
    }

    /// `square_feed`：GET `/api/sns/red/live/web/feed/v1/squarefeed`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn square_feed(
        &mut self,
        source: i64,
        category: &str,
        pre_source: &str,
        size: i64,
        image_formats: &[&str],
    ) -> Result<Value, ApiError> {
        let extra = json!({"image_formats": image_formats}).to_string();
        let api = format!(
            "/api/sns/red/live/web/feed/v1/squarefeed?source={source}&category={}&pre_source={}&extra_info={}&size={size}",
            quote_safe(category, b""),
            quote_safe(pre_source, b""),
            quote_safe(&extra, b":,"),
        );
        self.live_request(&api, "GET", None, &[]).await
    }

    /// `current_room_info`：GET `/api/sns/red/live/web/v1/room/current_room_info`。
    ///
    /// # Errors
    /// `room_id` / `request_user_id` 为空。
    pub async fn current_room_info(
        &mut self,
        room_id: &str,
        request_user_id: Option<&str>,
        source: &str,
        client_type: i64,
    ) -> Result<Value, ApiError> {
        let room_id = require(Some(room_id), "room_id")?;
        let user = match request_user_id {
            Some(value) => require(Some(value), "request_user_id")?,
            None => require(Some(&self.pc.auth.user_id), "request_user_id")?,
        };
        let api = splice(
            "/api/sns/red/live/web/v1/room/current_room_info",
            &[
                ("room_id", room_id.clone()),
                ("request_user_id", user),
                ("source", source.to_owned()),
                ("client_type", client_type.to_string()),
            ],
        );
        let meta = format!("roomId={room_id}");
        self.live_request(&api, "GET", None, &[("x-ratelimit-meta", &meta)])
            .await
    }

    /// `join_room`：POST `/api/sns/red/live/web/v1/center/room/join/room`。
    ///
    /// # Errors
    /// `room_id` 为空或（合成 view_session_id 时）`user_id` 为空。
    #[expect(clippy::too_many_arguments, reason = "与上游 join_room 参数一一对应")]
    pub async fn join_room(
        &mut self,
        room_id: &str,
        view_session_id: Option<&str>,
        host_id: &str,
        source: &str,
        pre_source: &str,
        client_type: i64,
        app_id: i64,
    ) -> Result<Value, ApiError> {
        let room_id = require(Some(room_id), "room_id")?;
        let view_id = match view_session_id.filter(|value| !value.is_empty()) {
            Some(value) => value.to_owned(),
            None => format!(
                "{}-{}",
                require(Some(&self.pc.auth.user_id), "user_id")?,
                now_ms()
            ),
        };
        let body = json!({
            "room_id": room_id,
            "source": source,
            "pre_source": pre_source,
            "client_type": client_type,
            "app_id": app_id,
            "view_session_id": view_id,
        });
        let meta = if host_id.is_empty() {
            format!("roomId={room_id}")
        } else {
            format!("roomId={room_id}&hostId={host_id}")
        };
        self.live_request(
            "/api/sns/red/live/web/v1/center/room/join/room",
            "POST",
            Some(&body),
            &[("x-ratelimit-meta", &meta)],
        )
        .await
    }

    /// `viewer_heart`：POST `/api/sns/red/live/v1/web/room_user/viewer_heart`。
    ///
    /// # Errors
    /// `room_id` / `host_id` 为空或（合成 view_session_id 时）`user_id` 为空。
    pub async fn viewer_heart(
        &mut self,
        room_id: &str,
        host_id: &str,
        heart_duration: i64,
        view_session_id: Option<&str>,
        source: &str,
        pre_source: &str,
    ) -> Result<Value, ApiError> {
        let room_id = require(Some(room_id), "room_id")?;
        let host_id = require(Some(host_id), "host_id")?;
        let view_id = match view_session_id.filter(|value| !value.is_empty()) {
            Some(value) => value.to_owned(),
            None => format!(
                "{}_{}",
                require(Some(&self.pc.auth.user_id), "user_id")?,
                now_ms()
            ),
        };
        let body = json!({
            "room_id": room_id,
            "host_id": host_id,
            "heart_duration": heart_duration,
            "source": source,
            "pre_source": pre_source,
            "view_session_id": view_id,
        });
        self.live_request(
            "/api/sns/red/live/v1/web/room_user/viewer_heart",
            "POST",
            Some(&body),
            &[],
        )
        .await
    }

    /// `join_business_base_info`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn join_business_base_info(
        &mut self,
        room_id: &str,
        host_id: &str,
        source: &str,
    ) -> Result<Value, ApiError> {
        let api = splice(
            "/api/sns/red/live/web/v1/room/join_business_base_info",
            &[
                ("room_id", room_id.to_owned()),
                ("source", source.to_owned()),
            ],
        );
        let meta = if host_id.is_empty() {
            format!("roomId={room_id}")
        } else {
            format!("roomId={room_id}&hostId={host_id}")
        };
        self.live_request(&api, "GET", None, &[("x-ratelimit-meta", &meta)])
            .await
    }

    /// `user_card`：GET `/api/sns/red/live/web/<room_id>/user_card`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn user_card(
        &mut self,
        user_id: &str,
        room_id: &str,
        query_room_id: Option<&str>,
        force_host_view: bool,
        source: &str,
    ) -> Result<Value, ApiError> {
        let api = splice(
            &format!("/api/sns/red/live/web/{room_id}/user_card"),
            &[
                ("user_id", user_id.to_owned()),
                ("room_id", query_room_id.unwrap_or(room_id).to_owned()),
                (
                    "force_host_view",
                    if force_host_view { "true" } else { "false" }.to_owned(),
                ),
                ("source", source.to_owned()),
            ],
        );
        self.live_request(&api, "GET", None, &[]).await
    }

    /// `join_comment_info`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn join_comment_info(
        &mut self,
        room_id: &str,
        source: &str,
        pre_source: &str,
        track_id: &str,
        client_type: i64,
        host_id: &str,
    ) -> Result<Value, ApiError> {
        let api = splice(
            "/api/sns/red/live/web/v1/room/join_comment_info",
            &[
                ("room_id", room_id.to_owned()),
                ("source", source.to_owned()),
                ("pre_source", pre_source.to_owned()),
                ("track_id", track_id.to_owned()),
                ("client_type", client_type.to_string()),
            ],
        );
        let meta = if host_id.is_empty() {
            format!("roomId={room_id}")
        } else {
            format!("roomId={room_id}&hostId={host_id}")
        };
        self.live_request(&api, "GET", None, &[("x-ratelimit-meta", &meta)])
            .await
    }

    /// `aggregate_business_info`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn aggregate_business_info(
        &mut self,
        room_id: &str,
        host_id: &str,
        client_type: i64,
    ) -> Result<Value, ApiError> {
        let api = splice(
            "/api/sns/red/live/web/v1/room/aggregate_business_info",
            &[
                ("room_id", room_id.to_owned()),
                ("host_id", host_id.to_owned()),
                ("client_type", client_type.to_string()),
            ],
        );
        let meta = format!("roomId={room_id}&hostId={host_id}");
        self.live_request(&api, "GET", None, &[("x-ratelimit-meta", &meta)])
            .await
    }

    /// `resource_by_id`（必填非空 `source_id`）。
    ///
    /// # Errors
    /// `source_id` 为空。
    pub async fn resource_by_id(&mut self, source_id: &str) -> Result<Value, ApiError> {
        let source_id = require(
            Some(source_id),
            "resource_by_id requires captured source_id",
        )?;
        let api = splice(
            "/api/sns/red/live/web/resource_by_id",
            &[("source_id", source_id)],
        );
        self.live_request(&api, "GET", None, &[]).await
    }

    /// `gift_panel`（只读目录）。
    ///
    /// # Errors
    /// `host_id` 或 `room_id` 为空。
    pub async fn gift_panel(
        &mut self,
        host_id: &str,
        room_id: &str,
        scene: &str,
    ) -> Result<Value, ApiError> {
        if host_id.is_empty() || room_id.is_empty() {
            return Err(ApiError::Api(
                "gift_panel requires captured host_id and room_id".to_owned(),
            ));
        }
        let api = splice(
            "/api/sns/red/live/web/gift/v1/gift_panel",
            &[
                ("host_id", host_id.to_owned()),
                ("room_id", room_id.to_owned()),
                ("scene", scene.to_owned()),
            ],
        );
        self.live_request(&api, "GET", None, &[]).await
    }

    /// `charge_panel`（只读）。
    ///
    /// # Errors
    /// `biz_scene` 为空。
    pub async fn charge_panel(&mut self, biz_scene: &str) -> Result<Value, ApiError> {
        if biz_scene.is_empty() {
            return Err(ApiError::Api(
                "charge_panel requires captured biz_scene".to_owned(),
            ));
        }
        let api = splice(
            "/api/sns/red/live/web/pay/v1/charge_panel",
            &[("biz_scene", biz_scene.to_owned())],
        );
        self.live_request(&api, "GET", None, &[]).await
    }

    /// `user_violation`（无 `?`）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn user_violation(&mut self) -> Result<Value, ApiError> {
        self.live_request(
            "/api/sns/red/live/web/comment/v1/user_violation",
            "GET",
            None,
            &[],
        )
        .await
    }

    /// `send_comment`：POST `/api/sns/v1/live/web/interaction/send_comment`。
    ///
    /// 写操作（直播弹幕）：按合规约定仅库内保留，CLI / MCP 不暴露。
    ///
    /// # Errors
    /// `room_id` / `host_id` 为空或 `comment` 为 `None`。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn send_comment(
        &mut self,
        room_id: &str,
        comment: Option<&str>,
        host_id: &str,
        source: &str,
        client_type: i64,
    ) -> Result<Value, ApiError> {
        if room_id.is_empty() || host_id.is_empty() {
            return Err(ApiError::Api(
                "send_comment requires captured room_id, host_id and comment".to_owned(),
            ));
        }
        let Some(comment) = comment else {
            return Err(ApiError::Api(
                "send_comment requires captured room_id, host_id and comment".to_owned(),
            ));
        };
        let body = json!({
            "room_id": room_id,
            "comment": comment,
            "source": source,
            "client_type": client_type,
        });
        let meta = format!("roomId={room_id}&hostId={host_id}");
        self.live_request(
            "/api/sns/v1/live/web/interaction/send_comment",
            "POST",
            Some(&body),
            &[("x-ratelimit-meta", &meta)],
        )
        .await
    }

    /// `mic_relation`。
    ///
    /// # Errors
    /// `user_ids` 为空。
    pub async fn mic_relation(
        &mut self,
        room_id: &str,
        user_ids: &[&str],
        sequence: i64,
        client_type: i64,
        app_id: i64,
        source: &str,
    ) -> Result<Value, ApiError> {
        if user_ids.is_empty() {
            return Err(ApiError::Api(
                "mic_relation user_ids must come from the browser capture".to_owned(),
            ));
        }
        let body = json!({
            "room_id": room_id,
            "user_ids": user_ids,
            "client_type": client_type,
            "app_id": app_id,
            "source": source,
            "sequence": sequence,
        });
        self.live_request(
            "/api/sns/red/live/web/v1/line/mic_relation",
            "POST",
            Some(&body),
            &[],
        )
        .await
    }

    // ---------- §3.8 消息域（edith） ----------

    /// `get_chats`。
    ///
    /// # Errors
    /// 见 [`ApiError`].
    pub async fn get_chats(
        &mut self,
        limit: i64,
        complete: bool,
        page: i64,
        source: &str,
    ) -> Result<Value, ApiError> {
        let api = splice(
            "/api/im/web/v3/chats",
            &[
                ("limit", limit.to_string()),
                (
                    "complete",
                    if complete { "true" } else { "false" }.to_owned(),
                ),
                ("page", page.to_string()),
                ("source", source.to_owned()),
            ],
        );
        self.im_get(&api).await
    }

    /// `get_group_chats`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_group_chats(
        &mut self,
        limit: i64,
        complete: bool,
        page: i64,
        source: &str,
    ) -> Result<Value, ApiError> {
        let api = splice(
            "/api/im/web/chats/group",
            &[
                ("limit", limit.to_string()),
                (
                    "complete",
                    if complete { "true" } else { "false" }.to_owned(),
                ),
                ("page", page.to_string()),
                ("source", source.to_owned()),
            ],
        );
        self.im_get(&api).await
    }

    /// `get_chat_info`：`chat_user_ids` 用 `,` 连接。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_chat_info(&mut self, chat_user_ids: &[&str]) -> Result<Value, ApiError> {
        let api = splice(
            "/api/im/web/v3/chats/info",
            &[("chat_user_ids", chat_user_ids.join(","))],
        );
        self.im_get(&api).await
    }

    /// `get_message_history`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_message_history(
        &mut self,
        chat_user_id: &str,
        last_id: i64,
        start_id: i64,
        limit: i64,
    ) -> Result<Value, ApiError> {
        let api = splice(
            "/api/im/web/messages/history",
            &[
                ("chat_user_id", chat_user_id.to_owned()),
                ("last_id", last_id.to_string()),
                ("start_id", start_id.to_string()),
                ("limit", limit.to_string()),
            ],
        );
        self.im_get(&api).await
    }

    /// `get_following`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_following(&mut self, page: i64, size: i64) -> Result<Value, ApiError> {
        let api = splice(
            "/api/im/web/users/following/all",
            &[("page", page.to_string()), ("size", size.to_string())],
        );
        self.im_get(&api).await
    }

    /// `get_unread`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_unread(&mut self) -> Result<Value, ApiError> {
        self.im_get("/api/im/web/chat/get_unread").await
    }

    /// `get_unread_count`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_unread_count(&mut self) -> Result<Value, ApiError> {
        self.im_get("/api/sns/web/unread_count").await
    }

    /// `get_web_config`：POST `/api/sns/web/v1/config`，空 body、无 `content-type`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_web_config(&mut self) -> Result<Value, ApiError> {
        self.im_request("/api/sns/web/v1/config", RequestBody::None, "POST", &[])
            .await
    }

    /// `get_system_config`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_system_config(&mut self) -> Result<Value, ApiError> {
        self.im_get("/api/sns/web/v1/system/config").await
    }

    /// `get_user_me`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_me(&mut self) -> Result<Value, ApiError> {
        self.im_get("/api/sns/web/v2/user/me").await
    }

    /// `get_recent_chats`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_recent_chats(&mut self) -> Result<Value, ApiError> {
        self.im_get("/api/sns/v1/im/web/get_recent_chats").await
    }

    /// `get_emoji_config`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_emoji_config(&mut self) -> Result<Value, ApiError> {
        self.im_get("/api/im/web/emoji/config").await
    }

    /// `get_redmoji_version`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_redmoji_version(&mut self) -> Result<Value, ApiError> {
        self.im_get("/api/im/redmoji/version").await
    }

    /// `get_message_config`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_message_config(&mut self, register_time: &str) -> Result<Value, ApiError> {
        let api = splice(
            "/api/sns/v2/message/config",
            &[("register_time", register_time.to_owned())],
        );
        self.im_get(&api).await
    }

    /// `get_smile_file_id`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_smile_file_id(&mut self) -> Result<Value, ApiError> {
        self.im_get("/api/im/web/v1/smiles/file_id").await
    }

    /// `detect_message_policy`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn detect_message_policy(&mut self, source: &str) -> Result<Value, ApiError> {
        let api = splice(
            "/api/sns/v6/message/web/detect",
            &[("source", source.to_owned())],
        );
        self.im_get(&api).await
    }

    // ---------- 捕获参数型（params 原样保序） ----------

    /// 捕获 params 的 GET：`voice_convert` / `get_all_offline_messages` /
    /// `get_group_message_history` / `get_message_location_list` /
    /// `get_stick_top_messages` / `delete_message`。
    ///
    /// # Errors
    /// `params` 不是非空对象。
    pub async fn im_get_captured(&mut self, path: &str, params: &Value) -> Result<Value, ApiError> {
        let pairs = captured_pairs(params)?;
        let api = splice_owned(path, &pairs);
        self.im_get(&api).await
    }

    /// 捕获 params 的 JSON POST：`report_offline_message_ack` / `revoke_message` /
    /// `revoke_group_all_message` / `report_total_unread` / `report_message_location_read` /
    /// `delete_personal_emoji`。
    ///
    /// # Errors
    /// `params` 不是非空对象。
    pub async fn im_post_captured(
        &mut self,
        path: &str,
        params: &Value,
        json_charset: bool,
    ) -> Result<Value, ApiError> {
        captured_pairs(params)?;
        let content_type = if json_charset {
            "application/json; charset=utf-8"
        } else {
            "application/json"
        };
        self.im_request(
            path,
            RequestBody::Json(params),
            "POST",
            &[("content-type", content_type)],
        )
        .await
    }

    /// `add_personal_emoji`：POST 表单（`urlencode(doseq=True)`）。
    ///
    /// 写操作：按合规约定仅库内保留，CLI / MCP 不暴露。
    ///
    /// # Errors
    /// `params` 不是非空对象。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn add_personal_emoji(&mut self, params: &Value) -> Result<Value, ApiError> {
        let Some(map) = params.as_object().filter(|map| !map.is_empty()) else {
            return Err(ApiError::Api(
                "captured params must be a non-empty mapping".to_owned(),
            ));
        };
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        for (key, value) in map {
            if let Some(items) = value.as_array() {
                for item in items {
                    serializer.append_pair(key, &value_string(item));
                }
            } else {
                serializer.append_pair(key, &value_string(value));
            }
        }
        let body = serializer.finish();
        self.im_request(
            "/api/im/web/v1/smiles/add",
            RequestBody::Raw(&body),
            "POST",
            &[(
                "content-type",
                "application/x-www-form-urlencoded; charset=utf-8",
            )],
        )
        .await
    }

    // ---------- 捕获参数型消息域接口（12 个具名封装） ----------

    /// `voice_convert(params)`：GET `/api/im/web/voice_convert?`（捕获参数原样透传）。
    ///
    /// # Errors
    /// `params` 不是非空对象或传输失败。
    #[allow(dead_code, reason = "捕获参数型接口：库内具名封装，CLI / MCP 暂不暴露")]
    pub(crate) async fn voice_convert(&mut self, params: &Value) -> Result<Value, ApiError> {
        self.im_get_captured(im_paths::VOICE_CONVERT, params).await
    }

    /// `get_all_offline_messages(params)`：GET `/api/im/web/v2/messages/offline?`。
    ///
    /// # Errors
    /// `params` 不是非空对象或传输失败。
    #[allow(dead_code, reason = "捕获参数型接口：库内具名封装，CLI / MCP 暂不暴露")]
    pub(crate) async fn get_all_offline_messages(
        &mut self,
        params: &Value,
    ) -> Result<Value, ApiError> {
        self.im_get_captured(im_paths::ALL_OFFLINE_MESSAGES, params)
            .await
    }

    /// `get_group_message_history(params)`：GET `/api/im/web/red/group/messages/history?`。
    ///
    /// # Errors
    /// `params` 不是非空对象或传输失败。
    #[allow(dead_code, reason = "捕获参数型接口：库内具名封装，CLI / MCP 暂不暴露")]
    pub(crate) async fn get_group_message_history(
        &mut self,
        params: &Value,
    ) -> Result<Value, ApiError> {
        self.im_get_captured(im_paths::GROUP_MESSAGE_HISTORY, params)
            .await
    }

    /// `get_message_location_list(params)`：GET `/api/im/web/v2/messages/location/list?`。
    ///
    /// # Errors
    /// `params` 不是非空对象或传输失败。
    #[allow(dead_code, reason = "捕获参数型接口：库内具名封装，CLI / MCP 暂不暴露")]
    pub(crate) async fn get_message_location_list(
        &mut self,
        params: &Value,
    ) -> Result<Value, ApiError> {
        self.im_get_captured(im_paths::MESSAGE_LOCATION_LIST, params)
            .await
    }

    /// `get_stick_top_messages(params)`：GET `/api/im/web/v1/group/stick_top/messages?`。
    ///
    /// # Errors
    /// `params` 不是非空对象或传输失败。
    #[allow(dead_code, reason = "捕获参数型接口：库内具名封装，CLI / MCP 暂不暴露")]
    pub(crate) async fn get_stick_top_messages(
        &mut self,
        params: &Value,
    ) -> Result<Value, ApiError> {
        self.im_get_captured(im_paths::STICK_TOP_MESSAGES, params)
            .await
    }

    /// `delete_message(params)`：GET `/api/sns/v6/message/web/delete_msg?`（写操作）。
    ///
    /// # Errors
    /// `params` 不是非空对象或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn delete_message(&mut self, params: &Value) -> Result<Value, ApiError> {
        self.im_get_captured(im_paths::DELETE_MESSAGE, params).await
    }

    /// `report_offline_message_ack(params)`：POST `/api/im/web/v2/messages/ack`（写操作）。
    ///
    /// # Errors
    /// `params` 不是非空对象或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn report_offline_message_ack(
        &mut self,
        params: &Value,
    ) -> Result<Value, ApiError> {
        self.im_post_captured(im_paths::REPORT_OFFLINE_MESSAGE_ACK, params, true)
            .await
    }

    /// `revoke_message(params)`：POST `/api/im/web/messages/revoke`（写操作）。
    ///
    /// # Errors
    /// `params` 不是非空对象或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn revoke_message(&mut self, params: &Value) -> Result<Value, ApiError> {
        self.im_post_captured(im_paths::REVOKE_MESSAGE, params, false)
            .await
    }

    /// `revoke_group_all_message(params)`：POST `/api/im/web/v1/group/remove_all_message`（写操作）。
    ///
    /// # Errors
    /// `params` 不是非空对象或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn revoke_group_all_message(
        &mut self,
        params: &Value,
    ) -> Result<Value, ApiError> {
        self.im_post_captured(im_paths::REVOKE_GROUP_ALL_MESSAGE, params, false)
            .await
    }

    /// `report_total_unread(params)`：POST `/api/im/web/v2/messages/total_unread`（写操作）。
    ///
    /// # Errors
    /// `params` 不是非空对象或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn report_total_unread(&mut self, params: &Value) -> Result<Value, ApiError> {
        self.im_post_captured(im_paths::REPORT_TOTAL_UNREAD, params, true)
            .await
    }

    /// `report_message_location_read(params)`：POST `/api/im/web/v2/messages/location/read`（写操作）。
    ///
    /// # Errors
    /// `params` 不是非空对象或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn report_message_location_read(
        &mut self,
        params: &Value,
    ) -> Result<Value, ApiError> {
        self.im_post_captured(im_paths::REPORT_MESSAGE_LOCATION_READ, params, true)
            .await
    }

    /// `delete_personal_emoji(params)`：POST `/api/im/web/v1/smiles/delete`（写操作）。
    ///
    /// # Errors
    /// `params` 不是非空对象或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn delete_personal_emoji(
        &mut self,
        params: &Value,
    ) -> Result<Value, ApiError> {
        self.im_post_captured(im_paths::DELETE_PERSONAL_EMOJI, params, false)
            .await
    }

    /// `send_captured_short_link_message`。
    ///
    /// 写操作：按合规约定仅库内保留，CLI / MCP 不暴露。
    ///
    /// # Errors
    /// `message` 不是非空字符串。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn send_captured_short_link_message(
        &mut self,
        message: &str,
    ) -> Result<Value, ApiError> {
        if message.is_empty() {
            return Err(ApiError::Api(
                "short link message must be a non-empty string".to_owned(),
            ));
        }
        let body = json!({"message": message});
        self.im_request(
            "/api/im/web/short_link/send_message",
            RequestBody::Json(&body),
            "POST",
            &[("content-type", "application/json;charset=UTF-8")],
        )
        .await
    }

    /// `send_short_link_message`（HTTP 兜底：protobuf → RSA → latin-1 JSON）。
    ///
    /// # Errors
    /// 校验失败或 RSA 失败。
    pub async fn send_short_link_message(
        &mut self,
        receiver: &str,
        content: Option<&str>,
        content_type: u64,
    ) -> Result<Value, ApiError> {
        let user_id = require(Some(&self.pc.auth.user_id), "auth.user_id")?;
        let mid = uuid::Uuid::new_v4().to_string();
        let timestamp = u64::try_from(now_ms()).unwrap_or(0);
        let body = super::im::build_short_link_body(
            receiver,
            content,
            content_type,
            &user_id,
            &mid,
            timestamp,
        )
        .map_err(|err| ApiError::Api(err.to_string()))?;
        self.im_request(
            "/api/im/web/short_link/send_message",
            RequestBody::Raw(&body),
            "POST",
            &[("content-type", "application/json;charset=UTF-8")],
        )
        .await
    }

    /// `mark_messages_read`（写操作；`chat_list` 每项需含五键并按键序输出）。
    ///
    /// 写操作：CLI / MCP 不暴露（仅协议测试用）。
    ///
    /// # Errors
    /// `chat_list` 任意项缺必需键。
    #[doc(hidden)]
    pub async fn mark_messages_read(
        &mut self,
        chat_list: &[Value],
        chat_total_unread_count: i64,
        mute_chat_total_unread_count: i64,
        stranger_total_unread_count: i64,
    ) -> Result<Value, ApiError> {
        const REQUIRED: [&str; 5] = [
            "chat_id",
            "read_store_id",
            "unread_count",
            "type",
            "need_rm_offline",
        ];
        let mut ordered_list = Vec::with_capacity(chat_list.len());
        for item in chat_list {
            let Some(map) = item.as_object() else {
                return Err(ApiError::Api(
                    "mark_messages_read chat_list items must be mappings".to_owned(),
                ));
            };
            let mut ordered = Map::new();
            for key in REQUIRED {
                let Some(value) = map.get(key) else {
                    return Err(ApiError::Api(format!(
                        "mark_messages_read chat_list item missing {key}"
                    )));
                };
                ordered.insert(key.to_owned(), value.clone());
            }
            for (key, value) in map {
                if !ordered.contains_key(key) {
                    ordered.insert(key.clone(), value.clone());
                }
            }
            ordered_list.push(Value::Object(ordered));
        }
        let body = json!({
            "chat_list": ordered_list,
            "chat_total_unread_count": chat_total_unread_count,
            "mute_chat_total_unread_count": mute_chat_total_unread_count,
            "stranger_total_unread_count": stranger_total_unread_count,
        });
        self.im_request(
            "/api/im/web/v2/messages/read",
            RequestBody::Json(&body),
            "POST",
            &[("content-type", "application/json; charset=UTF-8")],
        )
        .await
    }

    /// `get_celestial_lt`：刷新 RWP 登录令牌并写入 `local_storage["RWP_LOGIN_TOKEN"]`。
    ///
    /// # Errors
    /// 设备 ID 为空。
    pub async fn get_celestial_lt(&mut self) -> Result<Value, ApiError> {
        let mut device_id = self
            .pc
            .auth
            .profile
            .session_storage
            .get("XHS_TAB_DEVICE_ID")
            .filter(|value| !value.is_empty())
            .cloned()
            .unwrap_or_default();
        if device_id.is_empty() {
            device_id = self.pc.auth.profile.session.ensure_tab_device_id();
        }
        if device_id.is_empty() {
            return Err(ApiError::Api("XHS_TAB_DEVICE_ID is missing".to_owned()));
        }
        let result = self
            .im_request(
                "/api/sns/web/v1/celestial/lt",
                RequestBody::None,
                "GET",
                &[("c_device_id", &device_id)],
            )
            .await?;
        let data = result
            .get("data")
            .filter(|value| value.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        let ttl = data
            .get("expiredTime")
            .or_else(|| data.get("expired_time"))
            .filter(|value| !value.is_null());
        let expires = ttl.and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
                .map(|seconds| now_ms() + seconds * 1000 / 2)
        });
        let a_lt = data
            .get("aLt")
            .or_else(|| data.get("a_lt"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let r_lt = data
            .get("rLt")
            .or_else(|| data.get("r_lt"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let has_token = !a_lt.is_empty();
        let mut token = Map::new();
        token.insert("aLt".to_owned(), json!(a_lt));
        token.insert("rLt".to_owned(), json!(r_lt));
        token.insert("expiredAt".to_owned(), json!(expires));
        token.insert("uid".to_owned(), json!(self.pc.auth.user_id));
        let token = Value::Object(token);
        if has_token {
            let text = token.to_string();
            self.pc
                .auth
                .profile
                .local_storage
                .insert("RWP_LOGIN_TOKEN".to_owned(), text);
            self.pc.auth.profile.session.rwp_login_token = token;
        }
        Ok(result)
    }
}
