//! PC 冷启动链端到端测试：脚本化 HTTP/1.1 mock 服务端跑通 9 步冷链。
//!
//! 覆盖：导航换 `abRequestId` → 本地建档 → honeypot / DS 懒取 / redcaptcha /
//! sem → scripting `getdss()` → sbtsource → seccallback（假 websectiga 运行时）
//! → activate（mock 服务端做真实的 X25519 + AES-256-GCM 握手加密）。
//! 验证签名请求逐字节可被服务端接收、Cookie 按 host 隔离累积、状态写入
//! （tiga / dsllt / webSsk / fingerprint_ready）全部就位。

use std::fmt::Write as _;
use std::sync::Arc;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xhsctl_core::api::{PcLoginClient, PcLoginError, WebsectigaRuntime};
use xhsctl_core::profile::Endpoints;
use xhsctl_core::sign::ssk;

/// 假的 websectiga 运行时：返回固定 64 位十六进制。
struct FakeWebsectiga;

impl WebsectigaRuntime for FakeWebsectiga {
    fn generate(&self, code: &str, _ua: &str, _url: &str) -> Result<String, PcLoginError> {
        assert!(code.len() >= 1000, "程序长度门禁由调用方保证");
        Ok("a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6c7d8e9f0a1b2".to_owned())
    }
}

struct SeenRequest {
    path: String,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
}

/// 按路径返回 canned 响应：`(状态, Set-Cookie 列表, 响应体)`。
fn scripted_response(
    path: &str,
    body: &[u8],
    server_private: [u8; 32],
) -> (&'static str, Vec<String>, String) {
    if path == "/www/" || path == "/www/explore" {
        return (
            "200 OK",
            vec!["abRequestId=nav-ab-001".to_owned()],
            String::new(),
        );
    }
    if path.ends_with("/api/p/pj") {
        return ("200 OK", vec![], String::new());
    }
    if path.ends_with("/api/redcaptcha/v2/getconfig") {
        return ("200 OK", vec![], "{}".to_owned());
    }
    if path.ends_with("/api/sec/v1/ds") || path.starts_with("/as/api/sec/v1/ds?") {
        return (
            "200 OK",
            vec![],
            "var ds=function getdss(){return '1792000000123'};".to_owned(),
        );
    }
    if path.ends_with("/data/sem_sdk") {
        return (
            "200 OK",
            vec!["acw_tc=SemAcw".to_owned()],
            "/* sem */".to_owned(),
        );
    }
    if path.ends_with("/api/sec/v1/sbtsource") {
        return ("200 OK", vec![], "{}".to_owned());
    }
    if path.ends_with("/api/sec/v1/scripting") {
        if body.windows(11).any(|window| window == b"seccallback") {
            let program = "P".repeat(1200);
            return (
                "200 OK",
                vec![],
                format!(
                    r#"{{"success":true,"data":{{"secPoisonId":"SPID-1","data":"{program}"}}}}"#
                ),
            );
        }
        return (
            "200 OK",
            vec![],
            r#"{"success":true,"data":{"data":"function getdss(){return '1792000000999'}"}}"#
                .to_owned(),
        );
    }
    if path.ends_with("/api/sns/web/v1/login/activate") {
        // 解析客户端公钥，做真实的 SSK 握手加密
        let text = String::from_utf8_lossy(body).into_owned();
        let public_b64 = text
            .split("\"client_public_key_base64\":\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap_or_default();
        let client_public: [u8; 32] = base64::engine::general_purpose::STANDARD
            .decode(public_b64)
            .ok()
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .expect("合法公钥");
        let shared = ssk::shared_secret(&server_private, &client_public).expect("共享密钥");
        let cipher = Aes256Gcm::new_from_slice(&shared).expect("密钥长度");
        let mut nonce_bytes = [0u8; 12];
        getrandom::fill(&mut nonce_bytes).expect("熵源");
        let encrypted = cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &[7u8; 32],
                    aad: b"",
                },
            )
            .expect("加密");
        let mut blob = nonce_bytes.to_vec();
        blob.extend(encrypted);
        let ssk_b64 = base64::engine::general_purpose::STANDARD.encode(blob);
        return (
            "200 OK",
            vec![
                "web_session=visitor-session-1".to_owned(),
                "acw_tc=EdithAcw".to_owned(),
            ],
            format!(
                r#"{{"success":true,"data":{{"session":"visitor-session-1","ssk":"{ssk_b64}"}}}}"#
            ),
        );
    }
    ("404 Not Found", vec![], "{}".to_owned())
}

