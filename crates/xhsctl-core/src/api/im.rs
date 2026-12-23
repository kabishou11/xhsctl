//! 私信与直播的纯协议层：手写 protobuf、RWP 信封/帧、事件解码与 RSA 兜底。
//!
//! 对应 `docs/spec/08-api-live-im.md` §3.1–§3.5、§3.9。传输（WebSocket / HTTP）在
//! 其它模块；这里只做确定性的字节级编码与解码，便于单测。

use base64::Engine as _;
use indexmap::IndexMap;
use num_bigint::BigUint;
use serde_json::{Map, Value, json};

/// 推送网关默认地址。
pub const PUSH_URL: &str = "wss://apppush-rws.xiaohongshu.com/rwp";
/// 浏览器 UA（与上游 `BROWSER_UA` 一致）。
pub const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36";
/// 模数（1024 bit，256 个十六进制字符）。
pub const RSA_N_HEX: &str = "d321555d67813eace010dc27e72ab14876a9b671c7d58d3c9c2064cd60f7e9f7\
9ad3799657b35a1b7654d82725408a71549d5ade11e74bbf1ec39b549ed32116a\
ffd4f6b03f2c9c44d91f84157b159a8a225150916e2716cc82dc8fd62385e5a\
01c83b784c139462a1dd45d47d96ebb4f5068c42b3de8590123a03565a9e5aed";
/// RSA 指数。
pub const RSA_E: u32 = 65_537;
const RSA_BYTES: usize = 128;
const RSA_CHUNK_BYTES: usize = RSA_BYTES - 11;

/// IM 协议层错误。
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ImError {
    /// protobuf 解码失败。
    #[error("invalid protobuf: {0}")]
    Protobuf(String),
    /// 缺少必需字段或值非法。
    #[error("{0}")]
    Invalid(String),
    /// Base64 解码失败。
    #[error("invalid base64: {0}")]
    Base64(String),
    /// RSA 明文为空或数论转换失败。
    #[error("rsa failure: {0}")]
    Rsa(String),
    /// WebSocket 未连接。
    #[error("websocket is not connected")]
    NotConnected,
    /// WebSocket 连接级错误（握手超时/被拒/非文本帧）。
    #[error("{0}")]
    Connection(String),
    /// 传输失败。
    #[error("transport error: {0}")]
    Transport(String),
}

// ---------- protobuf 原语 ----------

fn pb_varint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(10);
    loop {
        let byte = u8::try_from(value & 0x7f).unwrap_or(0);
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

fn pb_tag(field: u32, wire: u8) -> Vec<u8> {
    pb_varint((u64::from(field) << 3) | u64::from(wire))
}

fn pb_uint(field: u32, value: u64) -> Vec<u8> {
    let mut out = pb_tag(field, 0);
    out.extend(pb_varint(value));
    out
}

fn pb_bool(field: u32, value: bool) -> Vec<u8> {
    pb_uint(field, u64::from(value))
}

fn pb_string(field: u32, value: &str) -> Vec<u8> {
    pb_message(field, value.as_bytes())
}

fn pb_message(field: u32, bytes: &[u8]) -> Vec<u8> {
    let mut out = pb_tag(field, 2);
    out.extend(pb_varint(bytes.len() as u64));
    out.extend_from_slice(bytes);
    out
}

fn read_varint(data: &[u8], offset: &mut usize) -> Result<u64, ImError> {
    let mut value: u64 = 0;
    let mut shift = 0u32;
    loop {
        let Some(&byte) = data.get(*offset) else {
            return Err(ImError::Protobuf("truncated varint".to_owned()));
        };
        *offset += 1;
        if shift >= 64 {
            return Err(ImError::Protobuf("varint overflow".to_owned()));
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
    }
}

/// 解码后的字段值（线型 0 → `Varint`，线型 2 → `Bytes`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PbValue {
    /// varint（线型 0）。
    Varint(u64),
    /// length-delimited（线型 2）。
    Bytes(Vec<u8>),
}

impl PbValue {
    fn as_u64(&self) -> u64 {
        match self {
            Self::Varint(value) => *value,
            Self::Bytes(_) => 0,
        }
    }

    fn as_text(&self) -> String {
        match self {
            Self::Varint(_) => String::new(),
            Self::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        }
    }
}

/// 按字段号解码（保持出现顺序；重复字段收集到同一个 Vec）。
///
/// # Errors
/// 线型非 0/2、varint 截断/溢出、长度越界或字段号为 0。
pub fn read_fields(data: &[u8]) -> Result<IndexMap<u32, Vec<PbValue>>, ImError> {
    let mut fields: IndexMap<u32, Vec<PbValue>> = IndexMap::new();
    let mut offset = 0usize;
    while offset < data.len() {
        let tag = read_varint(data, &mut offset)?;
        let field = u32::try_from(tag >> 3)
            .map_err(|_| ImError::Protobuf("field number overflow".to_owned()))?;
        if field == 0 {
            return Err(ImError::Protobuf("field number 0".to_owned()));
        }
        let wire = (tag & 7) as u8;
        let value = match wire {
            0 => PbValue::Varint(read_varint(data, &mut offset)?),
            2 => {
                let length = usize::try_from(read_varint(data, &mut offset)?)
                    .map_err(|_| ImError::Protobuf("length overflow".to_owned()))?;
                let end = offset
                    .checked_add(length)
                    .filter(|end| *end <= data.len())
                    .ok_or_else(|| ImError::Protobuf("length out of range".to_owned()))?;
                let bytes = data[offset..end].to_vec();
                offset = end;
                PbValue::Bytes(bytes)
            }
            other => {
                return Err(ImError::Protobuf(format!("unsupported wire type {other}")));
            }
        };
        fields.entry(field).or_default().push(value);
    }
    Ok(fields)
}

fn last_field(fields: &IndexMap<u32, Vec<PbValue>>, field: u32) -> Option<&PbValue> {
    fields.get(&field).and_then(|values| values.last())
}

// ---------- 消息编码器 ----------

/// `ChatCommand` 入参。
#[derive(Debug, Clone, Copy)]
pub struct ImChatCommandInput<'a> {
    /// 字段 1 `type`。
    pub type_: u64,
    /// 字段 2 `useStrategy`。
    pub use_strategy: bool,
    /// 字段 3 `strategy`。
    pub strategy: u64,
    /// 字段 4 `info`。
    pub info: &'a str,
}

