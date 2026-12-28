//! CLI / MCP 端到端测试共用的本地 mock HTTP 服务端（纯 std，无异步依赖）。
#![allow(dead_code, reason = "不同测试二进制只用到其中一部分辅助项")]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// 一次被 mock 记录下来的请求（含头与 body，用于等价性回归）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedRequest {
    /// HTTP 方法。
    pub method: String,
    /// 完整路径（含查询串）。
    pub path: String,
    /// 请求头（名统一小写，按到达顺序）。
    pub headers: Vec<(String, String)>,
    /// 请求体（UTF-8 lossy）。
    pub body: String,
}

impl RecordedRequest {
    /// 取某个头的值（名大小写不敏感）。
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// 去掉 `host` / `content-length` / `connection` 后的头名序列（用于比对线上头序）。
    #[must_use]
    pub fn header_names(&self) -> Vec<&str> {
        self.headers
            .iter()
            .map(|(name, _)| name.as_str())
            .filter(|name| !matches!(*name, "host" | "content-length" | "connection"))
            .collect()
    }
}

/// 本地 mock 服务端：返回小红书接口形状的最小 JSON，并记录命中路径与完整请求。
pub struct MockServer {
    /// `http://127.0.0.1:<port>`
    pub base: String,
    hits: Arc<Mutex<Vec<String>>>,
    details: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    fail_note_submit: Arc<AtomicBool>,
    drop_next: Arc<AtomicBool>,
}

