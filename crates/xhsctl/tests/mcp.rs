//! MCP stdio 协议的端到端测试：initialize → tools/list → tools/call。

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

mod common;

struct McpClient {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
}

impl McpClient {
    fn start(home: &str) -> Self {
        Self::start_with_env(home, &[])
    }

    fn start_with_env(home: &str, extra_env: &[(&str, &str)]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_xhsctl"));
        command
            .arg("mcp")
            .env("XHSCTL_HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in extra_env {
            command.env(key, value);
        }
        let mut child = command.spawn().expect("启动 xhsctl mcp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn send(&mut self, value: &Value) {
        writeln!(
            self.stdin,
            "{}",
            serde_json::to_string(value).expect("序列化")
        )
        .expect("写 stdin");
        self.stdin.flush().expect("flush");
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.stdout.read_line(&mut line).expect("读 stdout");
        assert!(!line.is_empty(), "服务端提前关闭了 stdout");
        serde_json::from_str(&line).expect("响应是 JSON")
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn temp_home() -> String {
    let seq = TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "xhsctl-mcp-home-{}-{seq}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&dir).expect("创建目录");
    dir.display().to_string()
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "端到端覆盖握手/工具清单/本地只读工具/预览"
)]
fn stdio_handshake_and_tools() {
    let home = temp_home();
    let mut client = McpClient::start(&home);

    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "cli-test", "version": "0.1"}
        }
    }));
    let init = client.read();
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["serverInfo"]["name"], "xhsctl");
    assert!(init["result"]["capabilities"]["tools"].is_object());

    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    client.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let list = client.read();
    let tools = list["result"]["tools"].as_array().expect("tools 数组");
    assert_eq!(tools.len(), 49, "49 个只读工具");
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for expected in [
        "xhs_status",
        "xhs_get_me",
        "xhs_search_notes",
        "xhs_search_users",
        "xhs_search_suggest",
        "xhs_get_note",
        "xhs_get_note_comments",
        "xhs_get_user",
        "xhs_get_user_notes",
        "xhs_get_feed",
        "xhs_get_notifications",
        "xhs_download_note",
        "xhs_research",
        "xhs_doctor",
        "xhs_risk_status",
        "xhs_search_filter",
        "xhs_get_trending",
        "xhs_get_user_likes",
        "xhs_get_user_collects",
        "xhs_get_notifications_detail",
        "xhs_get_inbox",
        "xhs_get_creator_notes",
        "xhs_get_creator_me",
        "xhs_get_creator_profile",
        "xhs_get_creator_stats",
        "xhs_get_creator_note_detail",
        "xhs_get_creator_notes_metrics",
        "xhs_comment_analysis",
        "xhs_get_creator_topics",
        "xhs_list_tracked",
        "xhs_report",
        "xhs_audit_list",
        "xhs_list_topics",
        "xhs_topic_calendar",
        "xhs_list_benchmarks",
        "xhs_list_assets",
        "xhs_list_publish_history",
        "xhs_analyze_user",
        "xhs_pgy_users",
        "xhs_pgy_user_detail",
        "xhs_qf_users",
        "xhs_search_onebox",
        "xhs_get_feed_channels",
        "xhs_get_user_board",
        "xhs_live_categories",
        "xhs_live_room",
        "xhs_im_chats",
        "xhs_im_history",
        "xhs_publish_preview",
    ] {
        assert!(names.contains(&expected), "缺工具 {expected}");
    }
    for tool in tools {
        assert_eq!(
            tool["annotations"]["readOnlyHint"], true,
            "{}",
            tool["name"]
        );
        assert!(tool["inputSchema"].is_object(), "inputSchema 必须是对象");
    }

    // xhs_status：未登录也成功（不联网）
    client.send(&json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "xhs_status", "arguments": {}}
    }));
    let status = client.read();
    assert_eq!(status["result"]["isError"], false);
    let text = status["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    let payload: Value = serde_json::from_str(text).expect("工具返回 JSON");
    assert_eq!(payload["logged_in"], false);

    // 未登录调 xhs_get_me：工具级错误（isError=true），提示下一步命令
    client.send(&json!({
        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": {"name": "xhs_get_me", "arguments": {}}
    }));
    let me = client.read();
    assert_eq!(me["result"]["isError"], true);
    let text = me["result"]["content"][0]["text"].as_str().expect("text");
    assert!(
        text.contains("xhsctl login"),
        "错误文案带下一步提示: {text}"
    );

    // 本地只读工具：doctor / risk / tracked，不联网也不需要登录
    for (id, name) in [
        (5, "xhs_doctor"),
        (6, "xhs_risk_status"),
        (7, "xhs_list_tracked"),
        (9, "xhs_list_topics"),
        (10, "xhs_topic_calendar"),
        (11, "xhs_list_benchmarks"),
        (13, "xhs_list_assets"),
        (14, "xhs_list_publish_history"),
    ] {
        client.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": name, "arguments": {}}
        }));
        let response = client.read();
        assert_eq!(response["result"]["isError"], false, "{name}: {response}");
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("text");
        let payload: Value = serde_json::from_str(text).expect("JSON");
        match name {
            "xhs_doctor" => assert!(payload["version"].is_string()),
            "xhs_risk_status" => assert_eq!(payload["active"], false),
            "xhs_topic_calendar" => {
                assert!(payload["today"].is_string());
                assert_eq!(payload["groups"], serde_json::json!([]));
            }
            _ => assert_eq!(payload["items"], serde_json::json!([])),
        }
    }

    // xhs_publish_preview：纯本地 dry-run（带一张合法 PNG → checklist_ok=true）
    let mut png = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    png.extend_from_slice(&100u32.to_be_bytes());
    png.extend_from_slice(&50u32.to_be_bytes());
    png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    let png_path = format!("{home}/sample.png");
    std::fs::write(&png_path, png).expect("写入测试图片");
    client.send(&json!({
        "jsonrpc": "2.0", "id": 8, "method": "tools/call",
        "params": {"name": "xhs_publish_preview", "arguments": {"title": "合规标题", "images": [png_path.clone()]}}
    }));
    let preview = client.read();
    assert_eq!(preview["result"]["isError"], false, "{preview}");
    let text = preview["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    let payload: Value = serde_json::from_str(text).expect("JSON");
    assert_eq!(payload["dry_run"], true);
    assert_eq!(payload["checklist_ok"], true, "{payload}");
    assert_eq!(payload["checks"].as_array().expect("checks").len(), 7);
    assert_eq!(payload["privacy_type"], 0, "默认公开（与 CLI 一致）");
    assert!(payload["privacy_warning"].is_null());

    // 显式 privacy=1：预览输出“仅自己可见”提醒
    client.send(&json!({
        "jsonrpc": "2.0", "id": 9, "method": "tools/call",
        "params": {"name": "xhs_publish_preview", "arguments": {"title": "合规标题", "images": [png_path], "privacy": 1}}
    }));
    let preview_private = client.read();
    assert_eq!(
        preview_private["result"]["isError"], false,
        "{preview_private}"
    );
    let text = preview_private["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    let payload: Value = serde_json::from_str(text).expect("JSON");
    assert_eq!(payload["privacy_type"], 1);
    assert!(
        payload["privacy_warning"]
            .as_str()
            .unwrap_or("")
            .contains("仅自己可见"),
        "{payload}"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "端到端验证 MCP 会话 + mock 端点 + 投影字段 + 共享限流"
)]
fn mock_endpoints_tool_flow() {
    let home = temp_home();
    common::write_mock_session(&home);
    let server = common::MockServer::start();
    let endpoints = server.endpoints_json();
    let mut client = McpClient::start_with_env(&home, &[("XHSCTL_TEST_ENDPOINTS", &endpoints)]);

    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "mock-test", "version": "0.1"}
        }
    }));
    let init = client.read();
    assert_eq!(init["result"]["serverInfo"]["name"], "xhsctl");
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    // xhs_get_me
    client.send(&json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "xhs_get_me", "arguments": {}}
    }));
    let me = client.read();
    assert_eq!(me["result"]["isError"], false, "{me}");
    let text = me["result"]["content"][0]["text"].as_str().expect("text");
    let payload: Value = serde_json::from_str(text).expect("JSON");
    assert_eq!(payload["user_id"], "u1");

    // xhs_search_notes：limit 前置 + fields 点路径投影
    client.send(&json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {
            "name": "xhs_search_notes",
            "arguments": {
                "query": "咖啡",
                "limit": 2,
                "fields": ["id", "note_card.display_title"]
            }
        }
    }));
    let search = client.read();
    assert_eq!(search["result"]["isError"], false, "{search}");
    let text = search["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    let payload: Value = serde_json::from_str(text).expect("JSON");
    assert_eq!(payload["items"].as_array().expect("items").len(), 2);
    assert_eq!(payload["items"][0]["id"], "note-1");
    assert_eq!(
        payload["items"][0]["note_card.display_title"],
        "咖啡探店指南"
    );
    assert!(
        payload["items"][0].get("xsec_token").is_none(),
        "投影后只保留指定字段"
    );

    // xhs_get_note：url 可直接传整段分享文案（从文案中提取 URL + xsec_token）
    client.send(&json!({
        "jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": {
            "name": "xhs_get_note",
            "arguments": {"url": "看看这篇 https://www.xiaohongshu.com/explore/note-1?xsec_token=tok-1 复制"}
        }
    }));
    let note = client.read();
    assert_eq!(note["result"]["isError"], false, "{note}");
    let text = note["result"]["content"][0]["text"].as_str().expect("text");
    let payload: Value = serde_json::from_str(text).expect("JSON");
    assert_eq!(payload["items"][0]["id"], "note-1");

    // xhs_comment_analysis
    client.send(&json!({
        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": {
            "name": "xhs_comment_analysis",
            "arguments": {"note_id": "note-1", "xsec_token": "tok-1", "limit": 10}
        }
    }));
    let analysis = client.read();
    assert_eq!(analysis["result"]["isError"], false, "{analysis}");
    let text = analysis["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    let payload: Value = serde_json::from_str(text).expect("JSON");
    assert_eq!(payload["analysis"]["top_comments"], 1);

    // xhs_get_notifications_detail（mentions）
    client.send(&json!({
        "jsonrpc": "2.0", "id": 5, "method": "tools/call",
        "params": {
            "name": "xhs_get_notifications_detail",
            "arguments": {"kind": "mentions", "limit": 5}
        }
    }));
    let mentions = client.read();
    assert_eq!(mentions["result"]["isError"], false, "{mentions}");
    let text = mentions["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    let payload: Value = serde_json::from_str(text).expect("JSON");
    assert_eq!(payload["kind"], "mentions");
    assert_eq!(payload["items"].as_array().expect("items").len(), 1);

    // xhs_analyze_user：抓取用户近期笔记并分析
    client.send(&json!({
        "jsonrpc": "2.0", "id": 6, "method": "tools/call",
        "params": {
            "name": "xhs_analyze_user",
            "arguments": {"user_id": "u1", "limit": 5}
        }
    }));
    let analyze = client.read();
    assert_eq!(analyze["result"]["isError"], false, "{analyze}");
    let text = analyze["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    let payload: Value = serde_json::from_str(text).expect("JSON");
    assert_eq!(payload["analysis"]["count"], 2);
    assert_eq!(payload["top_notes"][0]["note_id"], "note-1");
    assert_eq!(payload["items"].as_array().expect("items").len(), 2);

    // 新增只读工具：onebox / 频道 / 用户 board / 直播分类
    for (id, name, arguments) in [
        (
            20,
            "xhs_search_onebox",
            json!({"query": "咖啡", "biz_type": "web_search_user"}),
        ),
        (21, "xhs_get_feed_channels", json!({})),
        (
            22,
            "xhs_get_user_board",
            json!({"user_id": "u1", "num": 5, "page": 1}),
        ),
        (23, "xhs_live_categories", json!({})),
    ] {
        client.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }));
        let response = client.read();
        assert_eq!(response["result"]["isError"], false, "{name}: {response}");
    }

    // 请求确实打到 mock 端点
    let requests = server.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.contains("/api/sns/web/v2/user/me"))
    );
    assert!(
        requests
            .iter()
            .any(|request| request.contains("/api/sns/web/v1/search/notes"))
    );
    assert!(
        requests
            .iter()
            .any(|request| request.contains("/api/sns/web/v1/feed"))
    );
    assert!(
        requests
            .iter()
            .any(|request| request.contains("/api/sns/web/v2/comment/page"))
    );
    for endpoint in [
        "/api/sns/web/v1/search/onebox",
        "/api/sns/web/v1/homefeed/category",
        "/api/sns/web/v1/board/user",
        "/api/sns/red/live/web/feed/category",
    ] {
        assert!(
            requests.iter().any(|request| request.contains(endpoint)),
            "未命中 mock 端点 {endpoint}: {requests:?}"
        );
    }
}