/// 编码 `ChatCommand`（字段号 1→4；空串/0/False 也输出）。
#[must_use]
pub fn encode_im_chat_command(input: &ImChatCommandInput<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(pb_uint(1, input.type_));
    out.extend(pb_bool(2, input.use_strategy));
    out.extend(pb_uint(3, input.strategy));
    out.extend(pb_string(4, input.info));
    out
}

/// `ChatSendMessage` 入参（全部必填，空值与零值不省略）。
#[derive(Debug, Clone, Copy)]
pub struct ImChatMessageInput<'a> {
    /// 字段 1 `mid`。
    pub mid: &'a str,
    /// 字段 2 `ts`（毫秒）。
    pub ts: u64,
    /// 字段 3 `token`。
    pub token: &'a str,
    /// 字段 4 `sender`。
    pub sender: &'a str,
    /// 字段 5 `receiver`。
    pub receiver: &'a str,
    /// 字段 6 `content`。
    pub content: &'a str,
    /// 字段 7 `content_type`。
    pub content_type: u64,
    /// 字段 8 `nickname`。
    pub nickname: &'a str,
    /// 字段 9 `group_chat`。
    pub group_chat: bool,
    /// 字段 10 `command`（`None` 时整体省略）。
    pub command: Option<ImChatCommandInput<'a>>,
    /// 字段 11 `ref_id`。
    pub ref_id: &'a str,
    /// 字段 12 `trigger_source`。
    pub trigger_source: u64,
}

/// 编码 `ChatOneMessage` 外层（字段 1 = 1，字段 9 = `ChatSendMessage`）。
#[must_use]
pub fn encode_im_chat_message(input: &ImChatMessageInput<'_>) -> Vec<u8> {
    let mut send = Vec::new();
    send.extend(pb_string(1, input.mid));
    send.extend(pb_uint(2, input.ts));
    send.extend(pb_string(3, input.token));
    send.extend(pb_string(4, input.sender));
    send.extend(pb_string(5, input.receiver));
    send.extend(pb_string(6, input.content));
    send.extend(pb_uint(7, input.content_type));
    send.extend(pb_string(8, input.nickname));
    send.extend(pb_bool(9, input.group_chat));
    if let Some(command) = &input.command {
        send.extend(pb_message(10, &encode_im_chat_command(command)));
    }
    send.extend(pb_string(11, input.ref_id));
    send.extend(pb_uint(12, input.trigger_source));
    let mut out = pb_uint(1, 1);
    out.extend(pb_message(9, &send));
    out
}

// ---------- 消息解码器 ----------

/// 入站回执 `ChatACK`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImChatAck {
    /// `mid`。
    pub mid: String,
    /// `messageid`。
    pub messageid: String,
    /// `ts`。
    pub ts: u64,
    /// `token`。
    pub token: String,
    /// `code`。
    pub code: u64,
    /// `msg`。
    pub msg: String,
    /// `storeid`。
    pub storeid: u64,
}

/// 入站私信 `ChatMessage`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImChatMessage {
    /// `mid`。
    pub mid: String,
    /// `messageid`。
    pub messageid: String,
    /// `ts`。
    pub ts: u64,
    /// `token`。
    pub token: String,
    /// `payload`。
    pub payload: String,
    /// `payload` 可解析为 JSON 时的解析结果。
    pub payload_json: Option<Value>,
}

fn decode_ack_bytes(bytes: &[u8]) -> Result<ImChatAck, ImError> {
    let fields = read_fields(bytes)?;
    let text = |field| {
        last_field(&fields, field)
            .map(PbValue::as_text)
            .unwrap_or_default()
    };
    let number = |field| last_field(&fields, field).map_or(0, PbValue::as_u64);
    Ok(ImChatAck {
        mid: text(1),
        messageid: text(2),
        ts: number(3),
        token: text(4),
        code: number(5),
        msg: text(6),
        storeid: number(7),
    })
}

fn decode_message_bytes(bytes: &[u8]) -> Result<ImChatMessage, ImError> {
    let fields = read_fields(bytes)?;
    let text = |field| {
        last_field(&fields, field)
            .map(PbValue::as_text)
            .unwrap_or_default()
    };
    let payload = text(5);
    let payload_json = serde_json::from_str::<Value>(&payload).ok();
    Ok(ImChatMessage {
        mid: text(1),
        messageid: text(2),
        ts: last_field(&fields, 3).map_or(0, PbValue::as_u64),
        token: text(4),
        payload,
        payload_json,
    })
}

