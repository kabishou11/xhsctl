//! webprofile + 二维码登录 + user/me 验收的端到端测试（脚本化 mock 服务端）。
//!
//! 覆盖 §4 `ensure_webprofile`（profileData 生成、gid 换回、指纹就绪）、
//! §5 二维码 create → poll(0→2) → `login_by_qrcode_status`（get-login-mode 表、
//! `x-login-mode: ""`、新 X25519 握手、正式会话与 SSK 落到登录端 local_storage）、
//! §5.5 `user/me` 验收（`guest` 必须为布尔 `false`）。

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xhsctl_core::api::{PcLoginClient, PcLoginError, WebsectigaRuntime};
use xhsctl_core::profile::Endpoints;
use xhsctl_core::sign::ssk;

struct FakeWebsectiga;

impl WebsectigaRuntime for FakeWebsectiga {
    fn generate(&self, _code: &str, _ua: &str, _url: &str) -> Result<String, PcLoginError> {
        Ok("a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6c7d8e9f0a1b2".to_owned())
    }
}

struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
}

struct ServerState {
    server_private: [u8; 32],
    polls: AtomicI64,
}

/// 用 mock 服务端私钥加密 32 字节 SSK（与 activate 相同的握手布局）。
fn encrypt_ssk(state: &ServerState, client_public_b64: &str) -> String {
    let client_public: [u8; 32] = base64::engine::general_purpose::STANDARD
        .decode(client_public_b64)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .expect("合法公钥");
    let shared = ssk::shared_secret(&state.server_private, &client_public).expect("共享密钥");
    let cipher = Aes256Gcm::new_from_slice(&shared).expect("密钥长度");
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes).expect("熵源");
    let encrypted = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: &[9u8; 32],
                aad: b"",
            },
        )
        .expect("加密");
    let mut blob = nonce_bytes.to_vec();
    blob.extend(encrypted);
    base64::engine::general_purpose::STANDARD.encode(blob)
}

fn query_param(path: &str, name: &str) -> String {
    let query = path.split_once('?').map_or("", |(_, query)| query);
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default()
}

/// 按路径脚本化响应（冷启动链部分）。
fn scripted_chain(path: &str, body: &[u8]) -> Option<(&'static str, Vec<String>, String)> {
    if path == "/www/" || path == "/www/explore" {
        return Some((
            "200 OK",
            vec!["abRequestId=nav-ab-001".to_owned()],
            String::new(),
        ));
    }
    if path.ends_with("/api/p/pj") || path.ends_with("/api/sec/v1/sbtsource") {
        return Some(("200 OK", vec![], "{}".to_owned()));
    }
    if path.ends_with("/api/redcaptcha/v2/getconfig") {
        return Some(("200 OK", vec![], "{}".to_owned()));
    }
    if path.ends_with("/api/sec/v1/ds") || path.contains("/api/sec/v1/ds?") {
        return Some((
            "200 OK",
            vec![],
            "var ds=function getdss(){return '1792000000123'};".to_owned(),
        ));
    }
    if path.ends_with("/data/sem_sdk") {
        return Some(("200 OK", vec![], "/* sem */".to_owned()));
    }
    if path.ends_with("/api/sec/v1/scripting") {
        if body.windows(11).any(|window| window == b"seccallback") {
            return Some((
                "200 OK",
                vec![],
                format!(
                    r#"{{"success":true,"data":{{"secPoisonId":"SPID-1","data":"{}"}}}}"#,
                    "P".repeat(1200)
                ),
            ));
        }
        return Some((
            "200 OK",
            vec![],
            r#"{"success":true,"data":{"data":"function getdss(){return '1792000000999'}"}}"#
                .to_owned(),
        ));
    }
    None
}

