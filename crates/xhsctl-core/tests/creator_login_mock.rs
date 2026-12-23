//! Creator 登录链（12 步安全引导 + CAS 探测 + 二维码 + 验收）的脚本化 mock 测试。
//!
//! 覆盖 `docs/spec/05-login-creator.md`：
//! - §3 步骤 1–11 `prepare_login_session`：导航 → 本地 Cookie → honeypot →
//!   redcaptcha(0201) → DS scripting(0201) → sbtsource(0201) → activate → zones / tgt(0101)；
//! - §3 步骤 12 `complete_security`：seccallback → websectiga（转小写）→ webprofile(gid)；
//! - §5.1/§5.2 二维码创建与轮询；§7 `user/info` 验收；
//! - 各步线上头契约：导航无 Cookie、honeypot/redcaptcha 无 `authorization`、
//!   `user/info` 是 GET 却带 `content-type: application/json;charset=UTF-8`。

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xhsctl_core::api::{CreatorLoginClient, CreatorLoginError, PcLoginError, WebsectigaRuntime};
use xhsctl_core::profile::Endpoints;

struct FakeWebsectiga;

impl WebsectigaRuntime for FakeWebsectiga {
    fn generate(&self, code: &str, _ua: &str, _page_url: &str) -> Result<String, PcLoginError> {
        assert!(code.contains("_dsf"), "JSVMP 程序透传");
        // 大写返回，验证 Creator 侧转小写。
        Ok("A1B2C3D4E5F6A7B8C9D0E1F2A3B4C5D6E7F8A9B0C1D2E3F4A5B6C7D8E9F0A1B2".to_owned())
    }
}

#[derive(Clone)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
}