#[test]
fn tools_list_matches_schema_snapshot() {
    let home = temp_home();
    let mut client = McpClient::start(&home);
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "golden-test", "version": "0.1"}
        }
    }));
    let _ = client.read();
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    client.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let list = client.read();
    let tools = list["result"]["tools"].clone();
    let golden: Value =
        serde_json::from_str(include_str!("golden/mcp_tools.json")).expect("黄金快照 JSON");
    assert_eq!(
        tools, golden,
        "MCP 工具 schema 与黄金快照不一致（变更工具定义后需同步更新 tests/golden/mcp_tools.json）"
    );
}

#[test]
fn shared_rate_limiter_and_budget_across_tool_calls() {
    let home = temp_home();
    common::write_mock_session(&home);
    let server = common::MockServer::start();
    let now_ms = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("时钟")
            .as_millis(),
    )
    .unwrap_or(i64::MAX);
    let day = now_ms / 86_400_000;
    let budget_path = std::path::Path::new(&home).join("budget.json");
    std::fs::write(&budget_path, json!({"day": day, "used": 799}).to_string())
        .expect("写入预算状态");

    let endpoints = server.endpoints_json();
    let mut client = McpClient::start_with_env(&home, &[("XHSCTL_TEST_ENDPOINTS", &endpoints)]);
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "budget-test", "version": "0.1"}
        }
    }));
    let _ = client.read();
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    // 第一次调用：消耗最后一个预算并落盘 used=800。
    client.send(&json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "xhs_get_me", "arguments": {}}
    }));
    let first = client.read();
    assert_eq!(first["result"]["isError"], false, "{first}");
    let budget: Value =
        serde_json::from_str(&std::fs::read_to_string(&budget_path).expect("读预算"))
            .expect("JSON");
    assert_eq!(budget["used"], 800, "第一次调用后预算应记为 800");

    // 删除预算文件：第二次调用仍然被拦截，证明限流器状态跨调用共享（不是每次重建）。
    std::fs::remove_file(&budget_path).expect("删除预算文件");
    client.send(&json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "xhs_get_me", "arguments": {}}
    }));
    let second = client.read();
    assert_eq!(second["result"]["isError"], true, "{second}");
    let text = second["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(text.contains("预算"), "应提示预算耗尽: {text}");
    let hits = server
        .requests()
        .iter()
        .filter(|line| line.contains("/api/sns/web/v2/user/me"))
        .count();
    assert_eq!(hits, 1, "预算耗尽后不应再发出请求");
}

