//! RWP WebSocket 推送客户端（`XHSWebSocket` 的 Rust 版）。
//!
//! 对应 `docs/spec/08-api-live-im.md` §3.5：连接 `wss://apppush-rws.xiaohongshu.com/rwp`、
//! 串行等待握手应答、注册业务、进房、发送私信/直播弹幕帧与事件流解码。
//! 传输复用 [`crate::http::client::WireClient::connect_websocket`]（wreq `ws` feature）。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::api::im::{
    self, ImChatMessageInput, ImError, decode_text_frame, encode_im_chat_message,
    encode_room_text_payload, handshake_frame, heartbeat_frame, im_frame, join_room_frame,
    register_frame, room_frame, state_sync_frame, transport_heartbeat_frame,
    validate_captured_frame,
};
use crate::api::pc_auth::PcAuth;
use crate::http::client::WireClient;
use crate::http::cookies::cookie_header;
use crate::session::now_ms;

/// 握手应答超时（秒）。
pub const HANDSHAKE_ACK_TIMEOUT: Duration = Duration::from_secs(10);
/// 浏览器 `Origin` 头。
pub const PUSH_ORIGIN: &str = "https://www.xiaohongshu.com";

/// 推送客户端。
pub struct PushClient {
    /// 鉴权对象（提供 Cookie 与设备存储）。
    pub auth: PcAuth,
    /// 当前用户 ID。
    pub uid: String,
    /// RWP 登录令牌 `aLt`。
    pub sid: String,
    /// 标签页设备 ID。
    pub device_id: String,
    /// RWP 指纹。
    pub fingerprint: String,
    /// 推送网关地址。
    pub websocket_url: String,
    ws: Option<wreq::ws::WebSocket>,
    pending_texts: VecDeque<String>,
    http: WireClient,
}

fn storage_text(storage: &indexmap::IndexMap<String, String>, key: &str) -> String {
    storage
        .get(key)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_default()
}

fn session_value_text(value: &Value) -> String {
    match value {
        Value::Object(_) | Value::Array(_) | Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
    }
}

impl PushClient {
    /// 显式参数构造（`XHSWebSocket(auth, ...)`）。
    pub fn new(
        auth: PcAuth,
        uid: Option<&str>,
        device_id: Option<&str>,
        fingerprint: Option<&str>,
        sid: Option<&str>,
        websocket_url: Option<&str>,
    ) -> Result<Self, ImError> {
        let http =
            WireClient::new("chrome146").map_err(|err| ImError::Transport(err.to_string()))?;
        let uid = uid
            .filter(|value| !value.is_empty())
            .map_or_else(|| auth.user_id.clone(), ToOwned::to_owned);
        Ok(Self {
            uid,
            sid: sid.unwrap_or_default().to_owned(),
            device_id: device_id.unwrap_or_default().to_owned(),
            fingerprint: fingerprint.unwrap_or_default().to_owned(),
            websocket_url: websocket_url.unwrap_or(im::PUSH_URL).to_owned(),
            auth,
            ws: None,
            pending_texts: VecDeque::new(),
            http,
        })
    }

