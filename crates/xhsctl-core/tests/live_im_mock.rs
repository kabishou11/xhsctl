//! 直播域 / 消息域 HTTP 客户端的脚本化 mock 测试。

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xhsctl_core::api::im::BROWSER_UA;
use xhsctl_core::api::{LiveApi, PcAuth, PcAuthInput};
use xhsctl_core::policy::RateLimitConfig;
use xhsctl_core::profile::Endpoints;

fn fast_rate_limit() -> RateLimitConfig {
    RateLimitConfig {
        requests_per_second: 1000.0,
        burst: 1000,
        daily_budget: 100_000,
        jitter_fraction: 0.0,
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
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn header_names(&self) -> Vec<&str> {
        self.headers
            .iter()
            .map(|(key, _)| key.as_str())
            .filter(|key| *key != "host" && *key != "content-length")
            .collect()
    }
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
}

fn scripted(path: &str, body: &str) -> (&'static str, String) {
    if path == "/api/sns/red/live/web/feed/category?" {
        return ("200 OK", r#"{"ok":1}"#.to_owned());
    }
    if path.starts_with("/api/sns/red/live/web/feed/v1/squarefeed?") {
        return ("200 OK", r#"{"ok":2}"#.to_owned());
    }
    if path.starts_with("/api/sns/red/live/web/v1/room/current_room_info?") {
        return ("200 OK", r#"{"ok":3}"#.to_owned());
    }
    if path == "/api/sns/red/live/web/v1/center/room/join/room" {
        assert!(body.starts_with(
            r#"{"room_id":"123","source":"web_live","pre_source":"pc_web","client_type":1,"app_id":1,"view_session_id":"u1-"#
        ), "join body: {body}");
        return ("200 OK", r#"{"ok":4}"#.to_owned());
    }
    if path.starts_with("/api/im/web/v3/chats?") {
        return ("200 OK", r#"{"chats":[]}"#.to_owned());
    }
    if path == "/api/im/web/v2/messages/read" {
        assert!(
            body.starts_with(
                r#"{"chat_list":[{"chat_id":"c1","read_store_id":1,"unread_count":2,"type":"x","need_rm_offline":false,"extra":9}],"chat_total_unread_count":0,"mute_chat_total_unread_count":0,"stranger_total_unread_count":0}"#
            ),
            "read body: {body}"
        );
        return ("200 OK", r#"{"ok":5}"#.to_owned());
    }
    if path == "/api/sns/web/v1/celestial/lt" {
        return (
            "200 OK",
            r#"{"data":{"aLt":"a1","rLt":"r1","expiredTime":"3600"}}"#.to_owned(),
        );
    }
    ("404 Not Found", "{}".to_owned())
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
            let body_text = String::from_utf8_lossy(&body).into_owned();
            log.lock().expect("日志锁").push(Seen {
                method,
                path: path.clone(),
                headers,
                body: body_text.clone(),
            });
            let (status, body_out) = scripted(&path, &body_text);
            let mut response = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\n");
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

fn test_auth() -> PcAuth {
    let input = PcAuthInput {
        cookies: "a1=abc; web_session=ws; webId=wid; loadts=1760000000000; webBuild=6.57.6"
            .to_owned(),
        dsl: "1792000000000;1792000000123".to_owned(),
        session_storage: IndexMap::from([("XHS_TAB_DEVICE_ID".to_owned(), "dev-1".to_owned())]),
        ..PcAuthInput::default()
    };
    let mut auth = PcAuth::new(&input).expect("auth");
    auth.set_user_id("u1").expect("set_user_id");
    auth
}

fn endpoints(api_base: &str) -> Endpoints {
    Endpoints {
        api: api_base.to_owned(),
        live: api_base.to_owned(),
        security: api_base.to_owned(),
        ..Endpoints::default()
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "端到端断言覆盖直播域头顺序与查询编码"
)]
async fn live_domain_requests_follow_header_contracts() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut api = LiveApi::new(test_auth())
        .expect("客户端")
        .with_rate_limit(fast_rate_limit())
        .with_endpoints(endpoints(&api_base));

    let categories = api.list_categories().await.expect("list_categories");
    assert_eq!(categories["ok"], 1);

    let square = api
        .square_feed(13, "", "", 27, &["jpg", "webp", "avif"])
        .await
        .expect("square_feed");
    assert_eq!(square["ok"], 2);

    let room = api
        .current_room_info("123", None, "web_live", 1)
        .await
        .expect("current_room_info");
    assert_eq!(room["ok"], 3);

    let joined = api
        .join_room("123", None, "h1", "web_live", "pc_web", 1, 1)
        .await
        .expect("join_room");
    assert_eq!(joined["ok"], 4);

    let requests = log.lock().expect("日志锁").clone();
    let category = requests
        .iter()
        .find(|seen| seen.path == "/api/sns/red/live/web/feed/category?")
        .expect("category 请求");
    assert_eq!(
        category.header_names(),
        vec![
            "referer",
            "xy-common-params",
            "x-t",
            "x-s-common",
            "accept",
            "x-s",
            "user-agent",
            "accept-encoding",
            "accept-language",
            "cookie",
            "origin",
            "priority",
            "sec-fetch-dest",
            "sec-fetch-mode",
            "sec-fetch-site",
        ],
        "直播 GET 头顺序（无 trace、accept 在 user-agent 前）"
    );
    assert_eq!(category.method, "GET");
    assert_eq!(category.header("xy-common-params"), Some("platform=web"));
    assert_eq!(
        category.header("referer"),
        Some("https://www.xiaohongshu.com/")
    );
    assert_eq!(category.header("user-agent"), Some(BROWSER_UA));
    assert!(
        category.header("x-b3-traceid").is_none(),
        "直播域不发 trace 头"
    );
    assert!(category.header("sec-ch-ua").is_none());

    let square_request = requests
        .iter()
        .find(|seen| {
            seen.path
                .starts_with("/api/sns/red/live/web/feed/v1/squarefeed?")
        })
        .expect("square 请求");
    assert_eq!(
        square_request.path,
        "/api/sns/red/live/web/feed/v1/squarefeed?source=13&category=&pre_source=&extra_info=%7B%22image_formats%22:%5B%22jpg%22,%22webp%22,%22avif%22%5D%7D&size=27",
        "square_feed 查询串编码（: 与 , 保留）"
    );

    let room_request = requests
        .iter()
        .find(|seen| {
            seen.path
                .starts_with("/api/sns/red/live/web/v1/room/current_room_info?")
        })
        .expect("room 请求");
    assert_eq!(
        room_request.path,
        "/api/sns/red/live/web/v1/room/current_room_info?room_id=123&request_user_id=u1&source=web_live&client_type=1"
    );
    assert_eq!(room_request.header("x-ratelimit-meta"), Some("roomId=123"));
    let names = room_request.header_names();
    let rate = names
        .iter()
        .position(|n| *n == "x-ratelimit-meta")
        .expect("rate");
    let accept = names.iter().position(|n| *n == "accept").expect("accept");
    assert!(rate < accept, "x-ratelimit-meta 在 accept 之前: {names:?}");

    let join = requests
        .iter()
        .find(|seen| seen.path == "/api/sns/red/live/web/v1/center/room/join/room")
        .expect("join 请求");
    assert_eq!(join.method, "POST");
    assert!(
        join.body
            .starts_with(r#"{"room_id":"123","source":"web_live","pre_source":"pc_web""#),
        "{}",
        join.body
    );
    assert_eq!(
        join.header("x-ratelimit-meta"),
        Some("roomId=123&hostId=h1")
    );
    assert_eq!(
        join.header("content-type"),
        Some("application/json;charset=UTF-8")
    );
}

#[tokio::test]
async fn message_domain_and_celestial_token() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut api = LiveApi::new(test_auth())
        .expect("客户端")
        .with_rate_limit(fast_rate_limit())
        .with_endpoints(endpoints(&api_base));

    let chats = api.get_chats(100, true, 0, "pc").await.expect("get_chats");
    assert_eq!(chats["chats"], json!([]));

    let read = api
        .mark_messages_read(
            &[json!({
                "extra": 9,
                "need_rm_offline": false,
                "type": "x",
                "unread_count": 2,
                "read_store_id": 1,
                "chat_id": "c1",
            })],
            0,
            0,
            0,
        )
        .await
        .expect("mark_messages_read");
    assert_eq!(read["ok"], 5);

    let lt = api.get_celestial_lt().await.expect("get_celestial_lt");
    assert_eq!(lt["data"]["aLt"], "a1");
    let token = api
        .auth()
        .profile
        .local_storage
        .get("RWP_LOGIN_TOKEN")
        .expect("RWP_LOGIN_TOKEN");
    assert!(
        token.starts_with(r#"{"aLt":"a1","rLt":"r1","expiredAt":"#),
        "{token}"
    );
    assert!(token.ends_with(r#","uid":"u1"}"#), "{token}");

    let requests = log.lock().expect("日志锁").clone();
    let chats_request = requests
        .iter()
        .find(|seen| seen.path.starts_with("/api/im/web/v3/chats?"))
        .expect("chats 请求");
    assert_eq!(
        chats_request.path,
        "/api/im/web/v3/chats?limit=100&complete=true&page=0&source=pc"
    );
    assert!(chats_request.header("x-b3-traceid").is_some());
    assert!(chats_request.header("x-xray-traceid").is_some());
    assert!(chats_request.header("sec-ch-ua").is_none());
    assert_eq!(
        chats_request.header("referer"),
        Some("https://www.xiaohongshu.com/")
    );

    let read_request = requests
        .iter()
        .find(|seen| seen.path == "/api/im/web/v2/messages/read")
        .expect("read 请求");
    assert_eq!(
        read_request.header("content-type"),
        Some("application/json; charset=UTF-8")
    );

    let lt_request = requests
        .iter()
        .find(|seen| seen.path == "/api/sns/web/v1/celestial/lt")
        .expect("celestial 请求");
    assert_eq!(lt_request.header("c_device_id"), Some("dev-1"));
    let names = lt_request.header_names();
    let xray = names
        .iter()
        .position(|n| *n == "x-xray-traceid")
        .expect("xray");
    let cdev = names
        .iter()
        .position(|n| *n == "c_device_id")
        .expect("cdev");
    let xt = names.iter().position(|n| *n == "x-t").expect("x-t");
    assert!(
        xray < cdev && cdev < xt,
        "c_device_id 在 x-xray-traceid 与 x-t 之间"
    );
}