/// 解码 `ChatACK`（外层字段 5 的最后一个）。
///
/// # Errors
/// 缺字段 5 或 protobuf 非法。
pub fn decode_im_chat_ack(bytes: &[u8]) -> Result<ImChatAck, ImError> {
    let fields = read_fields(bytes)?;
    let Some(PbValue::Bytes(payload)) = last_field(&fields, 5) else {
        return Err(ImError::Invalid(
            "ChatOneMessage does not contain ChatACK field 5".to_owned(),
        ));
    };
    decode_ack_bytes(payload)
}

/// 解码 `ChatMessage`（外层字段 4 的最后一个）。
///
/// # Errors
/// 缺字段 4 或 protobuf 非法。
pub fn decode_im_chat_message(bytes: &[u8]) -> Result<ImChatMessage, ImError> {
    let fields = read_fields(bytes)?;
    let Some(PbValue::Bytes(payload)) = last_field(&fields, 4) else {
        return Err(ImError::Invalid(
            "ChatOneMessage does not contain ChatMessage field 4".to_owned(),
        ));
    };
    decode_message_bytes(payload)
}

/// `ChatOneMessage` 的两种分支（可同时存在）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImOneMessage {
    /// 入站私信（字段 4）。
    pub chat_message: Option<ImChatMessage>,
    /// 入站回执（字段 5）。
    pub chat_ack: Option<ImChatAck>,
}

impl ImOneMessage {
    /// 转成规格定义的 JSON 形状（`{"chatMessage": …}` 和/或 `{"chatACK": …}`）。
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        if let Some(message) = &self.chat_message {
            let mut item = Map::new();
            item.insert("mid".to_owned(), json!(message.mid));
            item.insert("messageid".to_owned(), json!(message.messageid));
            item.insert("ts".to_owned(), json!(message.ts));
            item.insert("token".to_owned(), json!(message.token));
            item.insert("payload".to_owned(), json!(message.payload));
            if let Some(parsed) = &message.payload_json {
                item.insert("payload_json".to_owned(), parsed.clone());
            }
            map.insert("chatMessage".to_owned(), Value::Object(item));
        }
        if let Some(ack) = &self.chat_ack {
            map.insert(
                "chatACK".to_owned(),
                json!({
                    "mid": ack.mid,
                    "messageid": ack.messageid,
                    "ts": ack.ts,
                    "token": ack.token,
                    "code": ack.code,
                    "msg": ack.msg,
                    "storeid": ack.storeid,
                }),
            );
        }
        Value::Object(map)
    }
}

/// 解码外层 `ChatOneMessage`（字段 4 与 5 都看，至少一个）。
///
/// # Errors
/// 两者都没有或 protobuf 非法。
pub fn decode_im_one_message(bytes: &[u8]) -> Result<ImOneMessage, ImError> {
    let fields = read_fields(bytes)?;
    let message = match last_field(&fields, 4) {
        Some(PbValue::Bytes(payload)) => Some(decode_message_bytes(payload)?),
        _ => None,
    };
    let ack = match last_field(&fields, 5) {
        Some(PbValue::Bytes(payload)) => Some(decode_ack_bytes(payload)?),
        _ => None,
    };
    if message.is_none() && ack.is_none() {
        return Err(ImError::Invalid(
            "no supported ChatOneMessage branch".to_owned(),
        ));
    }
    Ok(ImOneMessage {
        chat_message: message,
        chat_ack: ack,
    })
}

// ---------- RWP 信封与帧 ----------

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn b64_decode(text: &str) -> Result<Vec<u8>, ImError> {
    base64::engine::general_purpose::STANDARD
        .decode(text.as_bytes())
        .map_err(|err| ImError::Base64(err.to_string()))
}

/// `message_id()`：uuid4 前 14 位 + `-` + 毫秒时间戳十六进制末 11 位。
#[must_use]
pub fn message_id() -> String {
    let uuid = uuid::Uuid::new_v4().simple().to_string();
    let millis = format!("{:x}", crate::session::now_ms().max(0));
    let tail = if millis.len() > 11 {
        &millis[millis.len() - 11..]
    } else {
        &millis
    };
    format!("{}-{}", &uuid[..14], tail)
}

/// RWP 信封（键序 `v, t, m, b`）。
#[must_use]
pub fn envelope(transport_type: u32, message_id: Option<&str>, body: Option<&Value>) -> String {
    let mut map = Map::new();
    map.insert("v".to_owned(), json!(1));
    map.insert("t".to_owned(), json!(transport_type));
    if let Some(id) = message_id {
        map.insert("m".to_owned(), json!(id));
    }
    if let Some(body) = body {
        map.insert("b".to_owned(), body.clone());
    }
    Value::Object(map).to_string()
}

/// 握手帧（`s=0`）。
///
/// # Errors
/// 序列化失败（不会发生）。
pub fn handshake_frame(
    sid: &str,
    uid: &str,
    device_id: &str,
    fingerprint: &str,
) -> Result<String, ImError> {
    let payload = json!({
        "appId": "xhs-pc",
        "authInfo": {"authType": "generic", "sid": sid, "uid": uid, "domain": "red"},
        "deviceInfo": {
            "deviceId": device_id,
            "fingerprint": fingerprint,
            "platform": "browser",
            "os": "web",
            "osVersion": "10.15",
            "deviceName": "Chrome",
            "appVersion": "131.0.0.0",
            "userAgent": BROWSER_UA,
        },
        "serviceTag": "",
        "bizInfos": [
            {"bizName": "dqa_chatsearch", "serializeType": "protobuf"},
            {"bizName": "xhs_dots_pc", "serializeType": "protobuf"},
            {"bizName": "push", "serializeType": "json"},
        ],
        "roomInfo": [],
        "roomInfos": [],
        "tagInfo": [],
        "extInfo": {},
        "state": 1,
    });
    let body = json!({"d": {"a": 1, "s": 0, "b": payload}});
    let id = message_id();
    Ok(envelope(2, Some(&id), Some(&body)))
}

