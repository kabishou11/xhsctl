//! PC 业务接口 mock 契约测试：`bootstrap`（user/me）、`search_note`。
//!
//! 验证 §2 的 12 步装配在线上请求上的可见形态：头顺序逐项等于顺序表、
//! 缓存头插入位置、RAP 头、Cookie 注入、body 键序与筛选参数。

use std::fmt::Write as _;

use base64::Engine as _;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xhsctl_core::api::{PcApi, PcAuth, PcAuthInput, SearchNoteParams, SignFormat};
use xhsctl_core::http::tables;
use xhsctl_core::policy::RateLimitConfig;
use xhsctl_core::profile::Endpoints;
use xhsctl_core::store::SessionStore;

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

            let (content_type, body_out, set_cookies): (&str, String, Vec<&str>) = if path
                .contains("/api/sec/v1/ds?")
            {
                (
                    "application/javascript",
                    "var ds=function getdss(){return '1792000000123'};".to_owned(),
                    vec![],
                )
            } else if path.ends_with("/api/sns/web/v2/user/me") {
                (
                        "application/json",
                        r#"{"success":true,"msg":"","data":{"user_id":"uid-1","guest":false,"nickname":"测试"}}"#.to_owned(),
                        vec![],
                    )
            } else if path.ends_with("/api/sns/web/v1/search/notes") {
                (
                        "application/json",
                        r#"{"success":true,"msg":"","data":{"items":[{"id":"n1","title":"t"}],"has_more":true}}"#.to_owned(),
                        vec![],
                    )
            } else if path.ends_with("/api/sns/web/v1/system/config") {
                (
                    "application/json",
                    r#"{"success":true,"msg":"ok","data":{}}"#.to_owned(),
                    vec!["acw_tc=NewAcw; Path=/", "webId=wid2; Path=/"],
                )
            } else {
                (
                    "application/json",
                    r#"{"success":true,"msg":"ok","data":{}}"#.to_owned(),
                    vec![],
                )
            };
            let mut response = format!("HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\n");
            for cookie in set_cookies {
                let _ = write!(response, "set-cookie: {cookie}\r\n");
            }
            let _ = write!(
                response,
                "content-length: {}\r\nconnection: close\r\n\r\n",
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
        .find(|item| item.path.ends_with("/api/sns/web/v1/search/notes"))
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

/// 验证 search_note 请求：v1 edith 端点、无 RAP/xy、body 键序与取值。
fn verify_search(search: &Seen) {
    assert_eq!(search.method, "POST");
    assert!(
        search.path.ends_with("/api/sns/web/v1/search/notes"),
        "走 edith v1 搜索端点: {}",
        search.path
    );
    let names: Vec<&str> = search
        .headers
        .iter()
        .filter(|(name, _)| name != "host" && name != "content-length" && name != "connection")
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        names,
        tables::PC_BUSINESS_POST,
        "search_note 线上头序 = PC_BUSINESS_POST（无 RAP）"
    );
    assert!(
        !search
            .headers
            .iter()
            .any(|(name, _)| name == "x-rap-param" || name == "xy-direction"),
        "不发送 RAP/xy-direction"
    );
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
            "filters",
            "geo",
            "image_formats"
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
    assert_eq!(body["filters"].as_array().expect("filters").len(), 5);
    assert!(body.get("session_id").is_none());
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

fn header_names(seen: &Seen) -> Vec<&str> {
    seen.headers
        .iter()
        .filter(|(name, _)| name != "host" && name != "content-length" && name != "connection")
        .map(|(name, _)| name.as_str())
        .collect()
}

#[tokio::test]
async fn more_methods_smoke() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut auth = auth();
    auth.set_user_id("uid-1").expect("user_id");
    // 测试用高突发（避免多次请求触发布令牌桶等待）；
    let mut api = PcApi::new(auth)
        .expect("构造函数")
        .with_endpoints(endpoints(&api_base))
        .with_rate_limit(RateLimitConfig {
            requests_per_second: 100.0,
            burst: 100,
            daily_budget: 800,
            jitter_fraction: 0.0,
        });

    // note_info：xy + RAP → PC_XY_RAP_POST
    api.get_note_info("note-1", "tok-1", "pc_search")
        .await
        .expect("note_info");
    // web_config：空 body POST，无 content-type，缓存头
    api.get_web_config().await.expect("web_config");
    // system_config：回写响应 Cookie
    api.get_system_config().await.expect("system_config");
    assert_eq!(
        api.auth.profile.cookie_map.get("webId").map(String::as_str),
        Some("wid2"),
        "共享 Cookie 回写"
    );
    assert_eq!(
        api.auth
            .cookie_store
            .host_cookies_snapshot()
            .get("127.0.0.1")
            .map(String::as_str),
        Some("acw_tc=NewAcw"),
        "acw_tc 按 source_url 主机归档"
    );
    // user_board：query 逐字
    api.get_user_board("u1", 15, 1).await.expect("board");
    // search_user：嵌套 body
    api.search_user("x", 1).await.expect("search_user");
    // 纯函数：无痕图链接
    assert_eq!(
        xhsctl_core::api::pc::no_water_img_url(
            "https://sns-webpic-qc.xhscdn.com/2024/hash/notes_pre_post/id1!nd"
        ),
        "https://ci.xiaohongshu.com/notes_pre_post/id1?imageView2/format/jpeg"
    );

    let requests = log.lock().expect("日志锁");
    assert_more_methods_shapes(&requests);
}
fn assert_more_methods_shapes(requests: &[Seen]) {
    let find = |needle: &str| {
        requests
            .iter()
            .find(|item| item.path.contains(needle))
            .expect(needle)
    };

    let note = find("/api/sns/web/v1/feed");
    assert_eq!(note.method, "POST");
    assert_eq!(header_names(note), tables::PC_BUSINESS_POST);
    assert!(
        !note
            .headers
            .iter()
            .any(|(name, _)| name == "xy-direction" || name == "x-rap-param"),
        "不发送 xy-direction/x-rap-param"
    );
    let body: serde_json::Value = serde_json::from_slice(&note.body).expect("JSON");
    assert_eq!(body["source_note_id"], "note-1");
    assert_eq!(body["extra"]["need_body_topic"], "1");
    assert_eq!(body["xsec_source"], "pc_search");
    assert_eq!(
        body["image_formats"],
        serde_json::json!(["jpg", "webp", "avif"])
    );

    let web_config = find("/api/sns/web/v1/config");
    assert_eq!(web_config.method, "POST");
    assert!(web_config.body.is_empty(), "空 body");
    let mut expected: Vec<&str> = tables::PC_BUSINESS_POST
        .iter()
        .copied()
        .filter(|name| *name != "content-type")
        .collect();
    let cookie_at = expected.iter().position(|n| *n == "cookie").unwrap();
    expected.insert(cookie_at, "cache-control");
    let priority_at = expected.iter().position(|n| *n == "priority").unwrap();
    expected.insert(priority_at, "pragma");
    expected.dedup();
    assert_eq!(header_names(web_config), expected);
    assert!(
        !web_config
            .headers
            .iter()
            .any(|(name, _)| name == "content-type"),
        "空 body POST 不得带 content-type"
    );

    let board = find("/api/sns/web/v1/board/user");
    assert!(
        board.path.contains("user_id=u1&num=15&page=1"),
        "{}",
        board.path
    );

    let users = find("/web_api/sns/v1/search/user_info");
    let body: serde_json::Value = serde_json::from_slice(&users.body).expect("JSON");
    assert_eq!(body["keyword"], "x");
    assert_eq!(body["page"]["page"], 1);
    assert_eq!(body["page"]["page_size"], 20);
    assert!(body["search_id"].as_str().is_some_and(|v| !v.is_empty()));
}

