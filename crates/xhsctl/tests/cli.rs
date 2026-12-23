//! CLI 黑盒测试：输出信封、退出码与未登录路径。

use std::process::Command;

use serde_json::Value;

fn run(args: &[&str], home: &str) -> (i32, Value, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_xhsctl"))
        .args(args)
        .env("XHSCTL_HOME", home)
        .output()
        .expect("运行 xhsctl");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let json: Value = serde_json::from_str(&stdout).unwrap_or_else(|err| {
        panic!("stdout 不是 JSON 信封: {err}\nstdout={stdout}\nstderr={stderr}")
    });
    (code, json, stderr)
}

fn temp_home() -> String {
    let dir = std::env::temp_dir().join(format!("xhsctl-cli-test-{}", std::process::id()));
    let home = dir.join(format!("case-{}", rand_suffix()));
    std::fs::create_dir_all(&home).expect("创建测试目录");
    home.display().to_string()
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

#[test]
fn doctor_reports_envelope() {
    let home = temp_home();
    let (code, json, _) = run(&["--format", "json", "doctor"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["ok"], true);
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["data"]["session_present"], false);
    assert_eq!(json["error"], Value::Null);
    assert!(json["data"]["version"].is_string());
}

#[test]
fn not_logged_in_exits_3() {
    let home = temp_home();
    let (code, json, stderr) = run(&["--format", "json", "me"], &home);
    assert_eq!(code, 3, "未登录退出码");
    assert_eq!(json["ok"], false);
    assert_eq!(json["error"]["kind"], "not-logged-in");
    assert!(
        json["error"]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("xhsctl login")
    );
    assert!(stderr.contains("提示:"), "提示也写 stderr");
}

#[test]
fn status_and_logout_envelopes() {
    let home = temp_home();
    let (code, json, _) = run(&["--format", "json", "status"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["logged_in"], false);

    let (code, json, _) = run(&["--format", "json", "logout"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["cleared"], true);
}

#[test]
fn usage_error_uses_exit_2() {
    // clap 解析失败时退出码 2（用法错误）
    let home = temp_home();
    let output = Command::new(env!("CARGO_BIN_EXE_xhsctl"))
        .args(["definitely-not-a-command"])
        .env("XHSCTL_HOME", &home)
        .output()
        .expect("运行 xhsctl");
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn report_and_export_on_empty_db() {
    let home = temp_home();
    // report：会创建空的指标库
    let (code, json, _) = run(&["--format", "json", "report"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["ok"], true);
    assert_eq!(json["data"]["notes"], serde_json::json!([]));
    assert_eq!(json["data"]["days"], 7);
    assert!(
        std::path::Path::new(&home).join("xhsctl.db").exists(),
        "首次 report 应创建 xhsctl.db"
    );

    // doctor 能看到 db
    let (_, doctor, _) = run(&["--format", "json", "doctor"], &home);
    assert_eq!(doctor["data"]["db_present"], true);

    // export：写 CSV（含表头）
    let out = std::path::Path::new(&home).join("out.csv");
    let out_str = out.display().to_string();
    let (code, json, _) = run(&["--format", "json", "export", "--out", &out_str], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["rows"], 0);
    let csv = std::fs::read_to_string(&out).expect("CSV 文件");
    assert!(csv.starts_with(
        "note_id,title,user_id,user_name,updated_at,liked,collected,comment,share,latest_ts\n"
    ));
}

#[test]
fn track_requires_login() {
    let home = temp_home();
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "track",
            "https://www.xiaohongshu.com/explore/abc123",
        ],
        &home,
    );
    assert_eq!(code, 3, "未登录退出码");
    assert_eq!(json["ok"], false);
    assert_eq!(json["error"]["kind"], "not-logged-in");
}

fn run_env(args: &[&str], home: &str, extra_env: &[(&str, &str)]) -> (i32, Value, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xhsctl"));
    command.args(args).env("XHSCTL_HOME", home);
    for (key, value) in extra_env {
        command.env(key, value);
    }
    let output = command.output().expect("运行 xhsctl");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let json: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|err| panic!("stdout 不是 JSON: {err}\nstdout={stdout}\nstderr={stderr}"));
    (code, json, stderr)
}

#[test]
fn skill_install_writes_skill_md() {
    let home = temp_home();
    let target = format!("{home}/skills");
    let (code, json, _) = run(
        &["--format", "json", "skill", "install", "--dir", &target],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["installed"], true);
    let skill = std::fs::read_to_string(format!("{target}/SKILL.md")).expect("SKILL.md");
    assert!(skill.starts_with("---\nname: xhsctl\n"));
    assert!(skill.contains("xhs_search_notes"), "列出 MCP 工具");
}

#[test]
fn mcp_install_writes_config_with_backup() {
    let home = temp_home();
    let env = [("HOME", home.as_str())];
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "mcp",
            "install",
            "--client",
            "claude-code",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["clients"][0]["installed"], true);
    let config_path = format!("{home}/.claude.json");
    let config: Value =
        serde_json::from_str(&std::fs::read_to_string(&config_path).expect("配置")).expect("JSON");
    assert_eq!(config["mcpServers"]["xhsctl"]["args"][0], "mcp");
    assert!(config["mcpServers"]["xhsctl"]["command"].is_string());

    // 第二次安装：先备份再写入
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "mcp",
            "install",
            "--client",
            "claude-code",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["clients"][0]["installed"], true);
    assert!(
        std::path::Path::new(&format!("{home}/.claude.xhsctl.bak")).exists(),
        "第二次安装应留下备份"
    );

    // 未知客户端：用法错误（exit 2）
    let (code, json, _) = run_env(
        &["--format", "json", "mcp", "install", "--client", "nope"],
        &home,
        &env,
    );
    assert_eq!(code, 2);
    assert_eq!(json["ok"], false);
}

#[test]
fn mcp_http_announces_url() {
    use std::io::{BufRead, BufReader};
    let home = temp_home();
    let mut child = Command::new(env!("CARGO_BIN_EXE_xhsctl"))
        .args(["mcp", "--http", "127.0.0.1:0"])
        .env("XHSCTL_HOME", &home)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("启动 mcp --http");
    let stderr = child.stderr.take().expect("stderr");
    let mut reader = BufReader::new(stderr);
    let mut line = String::new();
    let mut found = false;
    for _ in 0..20 {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if line.contains("http://127.0.0.1:") && line.contains("/mcp") {
            found = true;
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(found, "应打印监听地址");
}
