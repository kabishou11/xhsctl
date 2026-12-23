//! MCP stdio 协议的端到端测试：initialize → tools/list → tools/call。

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

struct McpClient {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
}

impl McpClient {
    fn start(home: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_xhsctl"))
            .arg("mcp")
            .env("XHSCTL_HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("启动 xhsctl mcp");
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

fn temp_home() -> String {
    let dir = std::env::temp_dir().join(format!(
        "xhsctl-mcp-home-{}-{:?}",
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
    assert_eq!(tools.len(), 35, "35 个只读工具");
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
        "xhs_comment_analysis",
        "xhs_get_creator_topics",
        "xhs_list_tracked",
        "xhs_report",
        "xhs_audit_list",
        "xhs_pgy_users",
        "xhs_pgy_user_detail",
        "xhs_qf_users",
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
        "params": {"name": "xhs_publish_preview", "arguments": {"title": "合规标题", "images": [png_path]}}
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
}