#[tokio::test]
async fn xyw_sign_format_replaces_xs_only_for_data_paths() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut auth = auth();
    auth.set_user_id("uid-1").expect("user_id");
    let mut api = PcApi::new(auth)
        .expect("构造函数")
        .with_endpoints(endpoints(&api_base))
        .with_rate_limit(RateLimitConfig {
            requests_per_second: 100.0,
            burst: 100,
            daily_budget: 800,
            jitter_fraction: 0.0,
        })
        .with_sign_format(SignFormat::Xyw);

    // 白名单数据接口（otherinfo）：x-s 换成 XYW_
    api.get_user_info("u-target").await.expect("otherinfo");
    // 非白名单接口（user/me）：仍用 XYS_
    api.get_user_me().await.expect("user/me");

    let requests = log.lock().expect("日志锁");
    let otherinfo = requests
        .iter()
        .find(|seen| {
            seen.path
                .starts_with("/edith/api/sns/web/v1/user/otherinfo?")
        })
        .expect("otherinfo 请求");
    let xs = header(otherinfo, "x-s").expect("x-s");
    assert!(xs.starts_with("XYW_"), "应使用 XYW_ 签名: {xs}");
    let encoded = xs.strip_prefix("XYW_").expect("前缀");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded.as_bytes())
        .expect("base64");
    let envelope: serde_json::Value = serde_json::from_slice(&decoded).expect("JSON 信封");
    assert_eq!(envelope["signSvn"], "56");
    assert_eq!(envelope["signType"], "x2");
    assert_eq!(envelope["appId"], "xhs-pc-web");
    assert!(envelope["payload"].as_str().is_some_and(|v| !v.is_empty()));
    assert!(header(otherinfo, "x-s-common").is_some(), "x-s-common 保留");
    assert!(header(otherinfo, "x-t").is_some(), "x-t 保留");

    let user_me = requests
        .iter()
        .find(|seen| seen.path.ends_with("/api/sns/web/v2/user/me"))
        .expect("user/me 请求");
    assert!(
        header(user_me, "x-s")
            .unwrap_or_default()
            .starts_with("XYS_"),
        "非白名单接口保持 XYS_"
    );
}