/// 注册业务帧（`s=1`）。
#[must_use]
pub fn register_frame(biz: &str, serialize_type: &str) -> String {
    let body = json!({
        "d": {
            "a": 1,
            "s": 1,
            "b": {
                "bizInfo": {"bizName": biz, "serializeType": serialize_type},
                "register": true,
            },
        },
    });
    let id = message_id();
    envelope(2, Some(&id), Some(&body))
}

/// 进房帧（`s=8`）。
#[must_use]
pub fn join_room_frame(room_id: &str) -> String {
    let body = json!({
        "d": {
            "a": 1,
            "s": 8,
            "b": {"info": {"bizName": "room", "roomId": room_id, "roomType": "LIVE"}},
        },
    });
    let id = message_id();
    envelope(2, Some(&id), Some(&body))
}

/// 状态同步帧（`s=6`，`b` 必须是空对象）。
#[must_use]
pub fn state_sync_frame() -> String {
    let body = json!({"d": {"a": 1, "s": 6, "b": {}}});
    let id = message_id();
    envelope(2, Some(&id), Some(&body))
}

/// 传输心跳帧（`{"v":1,"t":0}`）。
#[must_use]
pub fn transport_heartbeat_frame() -> String {
    envelope(0, None, None)
}

/// 业务帧（`t=3`，`b.d` 键序 `a,c,biz,b,e,s`）。
///
/// # Errors
/// `biz` 或 `command` 为空。
pub fn business_frame(
    biz: &str,
    payload: &[u8],
    command: &str,
    service_id: &str,
    action: u32,
) -> Result<String, ImError> {
    if biz.is_empty() {
        return Err(ImError::Invalid("biz is required".to_owned()));
    }
    if command.is_empty() {
        return Err(ImError::Invalid("command is required".to_owned()));
    }
    let body = json!({
        "d": {
            "a": action,
            "c": command,
            "biz": biz,
            "b": b64(payload),
            "e": {},
            "s": service_id,
        },
    });
    let id = message_id();
    Ok(envelope(3, Some(&id), Some(&body)))
}

/// IM 业务帧（`action=2`、`service_id="rrmp.b.i"`）。
///
/// # Errors
/// 见 [`business_frame`]。
pub fn im_frame(payload: &[u8], command: &str) -> Result<String, ImError> {
    business_frame("im", payload, command, "rrmp.b.i", 2)
}

/// 直播间业务帧（只允许 `command == "sendMessage"`）。
///
/// # Errors
/// `command` 不是 `sendMessage` 或为空。
pub fn room_frame(payload: &[u8], command: &str) -> Result<String, ImError> {
    if command != "sendMessage" {
        return Err(ImError::Invalid(
            "room command must be sendMessage".to_owned(),
        ));
    }
    business_frame("room", payload, command, "rrmp.o.l", 0)
}

/// 直播间文本载荷（UTF-8 紧凑 JSON）。
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "与上游 encode_room_text_payload 参数一一对应"
)]
pub fn encode_room_text_payload(
    room_id: &str,
    room_type: &str,
    command: i64,
    nickname: &str,
    avatar: &str,
    user_id: &str,
    content: &str,
    priority: i64,
    role: i64,
) -> Vec<u8> {
    let custom = json!({
        "type": "text",
        "priority": priority,
        "profile": {
            "nickname": nickname,
            "avatar": avatar,
            "user_id": user_id,
            "role": role,
        },
        "desc": content,
    })
    .to_string();
    json!({
        "roomId": room_id,
        "roomType": room_type,
        "command": command,
        "customData": custom,
    })
    .to_string()
    .into_bytes()
}

/// 观众心跳帧（`t=3`，`c=liveHeartBeat`；`profile` 必须含
/// `nickname/avatar/user_id/role` 四键，输出时这四键在前）。
///
/// # Errors
/// `profile` 缺四键之一。
pub fn heartbeat_frame(room_id: &str, profile: &Map<String, Value>) -> Result<String, ImError> {
    const REQUIRED: [&str; 4] = ["nickname", "avatar", "user_id", "role"];
    let mut ordered = Map::new();
    for key in REQUIRED {
        let Some(value) = profile.get(key) else {
            return Err(ImError::Invalid(format!("profile missing key {key}")));
        };
        ordered.insert(key.to_owned(), value.clone());
    }
    for (key, value) in profile {
        if !ordered.contains_key(key) {
            ordered.insert(key.clone(), value.clone());
        }
    }
    let custom = json!({
        "type": "viewer_heart",
        "priority": 0,
        "profile": Value::Object(ordered),
        "source": "web_live",
        "desc": "",
    })
    .to_string();
    let payload = json!({
        "roomId": room_id,
        "roomType": "LIVE",
        "command": 1,
        "customData": custom,
    })
    .to_string();
    let body = json!({
        "d": {
            "a": 0,
            "c": "liveHeartBeat",
            "biz": "room",
            "b": b64(payload.as_bytes()),
            "e": {},
            "s": "rrmp.o.l",
        },
    });
    let id = message_id();
    Ok(envelope(3, Some(&id), Some(&body)))
}

// ---------- 抓包回放校验与事件解码 ----------