/// 按路径脚本化响应（webprofile 与二维码部分）。
fn scripted_login(
    state: &ServerState,
    path: &str,
    body: &[u8],
) -> Option<(&'static str, Vec<String>, String)> {
    if path.ends_with("/api/sns/web/v1/login/activate") || path.contains("/login/qrcode/status?") {
        let public_b64 = if path.contains("/login/qrcode/status?") {
            assert_eq!(query_param(path, "qr_id"), "qr-1");
            assert_eq!(query_param(path, "code"), "code-1");
            query_param(path, "client_public_key_base64")
        } else {
            let text = String::from_utf8_lossy(body).into_owned();
            text.split("\"client_public_key_base64\":\"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .unwrap_or_default()
                .to_owned()
        };
        assert_eq!(public_b64.len(), 44, "公钥 base64 44 字符");
        let ssk_b64 = encrypt_ssk(state, &public_b64);
        if path.contains("/login/qrcode/status?") {
            return Some((
                "200 OK",
                vec![
                    "web_session=formal-session-1".to_owned(),
                    "id_token=id-1".to_owned(),
                ],
                format!(
                    r#"{{"success":true,"data":{{"code_status":2,"login_info":{{"session":"formal-session-1","secure_session":"formal-secure-1","ssk":"{ssk_b64}"}}}}}}"#
                ),
            ));
        }
        return Some((
            "200 OK",
            vec!["web_session=visitor-session-1".to_owned()],
            format!(
                r#"{{"success":true,"data":{{"session":"visitor-session-1","ssk":"{ssk_b64}"}}}}"#
            ),
        ));
    }
    if path.ends_with("/api/sec/v1/shield/webprofile") {
        return Some(scripted_webprofile(body));
    }
    if path.ends_with("/api/redcaptcha/v2/qr/init") {
        let text = String::from_utf8_lossy(body);
        assert_eq!(
            text,
            r#"{"verifyType":"124","verifyUuid":"v-uuid","verifyBiz":"461","sourceSite":"/"}"#
        );
        return Some((
            "200 OK",
            vec![],
            r#"{"success":true,"data":{"rid":"rid-1"}}"#.to_owned(),
        ));
    }
    if path.ends_with("/api/redcaptcha/v2/qr/status/query") {
        let text = String::from_utf8_lossy(body);
        assert_eq!(
            text,
            r#"{"verifyType":"124","verifyUuid":"v-uuid","verifyBiz":"461","sourceSite":"/","rid":"rid-1"}"#
        );
        return Some((
            "200 OK",
            vec![],
            r#"{"success":true,"data":{"status":4}}"#.to_owned(),
        ));
    }
    if path.ends_with("/api/sns/web/v1/login/qrcode/create") {
        assert!(
            body.windows(11).any(|w| w == b"\"qr_type\":1"),
            "qr_type 请求体: {}",
            String::from_utf8_lossy(body)
        );
        return Some((
            "200 OK",
            vec![],
            r#"{"success":true,"data":{"qr_id":"qr-1","code":"code-1","url":"https://example/qr"}}"#
                .to_owned(),
        ));
    }
    if path.ends_with("/api/qrcode/userinfo") {
        let text = String::from_utf8_lossy(body).into_owned();
        assert!(text.contains("\"qrId\":\"qr-1\""), "qrId: {text}");
        let n = state.polls.fetch_add(1, Ordering::SeqCst);
        let status = if n == 0 { 0 } else { 2 };
        return Some((
            "200 OK",
            vec![],
            format!(r#"{{"success":true,"data":{{"codeStatus":{status}}}}}"#),
        ));
    }
    if path.ends_with("/api/sns/web/v2/user/me") {
        return Some((
            "200 OK",
            vec![],
            r#"{"success":true,"data":{"guest":false,"user_id":"u-1","nickname":"测试"}}"#
                .to_owned(),
        ));
    }
    None
}

/// webprofile 响应：校验 body 键序与 profileData 形态后下发 gid。
fn scripted_webprofile(body: &[u8]) -> (&'static str, Vec<String>, String) {
    let text = String::from_utf8_lossy(body).into_owned();
    assert!(
        text.starts_with(r#"{"platform":"Windows","sdkVersion":"4.4.3","svn":"2","profileData":""#),
        "webprofile body 键序/形态: {}",
        &text[..text.len().min(120)]
    );
    let profile_data = text
        .split("\"profileData\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_default();
    assert!(
        (10_000..=200_000).contains(&profile_data.len()),
        "profileData 长度门禁: {}",
        profile_data.len()
    );
    assert!(
        profile_data.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "profileData 是十六进制"
    );
    (
        "200 OK",
        vec!["gid=gid-001".to_owned()],
        r#"{"success":true,"data":{}}"#.to_owned(),
    )
}

/// 按路径脚本化响应（手机号登录部分）。
fn scripted_phone(path: &str, body: &[u8]) -> Option<(&'static str, Vec<String>, String)> {
    if path.contains("/api/sns/web/v2/login/send_code?") {
        assert!(path.contains("phone=13800138000"), "phone: {path}");
        assert!(path.contains("zone=86"), "zone: {path}");
        assert!(path.contains("type=login"), "type: {path}");
        return Some((
            "200 OK",
            vec![],
            r#"{"success":true,"msg":"ok"}"#.to_owned(),
        ));
    }
    if path.contains("/api/sns/web/v1/login/check_code?") {
        assert!(path.contains("code=123456"), "code: {path}");
        assert!(path.contains("zone=86"), "zone: {path}");
        return Some((
            "200 OK",
            vec![],
            r#"{"success":true,"data":{"mobile_token":"mt-1"}}"#.to_owned(),
        ));
    }
    if path.ends_with("/api/sns/web/v2/login/code") {
        let text = String::from_utf8_lossy(body).into_owned();
        assert!(
            text.starts_with(
                r#"{"mobile_token":"mt-1","zone":"86","phone":"13800138000","client_public_key_base64":""#
            ),
            "login/code 请求体键序: {}",
            &text[..text.len().min(120)]
        );
        assert!(text.contains("client_public_key_base64"), "带公钥");
        return Some((
            "200 OK",
            vec!["web_session=phone-session-1".to_owned()],
            r#"{"success":true,"data":{"session":"phone-session-1"}}"#.to_owned(),
        ));
    }
    None
}

/// 按路径脚本化响应。
fn scripted(state: &ServerState, path: &str, body: &[u8]) -> (&'static str, Vec<String>, String) {
    scripted_chain(path, body)
        .or_else(|| scripted_login(state, path, body))
        .or_else(|| scripted_phone(path, body))
        .unwrap_or(("404 Not Found", vec![], "{}".to_owned()))
}

async fn serve(
    listener: TcpListener,
    state: Arc<ServerState>,
    log: Arc<std::sync::Mutex<Vec<Seen>>>,
) {
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        let state = Arc::clone(&state);
        let log = Arc::clone(&log);
        tokio::spawn(async move {
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 8192];
            let header_end = loop {
                let Ok(read) = stream.read(&mut chunk).await else {
                    return;
                };
                if read == 0 {
                    return;
                }
                buffer.extend_from_slice(&chunk[..read]);
                if let Some(position) = find_header_end(&buffer) {
                    break position;
                }
            };
            let head = String::from_utf8_lossy(&buffer[..header_end - 4]).into_owned();
            let mut lines = head.split("\r\n");
            let request_line = lines.next().unwrap_or_default().to_owned();
            let mut parts = request_line.split(' ');
            let method = parts.next().unwrap_or_default().to_owned();
            let path = parts.next().unwrap_or_default().to_owned();
            let headers: Vec<(String, String)> = lines
                .filter(|line| !line.is_empty())
                .filter_map(|line| line.split_once(':'))
                .map(|(name, value)| (name.trim().to_lowercase(), value.trim().to_owned()))
                .collect();
            let content_length: usize = headers
                .iter()
                .find(|(name, _)| name == "content-length")
                .and_then(|(_, value)| value.parse().ok())
                .unwrap_or(0);
            let mut body = buffer[header_end..].to_vec();
            while body.len() < content_length {
                let Ok(read) = stream.read(&mut chunk).await else {
                    break;
                };
                body.extend_from_slice(&chunk[..read]);
            }
            log.lock().expect("日志锁").push(Seen {
                method,
                path: path.clone(),
                headers,
            });

            let (status, set_cookies, body_out) = scripted(&state, &path, &body);
            let mut response = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\n");
            for cookie in set_cookies {
                let _ = write!(response, "set-cookie: {cookie}\r\n");
            }
            let _ = write!(
                response,
                "content-length: {}\r\nconnection: close\r\n\r\n",
                body_out.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.write_all(body_out.as_bytes()).await;
            let _ = stream.flush().await;
        });
    }
}

fn endpoints(api_base: &str) -> Endpoints {
    Endpoints {
        web: format!("{api_base}/www"),
        api: format!("{api_base}/edith"),
        security: format!("{api_base}/as"),
        sem: format!("{api_base}/pages"),
        ..Endpoints::default()
    }
}

#[tokio::test]
async fn webprofile_and_qrcode_login_flow() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let mut server_private = [0u8; 32];
    getrandom::fill(&mut server_private).expect("熵源");
    let server_public = ssk::public_key(&server_private);
    let state = Arc::new(ServerState {
        server_private,
        polls: AtomicI64::new(0),
    });
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&state), Arc::clone(&log)));

    let mut client = PcLoginClient::new()
        .expect("客户端")
        .with_endpoints(endpoints(&api_base))
        .with_ssk_server_public(server_public);
    client
        .generate_init_cookies(&FakeWebsectiga)
        .await
        .expect("冷链");

    // §4 webprofile：换 gid、指纹就绪、profile_count 加 1
    let gid = client.ensure_webprofile().await.expect("webprofile");
    assert_eq!(gid, "gid-001");
    assert!(
        client.profile().session.fingerprint_ready,
        "webprofile 后就绪"
    );
    assert_eq!(client.profile().session.profile_count, 1);
    // 幂等：第二次直接返回
    assert_eq!(client.ensure_webprofile().await.expect("幂等"), "gid-001");

    // §5.1 创建二维码
    let qr = client.generate_qrcode().await.expect("创建二维码");
    assert_eq!(qr.qr_id, "qr-1");
    assert_eq!(qr.code, "code-1");
    assert_eq!(qr.qr_url, "https://example/qr");

    // §5.2 轮询：先 0（请扫描），再 2（验证成功）
    let first = client
        .check_qrcode_status(&qr.qr_id, &qr.code)
        .await
        .expect("轮询 1");
    assert_eq!(first.status, 0);
    assert!(!first.done);
    assert_eq!(first.msg, "请扫描二维码");
    let second = client
        .check_qrcode_status(&qr.qr_id, &qr.code)
        .await
        .expect("轮询 2");
    assert!(second.done);
    assert_eq!(second.msg, "验证成功");

    // §5.3 最终登录：GET qrcode/status + 新 X25519 握手
    client
        .login_by_qrcode_status(&qr.qr_id, &qr.code)
        .await
        .expect("最终登录");
    assert_eq!(
        client
            .profile()
            .cookie_map
            .get("web_session")
            .map(String::as_str),
        Some("formal-session-1"),
        "正式会话替换访客会话"
    );
    assert_eq!(
        client
            .profile()
            .cookie_map
            .get("web_session_sec")
            .map(String::as_str),
        Some("formal-secure-1"),
        "保存安全会话 Cookie（数据接口需要）"
    );
    // 正式 SSK 只写登录端 local_storage（带空格的 JSON，不进 profile.local_storage）
    let client_ssk = client
        .local_storage
        .get("webSsk")
        .expect("登录端 webSsk")
        .clone();
    assert!(
        client_ssk.starts_with("{\"xhs-pc-web\": \"") && client_ssk.ends_with("\"}"),
        "带空格 JSON: {client_ssk}"
    );
    assert!(
        client.profile().local_storage.get("webSsk") != Some(&client_ssk),
        "签名态仍用访客 SSK"
    );

    // §5.5 user/me 验收
    let info = client.get_user_info().await.expect("user/me");
    assert!(info.verified(), "guest 为布尔 false");

    // 请求形态断言
    assert_request_shapes(&log);
}

