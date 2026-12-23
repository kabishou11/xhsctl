//! 传输层集成测试：本地 HTTP/1.1 回显服务端。
//!
//! M0 验证 1 已在 TLS+HTTP/2 上证明 wreq 的头序原样上线（`spikes/http/`）；
//! 这里用更轻的明文 HTTP/1.1 回显服务端覆盖同一断言，加上请求体往返与
//! Set-Cookie 提取，作为常驻回归。

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xhsctl_core::http::client::{WireClient, WireRequest};
use xhsctl_core::http::tables::PC_BUSINESS_POST;
use xhsctl_core::http::{
    ACCEPT_ENCODING, ACCEPT_LANGUAGE_BUSINESS, ACCEPT_XHR, CONTENT_TYPE_PC, PC_ORIGIN, PC_REFERER,
    PRIORITY_XHR, ordered_wire_headers,
};

struct Echo {
    request_line: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
}

/// 收一个请求，回固定响应（带两个 Set-Cookie）。
async fn serve_once(listener: TcpListener) -> std::io::Result<Echo> {
    let (mut stream, _) = listener.accept().await?;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "连接在读到头之前关闭",
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = find_header_end(&buffer) {
            break position;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end - 4]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default().to_owned();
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
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }

    let payload = br#"{"ok":true}"#;
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
         set-cookie: a1=from_server; Path=/\r\n\
         set-cookie: acw_tc=Ac4x; Path=/; domain=.xiaohongshu.com\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(payload).await?;
    stream.flush().await?;
    Ok(Echo {
        request_line,
        headers,
        body,
    })
}

fn business_post_headers() -> Vec<(String, String)> {
    [
        ("x-s", "sig"),
        ("content-type", CONTENT_TYPE_PC),
        ("referer", PC_REFERER),
        ("user-agent", "UA"),
        ("accept", ACCEPT_XHR),
        ("x-t", "1"),
        ("x-s-common", "c"),
        ("x-b3-traceid", "b3"),
        ("x-xray-traceid", "xy"),
        ("accept-language", ACCEPT_LANGUAGE_BUSINESS),
        ("origin", PC_ORIGIN),
        ("priority", PRIORITY_XHR),
        ("sec-fetch-dest", "empty"),
        ("sec-fetch-mode", "cors"),
        ("sec-fetch-site", "same-site"),
    ]
    .iter()
    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
    .collect()
}

/// 传输层自管头（HTTP/1.1 必需或分帧需要），不参与头序契约。
const TRANSPORT_MANAGED: &[&str] = &[
    "host",
    "content-length",
    "connection",
    "transfer-encoding",
    "expect",
];

#[tokio::test]
async fn preserves_header_order_body_and_set_cookies() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地端口");
    let address = listener.local_addr().expect("本地地址");
    let server = tokio::spawn(serve_once(listener));

    let client = WireClient::new("chrome146").expect("档案可用");
    let ordered = ordered_wire_headers(
        &business_post_headers(),
        PC_BUSINESS_POST,
        "a1=x; web_session=s",
        ACCEPT_ENCODING,
        true,
        &[],
    )
    .expect("契约成立");
    let request = WireRequest {
        method: "POST".to_owned(),
        url: format!("http://{address}/api/sns/web/v1/search/notes"),
        headers: ordered,
        body: Some(br#"{"keyword":"rust"}"#.to_vec()),
        timeout: Some(Duration::from_secs(5)),
    };
    let response = client.execute(&request).await.expect("请求成功");

    assert_eq!(response.status, 200);
    assert_eq!(response.body, br#"{"ok":true}"#.to_vec());
    assert_eq!(
        response.set_cookie_pairs(),
        vec![
            ("a1".to_owned(), "from_server".to_owned()),
            ("acw_tc".to_owned(), "Ac4x".to_owned()),
        ]
    );

    let echo = server.await.expect("服务端存活").expect("收到完整请求");
    assert!(
        echo.request_line
            .starts_with("POST /api/sns/web/v1/search/notes HTTP/1.1"),
        "请求行: {}",
        echo.request_line
    );
    assert_eq!(echo.body, br#"{"keyword":"rust"}"#.to_vec());
    let on_wire: Vec<&str> = echo
        .headers
        .iter()
        .filter(|(name, _)| !TRANSPORT_MANAGED.contains(&name.as_str()))
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        on_wire, PC_BUSINESS_POST,
        "头序必须与顺序表逐项一致（cookie 由参数注入）"
    );
    // cookie 头确实带上了注入的值
    let cookie = echo
        .headers
        .iter()
        .find(|(name, _)| name == "cookie")
        .map(|(_, value)| value.clone());
    assert_eq!(cookie.as_deref(), Some("a1=x; web_session=s"));
}

#[tokio::test]
async fn get_without_body_has_no_content_length() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地端口");
    let address = listener.local_addr().expect("本地地址");
    let server = tokio::spawn(serve_once(listener));

    let client = WireClient::new("chrome146").expect("档案可用");
    // GET 表没有 content-type；登录前的请求没有 Cookie，cookie 声明为可选
    let get_headers: Vec<(String, String)> = business_post_headers()
        .into_iter()
        .filter(|(name, _)| name != "content-type")
        .collect();
    let ordered = ordered_wire_headers(
        &get_headers,
        xhsctl_core::http::tables::PC_BUSINESS_GET,
        "",
        ACCEPT_ENCODING,
        true,
        &["cookie"],
    )
    .expect("契约成立");
    let request = WireRequest {
        method: "GET".to_owned(),
        url: format!("http://{address}/api/sns/web/v1/homefeed"),
        headers: ordered,
        body: None,
        timeout: Some(Duration::from_secs(5)),
    };
    let response = client.execute(&request).await.expect("请求成功");
    assert_eq!(response.status, 200);

    let echo = server.await.expect("服务端存活").expect("收到完整请求");
    assert!(
        echo.request_line
            .starts_with("GET /api/sns/web/v1/homefeed")
    );
    assert_eq!(echo.body, [] as [u8; 0]);
    assert!(
        !echo
            .headers
            .iter()
            .any(|(name, _)| name == "content-length"),
        "无请求体的 GET 不应带 content-length"
    );
    assert!(
        !echo.headers.iter().any(|(name, _)| name == "cookie"),
        "空 Cookie 时不应有 cookie 头"
    );
}
