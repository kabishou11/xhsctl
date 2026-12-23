//! M0 验证 1：wreq 的 Chrome 模拟能否构建，以及请求头顺序是否原样上线。
//!
//! 起一个本地 TLS + HTTP/2 回显服务端，把收到的请求头按线上顺序返回；
//! 客户端用 wreq-util 的 Chrome146 档案（关闭默认头与重排表）发送三组请求，
//! 逐一比对“发出去的顺序”与“服务端收到的顺序”。

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use wreq::header::{HeaderMap, HeaderName, HeaderValue};
use wreq::redirect::Policy;
use wreq_util::{Emulation, Platform, Profile};

/// 上游业务 GET 的头顺序表，用来检验是否原样上线。
const WIRE_ORDER_GET: &[&str] = &[
    "referer",
    "x-xray-traceid",
    "x-t",
    "x-b3-traceid",
    "x-s-common",
    "user-agent",
    "accept",
    "x-s",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// 上游业务 POST 的头顺序表：`content-type` 插在 `accept` 之后。
const WIRE_ORDER_POST: &[&str] = &[
    "referer",
    "x-xray-traceid",
    "x-t",
    "x-b3-traceid",
    "x-s-common",
    "user-agent",
    "accept",
    "content-type",
    "x-s",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

fn ordered_headers(order: &[&'static str]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for name in order {
        map.append(
            HeaderName::from_static(name),
            HeaderValue::from_str(&format!("v-{name}")).expect("ASCII 取值"),
        );
    }
    map
}

/// 本地 TLS + HTTP/2 回显服务端：按收到顺序返回请求头。
async fn serve(listener: TcpListener, acceptor: tokio_rustls::TlsAcceptor) -> std::io::Result<()> {
    loop {
        let (tcp, _) = listener.accept().await?;
        let acceptor = acceptor.clone();
        tokio::spawn(async move {
            let tls = match acceptor.accept(tcp).await {
                Ok(tls) => tls,
                Err(err) => {
                    eprintln!("[server] tls 握手失败: {err}");
                    return;
                }
            };
            let mut conn = match h2::server::handshake(tls).await {
                Ok(conn) => conn,
                Err(err) => {
                    eprintln!("[server] h2 握手失败: {err}");
                    return;
                }
            };
            while let Some(request) = conn.accept().await {
                let (request, mut respond) = match request {
                    Ok(pair) => pair,
                    Err(err) => {
                        eprintln!("[server] 收请求失败: {err}");
                        break;
                    }
                };
                let method = request.method().to_string();
                let path = request.uri().path().to_string();
                let headers: Vec<(String, String)> = request
                    .headers()
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.to_string(),
                            v.to_str().unwrap_or("<non-utf8>").to_owned(),
                        )
                    })
                    .collect();
                let mut body = Vec::new();
                let mut stream = request.into_body();
                while let Some(chunk) = stream.data().await {
                    match chunk {
                        Ok(bytes) => body.extend_from_slice(&bytes),
                        Err(err) => {
                            eprintln!("[server] 读 body 失败: {err}");
                            break;
                        }
                    }
                }
    let payload = json!({
        "method": method,
        "path": path,
        "headers": headers,
        "body_len": body.len(),
        "body": String::from_utf8_lossy(&body),
    })
    .to_string();
                let head = http::Response::builder()
                    .status(200)
                    .header("content-type", "application/json")
                    .body(())
                    .expect("固定响应头");
                let mut send_stream = match respond.send_response(head, false) {
                    Ok(stream) => stream,
                    Err(err) => {
                        eprintln!("[server] 回响应头失败: {err}");
                        continue;
                    }
                };
                if let Err(err) = send_stream.send_data(payload.into(), true) {
                    eprintln!("[server] 回响应体失败: {err}");
                }
            }
        });
    }
}

fn build_client() -> wreq::Result<wreq::Client> {
    wreq::Client::builder()
        // 只取 TLS / HTTP2 指纹；默认头与重排表一律关掉，请求头 100% 由调用方控制
        .emulation(
            Emulation::builder()
                .profile(Profile::Chrome146)
                .platform(Platform::Windows)
                .http2(true)
                .headers(false)
                .build(),
        )
        .tls_cert_verification(false)
        .tls_verify_hostname(false)
        .no_proxy()
        .redirect(Policy::none())
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .timeout(Duration::from_secs(10))
        .build()
}

