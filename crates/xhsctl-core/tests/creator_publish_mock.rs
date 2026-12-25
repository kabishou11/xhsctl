//! Creator 发布链（许可 → 上传 PUT → 话题 → `post_note`）的脚本化 mock 测试。

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xhsctl_core::api::{CreatorApi, CreatorProfile, PostNoteInput};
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

#[expect(
    clippy::too_many_lines,
    reason = "脚本化 mock 响应包含发布与 Creator 数据中心接口"
)]
fn scripted(path: &str, body: &[u8]) -> (&'static str, Vec<String>, Vec<u8>) {
    if path.starts_with("/api/media/v1/upload/creator/permit?") {
        if path.contains("scene=video") {
            assert_eq!(
                path,
                "/api/media/v1/upload/creator/permit?biz_name=spectrum&scene=video&file_count=1&version=1&source=web"
            );
            return (
                "200 OK",
                vec![],
                br#"{"success":true,"data":{"uploadTempPermits":[{"fileIds":["spectrum/vid-1"],"expireTime":1760000999000,"token":"tok-v"}]}}"#.to_vec(),
            );
        }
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
            body.starts_with(&[0x89, b'P', b'N', b'G']) || body.starts_with(&[0xFF, 0xD8]),
            "上传体是 PNG 或 JPEG 字节"
        );
        return ("200 OK", vec![], Vec::new());
    }
    if path == "/spectrum/vid-1" {
        assert!(body.starts_with(b"\0\0\0"), "上传体是 MP4 字节");
        return ("200 OK", vec![], Vec::new());
    }
    if path.starts_with("/web_api/sns/capa/postgw/query_transcode?") {
        assert_eq!(
            path,
            "/web_api/sns/capa/postgw/query_transcode?video_id=vid-123&need_transcode=false&resource_type=0"
        );
        return (
            "200 OK",
            vec![],
            br#"{"success":true,"data":{"status":2}}"#.to_vec(),
        );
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
    if path.starts_with("/api/galaxy/v2/creator/note/user/posted?") {
        let payload = if path.ends_with("&page=0") {
            r#"{"success":true,"msg":"成功","data":{"notes":[{"id":"n1","display_title":"第一篇","likes":3}],"page":1}}"#
        } else {
            r#"{"success":true,"msg":"成功","data":{"notes":[{"id":"n2","display_title":"第二篇","likes":5}],"page":-1}}"#
        };
        return ("200 OK", vec![], payload.as_bytes().to_vec());
    }
    if path == "/api/galaxy/creator/home/personal_info" {
        return (
            "200 OK",
            vec![],
            r#"{"code":0,"data":{"name":"测试创作者","red_num":"123456","fans_count":1200,"follow_count":88,"faved_count":9000,"personal_desc":"简介一\n简介二","grow_info":{"level":4,"fans_count":1200,"max_fans_count":5000}}}"#.as_bytes().to_vec(),
        );
    }
    if path == "/api/galaxy/v2/creator/datacenter/account/base" {
        return (
            "200 OK",
            vec![],
            r#"{"code":0,"data":{"set_seven":{"view_count":70,"view_list":[{"count":1},{"count":2}],"impl_count":900,"impl_count_list":[{"count":40},{"count":50}],"cover_click_rate":17.0,"cover_click_rate_list":[{"count":16,"count_with_double":17.2}],"avg_view_time":39.8,"avg_view_time_list":[{"count":38,"count_with_double":39.8}],"video_full_view_rate":8.2,"video_full_view_rate_list":[{"count":8,"count_with_double":8.2}],"home_view_count":3,"home_view_list":[{"count":3}],"like_count":5,"like_list":[{"count":5}],"collect_count":6,"collect_list":[{"count":6}],"comment_count":7,"comment_list":[{"count":7}],"share_count":8,"share_list":[{"count":8}],"rise_fans_count":2,"rise_fans_list":[{"count":2}],"net_rise_fans_count":1,"net_rise_fans_count_list":[{"count":1}],"loss_fans_count":1,"loss_fans_count_list":[{"count":1}],"publish_note_num":4,"publish_note_num_list":[{"count":4}]},"set_thirty":{"view_count":300,"view_list":[{"count":10}]}}}"#.as_bytes().to_vec(),
        );
    }
    if path.starts_with("/api/galaxy/creator/datacenter/note/analyze/list?") {
        assert!(
            path.contains("type=0&page_size=10&page_num=1"),
            "analyze list query: {path}"
        );
        return (
            "200 OK",
            vec![],
            r#"{"code":0,"data":{"total":2,"note_infos":[{"id":"aaaaaaaaaaaaaaaaaaaaaaaa","title":"第一篇","post_time":1767225600000,"read_count":1200,"like_count":30,"fav_count":20,"comment_count":5,"share_count":4,"imp_count":9000,"increase_fans_count":7,"view_time_avg":12.5,"coverClickRate":18.2,"cover_url":"https://sns-img.example/a.jpg"},{"id":"bbbbbbbbbbbbbbbbbbbbbbbb","title":"第二篇","post_time":1767225600000,"read_count":300,"like_count":3,"fav_count":2,"comment_count":1,"share_count":0,"imp_count":900,"increase_fans_count":1,"view_time_avg":8.0,"coverClickRate":12.0,"cover_url":"https://sns-img.example/b.jpg"}]}}"#.as_bytes().to_vec(),
        );
    }
    if path.starts_with("/api/galaxy/creator/datacenter/note/base?note_id=") {
        let id = if path.contains("cccccccccccccccccccccccc") {
            "aaaaaaaaaaaaaaaaaaaaaaaa".to_owned()
        } else {
            path.split("note_id=")
                .nth(1)
                .unwrap_or_default()
                .split('&')
                .next()
                .unwrap_or_default()
                .to_owned()
        };
        let payload = format!(
            r#"{{"code":0,"data":{{"full_view_rate":8.2,"full_view_rate_with_fans":9.5,"exit_view2s_rate":27.1,"play60s_count":41163,"interaction_rate":3.1,"note_info":{{"id":"{id}","title":"示例笔记","type":"video","cover_url":"https://sns-img.example/a.jpg","post_time":1767225600000}},"hour":{{"view_list":[{{"date":1700000000000,"count":54}}]}},"day":{{"view_list":[{{"date":1700000000000,"count":307}}]}}}}}}"#
        );
        return ("200 OK", vec![], payload.into_bytes());
    }
    if path.starts_with("/api/galaxy/creator/datacenter/note/analyze/audience/trend?note_id=") {
        return (
            "200 OK",
            vec![],
            r#"{"code":0,"data":{"no_data":false}}"#.as_bytes().to_vec(),
        );
    }
    if path.starts_with("/api/galaxy/creator/datacenter/note/audience/source/detail?note_id=") {
        return (
            "200 OK",
            vec![],
            r#"{"code":0,"data":{"gender":[{"title":"男性","value":82}],"age":[{"title":"25-34","value":55}],"city":[{"title":"上海","value":8}],"interest":[{"title":"二次元","value":13}]}}"#.as_bytes().to_vec(),
        );
    }
    if path.starts_with("/api/galaxy/creator/datacenter/note/audience/source?note_id=") {
        return (
            "200 OK",
            vec![],
            r#"{"code":0,"data":{"source":[{"title":"首页推荐","value_with_double":89.9,"info":{"imp_count":1469,"view_count":276,"interaction_count":15}}]}}"#.as_bytes().to_vec(),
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
            if path == "/spectrum/vid-1" {
                let _ = write!(response, "x-ros-video-id: vid-123\r\n");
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

    let mut api = CreatorApi::new(ready_profile())
        .expect("客户端")
        .with_rate_limit(fast_rate_limit());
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
    let mut api = CreatorApi::new(ready_profile())
        .expect("客户端")
        .with_rate_limit(fast_rate_limit());
    let error = api
        .post_note(&PostNoteInput::default())
        .await
        .expect_err("空图片");
    assert!(error.to_string().contains("image media requires noteInfo"));
}

fn mp4_box(kind: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(
        &u32::try_from(8 + payload.len())
            .expect("size")
            .to_be_bytes(),
    );
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn full_box(payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 4];
    out.extend_from_slice(payload);
    out
}

fn split_annexb(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut nals = Vec::new();
    let mut index = 0usize;
    let mut current_start = None;
    while index + 3 < bytes.len() {
        let is_start3 = bytes[index..].starts_with(&[0, 0, 1]);
        let is_start4 = bytes[index..].starts_with(&[0, 0, 0, 1]);
        if is_start4 || is_start3 {
            let code_len = if is_start4 { 4 } else { 3 };
            if let Some(start) = current_start {
                nals.push(bytes[start..index].to_vec());
            }
            index += code_len;
            current_start = Some(index);
        } else {
            index += 1;
        }
    }
    if let Some(start) = current_start {
        nals.push(bytes[start..].to_vec());
    }
    nals
}

/// 用 OpenH264 编码一帧并封装为最小可解析 MP4（H.264/AVC）。
#[allow(clippy::similar_names)]
fn tiny_h264_mp4(width: u32, height: u32) -> Vec<u8> {
    use openh264::encoder::Encoder;
    use openh264::formats::YUVBuffer;

    let mut encoder = Encoder::new().expect("encoder");
    let yuv = YUVBuffer::new(width as usize, height as usize);
    let bitstream = encoder.encode(&yuv).expect("encode");
    let annexb = bitstream.to_vec();
    let nals = split_annexb(&annexb);
    let sps = nals.iter().find(|nal| nal[0] & 0x1f == 7).expect("SPS");
    let pps = nals.iter().find(|nal| nal[0] & 0x1f == 8).expect("PPS");
    let idr = nals
        .iter()
        .find(|nal| nal[0] & 0x1f == 5 || nal[0] & 0x1f == 1)
        .expect("frame");

    let mut avcc_payload = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE0 | 1];
    avcc_payload.extend_from_slice(&u16::try_from(sps.len()).expect("sps").to_be_bytes());
    avcc_payload.extend_from_slice(sps);
    avcc_payload.push(1);
    avcc_payload.extend_from_slice(&u16::try_from(pps.len()).expect("pps").to_be_bytes());
    avcc_payload.extend_from_slice(pps);
    let avcc = mp4_box(b"avcC", &avcc_payload);

    let mut sample = u32::try_from(idr.len())
        .expect("len")
        .to_be_bytes()
        .to_vec();
    sample.extend_from_slice(idr);

    let mut avc1_payload = vec![0u8; 24];
    avc1_payload.extend_from_slice(&u16::try_from(width).expect("w").to_be_bytes());
    avc1_payload.extend_from_slice(&u16::try_from(height).expect("h").to_be_bytes());
    avc1_payload.extend_from_slice(&[0u8; 50]);
    avc1_payload.extend_from_slice(&avcc);
    let avc1 = mp4_box(b"avc1", &avc1_payload);

    let mut stsd_payload = full_box(&1u32.to_be_bytes());
    stsd_payload.extend_from_slice(&avc1);
    let stsd = mp4_box(b"stsd", &stsd_payload);

    let mut stts_payload = full_box(&1u32.to_be_bytes());
    stts_payload.extend_from_slice(&1u32.to_be_bytes());
    stts_payload.extend_from_slice(&1000u32.to_be_bytes());
    let stts = mp4_box(b"stts", &stts_payload);

    let mut stsc_payload = full_box(&1u32.to_be_bytes());
    stsc_payload.extend_from_slice(&1u32.to_be_bytes());
    stsc_payload.extend_from_slice(&1u32.to_be_bytes());
    stsc_payload.extend_from_slice(&1u32.to_be_bytes());
    let stsc = mp4_box(b"stsc", &stsc_payload);

    let mut stsz_payload = full_box(&0u32.to_be_bytes());
    stsz_payload.extend_from_slice(&1u32.to_be_bytes());
    stsz_payload.extend_from_slice(&u32::try_from(sample.len()).expect("size").to_be_bytes());
    let stsz = mp4_box(b"stsz", &stsz_payload);

    let ftyp = mp4_box(b"ftyp", b"isom\0\0\0\x00isom");
    let offset = ftyp.len() + 8;
    let mut stco_payload = full_box(&1u32.to_be_bytes());
    stco_payload.extend_from_slice(&u32::try_from(offset).expect("offset").to_be_bytes());
    let stco = mp4_box(b"stco", &stco_payload);

    let mut stbl_payload = Vec::new();
    stbl_payload.extend_from_slice(&stsd);
    stbl_payload.extend_from_slice(&stts);
    stbl_payload.extend_from_slice(&stsc);
    stbl_payload.extend_from_slice(&stsz);
    stbl_payload.extend_from_slice(&stco);
    let minf = mp4_box(b"minf", &mp4_box(b"stbl", &stbl_payload));

    let mut mdhd_payload = full_box(&[0u8; 8]);
    mdhd_payload.extend_from_slice(&30000u32.to_be_bytes());
    mdhd_payload.extend_from_slice(&1000u32.to_be_bytes());
    mdhd_payload.extend_from_slice(&[0u8; 4]);
    let mdhd = mp4_box(b"mdhd", &mdhd_payload);

    let mut hdlr_payload = full_box(&[0u8; 4]);
    hdlr_payload.extend_from_slice(b"vide");
    hdlr_payload.extend_from_slice(&[0u8; 13]);
    let hdlr = mp4_box(b"hdlr", &hdlr_payload);

    let mut mdia_payload = Vec::new();
    mdia_payload.extend_from_slice(&mdhd);
    mdia_payload.extend_from_slice(&hdlr);
    mdia_payload.extend_from_slice(&minf);
    let mdia = mp4_box(b"mdia", &mdia_payload);

    let mut tkhd_payload = vec![0u8; 76];
    tkhd_payload.extend_from_slice(&(width << 16).to_be_bytes());
    tkhd_payload.extend_from_slice(&(height << 16).to_be_bytes());
    let tkhd = mp4_box(b"tkhd", &tkhd_payload);

    let mut trak_payload = Vec::new();
    trak_payload.extend_from_slice(&tkhd);
    trak_payload.extend_from_slice(&mdia);
    let moov = mp4_box(b"moov", &mp4_box(b"trak", &trak_payload));

    let mdat = mp4_box(b"mdat", &sample);
    let mut out = Vec::new();
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&mdat);
    out.extend_from_slice(&moov);
    out
}

#[tokio::test]
async fn creator_publish_video_flow() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut api = CreatorApi::new(ready_profile())
        .expect("客户端")
        .with_rate_limit(fast_rate_limit());
    api.endpoints = endpoints(&api_base);

    let video = tiny_h264_mp4(64, 48);
    let input = PostNoteInput {
        title: "视频标题".to_owned(),
        desc: "视频正文".to_owned(),
        privacy_type: 0,
        media_type: "video".to_owned(),
        video: Some(video),
        ..PostNoteInput::default()
    };
    let result = api.post_note(&input).await.expect("视频发布");
    assert!(result.success);
    assert_eq!(result.msg, "成功");

    let requests = log.lock().expect("日志锁").clone();
    let video_put = requests
        .iter()
        .find(|seen| seen.path == "/spectrum/vid-1")
        .expect("视频上传 PUT");
    assert_eq!(video_put.method, "PUT");
    assert!(
        video_put
            .header("authorization")
            .is_some_and(|value| value.contains("q-sign-algorithm=sha1"))
    );
    let cover_put = requests
        .iter()
        .filter(|seen| seen.path == "/spectrum/fid-1")
        .find(|seen| seen.body.starts_with(&[0xFF, 0xD8]))
        .expect("封面 JPEG 上传");
    assert_eq!(cover_put.method, "PUT");
    let transcode = requests
        .iter()
        .find(|seen| seen.path.contains("/query_transcode?"))
        .expect("转码查询");
    assert_eq!(transcode.method, "GET");

    let note = requests
        .iter()
        .find(|seen| seen.path == "/web_api/sns/v2/note")
        .expect("发布请求");
    let text = String::from_utf8_lossy(&note.body).into_owned();
    assert!(
        text.starts_with(
            r#"{"common":{"type":"video","title":"视频标题","note_id":"","desc":"视频正文","#
        ),
        "{text}"
    );
    assert!(!text.contains("\"post_loc\""), "未选地点时删除 post_loc");
    assert!(
        text.contains(r#""business_binds":"{\"version\":1,\"noteId\":0,\"bizType\":0,\"noteOrderBind\":{},\"notePostTiming\":{},\"noteCollectionBind\":{\"id\":\"\"},\"noteSketchCollectionBind\":{\"id\":\"\"},\"noteCopyBind\":{\"copyable\":true},"#),
        "{text}"
    );
    assert!(text.contains(r#""image_info":null,"video_info":{"fileid":"spectrum/vid-1","file_id":"spectrum/vid-1","format_width":64,"format_height":48,"video_preview_type":"","composite_metadata":{"video":{"bitrate":null,"colour_primaries":"BT.709","duration":33,"format":"AVC","frame_rate":30.0,"height":48,"matrix_coefficients":"BT.709","rotation":0,"transfer_characteristics":"BT.709","width":64},"audio":{"bitrate":null,"channels":2,"duration":33,"format":"AAC","sampling_rate":48000}}"#), "{text}");
    assert!(text.contains(r#""cover":{"fileid":"spectrum/fid-1","file_id":"spectrum/fid-1","height":48,"width":64,"frame":{"ts":0,"is_user_select":false,"is_upload":false},"stickers":{"version":2,"neptune":[]},"fonts":[],"extra_info_json":"{\"cover_recommend\":{\"isUseRecommend\":false,\"isAiCover\":false}}"}"#), "{text}");
    assert!(text.contains(r#""segments":{"count":1,"need_slice":false,"items":[{"mute":0,"speed":1,"start":0,"duration":0.033,"transcoded":0,"media_source":1,"original_metadata":{"video":{"bitrate":null,"colour_primaries":"BT.709","duration":33,"format":"AVC","frame_rate":30.0,"height":48,"matrix_coefficients":"BT.709","rotation":0,"transfer_characteristics":"BT.709","width":64},"audio":{"bitrate":null,"channels":2,"duration":33,"format":"AAC","sampling_rate":48000}}}]}"#), "{text}");
    assert!(
        text.ends_with(r#""entrance":"web","pk_cover_biz_relations":[]}}"#),
        "{text}"
    );
}

#[tokio::test]
async fn post_note_with_uploads_skips_upload_and_submits() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut api = CreatorApi::new(ready_profile())
        .expect("客户端")
        .with_rate_limit(fast_rate_limit());
    api.endpoints = endpoints(&api_base);

    let uploads = vec![xhsctl_core::api::UploadMediaResult {
        file_id: "fid-1".to_owned(),
        width: 200,
        height: 100,
        file_size: 1234,
        mime_type: "image/png".to_owned(),
        video_id: None,
    }];
    let input = PostNoteInput {
        title: "重试标题".to_owned(),
        desc: "重试正文".to_owned(),
        topics: vec!["测试".to_owned()],
        privacy_type: 0,
        media_type: "image".to_owned(),
        ..PostNoteInput::default()
    };
    let result = api
        .post_note_with_uploads(&input, &uploads, None)
        .await
        .expect("提交");
    assert!(result.success);
    assert_eq!(api.last_upload_results.len(), 1, "保留上传产物供再次重试");

    let requests = log.lock().expect("日志锁").clone();
    assert!(
        requests.iter().all(|request| !request
            .path
            .contains("/api/media/v1/upload/creator/permit?")),
        "重试不应重新申请上传许可"
    );
    assert!(
        requests
            .iter()
            .all(|request| !request.path.starts_with("/spectrum/")),
        "重试不应重新上传媒体"
    );
    let note = requests
        .iter()
        .find(|request| request.path == "/web_api/sns/v2/note")
        .expect("提交请求");
    let body = note.body_text();
    assert!(body.contains(r#""file_id":"spectrum/fid-1""#), "{body}");
    assert!(body.contains(r#""title":"重试标题""#), "{body}");
    assert!(
        body.contains(r#""desc":"重试正文 #测试[话题]# ""#),
        "{body}"
    );

    // 空上传结果应被拒绝
    let error = api
        .post_note_with_uploads(&input, &[], None)
        .await
        .expect_err("缺少上传产物");
    assert!(error.to_string().contains("image retry requires"));
}

#[tokio::test]
async fn creator_posted_notes_paginate_and_expose_data_notes() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut api = CreatorApi::new(ready_profile())
        .expect("客户端")
        .with_rate_limit(fast_rate_limit());
    api.endpoints = endpoints(&api_base);

    let result = api.get_all_posted_notes(0).await.expect("作品列表");
    assert!(result.success, "{}", result.msg);
    let notes = result
        .data()
        .get("notes")
        .and_then(serde_json::Value::as_array)
        .expect("结果应放在 data.notes 下（与其它接口一致，CLI/MCP 用 data() 取）");
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0]["id"], "n1");
    assert_eq!(notes[1]["id"], "n2");

    let paths: Vec<String> = log
        .lock()
        .expect("日志锁")
        .iter()
        .map(|seen| seen.path.clone())
        .collect();
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert!(paths[0].ends_with("tab=0&page=0"), "{paths:?}");
    assert!(paths[1].ends_with("tab=0&page=1"), "{paths:?}");
}

#[tokio::test]
async fn creator_analytics_endpoints_parse_and_paginate() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let log = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn(serve(listener, Arc::clone(&log)));

    let mut api = CreatorApi::new(ready_profile())
        .expect("客户端")
        .with_rate_limit(fast_rate_limit());
    api.endpoints = endpoints(&api_base);

    let profile = api.get_personal_info().await.expect("账号资料");
    assert!(profile.success, "{}", profile.msg);
    assert_eq!(profile.data()["name"], "测试创作者");
    assert_eq!(profile.data()["fans_count"], 1200);

    let stats = api.get_account_stats().await.expect("数据总览");
    assert!(stats.success, "{}", stats.msg);
    assert_eq!(stats.data()["set_seven"]["view_count"], 70);

    let analytics = api.get_all_note_analytics(2).await.expect("逐篇指标");
    assert!(analytics.success, "{}", analytics.msg);
    let infos = analytics.data()["note_infos"]
        .as_array()
        .expect("note_infos");
    assert_eq!(infos.len(), 2);
    assert_eq!(infos[0]["id"], "aaaaaaaaaaaaaaaaaaaaaaaa");
    assert_eq!(analytics.data()["total"], 2);
    assert_eq!(analytics.data()["truncated"], false);

    let detail = api
        .get_note_analytics_detail("aaaaaaaaaaaaaaaaaaaaaaaa")
        .await
        .expect("笔记详情");
    assert!(detail.success, "{}", detail.msg);
    assert_eq!(
        detail.data()["note_base"]["note_info"]["id"],
        "aaaaaaaaaaaaaaaaaaaaaaaa"
    );
    assert_eq!(
        detail.data()["audience_source"]["source"][0]["title"],
        "首页推荐"
    );
    assert_eq!(
        detail.data()["audience_source_detail"]["gender"][0]["title"],
        "男性"
    );

    let mismatch = api
        .get_note_analytics_detail("cccccccccccccccccccccccc")
        .await
        .expect("不匹配响应仍返回 ApiResult");
    assert!(!mismatch.success);
    assert!(mismatch.msg.contains("不匹配"), "{}", mismatch.msg);

    let paths: Vec<String> = log
        .lock()
        .expect("日志锁")
        .iter()
        .map(|seen| seen.path.clone())
        .collect();
    for needle in [
        "/api/galaxy/creator/home/personal_info",
        "/api/galaxy/v2/creator/datacenter/account/base",
        "/api/galaxy/creator/datacenter/note/analyze/list?type=0&page_size=10&page_num=1",
        "/api/galaxy/creator/datacenter/note/base?note_id=aaaaaaaaaaaaaaaaaaaaaaaa",
        "/api/galaxy/creator/datacenter/note/analyze/audience/trend?note_id=aaaaaaaaaaaaaaaaaaaaaaaa",
        "/api/galaxy/creator/datacenter/note/audience/source/detail?note_id=aaaaaaaaaaaaaaaaaaaaaaaa",
        "/api/galaxy/creator/datacenter/note/audience/source?note_id=aaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        assert!(
            paths
                .iter()
                .any(|path| path == needle || path.starts_with(&format!("{needle}&"))),
            "缺少请求 {needle}: {paths:?}"
        );
    }
}