/// 脚本化 mock 服务端：按路径回 canned 响应，记录收到的请求。
async fn serve(
    listener: TcpListener,
    server_private: [u8; 32],
    log: Arc<std::sync::Mutex<Vec<SeenRequest>>>,
) {
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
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
            let path = request_line
                .split(' ')
                .nth(1)
                .unwrap_or_default()
                .to_owned();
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
            log.lock().expect("日志锁").push(SeenRequest {
                path: path.clone(),
                body: body.clone(),
                headers,
            });

            let (status, set_cookies, body_out) = scripted_response(&path, &body, server_private);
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

/// 从 `{"xhs-pc-web":"..."}` 里取值（测试助手）。
fn rest_of(json: &str) -> String {
    json.split("\":\"")
        .nth(1)
        .unwrap_or_default()
        .trim_end_matches("\"}")
        .to_owned()
}

#[tokio::test]
async fn cold_chain_completes_all_nine_steps() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    // mock 服务端的临时 SSK 密钥对
    let mut server_private = [0u8; 32];
    getrandom::fill(&mut server_private).expect("熵源");
    let server_public = ssk::public_key(&server_private);
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, server_private, Arc::clone(&log)));

    let mut client = PcLoginClient::new()
        .expect("客户端")
        .with_endpoints(endpoints(&api_base))
        .with_ssk_server_public(server_public);
    client
        .generate_init_cookies(&FakeWebsectiga)
        .await
        .expect("冷链完成");

    let profile = client.profile();
    // 冷链终态：访客会话、SSK、指纹就绪、tiga/dsllt 写入
    assert_eq!(
        profile.cookie_map.get("web_session").map(String::as_str),
        Some("visitor-session-1")
    );
    let ssk_json = profile.local_storage.get("webSsk").expect("webSsk");
    assert!(ssk_json.contains("\"xhs-pc-web\""));
    let ssk_value = rest_of(ssk_json);
    assert_eq!(ssk_value.len(), 44, "SSK Base64 44 字符: {ssk_value}");
    assert!(profile.session.fingerprint_ready, "activate 后就绪");
    assert!(profile.session.last_tiga_update_time > 0);
    assert_eq!(profile.session.dsllt, profile.session.last_tiga_update_time);
    assert_eq!(
        profile.cookie_map.get("websectiga").map(String::as_str),
        Some("a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6c7d8e9f0a1b2")
    );
    assert_eq!(
        profile.cookie_map.get("sec_poison_id").map(String::as_str),
        Some("SPID-1")
    );
    // dsl 以 scripting 返回的 getdss 为准（覆盖懒取值）
    assert_eq!(profile.dsl, "1792000000999");
    // acw_tc 不进共享 Cookie（host 隔离）
    assert!(profile.cookie_map.get("acw_tc").is_none());

    // 请求序列与头契约
    let requests = log.lock().expect("日志锁");
    let paths: Vec<&str> = requests.iter().map(|item| item.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/www/",
            "/www/explore",
            "/as/api/p/pj",
            "/as/api/sec/v1/ds?appId=xhs-pc-web",
            "/edith/api/redcaptcha/v2/getconfig",
            "/pages/data/sem_sdk",
            "/as/api/sec/v1/scripting",
            "/as/api/sec/v1/sbtsource",
            "/as/api/sec/v1/scripting",
            "/edith/api/sns/web/v1/login/activate",
        ],
        "冷链请求序列"
    );
    // 首次导航不带 Cookie；sem 不带 Cookie
    assert!(!requests[0].headers.iter().any(|(name, _)| name == "cookie"));
    assert!(
        !requests[5].headers.iter().any(|(name, _)| name == "cookie"),
        "sem 无 Cookie"
    );
    // activate 带 Cookie（含 a1）且签名头齐备
    let activate = &requests[9];
    let cookie = activate
        .headers
        .iter()
        .find(|(name, _)| name == "cookie")
        .map(|(_, value)| value.clone())
        .expect("activate 带 Cookie");
    assert!(cookie.contains("a1="), "Cookie 含 a1: {cookie}");
    for name in ["x-s", "x-t", "x-s-common", "x-b3-traceid", "x-xray-traceid"] {
        assert!(
            activate.headers.iter().any(|(key, _)| key == name),
            "activate 缺 {name}"
        );
    }
    // seccallback 请求体带标记
    assert!(
        requests[8]
            .body
            .windows(11)
            .any(|window| window == b"seccallback")
    );
}