/// 比对发出去的头名顺序与服务端收到的顺序，返回是否一致。
fn compare(label: &str, expected: &[&str], received: &[(String, String)]) -> bool {
    let got: Vec<&str> = received.iter().map(|(k, _)| k.as_str()).collect();
    let ok = got == expected;
    println!(
        "{label}: {}",
        if ok { "顺序一致 ✓" } else { "顺序不一致 ✗" }
    );
    if !ok {
        println!("  发出: {expected:?}");
        println!("  收到: {got:?}");
    }
    let expected_set: std::collections::HashSet<&str> = expected.iter().copied().collect();
    let extra: Vec<&str> = got
        .iter()
        .copied()
        .filter(|name| !expected_set.contains(name))
        .collect();
    if !extra.is_empty() {
        println!("  ⚠️ 库自动追加的头: {extra:?}");
    }
    println!("  收到的完整顺序: {got:?}");
    ok
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let t0 = Instant::now();
    let client = build_client()?;
    println!("客户端构建耗时: {:?}", t0.elapsed());

    // 自签名证书 + 仅 ALPN h2
    let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()])?;
    let cert = certified.cert.der().clone();
    let key_der = certified.signing_key.serialize_der();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
        key_der,
    ));
    let mut tls_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)?;
    tls_config.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls_config));

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(serve(listener, acceptor));
    let base = format!("https://127.0.0.1:{port}");

    let mut all_ok = true;

    // 用例 1：业务 GET
    let t1 = Instant::now();
    let resp = client
        .get(format!("{base}/get"))
        .headers(ordered_headers(WIRE_ORDER_GET))
        .send()
        .await?;
    let first_latency = t1.elapsed();
    let value: Value = serde_json::from_slice(&resp.bytes().await?)?;
    all_ok &= compare("用例 1 业务 GET", WIRE_ORDER_GET, &json_headers(&value));

    // 用例 2：空 POST，不带 content-type
    let resp = client
        .post(format!("{base}/empty"))
        .headers(ordered_headers(WIRE_ORDER_GET))
        .send()
        .await?;
    let value: Value = serde_json::from_slice(&resp.bytes().await?)?;
    all_ok &= compare("用例 2 空 POST", WIRE_ORDER_GET, &json_headers(&value));
    println!(
        "  空 POST 的 body_len = {}",
        value["body_len"].as_u64().unwrap_or_default()
    );

    // 用例 3：带 JSON body 的 POST
    let t3 = Instant::now();
    let body = r#"{"keyword":"穿搭","page":1,"page_size":20}"#;
    let resp = client
        .post(format!("{base}/json"))
        .headers(ordered_headers(WIRE_ORDER_POST))
        .body(body.as_bytes().to_vec())
        .send()
        .await?;
    let second_latency = t3.elapsed();
    let value: Value = serde_json::from_slice(&resp.bytes().await?)?;
    all_ok &= compare("用例 3 JSON POST", WIRE_ORDER_POST, &json_headers(&value));
    println!(
        "  body 回显一致: {}",
        if value["body"].as_str() == Some(body) {
            "是 ✓"
        } else {
            "否 ✗"
        }
    );

    println!(
        "首个请求总耗时（含 TLS 握手）: {first_latency:?}；后续请求: {second_latency:?}"
    );

    // 用例 4：真实模拟档案下，显式关闭默认头后是否还有残留
    let resp = client
        .get(format!("{base}/bare"))
        .header("user-agent", "probe-only")
        .send()
        .await?;
    let value: Value = serde_json::from_slice(&resp.bytes().await?)?;
    let received = json_headers(&value);
    let names: Vec<&str> = received.iter().map(|(k, _)| k.as_str()).collect();
    println!("只设一个头时实际发出的头: {names:?}");

    println!(
        "\n结论: {}",
        if all_ok {
            "头顺序原样上线，库未自动追加多余的头"
        } else {
            "存在顺序被改写或多余头，需要处理"
        }
    );
    let _ = tokio::io::stdout()
        .write(format!("二进制路径见 target 目录\n").as_bytes())
        .await?;
    Ok(())
}

fn json_headers(value: &Value) -> Vec<(String, String)> {
    value["headers"]
        .as_array()
        .expect("headers 为数组")
        .iter()
        .map(|pair| {
            let mut it = pair.as_array().expect("键值对").iter();
            (
                it.next().and_then(Value::as_str).unwrap_or_default().to_owned(),
                it.next().and_then(Value::as_str).unwrap_or_default().to_owned(),
            )
        })
        .collect()
}