#[test]
fn creator_analytics_tools_return_normalized_data() {
    let home = temp_home();
    common::write_mock_creator_session(&home);
    let server = common::MockServer::start();
    let endpoints = server.endpoints_json();
    let mut client = McpClient::start_with_env(&home, &[("XHSCTL_TEST_ENDPOINTS", &endpoints)]);
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "creator-test", "version": "0.1"}
        }
    }));
    let _ = client.read();
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    client.send(&json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "xhs_get_creator_profile", "arguments": {}}
    }));
    let profile = client.read();
    assert_eq!(profile["result"]["isError"], false, "{profile}");
    let payload: Value = serde_json::from_str(
        profile["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("JSON");
    assert_eq!(payload["name"], "测试创作者");
    assert_eq!(payload["followers"], 1200);
    assert_eq!(payload["bio"], "简介一 | 简介二");

    client.send(&json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "xhs_get_creator_stats", "arguments": {"period": "thirty"}}
    }));
    let stats = client.read();
    assert_eq!(stats["result"]["isError"], false, "{stats}");
    let payload: Value = serde_json::from_str(
        stats["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("JSON");
    assert_eq!(payload["period"], "thirty");
    assert_eq!(payload["metrics"][0]["total"], 300);

    client.send(&json!({
        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": {
            "name": "xhs_get_creator_notes_metrics",
            "arguments": {"limit": 1, "fields": ["id", "views"]}
        }
    }));
    let notes = client.read();
    assert_eq!(notes["result"]["isError"], false, "{notes}");
    let payload: Value = serde_json::from_str(
        notes["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("JSON");
    let items = payload["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0],
        json!({"id": "aaaaaaaaaaaaaaaaaaaaaaaa", "views": 1200})
    );
    assert_eq!(payload["count"], 1);

    client.send(&json!({
        "jsonrpc": "2.0", "id": 5, "method": "tools/call",
        "params": {
            "name": "xhs_get_creator_note_detail",
            "arguments": {"note_id": "aaaaaaaaaaaaaaaaaaaaaaaa"}
        }
    }));
    let detail = client.read();
    assert_eq!(detail["result"]["isError"], false, "{detail}");
    let payload: Value = serde_json::from_str(
        detail["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("JSON");
    assert_eq!(payload["note_id"], "aaaaaaaaaaaaaaaaaaaaaaaa");
    assert_eq!(payload["note"]["title"], "示例笔记");
    assert_eq!(payload["audience"]["sources"][0]["title"], "首页推荐");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "端到端覆盖 prompts/resources 全部接口"
)]
fn prompts_and_resources_are_exposed() {
    let home = temp_home();
    let mut client = McpClient::start(&home);
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "prompt-test", "version": "0.1"}
        }
    }));
    let init = client.read();
    assert!(init["result"]["capabilities"]["prompts"].is_object());
    assert!(init["result"]["capabilities"]["resources"].is_object());
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    client.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "prompts/list"}));
    let prompts = client.read();
    let list = prompts["result"]["prompts"].as_array().expect("prompts");
    assert_eq!(list.len(), 4);
    let names: Vec<&str> = list
        .iter()
        .filter_map(|prompt| prompt["name"].as_str())
        .collect();
    for expected in [
        "xhs-research-brief",
        "xhs-weekly-review",
        "xhs-publish-check",
        "xhs-account-audit",
    ] {
        assert!(names.contains(&expected), "缺 prompt {expected}");
    }
    let research = list
        .iter()
        .find(|prompt| prompt["name"] == "xhs-research-brief")
        .expect("research prompt");
    assert_eq!(research["arguments"][0]["name"], "keyword");
    assert_eq!(research["arguments"][0]["required"], true);

    client.send(&json!({
        "jsonrpc": "2.0", "id": 3, "method": "prompts/get",
        "params": {"name": "xhs-research-brief", "arguments": {"keyword": "咖啡", "limit": 5}}
    }));
    let prompt = client.read();
    let messages = prompt["result"]["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
    let text = messages[0]["content"]["text"].as_str().expect("text");
    assert!(text.contains("xhs_search_notes"));
    assert!(text.contains("咖啡"));
    assert!(text.contains("limit=5"));

    client.send(&json!({
        "jsonrpc": "2.0", "id": 4, "method": "prompts/get",
        "params": {"name": "nope"}
    }));
    let missing = client.read();
    assert!(missing["error"].is_object(), "{missing}");

    client.send(&json!({"jsonrpc": "2.0", "id": 5, "method": "resources/list"}));
    let resources = client.read();
    let list = resources["result"]["resources"]
        .as_array()
        .expect("resources");
    assert_eq!(list.len(), 10);
    let uris: Vec<&str> = list
        .iter()
        .filter_map(|resource| resource["uri"].as_str())
        .collect();
    for expected in [
        "xhsctl://guide",
        "xhsctl://operations",
        "xhsctl://research",
        "xhsctl://strategy",
        "xhsctl://voice",
        "xhsctl://visual",
        "xhsctl://publishing",
        "xhsctl://review",
        "xhsctl://status",
        "xhsctl://doctor",
    ] {
        assert!(uris.contains(&expected), "缺 resource {expected}");
    }

    client.send(&json!({
        "jsonrpc": "2.0", "id": 6, "method": "resources/read",
        "params": {"uri": "xhsctl://guide"}
    }));
    let guide = client.read();
    let contents = guide["result"]["contents"].as_array().expect("contents");
    assert_eq!(contents[0]["uri"], "xhsctl://guide");
    assert_eq!(contents[0]["mimeType"], "text/markdown");
    let text = contents[0]["text"].as_str().expect("text");
    assert!(text.contains("xhsctl"));
    assert!(text.contains("xhs_search_notes"));

    client.send(&json!({
        "jsonrpc": "2.0", "id": 9, "method": "resources/read",
        "params": {"uri": "xhsctl://voice"}
    }));
    let voice = client.read();
    let voice_text = voice["result"]["contents"][0]["text"]
        .as_str()
        .expect("voice skill resource");
    assert!(voice_text.contains("本人真实素材"));
    assert!(voice_text.contains("伪造第一人称"));

    client.send(&json!({
        "jsonrpc": "2.0", "id": 7, "method": "resources/read",
        "params": {"uri": "xhsctl://status"}
    }));
    let status = client.read();
    let contents = status["result"]["contents"].as_array().expect("contents");
    assert_eq!(contents[0]["mimeType"], "application/json");
    let payload: Value =
        serde_json::from_str(contents[0]["text"].as_str().expect("text")).expect("JSON");
    assert_eq!(payload["status"]["logged_in"], false);
    assert_eq!(payload["risk"]["active"], false);

    client.send(&json!({
        "jsonrpc": "2.0", "id": 8, "method": "resources/read",
        "params": {"uri": "xhsctl://nope"}
    }));
    let missing = client.read();
    assert!(missing["error"].is_object(), "{missing}");
}