/// 请求形态断言：get-login-mode / user/me / webprofile / qrcode_create。
fn assert_request_shapes(log: &std::sync::Mutex<Vec<Seen>>) {
    let requests = log.lock().expect("日志锁");
    let find = |needle: &str| {
        requests
            .iter()
            .find(|item| item.path.contains(needle))
            .expect(needle)
    };
    // get-login-mode：GET + x-login-mode 空值 + 公钥在查询串 + 签名头齐备
    let qr_status = find("/login/qrcode/status?");
    assert_eq!(qr_status.method, "GET");
    assert!(
        qr_status
            .headers
            .iter()
            .any(|(name, _)| name == "x-login-mode")
    );
    assert!(qr_status.path.contains("client_public_key_base64="));
    assert!(qr_status.path.contains("qr_id=qr-1"));
    assert!(qr_status.headers.iter().any(|(name, _)| name == "x-s"));
    assert!(
        qr_status
            .headers
            .iter()
            .any(|(name, _)| name == "x-b3-traceid"),
        "get-login-mode 带追踪头"
    );
    // user/me：GET + 无 content-type
    let user_me = find("/api/sns/web/v2/user/me");
    assert_eq!(user_me.method, "GET");
    assert!(
        !user_me
            .headers
            .iter()
            .any(|(name, _)| name == "content-type")
    );
    // webprofile：安全域（无追踪头）+ content-type
    let webprofile = find("/api/sec/v1/shield/webprofile");
    assert!(
        !webprofile
            .headers
            .iter()
            .any(|(name, _)| name == "x-xray-traceid"),
        "webprofile 不带追踪头"
    );
    assert!(
        webprofile
            .headers
            .iter()
            .any(|(name, _)| name == "content-type"),
        "webprofile 带 content-type"
    );
    // 二维码创建：显式不带 b1 → x-s-common 里 x8 是 null
    let qr_create = find("/login/qrcode/create");
    let xs_common = qr_create
        .headers
        .iter()
        .find(|(name, _)| name == "x-s-common")
        .map(|(_, value)| value.clone())
        .expect("x-s-common");
    let decoded = decode_xs_common(&xs_common);
    assert!(
        decoded.contains("\"x8\":null"),
        "qrcode_create 的 x8 是 null: {decoded}"
    );
}