impl MockServer {
    /// 启动 mock 服务端（后台线程，非阻塞 accept）。
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定 mock 端口");
        listener.set_nonblocking(true).expect("设置非阻塞");
        let address = listener.local_addr().expect("mock 地址");
        let hits = Arc::new(Mutex::new(Vec::new()));
        let details = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let fail_note_submit = Arc::new(AtomicBool::new(false));
        let drop_next = Arc::new(AtomicBool::new(false));
        let hits_clone = Arc::clone(&hits);
        let details_clone = Arc::clone(&details);
        let stop_clone = Arc::clone(&stop);
        let fail_clone = Arc::clone(&fail_note_submit);
        let drop_clone = Arc::clone(&drop_next);
        thread::spawn(move || {
            while !stop_clone.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let hits = Arc::clone(&hits_clone);
                        let details = Arc::clone(&details_clone);
                        let fail = Arc::clone(&fail_clone);
                        let drop = Arc::clone(&drop_clone);
                        thread::spawn(move || handle(&mut stream, &hits, &details, &fail, &drop));
                    }
                    // 非阻塞 accept 可能因并发/信号返回 WouldBlock/EINTR/ECONNABORTED 等瞬时错误，继续监听
                    Err(_) => {
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        });
        Self {
            base: format!("http://{address}"),
            hits,
            details,
            stop,
            fail_note_submit,
            drop_next,
        }
    }

    /// 控制 `/web_api/sns/v2/note` 提交是否返回业务失败（用于端到端测试失败重试）。
    pub fn set_fail_note_submit(&self, fail: bool) {
        self.fail_note_submit.store(fail, Ordering::SeqCst);
    }

    /// 让下一个连接在响应前直接断开（模拟传输层失败，用于重试测试）。
    pub fn set_drop_next(&self, drop: bool) {
        self.drop_next.store(drop, Ordering::SeqCst);
    }

    /// `XHSCTL_TEST_ENDPOINTS` 环境变量值（所有站点指向 mock）。
    #[must_use]
    pub fn endpoints_json(&self) -> String {
        let base = &self.base;
        format!(
            r#"{{"api":"{base}","search":"{base}","security":"{base}","web":"{base}","login":"{base}","captcha":"{base}","sem":"{base}","creator_api":"{base}","live":"{base}","pgy":"{base}","upload":"{base}","short_link":"{base}"}}"#
        )
    }

    /// 已收到的 `"METHOD /path?query"` 列表。
    #[must_use]
    pub fn requests(&self) -> Vec<String> {
        self.hits.lock().expect("hits 锁").clone()
    }

    /// 已收到的完整请求（含头与 body），按到达顺序。
    #[must_use]
    pub fn request_details(&self) -> Vec<RecordedRequest> {
        self.details.lock().expect("details 锁").clone()
    }

    /// 命中某个路径片段的完整请求列表。
    #[must_use]
    pub fn requests_matching(&self, needle: &str) -> Vec<RecordedRequest> {
        self.request_details()
            .into_iter()
            .filter(|request| request.path.contains(needle))
            .collect()
    }

    /// 清空已记录的请求（路径 + 详情）。
    pub fn clear_requests(&self) {
        self.hits.lock().expect("hits 锁").clear();
        self.details.lock().expect("details 锁").clear();
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn handle(
    stream: &mut TcpStream,
    hits: &Mutex<Vec<String>>,
    details: &Mutex<Vec<RecordedRequest>>,
    fail_note_submit: &AtomicBool,
    drop_next: &AtomicBool,
) {
    // macOS 上 accept 出来的连接会继承监听 socket 的非阻塞标志；这里显式改回阻塞，
    // 否则偶发在请求字节到达前读到 WouldBlock 并提前关闭连接（客户端 SendRequest 错误）。
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        let Ok(read) = stream.read(&mut chunk) else {
            return;
        };
        if read == 0 {
            return;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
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
        let Ok(read) = stream.read(&mut chunk) else {
            break;
        };
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    hits.lock()
        .expect("hits 锁")
        .push(format!("{method} {path}"));
    details.lock().expect("details 锁").push(RecordedRequest {
        method: method.clone(),
        path: path.clone(),
        headers: headers.clone(),
        body: String::from_utf8_lossy(&body).into_owned(),
    });
    // 请求已记录、响应未发出就断开：模拟「请求已发出、响应前连接被重置」。
    if drop_next.swap(false, Ordering::SeqCst) {
        return;
    }
    if path.split('?').next() == Some("/a/short") {
        let response = "HTTP/1.1 302 Found\r\nlocation: https://www.xiaohongshu.com/explore/note-3?xsec_token=tok-3&xsec_source=pc_share\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
        return;
    }
    let body_text = String::from_utf8_lossy(&body);
    let body_out = scripted(&path, &body_text, fail_note_submit.load(Ordering::SeqCst));
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
        body_out.len(),
        body_out
    );
    let _ = stream.write_all(response.as_bytes());
}

#[expect(
    clippy::too_many_lines,
    reason = "mock 服务端按路径返回脚本化响应的集中表"
)]
fn scripted(path: &str, body: &str, fail_note_submit: bool) -> String {
    let path_only = path.split('?').next().unwrap_or(path);
    match path_only {
        "/api/sns/web/v2/user/me" => {
            r#"{"success":true,"msg":"","data":{"user_id":"u1","guest":false,"nickname":"测试用户"}}"#.to_owned()
        }
        "/api/sns/web/v1/search/recommend" => {
            r#"{"success":true,"msg":"","data":{"sug_items":[{"type":"top_note","text":"密码学被ai冲击","search_type":"notes"},{"type":"top_note","text":"密码学原理","search_type":"notes"}]}}"#.to_owned()
        }
        "/api/sns/web/v1/search/notes" => r#"{"success":true,"msg":"","data":{"items":[{"id":"note-1","xsec_token":"tok-1","note_card":{"display_title":"咖啡探店指南","user":{"user_id":"u1","nickname":"测试用户"},"interact_info":{"liked_count":"1.2万","collected_count":"300","comment_count":"45","share_count":"10"}}},{"id":"note-2","xsec_token":"tok-2","note_card":{"display_title":"咖啡器具清单","user":{"user_id":"u2","nickname":"作者B"},"interact_info":{"liked_count":"200","collected_count":"50","comment_count":"5","share_count":"1"}}}],"has_more":false}}"#.to_owned(),
        "/api/sns/web/v1/feed" => {
            if body.contains("note-xyz") {
                r#"{"success":true,"msg":"","data":{"items":[{"id":"note-xyz","xsec_token":"tok-xyz","note_card":{"display_title":"发布后的笔记","desc":"刚发布","type":"normal","user":{"user_id":"u1","nickname":"测试用户"},"interact_info":{"liked_count":"88","collected_count":"12","comment_count":"3","share_count":"1"}}}]}}"#.to_owned()
            } else if body.contains("note-3") {
                r#"{"success":true,"msg":"","data":{"items":[{"id":"note-3","xsec_token":"tok-3","note_card":{"display_title":"HTML 兜底笔记","desc":"正文","type":"normal","user":{"user_id":"u3","nickname":"作者C"},"interact_info":{"liked_count":"12","collected_count":"3","comment_count":"1","share_count":"0"}}}]}}"#.to_owned()
            } else {
                r#"{"success":true,"msg":"","data":{"items":[{"id":"note-1","xsec_token":"tok-1","note_card":{"display_title":"咖啡探店指南","desc":"正文内容","type":"normal","user":{"user_id":"u1","nickname":"测试用户"},"interact_info":{"liked_count":"1.2万","collected_count":"300","comment_count":"45","share_count":"10"},"tag_list":[{"name":"咖啡"}],"image_list":[{"url_default":"https://sns-webpic-qc.xhscdn.com/a/b/notes_pre_post/n1!nd"}]}}]}}"#.to_owned()
            }
        }
        "/explore/note-3" => r#"<html><head><title>note</title></head><body><script>window.__INITIAL_STATE__={"note":{"xsec_token":"tok-3","xsec_source":"pc_feed"}}</script></body></html>"#.to_owned(),
        "/explore/note-xyz" => r#"<html><head><title>note</title></head><body><script>window.__INITIAL_STATE__={"note":{"xsec_token":"tok-xyz","xsec_source":"pc_feed"}}</script></body></html>"#.to_owned(),
        "/api/sns/web/v2/comment/page" => r#"{"success":true,"msg":"","data":{"comments":[{"id":"c1","note_id":"note-1","content":"咖啡豆推荐","like_count":"5","sub_comment_has_more":false,"sub_comment_count":0,"user_info":{"user_id":"u2","nickname":"读者"},"sub_comments":[]}],"has_more":false,"cursor":""}}"#.to_owned(),
        "/api/sns/web/v2/comment/sub/page" => {
            r#"{"success":true,"msg":"","data":{"comments":[{"id":"c1-1","content":"作者回复","user_info":{"user_id":"u1","nickname":"测试用户"}}],"has_more":false,"cursor":""}}"#.to_owned()
        }
        "/api/sns/web/v1/user/otherinfo" => {
            r#"{"success":true,"msg":"","data":{"user":{"user_id":"u1","nickname":"测试用户","fans":100},"user_id":"u1"}}"#.to_owned()
        }
        "/api/sns/web/v1/user_posted" => r#"{"success":true,"msg":"","data":{"notes":[{"id":"note-1","xsec_token":"tok-1","note_card":{"display_title":"咖啡探店指南","user":{"user_id":"u1","nickname":"测试用户"},"interact_info":{"liked_count":"1.2万","collected_count":"300","comment_count":"45","share_count":"10"}}},{"id":"note-2","xsec_token":"tok-2","note_card":{"display_title":"咖啡器具清单","user":{"user_id":"u1","nickname":"测试用户"},"interact_info":{"liked_count":"200","collected_count":"50","comment_count":"5","share_count":"1"}}}],"cursor":"","has_more":false}}"#.to_owned(),
        "/api/sns/web/unread_count" => {
            r#"{"success":true,"msg":"","data":{"count":3,"mentions":1}}"#.to_owned()
        }
        "/api/sns/web/v1/you/mentions" => {
            r#"{"success":true,"msg":"","data":{"message_list":[{"id":"m1","title":"有人@你"}],"cursor":"","has_more":false}}"#.to_owned()
        }
        "/api/sns/web/v1/you/likes" | "/api/sns/web/v1/you/connections" => {
            r#"{"success":true,"msg":"","data":{"message_list":[],"cursor":"","has_more":false}}"#.to_owned()
        }
        "/web_api/sns/v1/search/topic" => {
            r#"{"success":true,"msg":"成功","data":{"topic_info_dtos":[{"id":"t1","link":"l1","name":"测试"}]}}"#.to_owned()
        }
        "/api/media/v1/upload/creator/permit" => {
            r#"{"success":true,"data":{"uploadTempPermits":[{"fileIds":["spectrum/fid-1"],"expireTime":1760000999000,"token":"tok-1"}]}}"#.to_owned()
        }
        "/api/solar/cooperator/content/tag_tree" => {
            r#"{"success":true,"data":[{"taxonomy1Tag":"美妆","taxonomy2Tags":["护肤","彩妆"]},{"taxonomy1Tag":"美食","taxonomy2Tags":["探店"]}]}"#.to_owned()
        }
        "/api/solar/user/info" => r#"{"success":true,"data":{"userId":"brand-1"}}"#.to_owned(),
        "/api/solar/cooperator/blogger/track" => {
            r#"{"success":true,"data":{"trackId":"track-1"}}"#.to_owned()
        }
        "/api/solar/cooperator/blogger/v2" => {
            r#"{"success":true,"data":{"total":2,"kols":[{"userId":"k1","nickname":"博主A"},{"userId":"k2","nickname":"博主B"}]}}"#.to_owned()
        }
        "/api/solar/kol/dataV3/dataSummary" => {
            r#"{"success":true,"data":{"userId":"k1","nickname":"博主A","fans":1000}}"#.to_owned()
        }
        "/api/solar/kol/dataV3/fansSummary" => {
            r#"{"success":true,"data":{"fans":1000,"femaleRate":0.7}}"#.to_owned()
        }
        "/api/solar/kol/data/k1/fans_overall_new_history" => {
            r#"{"success":true,"data":{"list":[{"date":"2026-12-23","value":12}]}}"#.to_owned()
        }
        "/api/solar/kol/dataV3/notesRate" => {
            r#"{"success":true,"data":{"notes":[{"noteId":"n1"}]}}"#.to_owned()
        }
        "/api/draco/distributor-square/distributors-tags" => {
            r#"{"success":true,"data":{"distributor_tag_map":{"distribution_category":[{"first_category":"美食","second_category":["探店","试吃"]}]}}}"#.to_owned()
        }
        "/api/draco/distributor-square/distributors" => {
            r#"{"success":true,"data":{"total":2,"list":[{"buyer_id":"d1","name":"分销A"},{"buyer_id":"d2","name":"分销B"}]}}"#.to_owned()
        }
        "/api/draco/distributor-square/distributor/detail/overview/v2" => {
            r#"{"success":true,"data":{"buyer_id":"d1","name":"分销A"}}"#.to_owned()
        }
        "/api/draco/distributor-square/distributor/cooperative/category/v2" => {
            r#"{"success":true,"data":{"list":[{"category":"美食"}]}}"#.to_owned()
        }
        "/api/draco/distributor-square/distributor/cooperative/shop/v2" => {
            r#"{"success":true,"data":{"list":[{"shop":"示例小店"}]}}"#.to_owned()
        }
        "/api/draco/distributor-square/distributor/cooperative/item/v2" => {
            r#"{"success":true,"data":{"list":[{"item":"示例商品"}]}}"#.to_owned()
        }
        "/api/draco/distributor-square/distribuitor/detail/fans" => {
            r#"{"success":true,"data":{"fans":500,"maleRate":0.3}}"#.to_owned()
        }
        "/api/galaxy/creator/home/personal_info" => {
            r#"{"code":0,"data":{"name":"测试创作者","red_num":"123456","fans_count":1200,"follow_count":88,"faved_count":9000,"personal_desc":"简介一\n简介二","grow_info":{"level":4,"fans_count":1200,"max_fans_count":5000}}}"#.to_owned()
        }
        "/api/galaxy/v2/creator/datacenter/account/base" => {
            r#"{"code":0,"data":{"set_seven":{"view_count":70,"view_list":[{"count":1},{"count":2}],"impl_count":900,"impl_count_list":[{"count":40},{"count":50}],"cover_click_rate":17.0,"cover_click_rate_list":[{"count":16,"count_with_double":17.2}],"avg_view_time":39.8,"avg_view_time_list":[{"count":38,"count_with_double":39.8}],"video_full_view_rate":8.2,"video_full_view_rate_list":[{"count":8,"count_with_double":8.2}],"home_view_count":3,"home_view_list":[{"count":3}],"like_count":5,"like_list":[{"count":5}],"collect_count":6,"collect_list":[{"count":6}],"comment_count":7,"comment_list":[{"count":7}],"share_count":8,"share_list":[{"count":8}],"rise_fans_count":2,"rise_fans_list":[{"count":2}],"net_rise_fans_count":1,"net_rise_fans_count_list":[{"count":1}],"loss_fans_count":1,"loss_fans_count_list":[{"count":1}],"publish_note_num":4,"publish_note_num_list":[{"count":4}]},"set_thirty":{"view_count":300,"view_list":[{"count":10}]}}}"#.to_owned()
        }
        "/api/galaxy/creator/datacenter/note/analyze/list" => {
            r#"{"code":0,"data":{"total":2,"note_infos":[{"id":"aaaaaaaaaaaaaaaaaaaaaaaa","title":"第一篇","post_time":1767225600000,"read_count":1200,"like_count":30,"fav_count":20,"comment_count":5,"share_count":4,"imp_count":9000,"increase_fans_count":7,"view_time_avg":12.5,"coverClickRate":18.2,"cover_url":"https://sns-img.example/a.jpg"},{"id":"bbbbbbbbbbbbbbbbbbbbbbbb","title":"第二篇","post_time":1767225600000,"read_count":300,"like_count":3,"fav_count":2,"comment_count":1,"share_count":0,"imp_count":900,"increase_fans_count":1,"view_time_avg":8.0,"coverClickRate":12.0,"cover_url":"https://sns-img.example/b.jpg"}]}}"#.to_owned()
        }
        "/api/galaxy/creator/datacenter/note/base" => {
            r#"{"code":0,"data":{"full_view_rate":8.2,"full_view_rate_with_fans":9.5,"exit_view2s_rate":27.1,"play60s_count":41163,"interaction_rate":3.1,"note_info":{"id":"aaaaaaaaaaaaaaaaaaaaaaaa","title":"示例笔记","type":"video","cover_url":"https://sns-img.example/a.jpg","post_time":1767225600000},"hour":{"view_list":[{"date":1700000000000,"count":54}]},"day":{"view_list":[{"date":1700000000000,"count":307}]}}}"#.to_owned()
        }
        "/api/galaxy/creator/datacenter/note/analyze/audience/trend" => {
            r#"{"code":0,"data":{"no_data":false}}"#.to_owned()
        }
        "/api/galaxy/creator/datacenter/note/audience/source/detail" => {
            r#"{"code":0,"data":{"gender":[{"title":"男性","value":82}],"age":[{"title":"25-34","value":55}],"city":[{"title":"上海","value":8}],"interest":[{"title":"二次元","value":13}]}}"#.to_owned()
        }
        "/api/galaxy/creator/datacenter/note/audience/source" => {
            r#"{"code":0,"data":{"source":[{"title":"首页推荐","value_with_double":89.9,"info":{"imp_count":1469,"view_count":276,"interaction_count":15}}]}}"#.to_owned()
        }
        "/web_api/sns/v2/note" => {
            if fail_note_submit {
                r#"{"success":false,"msg":"模拟提交失败"}"#.to_owned()
            } else {
                r#"{"success":true,"msg":"","data":{"note_id":"note-xyz"}}"#.to_owned()
            }
        }
        _ => r#"{"success":true,"msg":"ok","data":{}}"#.to_owned(),
    }
}