/// 校验抓包回放帧（`_captured_wire_frame`）。
///
/// # Errors
/// 帧不满足结构或 `biz` 约束。
pub fn validate_captured_frame(frame: &str, expected_biz: &str) -> Result<(), ImError> {
    let value: Value = serde_json::from_str(frame)
        .map_err(|err| ImError::Invalid(format!("captured frame is not JSON: {err}")))?;
    if value.get("v").and_then(Value::as_i64) != Some(1) {
        return Err(ImError::Invalid("captured frame v must be 1".to_owned()));
    }
    if value.get("t").is_none() {
        return Err(ImError::Invalid("captured frame missing t".to_owned()));
    }
    let Some(d) = value
        .get("b")
        .and_then(|b| b.get("d"))
        .and_then(Value::as_object)
    else {
        return Err(ImError::Invalid(
            "captured frame missing b.d object".to_owned(),
        ));
    };
    for key in ["a", "c", "biz", "b", "e", "s"] {
        if !d.contains_key(key) {
            return Err(ImError::Invalid(format!(
                "captured frame b.d missing {key}"
            )));
        }
    }
    if d.get("biz").and_then(Value::as_str) != Some(expected_biz) {
        return Err(ImError::Invalid(format!(
            "captured frame biz must be {expected_biz}"
        )));
    }
    let Some(payload) = d.get("b").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Err(ImError::Invalid(
            "captured frame b.d.b must be non-empty".to_owned(),
        ));
    };
    if expected_biz == "room" {
        if d.get("c").and_then(Value::as_str) != Some("sendMessage") {
            return Err(ImError::Invalid(
                "room captured frame command must be sendMessage".to_owned(),
            ));
        }
        let bytes = b64_decode(payload)?;
        let text = String::from_utf8(bytes)
            .map_err(|_| ImError::Invalid("room payload is not UTF-8".to_owned()))?;
        let json: Value = serde_json::from_str(&text)
            .map_err(|err| ImError::Invalid(format!("room payload not JSON: {err}")))?;
        let custom = match json.get("customData") {
            Some(Value::String(text)) => serde_json::from_str::<Value>(text).ok(),
            Some(value) => Some(value.clone()),
            None => None,
        };
        let is_text = custom
            .as_ref()
            .and_then(|value| value.get("type"))
            .and_then(Value::as_str)
            == Some("text");
        if !is_text {
            return Err(ImError::Invalid(
                "captured room frame must contain a text comment payload".to_owned(),
            ));
        }
    }
    Ok(())
}

/// 解码直播间推送（`decode_room_push`）：每条都保留，失败也带 `decode_error`。
#[must_use]
pub fn decode_room_push(frame: &Value) -> Vec<Value> {
    if frame.get("t").and_then(Value::as_i64) != Some(4) {
        return Vec::new();
    }
    let Some(d) = frame
        .get("b")
        .and_then(|b| b.get("d"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    if d.get("biz").and_then(Value::as_str) != Some("room") {
        return Vec::new();
    }
    let Some(items) = d.get("b").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| {
            let Some(envelope) = item.as_object() else {
                return json!({
                    "payload": null,
                    "decode_error": "item is not an object",
                    "envelope": {"raw": item},
                });
            };
            let Some(raw_b64) = envelope.get("d").and_then(Value::as_str) else {
                return json!({
                    "payload": null,
                    "decode_error": "item.d is not base64 text",
                    "envelope": item,
                });
            };
            let bytes = match b64_decode(raw_b64) {
                Ok(bytes) => bytes,
                Err(err) => {
                    return json!({
                        "payload": null,
                        "decode_error": err.to_string(),
                        "envelope": item,
                    });
                }
            };
            let text = match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(err) => {
                    return json!({
                        "payload": null,
                        "decode_error": format!("invalid UTF-8: {err}"),
                        "envelope": item,
                    });
                }
            };
            let Some(mut payload) = serde_json::from_str::<Value>(&text).ok() else {
                return json!({
                    "payload": null,
                    "decode_error": "decoded payload is not JSON",
                    "envelope": item,
                });
            };
            if !payload.is_object() {
                return json!({
                    "payload": payload,
                    "decode_error": "decoded payload is not an object",
                    "envelope": item,
                });
            }
            if let Some(custom) = payload
                .get("customData")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                && let Ok(parsed) = serde_json::from_str::<Value>(&custom)
                && let Some(object) = payload.as_object_mut()
            {
                object.insert("customData".to_owned(), parsed);
            }
            let event_type = payload
                .get("customData")
                .and_then(|custom| {
                    custom
                        .get("type")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                        .or_else(|| {
                            custom.get("command").map(|cmd| {
                                cmd.as_str().map_or_else(|| cmd.to_string(), str::to_owned)
                            })
                        })
                })
                .unwrap_or_default();
            json!({
                "payload": payload,
                "event_type": event_type,
                "envelope": item,
            })
        })
        .collect()
}