#[tokio::test]
async fn response_cookies_are_persisted_when_session_path_configured() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let dir = std::env::temp_dir().join(format!("xhsctl-session-test-{}", uuid::Uuid::new_v4()));
    let path = dir.join("session.json");
    let mut auth = auth();
    auth.set_user_id("uid-1").expect("user_id");
    let mut api = PcApi::new(auth)
        .expect("构造函数")
        .with_endpoints(endpoints(&api_base))
        .with_rate_limit(RateLimitConfig {
            requests_per_second: 100.0,
            burst: 100,
            daily_budget: 800,
            jitter_fraction: 0.0,
        })
        .with_session_path(path.clone());

    // mock 的 system/config 响应会 Set-Cookie: acw_tc=NewAcw / webId=wid2
    api.get_system_config().await.expect("system_config");
    let saved = SessionStore::new(path)
        .load()
        .expect("读取会话")
        .expect("已写回");
    assert!(
        saved.cookies.contains("webId=wid2"),
        "响应轮换的共享 Cookie 应写回: {}",
        saved.cookies
    );
    assert!(
        saved
            .host_cookies
            .values()
            .any(|value| value.contains("acw_tc=NewAcw")),
        "host Cookie 应写回: {:?}",
        saved.host_cookies
    );
    assert_eq!(saved.user_id, "uid-1");
}