#[expect(clippy::too_many_lines, reason = "脚本化 mock 覆盖完整 Creator 登录链")]
fn scripted(path: &str, body: &[u8]) -> (&'static str, Vec<String>, String) {
    let text = String::from_utf8_lossy(body).into_owned();
    if path == "/login" {
        return (
            "200 OK",
            vec!["acw_tc=creator-edge-login".to_owned()],
            String::new(),
        );
    }
    if path.ends_with("/api/p/pj") {
        assert_eq!(text, r#"{"callFrom":"ugc"}"#);
        return ("200 OK", vec![], "{}".to_owned());
    }
    if path.ends_with("/api/redcaptcha/v2/getconfig") {
        assert_eq!(text, "{}");
        return ("200 OK", vec![], "{}".to_owned());
    }
    if path.ends_with("/api/sec/v1/scripting") {
        if text.contains("seccallback") {
            assert_eq!(
                text,
                r#"{"callFrom":"creator-platform","callback":"seccallback"}"#
            );
            return (
                "200 OK",
                vec![],
                format!(
                    r#"{{"success":true,"data":{{"secPoisonId":"{}","data":"function _dsf(){{return 1}}"}}}}"#,
                    "S".repeat(36)
                ),
            );
        }
        assert_eq!(
            text,
            r#"{"callFrom":"creator-platform","callback":"","type":"ds","appId":"ugc"}"#
        );
        return (
            "200 OK",
            vec![],
            r#"{"success":true,"data":{"data":"function getdss(){return '1792000000123'}; function _dsf(u, input){ var out=[]; for(var i=0;i<16;i++) out.push(0); return out; }"}}"#
                .to_owned(),
        );
    }
    if path.ends_with("/api/sec/v1/sbtsource") {
        assert_eq!(text, r#"{"callFrom":"creator-platform","appId":"ugc"}"#);
        return ("200 OK", vec![], "{}".to_owned());
    }
    if path.starts_with("/api/cas/customer/web/zones?") {
        assert!(
            path.contains("service=http:%2F%2F127.0.0.1"),
            "zones query: {path}"
        );
        return (
            "200 OK",
            vec![],
            r#"{"success":true,"data":[{"code":"+86","name":"中国大陆"}]}"#.to_owned(),
        );
    }
    if path.ends_with("/api/cas/customer/web/service-ticket") {
        if text.contains("\"type\":\"tgt\"") {
            assert!(
                text.starts_with(r#"{"service":"http://127.0.0.1"#)
                    && text.ends_with(r#"","source":"","type":"tgt"}"#),
                "tgt body: {text}"
            );
            return (
                "200 OK",
                vec![],
                r#"{"success":true,"data":{"ticket":"","type":""}}"#.to_owned(),
            );
        }
        assert!(
            text.starts_with(r#"{"zone":"86","phone":"13800138000","verify_code":"123456","service":"http://127.0.0.1"#)
                && text.ends_with(r#"","source":"","type":"phoneVerifyCode"}"#),
            "phone ticket body: {text}"
        );
        return (
            "200 OK",
            vec![],
            r#"{"success":true,"data":{"type":"at"}}"#.to_owned(),
        );
    }
    if path.ends_with("/api/cas/customer/web/verify-code") {
        assert!(
            text.starts_with(r#"{"service":"http://127.0.0.1"#)
                && text.ends_with(r#"","phone":"13800138000","zone":"86"}"#),
            "verify-code body: {text}"
        );
        return ("200 OK", vec![], r#"{"success":true,"msg":""}"#.to_owned());
    }
    if path == "/publish/publish?source=official" {
        return (
            "302 Found",
            vec![
                "customer-sso-sid=sso-1".to_owned(),
                format!("acw_tc={}", "e".repeat(32)),
            ],
            String::new(),
        );
    }
    if path == "/new/home" {
        return ("200 OK", vec![], String::new());
    }
    if path.ends_with("/api/sec/v1/shield/webprofile") {
        assert!(
            text.starts_with(
                r#"{"platform":"Windows","sdkVersion":"4.3.6","svn":"2","profileData":"#
            ),
            "webprofile body: {}",
            &text[..text.len().min(120)]
        );
        let profile_data = text
            .split("\"profileData\":\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap_or_default();
        assert!(
            (5000..=20000).contains(&profile_data.len()),
            "profileData 长度: {}",
            profile_data.len()
        );
        assert!(
            profile_data
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
            "profileData 小写十六进制"
        );
        return (
            "200 OK",
            vec![
                format!("gid={}", "G".repeat(72)),
                format!("acw_tc={}", "g".repeat(72)),
            ],
            r#"{"success":true,"data":{}}"#.to_owned(),
        );
    }
    if path == "/api/cas/customer/web/qr-code" {
        assert!(
            text.starts_with(r#"{"service":"http://127.0.0.1"#),
            "qr-code body: {text}"
        );
        return (
            "200 OK",
            vec![],
            r#"{"success":true,"data":{"id":"qr-1","url":"https://example/qr","support_qr_code_channel_infos":[{"channel":"app"}]}}"#.to_owned(),
        );
    }
    if path.starts_with("/api/cas/customer/web/qr-code?") {
        assert!(
            path.contains("service=http:%2F%2F127.0.0.1")
                && path.contains("qr_code_id=qr-1")
                && path.ends_with("&source="),
            "qr status path: {path}"
        );
        return (
            "200 OK",
            vec![],
            r#"{"success":true,"data":{"status":1,"ticket":"tgt-ok","type":"at","avatar":"https://example/a.png"}}"#
                .to_owned(),
        );
    }
    if path.ends_with("/api/galaxy/user/info") {
        return (
            "200 OK",
            vec![],
            r#"{"success":true,"data":{"userName":"测试账号","redId":"1"}}"#.to_owned(),
        );
    }
    ("404 Not Found", vec![], "{}".to_owned())
}

async fn serve(listener: TcpListener, log: Arc<Mutex<Vec<Seen>>>) {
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
                body: String::from_utf8_lossy(&body).into_owned(),
            });
            let (status, set_cookies, body_out) = scripted(&path, &body);
            let mut response = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\n");
            if status.starts_with("302") {
                let _ = write!(response, "location: /new/home\r\n");
            }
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
        web: api_base.to_owned(),
        api: api_base.to_owned(),
        search: api_base.to_owned(),
        login: api_base.to_owned(),
        security: api_base.to_owned(),
        captcha: api_base.to_owned(),
        sem: api_base.to_owned(),
        creator_api: api_base.to_owned(),
        ..Endpoints::default()
    }
}

#[tokio::test]
#[expect(clippy::too_many_lines, reason = "端到端断言覆盖 12 步冷链与头契约")]
async fn creator_security_bootstrap_and_qr_login_flow() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut client = CreatorLoginClient::new()
        .expect("客户端")
        .with_endpoints(endpoints(&api_base));

    // 步骤 1–11：准备匿名会话（activate 已执行，tier 切到 0101）。
    let (cookies, probe) = client
        .prepare_login_session(&FakeWebsectiga)
        .await
        .expect("prepare_login_session");
    assert!(!probe.active, "匿名会话没有 ticket");
    assert!(cookies.contains_key("a1"));
    assert!(cookies.contains_key("webId"));
    assert!(cookies.contains_key("loadts"));
    assert!(client.profile().session.security_ready);
    assert_ne!(client.profile().dsl, "");
    assert_ne!(client.profile().ds_program, "");

    // 步骤 12：seccallback → websectiga → webprofile。
    client
        .complete_security(&FakeWebsectiga)
        .await
        .expect("complete_security");
    let profile = client.profile();
    assert_eq!(
        profile.cookies.get("websectiga").map(String::as_str),
        Some("a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6c7d8e9f0a1b2"),
        "Creator websectiga 转小写"
    );
    let sec_poison = "S".repeat(36);
    assert_eq!(
        profile.cookies.get("sec_poison_id").map(String::as_str),
        Some(sec_poison.as_str()),
        "sec_poison_id 写入"
    );
    let expected_gid = "G".repeat(72);
    assert_eq!(
        profile.cookies.get("gid").map(String::as_str),
        Some(expected_gid.as_str())
    );
    assert_eq!(profile.session.profile_count, 1);
    client
        .check_security_cookies()
        .expect("三项安全 Cookie 齐备");

    // 5.1 创建二维码
    let qr = client.generate_qrcode(None).await.expect("创建二维码");
    assert_eq!(qr.qr_id, "qr-1");
    assert_eq!(qr.qr_url, "https://example/qr");
    assert_eq!(qr.support_channels.len(), 1);

    // 5.2 轮询状态
    let status = client.query_qrcode_status(&qr.qr_id).await.expect("轮询");
    assert!(status.success);
    assert_eq!(status.message, "验证成功");
    assert_eq!(status.status, Some(1));
    assert_eq!(status.ticket, "tgt-ok");
    assert_eq!(status.kind, "at");

    // 7 验收
    let info = client.get_user_info().await.expect("user/info");
    assert!(info.success);
    assert_eq!(info.msg, "成功");
    assert_eq!(info.data["userName"], "测试账号");

    // 线上形态断言
    let requests = log.lock().expect("日志锁").clone();
    let login = requests
        .iter()
        .find(|seen| seen.method == "GET" && seen.path == "/login")
        .expect("登录页导航");
    assert!(login.header("cookie").is_none(), "导航不带 Cookie");
    assert_eq!(login.header("sec-fetch-site"), Some("none"));
    assert_eq!(login.header("upgrade-insecure-requests"), Some("1"));
    assert_eq!(login.header("priority"), Some("u=0, i"));

    let honeypot = requests
        .iter()
        .find(|seen| seen.path.ends_with("/api/p/pj"))
        .expect("honeypot");
    assert!(
        honeypot.header("authorization").is_none(),
        "honeypot 无 authorization"
    );
    assert_eq!(
        honeypot.header("origin"),
        Some("https://creator.xiaohongshu.com")
    );
    assert!(honeypot.header("cookie").is_some_and(|c| c.contains("a1=")));

    let redcaptcha = requests
        .iter()
        .find(|seen| seen.path.ends_with("/api/redcaptcha/v2/getconfig"))
        .expect("redcaptcha");
    assert!(
        redcaptcha.header("authorization").is_none(),
        "redcaptcha 无 authorization"
    );
    assert!(redcaptcha.header("x-b3-traceid").is_some());
    assert!(redcaptcha.header("x-xray-traceid").is_some());
    assert_eq!(redcaptcha.header("content-type"), Some("application/json"));

    let ds_scripting = requests
        .iter()
        .find(|seen| {
            seen.path.ends_with("/api/sec/v1/scripting") && seen.body.contains("\"type\":\"ds\"")
        })
        .expect("DS scripting");
    assert!(
        ds_scripting.header("authorization").is_some(),
        "DS scripting 带空 authorization"
    );
    let seccallback = requests
        .iter()
        .find(|seen| {
            seen.path.ends_with("/api/sec/v1/scripting") && seen.body.contains("seccallback")
        })
        .expect("seccallback");
    assert!(
        seccallback.header("x-b3-traceid").is_none(),
        "security 顺序无追踪头"
    );

    let zones = requests
        .iter()
        .find(|seen| seen.path.starts_with("/api/cas/customer/web/zones?"))
        .expect("zones");
    let expected_meta = format!("host={}", address.ip());
    assert_eq!(
        zones.header("x-ratelimit-meta"),
        Some(expected_meta.as_str()),
        "x-ratelimit-meta = host=<creator host>"
    );
    assert_eq!(
        zones.header("origin"),
        Some("https://creator.xiaohongshu.com")
    );
    assert!(
        zones.header("content-type").is_none(),
        "zones 是 GET 无 content-type"
    );

    let user_info = requests
        .iter()
        .find(|seen| seen.path.ends_with("/api/galaxy/user/info"))
        .expect("user/info");
    assert_eq!(
        user_info.header("content-type"),
        Some("application/json;charset=UTF-8"),
        "GET 却带 content-type"
    );
    assert!(user_info.header("origin").is_none(), "user/info 无 origin");
    assert!(user_info.header("x-b3-traceid").is_some());
}

#[tokio::test]
async fn creator_security_gate_error_messages() {
    let mut client = CreatorLoginClient::new().expect("客户端");
    let error = client
        .generate_qrcode(None)
        .await
        .expect_err("缺安全 Cookie 被门禁拦截");
    assert!(
        error.to_string().starts_with(
            "Creator security bootstrap incomplete: websectiga(length=0, expected=64)"
        )
    );
    let error: CreatorLoginError = client.check_security_cookies().unwrap_err();
    assert!(error.to_string().contains("gid(length=0, expected=72)"));
}

#[tokio::test]
async fn creator_phone_login_calls() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut client = CreatorLoginClient::new()
        .expect("客户端")
        .with_endpoints(endpoints(&api_base));
    client
        .prepare_login_session(&FakeWebsectiga)
        .await
        .expect("准备会话");
    client
        .complete_security(&FakeWebsectiga)
        .await
        .expect("安全引导");

    let (sent, message) = client
        .send_phone_code("13800138000", "86")
        .await
        .expect("发送验证码");
    assert!(sent);
    assert_eq!(message, "成功");

    let (logged, message) = client
        .login_by_phone("13800138000", "123456", "86")
        .await
        .expect("校验验证码");
    assert!(logged);
    assert_eq!(message, "成功");

    let info = client.get_user_info().await.expect("user/info");
    assert!(info.success);

    let requests = log.lock().expect("日志锁").clone();
    let verify = requests
        .iter()
        .find(|seen| seen.path.ends_with("/api/cas/customer/web/verify-code"))
        .expect("verify-code 请求");
    assert!(
        verify.header("x-ratelimit-meta").is_some(),
        "cas-post 带限流头"
    );
    assert!(verify.header("authorization").is_some());
    assert!(verify.header("content-type").is_some());
}

#[tokio::test]
async fn creator_publish_navigation_follows_redirect() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut client = CreatorLoginClient::from_cookies("a1=abc; loadts=1760000000000")
        .expect("客户端")
        .with_endpoints(endpoints(&api_base));
    let cookies = client
        .bootstrap_publish_navigation(None)
        .await
        .expect("发布页导航");
    assert_eq!(
        cookies.get("customer-sso-sid").map(String::as_str),
        Some("sso-1"),
        "重定向链上的 Set-Cookie 合并进共享表"
    );
    assert!(
        client
            .cookie_store()
            .host_cookies_snapshot()
            .values()
            .any(|value| value.contains("acw_tc=")),
        "host-only acw_tc 进主机桶"
    );

    let requests = log.lock().expect("日志锁").clone();
    assert_eq!(requests.len(), 2, "跟随一次重定向");
    assert_eq!(requests[0].path, "/publish/publish?source=official");
    assert_eq!(requests[0].header("sec-fetch-site"), Some("same-site"));
    assert!(
        requests[0]
            .header("cookie")
            .is_some_and(|cookie| cookie.contains("a1=abc"))
    );
    assert_eq!(requests[1].path, "/new/home");
}
