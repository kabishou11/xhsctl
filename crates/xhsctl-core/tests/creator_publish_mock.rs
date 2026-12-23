//! Creator 发布链（许可 → 上传 PUT → 话题 → `post_note`）的脚本化 mock 测试。

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xhsctl_core::api::{CreatorApi, CreatorProfile, PostNoteInput};
use xhsctl_core::profile::Endpoints;

const DS_PROGRAM: &str =
    "function _dsf(u, input){ var out=[]; for (var i=0;i<16;i++) out.push(0); return out; }";

#[derive(Clone)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    bytes
}

fn scripted(path: &str, body: &[u8]) -> (&'static str, Vec<String>, Vec<u8>) {
    if path.starts_with("/api/media/v1/upload/creator/permit?") {
        assert_eq!(
            path,
            "/api/media/v1/upload/creator/permit?biz_name=spectrum&scene=image&file_count=1&version=1&source=web"
        );
        return (
            "200 OK",
            vec![],
            br#"{"success":true,"data":{"uploadTempPermits":[{"fileIds":["spectrum/fid-1"],"expireTime":1760000999000,"token":"tok-1"}]}}"#.to_vec(),
        );
    }
    if path == "/spectrum/fid-1" {
        assert!(
            body.starts_with(&[0x89, b'P', b'N', b'G']),
            "上传体是图片字节"
        );
        return ("200 OK", vec![], Vec::new());
    }
    if path == "/web_api/sns/v1/search/topic" {
        let text = String::from_utf8_lossy(body).into_owned();
        assert!(text.contains(r#""keyword":"测试""#), "topic body: {text}");
        return (
            "200 OK",
            vec![],
            r#"{"success":true,"msg":"成功","data":{"topic_info_dtos":[{"id":"t1","link":"l1","name":"测试"}]}}"#
                .as_bytes()
                .to_vec(),
        );
    }
    if path == "/web_api/sns/v2/note" {
        return (
            "200 OK",
            vec![],
            br#"{"result":0,"success":true,"msg":""}"#.to_vec(),
        );
    }
    ("404 Not Found", vec![], b"{}".to_vec())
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
                body: body.clone(),
            });
            let (status, set_cookies, body_out) = scripted(&path, &body);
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
            let _ = stream.write_all(&body_out).await;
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
        upload: api_base.to_owned(),
        ..Endpoints::default()
    }
}

fn ready_profile() -> CreatorProfile {
    let cookie = format!(
        "a1=abc; web_session=ws; gid={}; websectiga={}; sec_poison_id={}; loadts=1760000000000; ets=1760000000000; webBuild=1.26.0; xsecappid=ugc; acw_tc=edge",
        "G".repeat(72),
        "W".repeat(64),
        "S".repeat(36),
    );
    let mut profile = CreatorProfile::new(&cookie).expect("档案");
    DS_PROGRAM.clone_into(&mut profile.ds_program);
    profile
}

