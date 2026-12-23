//! PC 业务接口 mock 契约测试：`bootstrap`（user/me）、`search_note`。
//!
//! 验证 §2 的 12 步装配在线上请求上的可见形态：头顺序逐项等于顺序表、
//! 缓存头插入位置、RAP 头、Cookie 注入、body 键序与筛选参数。

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xhsctl_core::api::{PcApi, PcAuth, PcAuthInput, SearchNoteParams};
use xhsctl_core::http::tables;
use xhsctl_core::profile::Endpoints;

struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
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
                body,
            });

            let (content_type, body_out): (&str, String) = if path.contains("/api/sec/v1/ds?") {
                (
                    "application/javascript",
                    "var ds=function getdss(){return '1792000000123'};".to_owned(),
                )
            } else if path.ends_with("/api/sns/web/v2/user/me") {
                (
                    "application/json",
                    r#"{"success":true,"msg":"","data":{"user_id":"uid-1","guest":false,"nickname":"测试"}}"#.to_owned(),
                )
            } else if path.ends_with("/api/sns/web/v2/search/notes") {
                (
                    "application/json",
                    r#"{"success":true,"msg":"","data":{"items":[{"id":"n1","title":"t"}],"has_more":true}}"#.to_owned(),
                )
            } else {
                (
                    "application/json",
                    r#"{"success":false,"msg":"not found"}"#.to_owned(),
                )
            };
            let mut response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body_out.len()
            );
            response.push_str(&body_out);
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.flush().await;
        });
    }
}

fn endpoints(api_base: &str) -> Endpoints {
    Endpoints {
        api: format!("{api_base}/edith"),
        search: format!("{api_base}/so"),
        security: format!("{api_base}/as"),
        ..Endpoints::default()
    }
}

fn auth() -> PcAuth {
    let input = PcAuthInput {
        cookies: "a1=abc123def; web_session=sess-1; webId=wid; loadts=1760000000000; gid=g1"
            .to_owned(),
        ..PcAuthInput::default()
    };
    PcAuth::new(&input).expect("构造 PcAuth")
}

fn header<'a>(seen: &'a Seen, name: &str) -> Option<&'a str> {
    seen.headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

#[tokio::test]
async fn bootstrap_and_search_note_mock_contract() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut api = PcApi::new(auth())
        .expect("构造函数")
        .with_endpoints(endpoints(&api_base));

    // ---- bootstrap：user/me 取 user_id ----
    api.bootstrap().await.expect("bootstrap");
    assert_eq!(api.auth.user_id, "uid-1");

    // ---- search_note ----
    let result = api
        .search_note(&SearchNoteParams::new("穿搭"))
        .await
        .expect("搜索");
    assert!(result.success);
    assert_eq!(result.data()["items"][0]["id"], "n1");
    assert_eq!(result.data()["has_more"], true);

    let requests = log.lock().expect("日志锁");
    // 1) DSL 懒取（PcAuth 没带 dsl → 第一次签名前 GET DS）
    assert!(
        requests[0]
            .path
            .contains("/as/api/sec/v1/ds?appId=xhs-pc-web"),
        "首请求应为 DS 懒取: {}",
        requests[0].path
    );
    let user_me = requests
        .iter()
        .find(|item| item.path.ends_with("/api/sns/web/v2/user/me"))
        .expect("user/me 请求");
    verify_user_me(user_me);
    let search = requests
        .iter()
        .find(|item| item.path.ends_with("/api/sns/web/v2/search/notes"))
        .expect("search 请求");
    verify_search(search);
}

/// 验证 user/me 请求：头序、缓存头插入位置、业务头与 Cookie。
fn verify_user_me(user_me: &Seen) {
    assert_eq!(user_me.method, "GET");
    let names: Vec<&str> = user_me
        .headers
        .iter()
        .filter(|(name, _)| name != "host" && name != "content-length" && name != "connection")
        .map(|(name, _)| name.as_str())
        .collect();
    let mut expected_me: Vec<&str> = tables::PC_BUSINESS_GET.to_vec();
    let cookie_at = expected_me.iter().position(|n| *n == "cookie").unwrap();
    expected_me.insert(cookie_at, "cache-control");
    let priority_at = expected_me.iter().position(|n| *n == "priority").unwrap();
    expected_me.insert(priority_at, "pragma");
    assert_eq!(names, expected_me, "user/me 线上头序（缓存头插入位置）");
    assert_eq!(header(user_me, "cache-control"), Some("no-cache"));
    assert_eq!(header(user_me, "pragma"), Some("no-cache"));
    assert!(
        header(user_me, "accept-language")
            .is_some_and(|v| v.starts_with("zh-CN,zh;q=0.9,en;q=0.8")),
        "业务长语言表"
    );
    assert!(header(user_me, "x-s").is_some_and(|v| v.starts_with("XYS_")));
    assert!(header(user_me, "x-t").is_some());
    assert!(header(user_me, "x-s-common").is_some());
    let me_cookie = header(user_me, "cookie").expect("user/me 带 cookie");
    assert!(me_cookie.contains("a1=abc123def") && me_cookie.contains("web_session=sess-1"));
    // 业务请求无 client hints
    assert!(
        !user_me
            .headers
            .iter()
            .any(|(name, _)| name.starts_with("sec-ch-ua"))
    );
}

/// 验证 search_note 请求：头序 = PC_RAP_POST、RAP 头、body 键序与取值。
fn verify_search(search: &Seen) {
    assert_eq!(search.method, "POST");
    assert!(search.path.starts_with("/so/"), "走 so 域: {}", search.path);
    let names: Vec<&str> = search
        .headers
        .iter()
        .filter(|(name, _)| name != "host" && name != "content-length" && name != "connection")
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        names,
        tables::PC_RAP_POST,
        "search_note 线上头序 = PC_RAP_POST"
    );
    assert!(header(search, "x-rap-param").is_some_and(|v| !v.is_empty()));
    assert_eq!(
        header(search, "content-type"),
        Some("application/json;charset=UTF-8")
    );
    assert!(
        header(search, "cookie").is_some_and(|v| v.contains("a1=abc123def")),
        "so 主机视角共享 Cookie"
    );
    // body 键序与取值
    let body: serde_json::Value = serde_json::from_slice(&search.body).expect("JSON body");
    let keys: Vec<&str> = body
        .as_object()
        .expect("对象")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "keyword",
            "page",
            "page_size",
            "search_id",
            "sort",
            "note_type",
            "ext_flags",
            "geo",
            "image_formats",
            "session_id"
        ]
    );
    assert_eq!(body["keyword"], "穿搭");
    assert_eq!(body["page"], 1);
    assert_eq!(body["page_size"], 20);
    assert_eq!(body["sort"], "general");
    assert_eq!(body["note_type"], 0);
    assert_eq!(body["geo"], "");
    assert_eq!(
        body["image_formats"],
        serde_json::json!(["jpg", "webp", "avif"])
    );
    assert_eq!(body["session_id"].as_str().map(str::len), Some(36));
    assert_ne!(body["search_id"].as_str().unwrap_or(""), "");
    // 请求体字节 = 签名输入（紧凑 JSON、非 ASCII 原样）
    assert!(
        String::from_utf8_lossy(&search.body).contains("\"keyword\":\"穿搭\""),
        "非 ASCII 不转义"
    );
    // 搜索不得带 xy-direction
    assert!(
        !search
            .headers
            .iter()
            .any(|(name, _)| name == "xy-direction")
    );
}