/// 搜索会话流程的请求序列与条数等价性护栏。
///
/// 钉住「预热 → 正式搜索 → 尾部联想」这条链路，防止后续精简/提速时
/// 悄悄少发或多发请求（少发预热会降低风控通过率，多发会浪费日预算）。
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "一条链路同时覆盖新会话/复用/显式 search_id/换筛选四种路径"
)]
async fn search_flow_request_sequence_is_stable() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut auth = auth();
    auth.set_user_id("uid-1").expect("user_id");
    // 预置 dsl（profile + auth 同步），避免 DS 懒取混进序列断言
    auth.profile.set_dsl("1760000000000;1792000000123");
    auth.dsl.clone_from(&auth.profile.dsl);
    let mut api = PcApi::new(auth)
        .expect("构造函数")
        .with_endpoints(endpoints(&api_base))
        .with_rate_limit(RateLimitConfig {
            requests_per_second: 1000.0,
            burst: 1000,
            daily_budget: 800,
            jitter_fraction: 0.0,
        });

    // ① 新会话：onebox + filter 预热 → search → recommend
    api.search_note(&SearchNoteParams::new("咖啡"))
        .await
        .expect("首次搜索");

    let first: Vec<String> = {
        let requests = log.lock().expect("日志锁");
        requests
            .iter()
            .map(|item| format!("{} {}", item.method, item.path))
            .collect()
    };
    let expected_first = vec![
        "POST /edith/api/sns/web/v1/search/onebox".to_owned(),
        format!(
            "GET /edith/api/sns/web/v1/search/filter?keyword=%E5%92%96%E5%95%A1&search_id={}",
            first_search_id(&first)
        ),
        "POST /edith/api/sns/web/v1/search/notes".to_owned(),
        "GET /edith/api/sns/web/v1/search/recommend?keyword=%E5%92%96%E5%95%A1".to_owned(),
    ];
    assert_eq!(
        first, expected_first,
        "新会话的请求序列或条数漂移（预热 onebox+filter → 搜索 → 联想）"
    );

    // ② 复用会话（同关键词/排序/类型，TTL 内）：不再预热、不再尾部联想
    log.lock().expect("日志锁").clear();
    api.search_note(&SearchNoteParams::new("咖啡"))
        .await
        .expect("复用会话搜索");
    let second: Vec<String> = {
        let requests = log.lock().expect("日志锁");
        requests
            .iter()
            .map(|item| format!("{} {}", item.method, item.path))
            .collect()
    };
    assert_eq!(
        second,
        vec!["POST /edith/api/sns/web/v1/search/notes".to_owned()],
        "复用会话不应再发预热与尾部联想请求"
    );

    // ③ 显式传入 search_id：同样不预热、不联想
    log.lock().expect("日志锁").clear();
    let explicit = SearchNoteParams {
        search_id: Some("sid-explicit"),
        ..SearchNoteParams::new("咖啡")
    };
    api.search_note(&explicit).await.expect("显式 search_id");
    let third: Vec<String> = {
        let requests = log.lock().expect("日志锁");
        requests
            .iter()
            .map(|item| format!("{} {}", item.method, item.path))
            .collect()
    };
    assert_eq!(
        third,
        vec!["POST /edith/api/sns/web/v1/search/notes".to_owned()],
        "显式 search_id 不应触发预热与尾部联想"
    );

    // ④ 显式 search_id 必须原样进入请求体（预热与正式搜索共用同一 search_id）
    {
        let requests = log.lock().expect("日志锁");
        let body = String::from_utf8_lossy(&requests[0].body).into_owned();
        assert!(
            body.contains(r#""search_id":"sid-explicit""#),
            "显式 search_id 未进入请求体: {body}"
        );
    }

    // ⑤ 同一关键词换时间筛选：平台把筛选绑定在 search_id 上，必须开新会话（重新预热并换 search_id）
    log.lock().expect("日志锁").clear();
    let filtered = SearchNoteParams {
        note_time: 1,
        ..SearchNoteParams::new("咖啡")
    };
    api.search_note(&filtered).await.expect("换筛选搜索");
    let fourth: Vec<String> = {
        let requests = log.lock().expect("日志锁");
        requests
            .iter()
            .map(|item| format!("{} {}", item.method, item.path))
            .collect()
    };
    let fresh_sid = first_search_id(&fourth);
    assert_ne!(
        fresh_sid,
        first_search_id(&first),
        "换时间筛选必须换 search_id（否则新筛选会被平台忽略）"
    );
    assert_eq!(fourth[0], "POST /edith/api/sns/web/v1/search/onebox");
    assert!(
        fourth[1].contains(&format!("search_id={fresh_sid}")),
        "预热应与正式搜索共用新的 search_id: {fourth:?}"
    );
    assert_eq!(fourth.len(), 4, "新会话应重新走预热→搜索→联想: {fourth:?}");
    let requests = log.lock().expect("日志锁");
    let body = requests
        .iter()
        .find(|item| item.path.ends_with("/search/notes"))
        .map(|item| String::from_utf8_lossy(&item.body).into_owned())
        .expect("search 请求");
    assert!(body.contains("一天内"), "时间筛选未进入请求体: {body}");
    assert!(
        body.contains(&format!(r#""search_id":"{fresh_sid}""#)),
        "{body}"
    );
}

/// 从首次序列里取出预热 filter 请求带的 `search_id`（用于拼出期望路径）。
fn first_search_id(sequence: &[String]) -> String {
    let filter = sequence
        .iter()
        .find(|entry| entry.contains("/search/filter?"))
        .expect("应有 filter 预热请求");
    filter
        .rsplit_once("search_id=")
        .map(|(_, tail)| tail.to_owned())
        .expect("filter 请求应带 search_id")
}