#[tokio::test]
#[expect(clippy::too_many_lines, reason = "端到端断言覆盖许可/上传/话题/发布")]
async fn creator_publish_image_flow() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut api = CreatorApi::new(ready_profile()).expect("客户端");
    api.endpoints = endpoints(&api_base);

    let permit = api.get_file_ids("image").await.expect("上传许可");
    assert!(permit.success);
    assert_eq!(permit.msg, "获取fileIds成功");
    assert_ne!(permit.x_t, "");
    assert_eq!(permit.x_t.chars().take(10).collect::<String>().len(), 10);

    let image = png(200, 100);
    let uploaded = api.upload_media(&image, "image").await.expect("上传");
    assert_eq!(uploaded.file_id, "fid-1");
    assert_eq!(uploaded.width, 200);
    assert_eq!(uploaded.height, 100);
    assert_eq!(uploaded.file_size, image.len());

    // 过宽图高度按 2:1 截断（上游只改上报值）
    let wide = png(400, 100);
    // 第一次 permit 已经被消耗；这里只验证解析逻辑走同一上传路径会再次请求许可
    let uploaded_wide = api.upload_media(&wide, "image").await.expect("上传宽图");
    assert_eq!(uploaded_wide.width, 400);
    assert_eq!(uploaded_wide.height, 200);

    let input = PostNoteInput {
        title: "标题".to_owned(),
        desc: "正文".to_owned(),
        privacy_type: 1,
        topics: vec!["测试".to_owned()],
        images: vec![image],
        ..PostNoteInput::default()
    };
    let result = api.post_note(&input).await.expect("发布");
    assert!(result.success);
    assert_eq!(result.msg, "成功");

    let requests = log.lock().expect("日志锁").clone();
    // 许可请求头：签名头齐全、cookie 已按发布顺序重排
    let permit_req = requests
        .iter()
        .find(|seen| {
            seen.path
                .starts_with("/api/media/v1/upload/creator/permit?")
        })
        .expect("许可请求");
    for name in ["x-s", "x-t", "x-s-common", "authorization", "cookie"] {
        assert!(permit_req.header(name).is_some(), "许可请求缺少 {name}");
    }
    let permit_cookie = permit_req.header("cookie").expect("cookie");
    assert!(
        permit_cookie.starts_with("ets=1760000000000; a1=abc"),
        "{permit_cookie}"
    );
    assert!(
        permit_cookie.ends_with("loadts=1760000000000"),
        "{permit_cookie}"
    );
    let acw = permit_cookie.find("acw_tc=edge").expect("acw_tc");
    let tiga = permit_cookie.find("websectiga=").expect("websectiga");
    assert!(acw < tiga, "acw_tc 在 websectiga 之前: {permit_cookie}");

    // PUT 上传：q-sign 头、无 cookie、空值缓存头
    let put = requests
        .iter()
        .find(|seen| seen.method == "PUT" && seen.path == "/spectrum/fid-1")
        .expect("上传 PUT");
    let auth = put.header("authorization").expect("authorization");
    assert!(
        auth.starts_with("q-sign-algorithm=sha1&q-ak=null&q-sign-time="),
        "{auth}"
    );
    assert!(auth.contains("&q-header-list=content-length;host&q-url-param-list=&q-signature="));
    assert_eq!(put.header("x-cos-security-token"), Some("tok-1"));
    assert!(put.header("cookie").is_none(), "上传域不带 Cookie");
    assert_eq!(put.header("cache-control"), Some(""));
    assert_eq!(put.header("content-type"), Some(""));
    assert_eq!(put.header("sec-fetch-site"), Some("same-site"));

    // 发布请求：x-rap-param 在 x-s-common 之后、cookie/accept-encoding 在最后
    let note = requests
        .iter()
        .find(|seen| seen.path == "/web_api/sns/v2/note")
        .expect("发布请求");
    let names: Vec<&str> = note.headers.iter().map(|(name, _)| name.as_str()).collect();
    let rap_pos = names
        .iter()
        .position(|name| *name == "x-rap-param")
        .expect("x-rap-param");
    let common_pos = names
        .iter()
        .position(|name| *name == "x-s-common")
        .expect("x-s-common");
    let cookie_pos = names
        .iter()
        .position(|name| *name == "cookie")
        .expect("cookie");
    let encoding_pos = names
        .iter()
        .position(|name| *name == "accept-encoding")
        .expect("accept-encoding");
    assert!(common_pos < rap_pos && rap_pos < cookie_pos && cookie_pos < encoding_pos);
    assert!(note.header("x-rap-param").expect("rap").starts_with("ByQB"));
    let note_text = note.body_text();
    assert!(
        note_text.starts_with(
            r#"{"common":{"type":"normal","title":"标题","note_id":"","desc":"正文 #测试[话题]# ","source":"#
        ),
        "{note_text}"
    );
    assert!(
        !note_text.contains("\"post_loc\""),
        "未选地点时删除 post_loc"
    );
    assert!(
        note_text.contains(r#""hash_tag":[{"id":"t1","link":"l1","name":"测试","type":"topic"}]"#),
        "{note_text}"
    );
    assert!(
        note_text.contains(r#""desc":"正文 #测试[话题]# ","#),
        "{note_text}"
    );
}

#[tokio::test]
async fn post_note_requires_images() {
    let mut api = CreatorApi::new(ready_profile()).expect("客户端");
    let error = api
        .post_note(&PostNoteInput::default())
        .await
        .expect_err("空图片");
    assert!(error.to_string().contains("image media requires noteInfo"));
}