    /// 从 Auth 存储构造（`from_auth_storage`）：读 `RWP_LOGIN_TOKEN`、过期清理、设备值。
    ///
    /// # Errors
    /// `RWP_LOGIN_TOKEN.uid` 与 `auth.user_id` 不一致。
    pub fn from_auth_storage(
        mut auth: PcAuth,
        websocket_url: Option<&str>,
    ) -> Result<Self, ImError> {
        let raw_token = auth
            .profile
            .local_storage
            .get("RWP_LOGIN_TOKEN")
            .cloned()
            .unwrap_or_default();
        let mut token: Value = if raw_token.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str::<Value>(&raw_token)
                .ok()
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({}))
        };
        if let Some(expired) = token.get("expiredAt").filter(|value| !value.is_null())
            && let Some(expired_ms) = expired
                .as_i64()
                .or_else(|| expired.as_str().and_then(|text| text.parse().ok()))
            && expired_ms <= now_ms()
        {
            token = json!({});
            auth.profile
                .local_storage
                .insert("RWP_LOGIN_TOKEN".to_owned(), String::new());
            auth.profile.session.rwp_login_token = json!({});
        }
        let token_uid = token.get("uid").map(session_value_text).unwrap_or_default();
        let auth_uid = auth.user_id.clone();
        if !token_uid.is_empty() && !auth_uid.is_empty() && token_uid != auth_uid {
            return Err(ImError::Invalid("uid does not match".to_owned()));
        }
        let mut sid = token.get("aLt").map(session_value_text).unwrap_or_default();
        if sid.is_empty() {
            sid = auth
                .profile
                .session
                .rwp_login_token
                .get("aLt")
                .map(session_value_text)
                .unwrap_or_default();
        }
        let mut device_id = storage_text(&auth.profile.session_storage, "XHS_TAB_DEVICE_ID");
        if device_id.is_empty() {
            device_id.clone_from(&auth.profile.session.tab_device_id);
        }
        let mut fingerprint = storage_text(&auth.profile.session_storage, "XHS_RWP_FINGERPRINT");
        if fingerprint.is_empty() {
            fingerprint.clone_from(&auth.profile.session.rwp_fingerprint);
        }
        let uid = if token_uid.is_empty() {
            auth_uid
        } else {
            token_uid
        };
        let http =
            WireClient::new("chrome146").map_err(|err| ImError::Transport(err.to_string()))?;
        Ok(Self {
            auth,
            uid,
            sid,
            device_id,
            fingerprint,
            websocket_url: websocket_url.unwrap_or(im::PUSH_URL).to_owned(),
            ws: None,
            pending_texts: VecDeque::new(),
            http,
        })
    }

    /// 注入主机级 Cookie 存储（会话恢复/测试用）。
    #[must_use]
    pub fn with_cookie_store(mut self, store: crate::http::HostCookieStore) -> Self {
        self.auth.cookie_store = store;
        self
    }

    /// 是否已连接。
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.ws.is_some()
    }

    /// 连接并完成握手/注册/进房（§3.5.5）。
    ///
    /// # Errors
    /// 四个状态值任一为空、传输失败、握手超时或被拒。
    pub async fn connect(&mut self, room_id: Option<&str>) -> Result<(), ImError> {
        if self.uid.is_empty()
            || self.sid.is_empty()
            || self.device_id.is_empty()
            || self.fingerprint.is_empty()
        {
            return Err(ImError::Invalid(
                "RWP connection state is not ready in Auth state".to_owned(),
            ));
        }
        let cookie_url = if let Some(rest) = self.websocket_url.strip_prefix("wss://") {
            format!("https://{rest}")
        } else if let Some(rest) = self.websocket_url.strip_prefix("ws://") {
            format!("http://{rest}")
        } else {
            self.websocket_url.clone()
        };
        let combined = self
            .auth
            .cookie_store
            .cookies_for_url(&cookie_url, &self.auth.profile.cookie_map);
        let cookie = cookie_header(&combined);
        let mut headers = vec![
            ("user-agent".to_owned(), im::BROWSER_UA.to_owned()),
            ("origin".to_owned(), PUSH_ORIGIN.to_owned()),
        ];
        if !cookie.is_empty() {
            headers.push(("cookie".to_owned(), cookie));
        }
        let ws = self
            .http
            .connect_websocket(&self.websocket_url, &headers)
            .await
            .map_err(|err| ImError::Transport(err.to_string()))?;
        self.ws = Some(ws);

        // 握手帧 → 串行等待应答（c=0）→ 再注册/进房
        let handshake = handshake_frame(&self.sid, &self.uid, &self.device_id, &self.fingerprint)?;
        let message_id = serde_json::from_str::<Value>(&handshake)
            .ok()
            .and_then(|value| {
                value
                    .get("m")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
            })
            .ok_or_else(|| ImError::Invalid("handshake frame missing message id".to_owned()))?;
        self.send_text(&handshake).await?;
        self.wait_transport_ack(&message_id, "handshake", HANDSHAKE_ACK_TIMEOUT)
            .await?;

        self.send_text(&register_frame("im", "protobuf")).await?;
        if let Some(room_id) = room_id.filter(|value| !value.is_empty()) {
            self.send_text(&register_frame("room", "json")).await?;
            self.send_text(&join_room_frame(room_id)).await?;
        }
        Ok(())
    }

    /// 等待指定 `m` 的传输应答（§3.5.6）；无关帧进 `pending_texts`。
    ///
    /// # Errors
    /// 超时、非文本帧、连接关闭或应答 `c != 0`。
    pub async fn wait_transport_ack(
        &mut self,
        message_id: &str,
        operation: &str,
        timeout: Duration,
    ) -> Result<Value, ImError> {
        let deadline = Instant::now() + timeout;
        let timeout_message = || {
            ImError::Connection(format!(
                "{operation} ack not received within {}s",
                timeout.as_secs()
            ))
        };
        loop {
            if Instant::now() >= deadline {
                return Err(timeout_message());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let ws = self.ws.as_mut().ok_or(ImError::NotConnected)?;
            let received = tokio::time::timeout(remaining, ws.recv()).await;
            let message = match received {
                Err(_) => return Err(timeout_message()),
                Ok(None) => {
                    return Err(ImError::Connection(
                        "websocket closed while waiting for ack".to_owned(),
                    ));
                }
                Ok(Some(Err(err))) => return Err(ImError::Transport(err.to_string())),
                Ok(Some(Ok(message))) => message,
            };
            let wreq::ws::message::Message::Text(text) = message else {
                return Err(ImError::Connection(format!(
                    "unexpected non-text frame while waiting for {operation} ack"
                )));
            };
            let raw = text.as_str().to_owned();
            let frame = serde_json::from_str::<Value>(&raw).ok();
            let matches = frame
                .as_ref()
                .filter(|value| value.is_object())
                .and_then(|value| value.get("m"))
                .and_then(Value::as_str)
                == Some(message_id);
            let Some(frame) = frame.filter(|_| matches) else {
                self.pending_texts.push_back(raw);
                continue;
            };
            let code = frame
                .get("b")
                .and_then(|b| b.get("a"))
                .and_then(|a| a.get("c"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            if code != 0 {
                return Err(ImError::Connection(format!(
                    "{operation} rejected: c={code} m={message_id}"
                )));
            }
            return Ok(frame);
        }
    }

    /// 发送一帧文本（未连接返回错误）。
    ///
    /// # Errors
    /// 未连接或传输失败。
    pub(crate) async fn send_text(&mut self, text: &str) -> Result<(), ImError> {
        let ws = self.ws.as_mut().ok_or(ImError::NotConnected)?;
        ws.send(wreq::ws::message::Message::text(text.to_owned()))
            .await
            .map_err(|err| ImError::Transport(err.to_string()))
    }

    /// 发送传输心跳（`{"v":1,"t":0}`）。
    ///
    /// # Errors
    /// 未连接或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn send_transport_heartbeat(&mut self) -> Result<(), ImError> {
        self.send_text(&transport_heartbeat_frame()).await
    }

    /// 发送状态同步（`t=2,s=6,b={}`）。
    ///
    /// # Errors
    /// 未连接或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn send_state_sync(&mut self) -> Result<(), ImError> {
        self.send_text(&state_sync_frame()).await
    }

    /// 发送观众心跳帧。
    ///
    /// # Errors
    /// `profile` 缺四键、未连接或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn send_heartbeat(
        &mut self,
        room_id: &str,
        profile: &Map<String, Value>,
    ) -> Result<(), ImError> {
        let frame = heartbeat_frame(room_id, profile)?;
        self.send_text(&frame).await
    }

    /// 发送 IM 业务帧（`action=2`、`rrmp.b.i`）。
    ///
    /// # Errors
    /// 未连接、帧构造失败或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn send_im(&mut self, payload: &[u8], command: &str) -> Result<(), ImError> {
        let frame = im_frame(payload, command)?;
        self.send_text(&frame).await
    }

    /// 发送直播间文本业务帧（仅 `sendMessage`）。
    ///
    /// # Errors
    /// `command` 非法、未连接或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn send_room(&mut self, payload: &[u8], command: &str) -> Result<(), ImError> {
        let frame = room_frame(payload, command)?;
        self.send_text(&frame).await
    }

    /// 发送私信（§3.5.8）：返回 `{"mid", "frame"}`。
    ///
    /// 写操作：CLI / MCP 不暴露（仅协议测试用）。
    ///
    /// # Errors
    /// `receiver` 为空、`auth.user_id` 为空、未连接或传输失败。
    #[doc(hidden)]
    pub async fn send_private_message(
        &mut self,
        receiver: &str,
        content: Option<&str>,
        content_type: u64,
    ) -> Result<Value, ImError> {
        if receiver.is_empty() {
            return Err(ImError::Invalid("receiver is required".to_owned()));
        }
        let Some(content) = content else {
            return Err(ImError::Invalid("content is required".to_owned()));
        };
        if self.auth.user_id.is_empty() {
            return Err(ImError::Invalid("auth.user_id is required".to_owned()));
        }
        let mid = uuid::Uuid::new_v4().to_string();
        let ts = u64::try_from(now_ms()).unwrap_or(0);
        let payload = encode_im_chat_message(&ImChatMessageInput {
            mid: &mid,
            ts,
            token: "",
            sender: &self.auth.user_id,
            receiver,
            content,
            content_type,
            nickname: "",
            group_chat: false,
            command: None,
            ref_id: "",
            trigger_source: 1,
        });
        let frame = im_frame(&payload, "sendMessage")?;
        self.send_text(&frame).await?;
        Ok(json!({"mid": mid, "frame": frame}))
    }

    /// 发送直播间文本弹幕（§3.5.9）：返回 `{"frame"}`。
    ///
    /// # Errors
    /// 未连接、帧构造失败或传输失败。
    #[expect(
        clippy::too_many_arguments,
        reason = "与上游 send_room_text 参数一一对应"
    )]
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn send_room_text(
        &mut self,
        room_id: &str,
        room_type: &str,
        command: i64,
        nickname: &str,
        avatar: &str,
        user_id: &str,
        content: &str,
        priority: i64,
        role: i64,
    ) -> Result<Value, ImError> {
        let payload = encode_room_text_payload(
            room_id, room_type, command, nickname, avatar, user_id, content, priority, role,
        );
        let frame = room_frame(&payload, "sendMessage")?;
        self.send_text(&frame).await?;
        Ok(json!({"frame": frame}))
    }

    /// 回放抓包 IM 整帧（原样发送，不重新序列化）。
    ///
    /// 写操作：CLI / MCP 不暴露（仅协议测试用）。
    ///
    /// # Errors
    /// 帧结构校验失败、未连接或传输失败。
    #[doc(hidden)]
    pub async fn send_captured_im_frame(&mut self, frame: &str) -> Result<Value, ImError> {
        validate_captured_frame(frame, "im")?;
        self.send_text(frame).await?;
        Ok(json!({"frame": frame}))
    }

    /// 回放抓包直播文本整帧（原样发送）。
    ///
    /// # Errors
    /// 帧结构/载荷校验失败、未连接或传输失败。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn send_captured_room_frame(&mut self, frame: &str) -> Result<Value, ImError> {
        validate_captured_frame(frame, "room")?;
        self.send_text(frame).await?;
        Ok(json!({"frame": frame}))
    }

    /// 事件流（§3.5.10）：先回放 `pending_texts`，再读 WebSocket；未连接返回 `None` 结束。
    ///
    /// 返回 `None` 表示连接已关闭。
    ///
    /// # Errors
    /// 未连接时返回 [`ImError::NotConnected`]；传输失败。
    pub async fn next_event(&mut self) -> Result<Option<Value>, ImError> {
        if let Some(text) = self.pending_texts.pop_front() {
            return Ok(Some(decode_text_frame(&text)));
        }
        let Some(ws) = self.ws.as_mut() else {
            return Err(ImError::NotConnected);
        };
        let Some(received) = ws.recv().await else {
            return Ok(None);
        };
        let message = received.map_err(|err| ImError::Transport(err.to_string()))?;
        let event = match message {
            wreq::ws::message::Message::Text(text) => decode_text_frame(text.as_str()),
            wreq::ws::message::Message::Binary(data) => {
                json!({"type": "Binary", "data": data.to_vec()})
            }
            wreq::ws::message::Message::Ping(data) => {
                json!({"type": "Ping", "data": data.to_vec()})
            }
            wreq::ws::message::Message::Pong(data) => {
                json!({"type": "Pong", "data": data.to_vec()})
            }
            wreq::ws::message::Message::Close(_) => json!({"type": "Close", "data": null}),
        };
        Ok(Some(event))
    }

    /// 关闭连接（幂等）。
    pub async fn close(&mut self) {
        if let Some(ws) = self.ws.take() {
            let _ = ws.close(wreq::ws::message::CloseCode::NORMAL, "").await;
        }
    }
}