#[test]
fn remaining_prompts_and_resources_branches() {
    let home = temp_home();
    let mut client = McpClient::start(&home);
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "prompt-branch-test", "version": "0.1"}
        }
    }));
    client.read();
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    // weekly-review：days 数字参数生效
    client.send(&json!({
        "jsonrpc": "2.0", "id": 2, "method": "prompts/get",
        "params": {"name": "xhs-weekly-review", "arguments": {"days": 3}}
    }));
    let prompt = client.read();
    let text = prompt["result"]["messages"][0]["content"]["text"]
        .as_str()
        .expect("text");
    assert!(text.contains("近 3 天"), "{text}");

    // weekly-review：缺省 days=7
    client.send(&json!({
        "jsonrpc": "2.0", "id": 3, "method": "prompts/get",
        "params": {"name": "xhs-weekly-review", "arguments": {}}
    }));
    let prompt = client.read();
    let text = prompt["result"]["messages"][0]["content"]["text"]
        .as_str()
        .expect("text");
    assert!(text.contains("近 7 天"), "{text}");

    // publish-check：title 必填，desc/topics 缺省有占位文案
    client.send(&json!({
        "jsonrpc": "2.0", "id": 4, "method": "prompts/get",
        "params": {"name": "xhs-publish-check", "arguments": {"title": "测试标题"}}
    }));
    let prompt = client.read();
    let text = prompt["result"]["messages"][0]["content"]["text"]
        .as_str()
        .expect("text");
    assert!(text.contains("测试标题"));
    assert!(text.contains("（未提供"));

    // publish-check：缺 title 报 invalid params
    client.send(&json!({
        "jsonrpc": "2.0", "id": 5, "method": "prompts/get",
        "params": {"name": "xhs-publish-check", "arguments": {}}
    }));
    let missing = client.read();
    assert!(missing["error"].is_object(), "{missing}");

    // research-brief：缺 keyword 报 invalid params；布尔参数被接受为字符串
    client.send(&json!({
        "jsonrpc": "2.0", "id": 6, "method": "prompts/get",
        "params": {"name": "xhs-research-brief", "arguments": {}}
    }));
    let missing = client.read();
    assert!(missing["error"].is_object(), "{missing}");
    client.send(&json!({
        "jsonrpc": "2.0", "id": 7, "method": "prompts/get",
        "params": {"name": "xhs-account-audit", "arguments": {"account": true}}
    }));
    let prompt = client.read();
    let text = prompt["result"]["messages"][0]["content"]["text"]
        .as_str()
        .expect("text");
    assert!(text.contains("`true`"), "{text}");

    // operations / doctor 资源可读
    client.send(&json!({
        "jsonrpc": "2.0", "id": 8, "method": "resources/read",
        "params": {"uri": "xhsctl://operations"}
    }));
    let operations = client.read();
    let contents = operations["result"]["contents"]
        .as_array()
        .expect("contents");
    assert_eq!(contents[0]["mimeType"], "text/markdown");
    assert!(
        contents[0]["text"].as_str().expect("text").contains("运营"),
        "operations 资源应含运营 playbook 内容"
    );

    client.send(&json!({
        "jsonrpc": "2.0", "id": 9, "method": "resources/read",
        "params": {"uri": "xhsctl://doctor"}
    }));
    let doctor = client.read();
    let contents = doctor["result"]["contents"].as_array().expect("contents");
    assert_eq!(contents[0]["mimeType"], "application/json");
    let payload: Value =
        serde_json::from_str(contents[0]["text"].as_str().expect("text")).expect("JSON");
    assert!(payload["version"].is_string());

    // status 资源含 version 与 budget 快照
    client.send(&json!({
        "jsonrpc": "2.0", "id": 10, "method": "resources/read",
        "params": {"uri": "xhsctl://status"}
    }));
    let status = client.read();
    let contents = status["result"]["contents"].as_array().expect("contents");
    let payload: Value =
        serde_json::from_str(contents[0]["text"].as_str().expect("text")).expect("JSON");
    assert!(payload["version"].is_string());
    assert!(payload["budget"]["daily_limit"].is_number());
    assert!(payload["budget"]["remaining_today"].is_number());
}