/// 手机号登录链路：send_code → check_code → login/code → user/me 验收。
#[tokio::test]
async fn phone_login_flow() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let mut server_private = [0u8; 32];
    getrandom::fill(&mut server_private).expect("熵源");
    let server_public = ssk::public_key(&server_private);
    let state = Arc::new(ServerState {
        server_private,
        polls: AtomicI64::new(0),
    });
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&state), Arc::clone(&log)));

    let mut client = PcLoginClient::new()
        .expect("客户端")
        .with_endpoints(endpoints(&api_base))
        .with_ssk_server_public(server_public);
    client
        .generate_init_cookies(&FakeWebsectiga)
        .await
        .expect("冷链");
    client.ensure_webprofile().await.expect("webprofile");

    let sent = client
        .send_phone_code("13800138000", "86")
        .await
        .expect("发送验证码");
    assert_eq!(sent["success"], true);

    client
        .login_by_phone("13800138000", "123456", "86")
        .await
        .expect("换取会话");
    assert_eq!(
        client
            .profile()
            .cookie_map
            .get("web_session")
            .map(String::as_str),
        Some("phone-session-1"),
        "正式会话写入"
    );
    let info = client.get_user_info().await.expect("user/me");
    assert!(info.verified());
}

/// 把自定义字母表的 `x-s-common` 解码回 JSON 文本（查看用）。
fn decode_xs_common(text: &str) -> String {
    const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let alphabet = &xhsctl_core::sign::encoding::ALPHABET_XS;
    let translated: Vec<u8> = text
        .bytes()
        .map(|byte| {
            if byte == b'=' {
                b'='
            } else {
                let index = alphabet
                    .iter()
                    .position(|candidate| *candidate == byte)
                    .expect("字母表内");
                STD[index]
            }
        })
        .collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(translated)
        .expect("标准 Base64");
    String::from_utf8(bytes).expect("UTF-8")
}