/// 写入一个可用的 PC 会话文件（dsl 预置以避免懒取 DS 请求）。
pub fn write_mock_session(home: &str) {
    let session = serde_json::json!({
        "cookies": "a1=abc123; web_session=sess-1; webId=wid; loadts=1760000000000; webBuild=6.57.6",
        "user_id": "u1",
        "login_source": "qrcode",
        "dsl": "1792000000123;1792000000123"
    });
    std::fs::write(
        std::path::Path::new(home).join("session.json"),
        session.to_string(),
    )
    .expect("写入 mock 会话");
}

/// 写入一个可用的 Creator 会话文件（含 `_dsf` 程序与安全 Cookie）。
pub fn write_mock_creator_session(home: &str) {
    let cookies = format!(
        "a1=abc; web_session=ws; gid={}; websectiga={}; sec_poison_id={}; loadts=1760000000000; ets=1760000000000; webBuild=1.26.0; xsecappid=ugc; acw_tc=edge",
        "G".repeat(72),
        "W".repeat(64),
        "S".repeat(36),
    );
    let session = serde_json::json!({
        "cookies": cookies,
        "dsl": "1792000000123",
        "ds_program": "function _dsf(u, input){ var out=[]; for (var i=0;i<16;i++) out.push(0); return out; }",
        "user_name": "测试用户",
        "red_id": "red-1",
        "login_source": "qrcode"
    });
    std::fs::write(
        std::path::Path::new(home).join("creator_session.json"),
        session.to_string(),
    )
    .expect("写入 mock Creator 会话");
}