/// 解码文本推送帧（`_decode_text_frame`），附加 `decoded` 节点。
#[must_use]
pub fn decode_text_frame(data: &str) -> Value {
    let Ok(mut frame) = serde_json::from_str::<Value>(data) else {
        return json!({"raw": data});
    };
    let mut decoded = Map::new();
    let biz = frame
        .get("b")
        .and_then(|b| b.get("d"))
        .and_then(|d| d.get("biz"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if biz == "im" {
        let payload = frame
            .get("b")
            .and_then(|b| b.get("d"))
            .and_then(|d| d.get("b"))
            .cloned()
            .unwrap_or(Value::Null);
        match payload {
            Value::String(text) if !text.is_empty() => {
                match b64_decode(&text).and_then(|bytes| decode_im_one_message(&bytes)) {
                    Ok(message) => {
                        decoded.insert("im".to_owned(), message.to_json());
                    }
                    Err(err) => {
                        decoded.insert("im_error".to_owned(), json!(err.to_string()));
                    }
                }
            }
            Value::Array(items) => {
                let mut list = Vec::with_capacity(items.len());
                for item in items {
                    let Some(text) = item.get("d").and_then(Value::as_str) else {
                        list.push(json!({
                            "decode_error": "item.d is not base64 text",
                            "envelope": item,
                        }));
                        continue;
                    };
                    match b64_decode(text).and_then(|bytes| decode_im_one_message(&bytes)) {
                        Ok(message) => list.push(message.to_json()),
                        Err(err) => list.push(json!({
                            "decode_error": err.to_string(),
                            "envelope": item,
                        })),
                    }
                }
                if !list.is_empty() {
                    decoded.insert("im".to_owned(), Value::Array(list));
                }
            }
            _ => {}
        }
    }
    if !decoded.contains_key("im")
        && let Some(text) = frame
            .get("b")
            .and_then(|b| b.get("a"))
            .and_then(|a| a.get("b"))
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        && let Ok(message) = b64_decode(text).and_then(|bytes| decode_im_one_message(&bytes))
    {
        decoded.insert("im".to_owned(), message.to_json());
    }
    let room = decode_room_push(&frame);
    if !room.is_empty() {
        decoded.insert("room".to_owned(), Value::Array(room));
    }
    if !decoded.is_empty()
        && let Some(object) = frame.as_object_mut()
    {
        object.insert("decoded".to_owned(), Value::Object(decoded));
    }
    frame
}

// ---------- RSA 短链私信兜底 ----------

fn random_nonzero(length: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(length);
    let mut buffer = [0u8; 32];
    while out.len() < length {
        getrandom::fill(&mut buffer).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
        out.extend(buffer.iter().copied().filter(|byte| *byte != 0));
    }
    out.truncate(length);
    out
}

/// RSAES-PKCS1-v1_5 分片加密（117 字节一片，每片输出 128 字节）。
///
/// # Errors
/// 模数解析异常。
pub fn rsa_encrypt_short_link_payload(payload: &[u8]) -> Result<Vec<u8>, ImError> {
    let modulus = BigUint::parse_bytes(RSA_N_HEX.as_bytes(), 16)
        .ok_or_else(|| ImError::Rsa("invalid RSA modulus".to_owned()))?;
    let exponent = BigUint::from(RSA_E);
    let mut encrypted = Vec::new();
    for chunk in payload.chunks(RSA_CHUNK_BYTES) {
        let padding_len = RSA_BYTES - chunk.len() - 3;
        let padding = random_nonzero(padding_len);
        let mut encoded = Vec::with_capacity(RSA_BYTES);
        encoded.extend_from_slice(&[0x00, 0x02]);
        encoded.extend_from_slice(&padding);
        encoded.push(0x00);
        encoded.extend_from_slice(chunk);
        let cipher = BigUint::from_bytes_be(&encoded).modpow(&exponent, &modulus);
        let bytes = cipher.to_bytes_be();
        let mut block = vec![0u8; RSA_BYTES - bytes.len().min(RSA_BYTES)];
        if bytes.len() > RSA_BYTES {
            return Err(ImError::Rsa("ciphertext exceeds modulus size".to_owned()));
        }
        block.extend_from_slice(&bytes);
        encrypted.extend(block);
    }
    Ok(encrypted)
}

/// 构造短链私信请求体 `{"message": <latin-1 字符串>}`（UTF-8 紧凑 JSON，键序固定）。
///
/// # Errors
/// `receiver` 为空、`content` 为 `None` 或 RSA 失败。
pub fn build_short_link_body(
    receiver: &str,
    content: Option<&str>,
    content_type: u64,
    sender: &str,
    mid: &str,
    ts: u64,
) -> Result<String, ImError> {
    if receiver.is_empty() {
        return Err(ImError::Invalid("receiver is required".to_owned()));
    }
    let Some(content) = content else {
        return Err(ImError::Invalid("content is required".to_owned()));
    };
    if sender.is_empty() {
        return Err(ImError::Invalid("auth.user_id is required".to_owned()));
    }
    let payload = encode_im_chat_message(&ImChatMessageInput {
        mid,
        ts,
        token: "",
        sender,
        receiver,
        content,
        content_type,
        nickname: "",
        group_chat: false,
        command: None,
        ref_id: "",
        trigger_source: 1,
    });
    let encrypted = rsa_encrypt_short_link_payload(&payload)?;
    let latin1: String = encrypted.iter().map(|byte| char::from(*byte)).collect();
    let mut map = Map::new();
    map.insert("message".to_owned(), Value::String(latin1));
    Ok(Value::Object(map).to_string())
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    fn hex_lower(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            let _ = write!(out, "{byte:02x}");
        }
        out
    }

    #[test]
    fn protobuf_primitives_and_chat_message_encoding() {
        let command = ImChatCommandInput {
            type_: 1,
            use_strategy: true,
            strategy: 0,
            info: "x",
        };
        assert_eq!(
            hex_lower(&encode_im_chat_command(&command)),
            "080110011800220178"
        );
        let encoded = encode_im_chat_message(&ImChatMessageInput {
            mid: "m1",
            ts: 7,
            token: "",
            sender: "s",
            receiver: "r",
            content: "hi",
            content_type: 1,
            nickname: "",
            group_chat: false,
            command: None,
            ref_id: "",
            trigger_source: 1,
        });
        let fields = read_fields(&encoded).expect("fields");
        assert_eq!(
            fields.get(&1).and_then(|v| v.first()),
            Some(&PbValue::Varint(1)),
            "外层字段 1 恒为 1"
        );
        let Some(PbValue::Bytes(send)) = fields.get(&9).and_then(|v| v.first()) else {
            panic!("字段 9 应在");
        };
        let inner = read_fields(send).expect("inner");
        assert_eq!(
            inner.get(&1).and_then(|v| v.first()).map(PbValue::as_text),
            Some("m1".to_owned())
        );
        assert_eq!(
            inner.get(&2).and_then(|v| v.first()).map(PbValue::as_u64),
            Some(7)
        );
        assert!(
            inner
                .get(&3)
                .and_then(|v| v.first())
                .is_some_and(|v| v.as_text().is_empty()),
            "空 token 也输出"
        );
        assert!(inner.get(&10).is_none(), "command=None 不写字段 10");
        assert_eq!(
            inner.get(&12).and_then(|v| v.first()).map(PbValue::as_u64),
            Some(1)
        );
    }

    #[test]
    fn decode_ack_and_message_roundtrip() {
        let mut ack = Vec::new();
        ack.extend(pb_uint(1, 1));
        let mut sub = Vec::new();
        sub.extend(pb_string(1, "mid-1"));
        sub.extend(pb_string(2, "msg-1"));
        sub.extend(pb_uint(3, 42));
        sub.extend(pb_string(4, "tok"));
        sub.extend(pb_uint(5, 0));
        sub.extend(pb_string(6, "ok"));
        sub.extend(pb_uint(7, 9));
        ack.extend(pb_message(5, &sub));
        let decoded = decode_im_chat_ack(&ack).expect("ack");
        assert_eq!(decoded.mid, "mid-1");
        assert_eq!(decoded.messageid, "msg-1");
        assert_eq!(decoded.code, 0);
        assert_eq!(decoded.storeid, 9);

        let mut outer = Vec::new();
        outer.extend(pb_uint(1, 1));
        let mut msg = Vec::new();
        msg.extend(pb_string(1, "mid-2"));
        msg.extend(pb_string(2, "msg-2"));
        msg.extend(pb_uint(3, 99));
        msg.extend(pb_string(4, "tok2"));
        msg.extend(pb_string(5, r#"{"sender":"u1"}"#));
        outer.extend(pb_message(4, &msg));
        let one = decode_im_one_message(&outer).expect("one");
        let message = one.chat_message.clone().expect("chatMessage");
        assert_eq!(message.mid, "mid-2");
        assert_eq!(message.ts, 99);
        assert_eq!(message.payload_json, Some(json!({"sender": "u1"})));
        assert!(one.chat_ack.is_none());
        assert!(one.to_json()["chatMessage"].is_object());
        assert!(
            decode_im_one_message(&pb_uint(1, 1))
                .unwrap_err()
                .to_string()
                .contains("no supported ChatOneMessage branch")
        );
    }

    #[test]
    fn read_fields_rejects_bad_wire_and_truncation() {
        assert!(read_fields(&[0x08]).is_err(), "truncated varint");
        assert!(read_fields(&[0x0b]).is_err(), "wire type 3");
        assert!(
            read_fields(&[0x0a, 0x05, 0x01]).is_err(),
            "length out of range"
        );
    }

    #[test]
    fn message_id_shape() {
        let id = message_id();
        let (head, tail) = id.split_once('-').expect("连字符");
        assert_eq!(head.len(), 14);
        assert_eq!(tail.len(), 11);
        assert!(head.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(tail.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn rwp_frames_have_fixed_shapes() {
        assert_eq!(transport_heartbeat_frame(), r#"{"v":1,"t":0}"#);
        assert_eq!(
            state_sync_frame()
                .split_once(r#""b":"#)
                .map(|(_, rest)| rest),
            Some(r#"{"d":{"a":1,"s":6,"b":{}}}}"#)
        );
        let register = register_frame("im", "protobuf");
        assert!(register.contains(r#""b":{"d":{"a":1,"s":1,"b":{"bizInfo":{"bizName":"im","serializeType":"protobuf"},"register":true}}}"#), "{register}");
        let join = join_room_frame("123");
        assert!(
            join.contains(r#""roomId":"123","roomType":"LIVE""#),
            "{join}"
        );
        let handshake = handshake_frame("sid1", "uid1", "dev1", "fp1").expect("handshake");
        assert!(handshake.contains(r#""appId":"xhs-pc","authInfo":{"authType":"generic","sid":"sid1","uid":"uid1","domain":"red"}"#), "{handshake}");
        assert!(handshake.contains(
            r#""deviceInfo":{"deviceId":"dev1","fingerprint":"fp1","platform":"browser","os":"web","osVersion":"10.15","deviceName":"Chrome","appVersion":"131.0.0.0","userAgent":"Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36"}"#
        ));
        assert!(handshake.contains(r#""serviceTag":"","bizInfos":[{"bizName":"dqa_chatsearch","serializeType":"protobuf"},{"bizName":"xhs_dots_pc","serializeType":"protobuf"},{"bizName":"push","serializeType":"json"}],"roomInfo":[],"roomInfos":[],"tagInfo":[],"extInfo":{},"state":1"#));
    }

    #[test]
    fn business_frames_and_room_text_payload() {
        let frame = im_frame(b"abc", "sendMessage").expect("im frame");
        assert!(
            frame.contains(
                r#""b":{"d":{"a":2,"c":"sendMessage","biz":"im","b":"YWJj","e":{},"s":"rrmp.b.i"}}"#
            ),
            "{frame}"
        );
        assert!(room_frame(b"x", "other").is_err());
        let room = room_frame(b"x", "sendMessage").expect("room");
        assert!(
            room.contains(
                r#""a":0,"c":"sendMessage","biz":"room","b":"eA==","e":{},"s":"rrmp.o.l""#
            ),
            "{room}"
        );
        let payload =
            encode_room_text_payload("r1", "LIVE", 1, "nick", "http://a", "u1", "hi", 0, 1);
        let text = String::from_utf8(payload).expect("utf8");
        assert_eq!(
            text,
            r#"{"roomId":"r1","roomType":"LIVE","command":1,"customData":"{\"type\":\"text\",\"priority\":0,\"profile\":{\"nickname\":\"nick\",\"avatar\":\"http://a\",\"user_id\":\"u1\",\"role\":1},\"desc\":\"hi\"}"}"#
        );
    }

    #[test]
    fn heartbeat_profile_key_order_and_requirement() {
        let mut profile = Map::new();
        profile.insert("extra".to_owned(), json!(true));
        profile.insert("role".to_owned(), json!(1));
        profile.insert("user_id".to_owned(), json!("u1"));
        profile.insert("avatar".to_owned(), json!("a"));
        profile.insert("nickname".to_owned(), json!("n"));
        let frame = heartbeat_frame("r1", &profile).expect("heartbeat");
        let payload = frame
            .split(r#""b":""#)
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("b");
        let decoded = String::from_utf8(b64_decode(payload).expect("b64")).expect("utf8");
        let outer: Value = serde_json::from_str(&decoded).expect("payload json");
        let custom: Value =
            serde_json::from_str(outer["customData"].as_str().expect("customData 字符串"))
                .expect("custom json");
        let keys: Vec<&String> = custom["profile"]
            .as_object()
            .expect("profile")
            .keys()
            .collect();
        assert_eq!(keys, vec!["nickname", "avatar", "user_id", "role", "extra"]);
        let mut missing = Map::new();
        missing.insert("nickname".to_owned(), json!("n"));
        assert!(heartbeat_frame("r1", &missing).is_err());
    }

    #[test]
    fn decode_text_frame_handles_im_and_room() {
        // 出站 IM 帧回显的回执兜底（b.a.b）
        let mut outer = Vec::new();
        let mut sub = Vec::new();
        sub.extend(pb_string(1, "mid-9"));
        sub.extend(pb_string(2, "msg-9"));
        let mut ack_sub = Vec::new();
        ack_sub.extend(pb_string(1, "mid-9"));
        ack_sub.extend(pb_string(2, "msg-9"));
        ack_sub.extend(pb_uint(5, 0));
        outer.extend(pb_message(5, &ack_sub));
        let _ = sub;
        let text = envelope(3, Some("m1"), Some(&json!({"a": {"b": b64(&outer)}})));
        let decoded = decode_text_frame(&text);
        assert_eq!(decoded["decoded"]["im"]["chatACK"]["mid"], "mid-9");

        // 直播间 t=4 推送列表
        let custom = json!({"type": "text", "desc": "hi"}).to_string();
        let payload = json!({"command": 1, "customData": custom}).to_string();
        let item = json!({"d": b64(payload.as_bytes())});
        let bad_item = json!({"d": 42});
        let frame = json!({
            "v": 1,
            "t": 4,
            "b": {"d": {"biz": "room", "b": [item, bad_item]}},
        });
        let decoded = decode_text_frame(&frame.to_string());
        let room = decoded["decoded"]["room"].as_array().expect("room");
        assert_eq!(room.len(), 2);
        assert_eq!(room[0]["event_type"], "text");
        assert_eq!(room[0]["payload"]["customData"]["desc"], "hi");
        assert_eq!(room[1]["decode_error"], "item.d is not base64 text");
        assert!(decode_text_frame("not json")["raw"].is_string());
    }

    #[test]
    fn captured_frame_validation() {
        let good = im_frame(b"abc", "sendMessage").expect("frame");
        validate_captured_frame(&good, "im").expect("合法 IM 帧");
        assert!(validate_captured_frame(&good, "room").is_err());
        let room_payload = encode_room_text_payload("r1", "LIVE", 1, "n", "a", "u", "hi", 0, 1);
        let room = room_frame(&room_payload, "sendMessage").expect("room frame");
        validate_captured_frame(&room, "room").expect("合法直播帧");
    }

    #[test]
    fn rsa_short_link_chunks_and_body() {
        let small = rsa_encrypt_short_link_payload(b"hello").expect("rsa");
        assert_eq!(small.len(), 128);
        let big = rsa_encrypt_short_link_payload(&[7u8; 200]).expect("rsa");
        assert_eq!(big.len(), 256);
        let body = build_short_link_body("r1", Some("hi"), 1, "u1", "mid", 7).expect("body");
        assert!(body.starts_with(r#"{"message":""#), "{body}");
        assert!(body.ends_with(r#""}"#));
        assert!(build_short_link_body("", Some("x"), 1, "u1", "m", 1).is_err());
        assert!(build_short_link_body("r", None, 1, "u1", "m", 1).is_err());
    }
}