#[tokio::test]
async fn risk_qr_verify_flow() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let mut server_private = [0u8; 32];
    getrandom::fill(&mut server_private).expect("熵源");
    let server_public = ssk::public_key(&server_private);
    let state = Arc::new(ServerState {
        server_private,
        polls: AtomicI64::new(0),
    });
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&state), Arc::clone(&log)));

    let mut client = PcLoginClient::new()
        .expect("客户端")
        .with_endpoints(endpoints(&api_base))
        .with_ssk_server_public(server_public);
    client
        .risk_verify_prepare(
            "a1=abc123def456; web_session=sess-1; loadts=1760000000000",
            &FakeWebsectiga,
        )
        .await
        .expect("安全引导");
    let rid = client
        .risk_qr_init("v-uuid", "124", "461")
        .await
        .expect("qr/init");
    assert_eq!(rid, "rid-1");
    let status = client
        .risk_qr_poll("v-uuid", "124", "461", &rid)
        .await
        .expect("qr/status");
    assert_eq!(status, 4);
    let requests = log.lock().expect("日志锁");
    assert!(
        requests
            .iter()
            .any(|seen| seen.path.ends_with("/api/sec/v1/shield/webprofile"))
    );
    assert!(
        requests
            .iter()
            .any(|seen| seen.path.ends_with("/api/redcaptcha/v2/qr/init"))
    );
}
