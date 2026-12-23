//! RWP WebSocket 客户端（`PushClient`）的本地 WS 服务端测试。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use indexmap::IndexMap;
use serde_json::Value;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

use xhsctl_core::api::im::{PbValue, read_fields};
use xhsctl_core::api::{PcAuth, PcAuthInput, PushClient};
use xhsctl_core::http::HostCookieStore;

fn auth_with_token(token: Option<&str>) -> PcAuth {
    let mut local_storage = IndexMap::new();
    if let Some(token) = token {
        local_storage.insert("RWP_LOGIN_TOKEN".to_owned(), token.to_owned());
    }
    let input = PcAuthInput {
        cookies: "a1=abc; web_session=ws; webId=wid; loadts=1760000000000; webBuild=6.57.6"
            .to_owned(),
        local_storage,
        session_storage: IndexMap::from([
            ("XHS_TAB_DEVICE_ID".to_owned(), "dev-1".to_owned()),
            ("XHS_RWP_FINGERPRINT".to_owned(), "fp-1".to_owned()),
        ]),
        ..PcAuthInput::default()
    };
    let mut auth = PcAuth::new(&input).expect("auth");
    auth.set_user_id("u1").expect("uid");
    auth
}

#[test]
fn from_auth_storage_handles_token_and_device_state() {
    let future = xhsctl_core::session::now_ms() + 100_000;
    let token = format!(r#"{{"aLt":"sid-1","rLt":"rlt-1","expiredAt":{future},"uid":"u1"}}"#);
    let client = PushClient::from_auth_storage(auth_with_token(Some(&token)), None)
        .expect("from_auth_storage");
    assert_eq!(client.sid, "sid-1");
    assert_eq!(client.uid, "u1");
    assert_eq!(client.device_id, "dev-1");
    assert_eq!(client.fingerprint, "fp-1");

    // 过期令牌被清空（localStorage 与 session 同步清空）
    let expired = r#"{"aLt":"old","rLt":"old","expiredAt":1,"uid":"u1"}"#;
    let client =
        PushClient::from_auth_storage(auth_with_token(Some(expired)), None).expect("expired");
    assert_eq!(client.sid, "");
    assert_eq!(
        client
            .auth
            .profile
            .local_storage
            .get("RWP_LOGIN_TOKEN")
            .map(String::as_str),
        Some("")
    );
    assert_eq!(
        client.auth.profile.session.rwp_login_token,
        serde_json::json!({})
    );

    // 无 localStorage 令牌时回退到 session 里的 rwp_login_token
    let mut auth = auth_with_token(None);
    auth.profile.session.rwp_login_token = serde_json::json!({"aLt": "sid-session"});
    let client = PushClient::from_auth_storage(auth, None).expect("fallback");
    assert_eq!(client.sid, "sid-session");

    // uid 不一致 → 报错
    let mismatch = format!(r#"{{"aLt":"sid-1","expiredAt":{future},"uid":"u2"}}"#);
    let error = PushClient::from_auth_storage(auth_with_token(Some(&mismatch)), None)
        .err()
        .expect("uid mismatch");
    assert!(error.to_string().contains("uid does not match"));
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "端到端覆盖握手/注册/进房/推送/私信/回执"
)]
async fn push_client_handshake_send_and_events() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let seen_headers: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let headers_clone = Arc::clone(&seen_headers);

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws =
            tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response: Response| {
                for (name, value) in request.headers() {
                    headers_clone.lock().expect("锁").push((
                        name.as_str().to_lowercase(),
                        value.to_str().unwrap_or_default().to_owned(),
                    ));
                }
                Ok(response)
            })
            .await
            .expect("ws accept");

        // 握手帧
        let Message::Text(handshake) = ws.next().await.expect("frame").expect("ok") else {
            panic!("expected text handshake");
        };
        let handshake: Value = serde_json::from_str(handshake.as_str()).expect("json");
        assert_eq!(handshake["v"], 1);
        assert_eq!(handshake["t"], 2);
        let message_id = handshake["m"].as_str().expect("m").to_owned();
        assert_eq!(handshake["b"]["d"]["s"], 0);
        assert_eq!(handshake["b"]["d"]["b"]["appId"], "xhs-pc");
        assert_eq!(handshake["b"]["d"]["b"]["authInfo"]["sid"], "sid-1");
        assert_eq!(handshake["b"]["d"]["b"]["authInfo"]["uid"], "u1");

        // 先发一个无关帧（应被缓冲），再发 ack
        ws.send(Message::text(r#"{"keepalive":true}"#))
            .await
            .expect("send");
        let ack = format!(r#"{{"v":1,"t":2,"m":"{message_id}","b":{{"a":{{"c":0}}}}}}"#);
        ws.send(Message::text(ack)).await.expect("send");

        // register im → room → join
        let Message::Text(register_im) = ws.next().await.expect("f").expect("ok") else {
            panic!("register im");
        };
        assert!(register_im.as_str().contains(r#""s":1"#));
        assert!(register_im.as_str().contains(r#""bizName":"im""#));
        let Message::Text(register_room) = ws.next().await.expect("f").expect("ok") else {
            panic!("register room");
        };
        assert!(register_room.as_str().contains(r#""bizName":"room""#));
        let Message::Text(join) = ws.next().await.expect("f").expect("ok") else {
            panic!("join");
        };
        assert!(join.as_str().contains(r#""s":8"#));
        assert!(join.as_str().contains(r#""roomId":"r1""#));

        // 服务端推送：直播间文本
        let custom = r#"{"type":"text","desc":"hi"}"#;
        let payload = format!(
            r#"{{"command":1,"customData":"{}"}}"#,
            custom.replace('"', "\\\"")
        );
        let item = serde_json::json!({"d": base64_encode(payload.as_bytes())});
        let push = serde_json::json!({
            "v": 1, "t": 4, "b": {"d": {"biz": "room", "b": [item]}}
        });
        ws.send(Message::text(push.to_string()))
            .await
            .expect("push");

        // 客户端私信帧
        let Message::Text(dm) = ws.next().await.expect("f").expect("ok") else {
            panic!("dm frame");
        };
        let dm_frame: Value = serde_json::from_str(dm.as_str()).expect("dm json");
        assert_eq!(dm_frame["v"], 1);
        assert_eq!(dm_frame["t"], 3);
        let mid = dm_frame["m"].as_str().expect("m").to_owned();
        assert_eq!(
            mid.len(),
            26,
            "信封 m 仍是 message_id() 形态（上游 im_frame 实现）"
        );
        assert_eq!(dm_frame["b"]["d"]["a"], 2);
        assert_eq!(dm_frame["b"]["d"]["c"], "sendMessage");
        assert_eq!(dm_frame["b"]["d"]["biz"], "im");
        assert_eq!(dm_frame["b"]["d"]["s"], "rrmp.b.i");
        let payload_b64 = dm_frame["b"]["d"]["b"].as_str().expect("b");
        let payload_bytes = base64_decode(payload_b64);
        let outer = read_fields(&payload_bytes).expect("outer");
        assert_eq!(
            outer.get(&1).and_then(|v| v.first()),
            Some(&PbValue::Varint(1))
        );
        let Some(PbValue::Bytes(send)) = outer.get(&9).and_then(|v| v.first()) else {
            panic!("field 9");
        };
        let send = read_fields(send).expect("send");
        let proto_mid = send
            .get(&1)
            .and_then(|v| v.first())
            .map(|v| match v {
                PbValue::Bytes(bytes) => String::from_utf8(bytes.clone()).expect("utf8"),
                PbValue::Varint(_) => String::new(),
            })
            .unwrap_or_default();
        assert_eq!(proto_mid.len(), 36, "protobuf 字段 1 是 uuid4");
        assert_eq!(
            send.get(&5).and_then(|v| v.first()),
            Some(&PbValue::Bytes(b"u2".to_vec()))
        );
        assert_eq!(
            send.get(&6).and_then(|v| v.first()),
            Some(&PbValue::Bytes("你好".as_bytes().to_vec()))
        );

        // 回执帧（b.a.b 是 ChatACK 的 base64）
        let mut ack_sub = Vec::new();
        ack_sub.extend(pb_string(1, &proto_mid));
        ack_sub.extend(pb_string(2, "msg-1"));
        ack_sub.extend(pb_uint(5, 0));
        let mut one = Vec::new();
        one.extend(pb_message(5, &ack_sub));
        let ack_frame = serde_json::json!({
            "v": 3, "t": 3, "m": proto_mid, "b": {"a": {"b": base64_encode(&one)}}
        });
        ws.send(Message::text(ack_frame.to_string()))
            .await
            .expect("ack");
        tokio::time::sleep(Duration::from_millis(50)).await;
    });

    let future = xhsctl_core::session::now_ms() + 100_000;
    let token = format!(r#"{{"aLt":"sid-1","expiredAt":{future},"uid":"u1"}}"#);
    let auth = auth_with_token(Some(&token));
    let mut client = PushClient::from_auth_storage(auth, Some(&format!("ws://{address}/rwp")))
        .expect("client")
        .with_cookie_store(HostCookieStore::from_cookies(&IndexMap::from([(
            "127.0.0.1".to_owned(),
            "acw_tc=edge".to_owned(),
        )])));
    client.connect(Some("r1")).await.expect("connect");

    let headers = seen_headers.lock().expect("锁").clone();
    let header = |name: &str| -> Option<String> {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    };
    assert_eq!(
        header("user-agent").as_deref(),
        Some(xhsctl_core::api::im::BROWSER_UA)
    );
    assert_eq!(
        header("origin").as_deref(),
        Some("https://www.xiaohongshu.com")
    );
    let cookie = header("cookie").unwrap_or_default();
    assert!(cookie.contains("a1=abc"), "cookie: {cookie}");
    assert!(cookie.contains("acw_tc=edge"), "host cookie: {cookie}");

    // 缓冲的无关帧先产出
    let pending = client.next_event().await.expect("event").expect("some");
    assert_eq!(pending["keepalive"], true);

    // 直播间推送
    let room_event = client.next_event().await.expect("event").expect("some");
    assert_eq!(room_event["decoded"]["room"][0]["event_type"], "text");
    assert_eq!(
        room_event["decoded"]["room"][0]["payload"]["customData"]["desc"],
        "hi"
    );

    // 私信发送
    let dm = client
        .send_private_message("u2", Some("你好"), 1)
        .await
        .expect("send_private_message");
    assert_eq!(dm["mid"].as_str().expect("mid").len(), 36);
    assert!(dm["frame"].as_str().expect("frame").contains("sendMessage"));

    // 回执事件
    let ack_event = client.next_event().await.expect("event").expect("some");
    assert_eq!(ack_event["decoded"]["im"]["chatACK"]["messageid"], "msg-1");
    assert_eq!(
        ack_event["decoded"]["im"]["chatACK"]["mid"]
            .as_str()
            .expect("mid")
            .len(),
        36
    );

    // 抓包回放校验
    let bad =
        r#"{"v":1,"t":3,"b":{"d":{"a":2,"c":"sendMessage","biz":"im","b":"YWJj","e":{},"s":"x"}}}"#;
    client
        .send_captured_im_frame(bad)
        .await
        .expect("captured im");

    client.close().await;
    server.await.expect("server");
}

fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn base64_decode(text: &str) -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(text.as_bytes())
        .expect("b64")
}

fn pb_string(field: u32, value: &str) -> Vec<u8> {
    let mut out = pb_tag(field, 2);
    out.extend(pb_varint(value.len() as u64));
    out.extend_from_slice(value.as_bytes());
    out
}

fn pb_uint(field: u32, value: u64) -> Vec<u8> {
    let mut out = pb_tag(field, 0);
    out.extend(pb_varint(value));
    out
}

fn pb_message(field: u32, bytes: &[u8]) -> Vec<u8> {
    let mut out = pb_tag(field, 2);
    out.extend(pb_varint(bytes.len() as u64));
    out.extend_from_slice(bytes);
    out
}

fn pb_varint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (value & 0x7f) as u8;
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
