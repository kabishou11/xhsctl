//! CLI 黑盒测试：输出信封、退出码与未登录路径。

use std::process::Command;

use serde_json::Value;

mod common;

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

static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn temp_home() -> String {
    let dir = std::env::temp_dir().join(format!("xhsctl-cli-test-{}", std::process::id()));
    let home = dir.join(format!("case-{}", rand_suffix()));
    std::fs::create_dir_all(&home).expect("创建测试目录");
    home.display().to_string()
}

fn rand_suffix() -> u128 {
    let seq = u128::from(TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    (seq << 96) | nanos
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
fn completions_emit_raw_scripts_for_shells() {
    let home = temp_home();
    for (shell, marker) in [
        ("bash", "_xhsctl"),
        ("zsh", "#compdef xhsctl"),
        ("fish", "complete -c xhsctl"),
        ("powershell", "xhsctl"),
    ] {
        let (code, stdout, stderr) = run_raw_env(&["completions", shell], &home, &[]);
        assert_eq!(code, 0, "{shell}: {stderr}");
        assert!(stdout.contains(marker), "{shell}: {stdout}");
        assert!(
            !stdout.trim_start().starts_with("{\n  \"ok\""),
            "{shell} 应输出原始脚本而不是 JSON 信封"
        );
    }
    let output = Command::new(env!("CARGO_BIN_EXE_xhsctl"))
        .args(["completions", "tcsh"])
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

    // doctor 能看到 db 且完整性检查通过
    let (_, doctor, _) = run(&["--format", "json", "doctor"], &home);
    assert_eq!(doctor["data"]["db_present"], true);
    assert_eq!(doctor["data"]["db_integrity_ok"], true);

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

fn run_raw_env(args: &[&str], home: &str, extra_env: &[(&str, &str)]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xhsctl"));
    command.args(args).env("XHSCTL_HOME", home);
    for (key, value) in extra_env {
        command.env(key, value);
    }
    let output = command.output().expect("运行 xhsctl");
    let code = output.status.code().unwrap_or(-1);
    (
        code,
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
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
fn skill_install_writes_all_modules_and_preserves_local_profile() {
    let home = temp_home();
    let target = format!("{home}/skills");
    let (code, json, _) = run(
        &["--format", "json", "skill", "install", "--dir", &target],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["installed"], true);
    assert_eq!(json["data"]["skills"].as_array().unwrap().len(), 8);
    let tool_skill =
        std::fs::read_to_string(format!("{target}/xhsctl/SKILL.md")).expect("xhsctl SKILL.md");
    assert!(tool_skill.starts_with("---\nname: xhsctl\n"));
    assert!(tool_skill.contains("xhs_search_notes"), "列出 MCP 工具");
    let voice_skill = std::fs::read_to_string(format!("{target}/xhs-voice/SKILL.md"))
        .expect("xhs-voice SKILL.md");
    assert!(voice_skill.contains("本人真实素材"));

    let template = std::path::Path::new(&home).join("operator-profile.template.md");
    assert!(template.exists(), "缺少本机账号资料空白模板");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&template).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "本机账号资料模板权限应为 0600");
    }
    let private_profile = std::path::Path::new(&home).join("operator-profile.md");
    std::fs::write(&private_profile, "user-authored-profile").expect("写测试私有资料");
    let (second_code, second, _) = run(
        &["--format", "json", "skill", "install", "--dir", &target],
        &home,
    );
    assert_eq!(second_code, 0);
    assert_eq!(second["data"]["profile_template_created"], false);
    assert_eq!(
        std::fs::read_to_string(private_profile).unwrap(),
        "user-authored-profile",
        "重复安装不能覆盖用户资料"
    );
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
fn mcp_install_codex_toml_config_merges_and_backs_up() {
    let home = temp_home();
    let env = [("HOME", home.as_str())];
    let codex_dir = std::path::Path::new(&home).join(".codex");
    std::fs::create_dir_all(&codex_dir).expect("创建 .codex");
    let config_path = codex_dir.join("config.toml");
    std::fs::write(
        &config_path,
        "model = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"other\"\n",
    )
    .expect("写入已有 TOML");

    let (code, json, _) = run_env(
        &["--format", "json", "mcp", "install", "--client", "codex"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["clients"][0]["installed"], true, "{json}");
    assert_eq!(json["data"]["clients"][0]["client"], "codex");
    let text = std::fs::read_to_string(&config_path).expect("读取 TOML");
    assert!(text.contains("model = \"gpt-5\""), "{text}");
    assert!(text.contains("[mcp_servers.other]"), "{text}");
    assert!(text.contains("[mcp_servers.xhsctl]"), "{text}");
    assert!(text.contains("args = [\"mcp\"]"), "{text}");

    // 再次安装：先备份，且不破坏其他配置
    let (code, json, _) = run_env(
        &["--format", "json", "mcp", "install", "--client", "codex"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    let backup = codex_dir.join("config.xhsctl.bak");
    assert!(backup.exists(), "第二次安装应留下备份");
    let backup_text = std::fs::read_to_string(backup).expect("读取备份");
    assert!(backup_text.contains("model = \"gpt-5\""), "{backup_text}");
    assert!(
        backup_text.contains("[mcp_servers.xhsctl]"),
        "{backup_text}"
    );
    let text = std::fs::read_to_string(&config_path).expect("读取 TOML 2");
    assert!(text.contains("[mcp_servers.xhsctl]"), "{text}");
    assert_eq!(
        text.matches("[mcp_servers.xhsctl]").count(),
        1,
        "不应重复写入多个 xhsctl 表"
    );
    // doctor 识别 Codex 配置已安装
    let (code, json, _) = run_env(&["--format", "json", "doctor"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert!(
        json["data"]["mcp_clients"]
            .as_array()
            .expect("clients")
            .iter()
            .any(|entry| entry["client"] == "codex" && entry["installed"] == true),
        "{json}"
    );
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

fn temp_png(home: &str) -> String {
    let mut bytes = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    bytes.extend_from_slice(&100u32.to_be_bytes());
    bytes.extend_from_slice(&50u32.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    let path = std::path::Path::new(home).join("sample.png");
    std::fs::write(&path, bytes).expect("写入测试图片");
    path.display().to_string()
}

#[test]
fn creator_publish_previews_without_yes() {
    let home = temp_home();
    let png = temp_png(&home);
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "creator",
            "publish",
            "--title",
            "测试标题",
            "--desc",
            "正文",
            "--topics",
            "话题1,话题2",
            "--images",
            &png,
        ],
        &home,
    );
    assert_eq!(code, 0, "默认是 dry-run 预览");
    assert_eq!(json["ok"], true);
    assert_eq!(json["data"]["dry_run"], true);
    assert_eq!(json["data"]["title"], "测试标题");
    assert_eq!(
        json["data"]["topics"],
        serde_json::json!(["话题1", "话题2"])
    );
    assert_eq!(json["data"]["images"][0]["width"], 100);
    assert_eq!(json["data"]["images"][0]["height"], 50);
    assert_eq!(json["data"]["privacy_type"], 0, "不传 --privacy 时默认公开");
    assert!(json["data"]["privacy_warning"].is_null());
    assert!(
        json["data"]["note"]
            .as_str()
            .unwrap_or("")
            .contains("--yes")
    );

    // 显式 --privacy 1：仍允许，但输出提醒「仅自己可见不会获得曝光」
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "creator",
            "publish",
            "--title",
            "测试标题",
            "--images",
            &png,
            "--privacy",
            "1",
        ],
        &home,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["privacy_type"], 1);
    assert!(
        json["data"]["privacy_warning"]
            .as_str()
            .unwrap_or("")
            .contains("仅自己可见"),
        "仅自己可见应给出提醒: {json}"
    );

    // --yes 才会走真实路径；没有 Creator 会话时退出码 3
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "creator",
            "publish",
            "--title",
            "测试标题",
            "--images",
            &png,
            "--yes",
        ],
        &home,
    );
    assert_eq!(code, 3, "未登录 Creator 退出码");
    assert_eq!(json["error"]["kind"], "not-logged-in");
    assert!(
        json["error"]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("creator login")
    );
}

#[test]
fn creator_status_reports_envelope() {
    let home = temp_home();
    let (code, json, _) = run(&["--format", "json", "creator", "status"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["platform"], "creator");
    assert_eq!(json["data"]["logged_in"], false);
    let (code, json, _) = run(&["--format", "json", "creator", "logout"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["cleared"], true);
}

#[test]
fn live_and_im_commands_guard_and_login() {
    let home = temp_home();
    let (code, json, _) = run(&["--format", "json", "live", "room", "123"], &home);
    assert_eq!(code, 3, "直播接口需要登录");
    assert_eq!(json["error"]["kind"], "not-logged-in");

    let (code, json, _) = run(&["--format", "json", "im", "chats"], &home);
    assert_eq!(code, 3, "私信接口需要登录");
    assert_eq!(json["error"]["kind"], "not-logged-in");

    let (code, json, _) = run(
        &["--format", "json", "im", "send", "u2", "--content", "你好"],
        &home,
    );
    assert_eq!(code, 8, "写操作未确认 → write-blocked");
    assert_eq!(json["error"]["kind"], "write-blocked");
    assert!(
        json["error"]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("--yes")
    );
}

#[test]
fn creator_publish_media_selection_guards() {
    let home = temp_home();
    let (code, json, _) = run(
        &["--format", "json", "creator", "publish", "--title", "t"],
        &home,
    );
    assert_eq!(code, 2, "缺少 --images/--video → 用法错误");
    assert!(
        json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("--images")
    );
    let png = temp_png(&home);
    let (code, json, _) = run(
        &[
            "--format", "json", "creator", "publish", "--title", "t", "--images", &png, "--video",
            "x.mp4",
        ],
        &home,
    );
    assert_eq!(code, 2, "--video 与 --images 不能同时使用");
    assert!(
        json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("--images")
    );
}

#[test]
fn risk_commands_and_guard() {
    let home = temp_home();
    let (code, json, _) = run(&["--format", "json", "risk", "status"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["active"], false);

    let (code, json, _) = run(&["--format", "json", "risk", "verify"], &home);
    assert_eq!(code, 0);
    let steps = json["data"]["steps"].as_array().expect("steps");
    assert_eq!(steps.len(), 5);
    assert!(
        steps
            .iter()
            .any(|step| step.as_str().unwrap_or("").contains("通知中心")),
        "{json}"
    );
    // 没有待验证记录时 --qr 直接用法错误（不发网络请求）
    let (code, json, _) = run(&["--format", "json", "risk", "verify", "--qr"], &home);
    assert_eq!(code, 2);
    assert_eq!(json["error"]["kind"], "usage");

    // 模拟上一次 461 + 已登录会话：后续命令被本地守卫拦截（退出码 6，不发请求）
    let home_path = std::path::Path::new(&home);
    std::fs::write(
        home_path.join("risk.json"),
        r#"{"triggered_at":1000,"status":461,"verify_uuid":"v1","verify_type":"slide"}"#,
    )
    .expect("写入 risk.json");
    std::fs::write(
        home_path.join("session.json"),
        r#"{"cookies":"a1=abc; web_session=ws; webId=wid; loadts=1760000000000","user_id":"u1"}"#,
    )
    .expect("写入 session.json");

    let (code, json, _) = run(&["--format", "json", "me"], &home);
    assert_eq!(code, 6, "风控暂停期间拒绝发请求");
    assert_eq!(json["error"]["kind"], "risk-verify");
    assert!(
        json["error"]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("risk verify")
    );

    let (code, json, _) = run(&["--format", "json", "doctor"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["risk_active"], true);
    assert_eq!(json["data"]["risk_status"], 461);

    let (code, json, _) = run(&["--format", "json", "risk", "clear"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["cleared"], true);
    assert_eq!(json["data"]["rate_halved"], true);

    let (code, json, _) = run(&["--format", "json", "risk", "status"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["active"], false);
    assert_eq!(json["data"]["rate_halved"], true);
}

#[test]
fn audit_list_shows_local_write_records() {
    let home = temp_home();
    let (code, _, _) = run(&["--format", "json", "logout"], &home);
    assert_eq!(code, 0);
    let (code, json, _) = run(&["--format", "json", "audit", "list"], &home);
    assert_eq!(code, 0);
    let items = json["data"]["items"].as_array().expect("items");
    assert!(
        items.iter().any(|item| item["action"] == "session_logout"
            && item["state"] == "success"
            && item["ok"] == true),
        "审计应包含 logout 记录: {items:?}"
    );
    assert_eq!(json["meta"]["count"], items.len());
}

#[test]
fn mcp_http_non_loopback_requires_token() {
    let home = temp_home();
    let output = Command::new(env!("CARGO_BIN_EXE_xhsctl"))
        .args(["mcp", "--http", "0.0.0.0:0"])
        .env("XHSCTL_HOME", &home)
        .output()
        .expect("运行 xhsctl");
    assert_eq!(
        output.status.code(),
        Some(2),
        "非回环地址无 token → 用法错误"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--token"), "{stderr}");

    let output = Command::new(env!("CARGO_BIN_EXE_xhsctl"))
        .args(["mcp", "--http", "0.0.0.0:0", "--token", "short"])
        .env("XHSCTL_HOME", &home)
        .output()
        .expect("运行 xhsctl");
    assert_eq!(output.status.code(), Some(2), "短 token 也应拒绝");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("至少 16"), "{stderr}");
}

#[test]
fn track_all_and_overview_offline_on_empty_db() {
    let home = temp_home();
    let (code, json, _) = run(&["--format", "json", "track", "--all"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["refreshed"], true);
    assert_eq!(json["data"]["tracked_total"], 0);
    assert_eq!(json["data"]["items"], serde_json::json!([]));

    let (code, json, _) = run(&["--format", "json", "overview", "--offline"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["offline"], true);
    assert_eq!(json["data"]["notes"]["tracked_total"], 0);
    assert_eq!(json["data"]["notifications"], Value::Null);
    assert_eq!(json["data"]["notifications_skipped"], Value::Null);

    // 既没 url 也没 --all → 用法错误
    let (code, json, _) = run(&["--format", "json", "track"], &home);
    assert_eq!(code, 2);
    assert!(
        json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("--all")
    );
}

#[test]
fn export_series_and_json_variants() {
    let home = temp_home();
    let series_csv = format!("{home}/series.csv");
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "export",
            "--out",
            &series_csv,
            "--series",
        ],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["series"], true);
    let csv = std::fs::read_to_string(&series_csv).expect("series csv");
    assert!(csv.starts_with("note_id,title,user_id,user_name,ts,liked,collected,comment,share\n"));

    let json_out = format!("{home}/snapshot.json");
    let (code, json, _) = run(
        &[
            "--format", "json", "export", "--out", &json_out, "--json", "--series",
        ],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["format"], "json");
    let payload: Value =
        serde_json::from_str(&std::fs::read_to_string(&json_out).expect("json file"))
            .expect("json");
    assert_eq!(payload["notes"], serde_json::json!([]));

    // XLSX：Notes + Series 两个工作表（Stored ZIP，可直接打开）
    let xlsx_out = format!("{home}/out.xlsx");
    let (code, json, _) = run(
        &[
            "--format", "json", "export", "--out", &xlsx_out, "--xlsx", "--series",
        ],
        &home,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["format"], "xlsx");
    assert_eq!(json["data"]["series"], true);
    let bytes = std::fs::read(&xlsx_out).expect("xlsx 文件");
    assert_eq!(&bytes[..4], b"PK\x03\x04");
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("xl/worksheets/sheet1.xml"));
    assert!(text.contains("xl/worksheets/sheet2.xml"));
    assert!(text.contains("<autoFilter"));

    // --json 与 --xlsx 互斥（clap 用法错误退出 2）
    let output = Command::new(env!("CARGO_BIN_EXE_xhsctl"))
        .args(["export", "--json", "--xlsx"])
        .env("XHSCTL_HOME", &home)
        .output()
        .expect("运行 xhsctl");
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn db_backup_and_restore_require_yes() {
    let home = temp_home();
    let backup = format!("{home}/backup.db");
    let (code, json, _) = run(
        &["--format", "json", "db", "backup", "--out", &backup],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["backed_up"], true);
    assert!(std::path::Path::new(&backup).exists());

    // 重复备份拒绝覆盖
    let (code, json, _) = run(
        &["--format", "json", "db", "backup", "--out", &backup],
        &home,
    );
    assert_eq!(code, 1);
    assert!(
        json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("已存在")
    );

    // restore 未带 --yes → write-blocked
    let (code, json, _) = run(&["--format", "json", "db", "restore", &backup], &home);
    assert_eq!(code, 8);
    assert_eq!(json["error"]["kind"], "write-blocked");

    let (code, json, _) = run(
        &["--format", "json", "db", "restore", &backup, "--yes"],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["restored"], true);
    assert!(json["data"]["auto_backup"].is_string());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "选题 CRUD/筛选/日期校验/删除/表格输出端到端覆盖"
)]
fn topic_library_crud_and_search() {
    let home = temp_home();
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "topic",
            "add",
            "咖啡探店",
            "--conclusion",
            "中位点赞 100",
            "--plan-date",
            "2026-12-31",
        ],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["added"], true);
    let id = json["data"]["id"].as_i64().expect("id");

    let (code, _, _) = run(
        &[
            "--format",
            "json",
            "topic",
            "add",
            "咖啡器具",
            "--status",
            "planned",
        ],
        &home,
    );
    assert_eq!(code, 0);

    // 未知状态 → 用法错误
    let (code, json, _) = run(
        &["--format", "json", "topic", "add", "x", "--status", "bogus"],
        &home,
    );
    assert_eq!(code, 2);
    assert!(
        json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("状态")
    );

    // 本地检索 + 状态过滤
    let (code, json, _) = run(
        &["--format", "json", "topic", "list", "--keyword", "探店"],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["items"].as_array().expect("items").len(), 1);
    assert_eq!(json["data"]["items"][0]["keyword"], "咖啡探店");

    let (code, json, _) = run(
        &["--format", "json", "topic", "list", "--status", "planned"],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["items"][0]["keyword"], "咖啡器具");

    // 更新
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "topic",
            "update",
            &id.to_string(),
            "--status",
            "drafted",
            "--conclusion",
            "改成测评角度",
        ],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["updated"], true);
    let (_, json, _) = run(
        &["--format", "json", "topic", "list", "--keyword", "探店"],
        &home,
    );
    assert_eq!(json["data"]["items"][0]["status"], "drafted");
    assert_eq!(json["data"]["items"][0]["conclusion"], "改成测评角度");
    let (code, table, _) = run_raw_env(
        &["--format", "table", "topic", "list", "--keyword", "探店"],
        &home,
        &[],
    );
    assert_eq!(code, 0);
    assert!(table.contains("咖啡探店"), "{table}");
    assert!(table.contains("drafted"), "{table}");

    // 计划日期格式本地校验（非法日期拒绝写入）
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "topic",
            "add",
            "坏日期选题",
            "--plan-date",
            "2026-02-30",
        ],
        &home,
    );
    assert_eq!(code, 2);
    assert_eq!(json["error"]["kind"], "usage");
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "topic",
            "update",
            &id.to_string(),
            "--plan-date",
            "2026/12/31",
        ],
        &home,
    );
    assert_eq!(code, 2);
    assert_eq!(json["error"]["kind"], "usage");

    // 删除 + 删除不存在 → not-found(5)
    let (code, json, _) = run(
        &["--format", "json", "topic", "remove", &id.to_string()],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["removed"], true);
    let (code, _, _) = run(
        &["--format", "json", "topic", "remove", &id.to_string()],
        &home,
    );
    assert_eq!(code, 5);
}

#[test]
fn benchmark_list_crud_and_filters() {
    let home = temp_home();
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "benchmark",
            "add",
            "https://www.xiaohongshu.com/user/profile/u-1",
            "--name",
            "对标A",
            "--note",
            "封面风格",
            "--tags",
            "美妆,测评",
        ],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["user_id"], "u-1");

    let (code, _, _) = run(
        &[
            "--format",
            "json",
            "benchmark",
            "add",
            "u-2",
            "--tags",
            "咖啡",
        ],
        &home,
    );
    assert_eq!(code, 0);

    let (code, json, _) = run(
        &["--format", "json", "benchmark", "list", "--tag", "美妆"],
        &home,
    );
    assert_eq!(code, 0);
    let items = json["data"]["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["user_name"], "对标A");
    assert_eq!(items[0]["note"], "封面风格");

    let (code, json, _) = run(&["--format", "json", "benchmark", "remove", "u-2"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["removed"], true);
    let (code, _, _) = run(&["--format", "json", "benchmark", "remove", "u-2"], &home);
    assert_eq!(code, 5);
}

#[test]
fn new_read_commands_require_login_and_validate_usage() {
    let home = temp_home();
    for args in [
        vec!["--format", "json", "discover", "trending"],
        vec!["--format", "json", "discover", "channels"],
        vec!["--format", "json", "pgy", "categories"],
        vec!["--format", "json", "qf", "categories"],
        vec!["--format", "json", "research", "咖啡"],
        vec!["--format", "json", "collect", "search", "咖啡"],
        vec![
            "--format",
            "json",
            "search",
            "咖啡",
            "--note-time",
            "2",
            "--distance",
            "1",
        ],
    ] {
        let (code, json, _) = run(&args, &home);
        assert_eq!(code, 3, "{args:?} 未登录应退出 3");
        assert_eq!(json["error"]["kind"], "not-logged-in", "{args:?}");
    }

    // 用户列表模式互斥
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "user",
            "https://www.xiaohongshu.com/user/profile/u-1",
            "--notes",
            "--likes",
        ],
        &home,
    );
    assert_eq!(code, 2);
    assert!(
        json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("只能选一个")
    );
}

#[test]
fn asset_library_add_list_remove() {
    let home = temp_home();
    let png = temp_png(&home);
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "asset",
            "add",
            &png,
            "--tags",
            "封面,测试",
        ],
        &home,
    );
    assert_eq!(code, 0);
    let item = &json["data"]["items"][0];
    assert_eq!(item["kind"], "image");
    assert_eq!(item["width"], 100);
    assert_eq!(item["height"], 50);
    let id = item["id"].as_i64().expect("id");

    let (code, json, _) = run(&["--format", "json", "asset", "list"], &home);
    assert_eq!(code, 0);
    let items = json["data"]["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["tags"], "封面,测试");

    let (code, _, _) = run(
        &["--format", "json", "asset", "remove", &id.to_string()],
        &home,
    );
    assert_eq!(code, 0);
    let (code, _, _) = run(
        &["--format", "json", "asset", "remove", &id.to_string()],
        &home,
    );
    assert_eq!(code, 5);

    let bad = format!("{home}/bad.bin");
    std::fs::write(&bad, b"not media").expect("写入垃圾文件");
    let (code, _, _) = run(&["--format", "json", "asset", "add", &bad], &home);
    assert_eq!(code, 1);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "内容日历端到端覆盖 JSON/Markdown/表格/非法日期"
)]
fn topic_calendar_groups_and_marks_overdue() {
    let home = temp_home();
    for args in [
        vec![
            "逾期选题",
            "--status",
            "planned",
            "--plan-date",
            "2026-12-20",
            "--conclusion",
            "需要补上",
        ],
        vec![
            "未来选题",
            "--status",
            "planned",
            "--plan-date",
            "2026-12-31",
            "--conclusion",
            "下周发布",
        ],
        vec![
            "已发布旧题",
            "--status",
            "published",
            "--plan-date",
            "2026-12-22",
        ],
        vec![
            "超范围选题",
            "--status",
            "planned",
            "--plan-date",
            "2027-03-01",
        ],
        vec!["无日期选题", "--status", "planned"],
        vec![
            "已放弃选题",
            "--status",
            "dropped",
            "--plan-date",
            "2026-12-25",
        ],
    ] {
        let mut full = vec!["--format", "json", "topic", "add"];
        full.extend(args);
        let (code, json, _) = run(&full, &home);
        assert_eq!(code, 0, "{json}");
    }
    let md_path = format!("{home}/calendar.md");
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "topic",
            "calendar",
            "--as-of",
            "2026-12-24",
            "--days",
            "30",
            "--md",
            &md_path,
        ],
        &home,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["today"], "2026-12-24");
    assert_eq!(json["data"]["to"], "2027-01-23");
    let groups = json["data"]["groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 1, "{json}");
    assert_eq!(groups[0]["date"], "2026-12-31");
    assert_eq!(groups[0]["items"][0]["keyword"], "未来选题");
    let overdue = json["data"]["overdue"].as_array().expect("overdue");
    assert_eq!(overdue.len(), 1, "{json}");
    assert_eq!(overdue[0]["keyword"], "逾期选题");
    assert_eq!(json["meta"]["count"], 2);
    assert_eq!(json["meta"]["scheduled"], 1);
    assert_eq!(json["meta"]["overdue"], 1);
    let md = std::fs::read_to_string(&md_path).expect("日历 Markdown");
    assert!(md.starts_with("# 内容日历（2026-12-24 起 30 天）"), "{md}");
    assert!(md.contains("### 2026-12-31"), "{md}");
    assert!(md.contains("未来选题"), "{md}");
    assert!(md.contains("逾期未完成"), "{md}");

    let (code, table, _) = run_raw_env(
        &[
            "--format",
            "table",
            "topic",
            "calendar",
            "--as-of",
            "2026-12-24",
            "--days",
            "30",
        ],
        &home,
        &[],
    );
    assert_eq!(code, 0);
    assert!(
        table.contains("内容日历 2026-12-24 ~ 2027-01-23"),
        "{table}"
    );
    assert!(table.contains("未来选题"), "{table}");

    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "topic",
            "calendar",
            "--as-of",
            "2026-99-99",
        ],
        &home,
    );
    assert_eq!(code, 2);
    assert_eq!(json["error"]["kind"], "usage");
}

#[test]
fn mock_collect_fast_mode_skips_detail_requests() {
    let home = temp_home();
    let server = common::MockServer::start();
    common::write_mock_session(&home);
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];
    let out = format!("{home}/collect-fast");
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "collect",
            "search",
            "咖啡",
            "--limit",
            "2",
            "--no-detail",
            "--xlsx",
            "--sort",
            "2",
            "--note-time",
            "2",
            "--out",
            &out,
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["filters"]["sort"], 2, "{json}");
    assert_eq!(json["data"]["filters"]["note_time"], 2, "{json}");
    let items = json["data"]["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["title"], "咖啡探店指南");
    assert_eq!(items[0]["liked"], 12000);
    assert!(std::path::Path::new(&out).join("notes.csv").exists());
    assert!(std::path::Path::new(&out).join("notes.xlsx").exists());
    let note_dir = items[0]["dir"].as_str().expect("dir");
    let note_md =
        std::fs::read_to_string(std::path::Path::new(note_dir).join("note.md")).expect("note.md");
    assert!(note_md.starts_with("# 咖啡探店指南"), "{note_md}");
    let requests = server.requests();
    assert!(
        requests
            .iter()
            .any(|line| line.contains("/api/sns/web/v1/search/notes"))
    );
    assert!(
        !requests
            .iter()
            .any(|line| line.contains("/api/sns/web/v1/feed")),
        "快速模式不应抓取笔记详情: {requests:?}"
    );

    // --no-detail 与 --with-media 互斥
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "collect",
            "search",
            "咖啡",
            "--no-detail",
            "--with-media",
            "--out",
            &out,
        ],
        &home,
        &env,
    );
    assert_eq!(code, 2);
    assert_eq!(json["error"]["kind"], "usage");
}

#[test]
fn mock_explicit_xsec_token_options() {
    let home = temp_home();
    let server = common::MockServer::start();
    common::write_mock_session(&home);
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];

    // 显式 token 覆盖缓存，裸 note_id 不应回退抓 HTML
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "note",
            "note-1",
            "--xsec-token",
            "tok-explicit",
            "--xsec-source",
            "pc_explicit",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["id"], "note-1");

    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "comments",
            "note-1",
            "--xsec-token",
            "tok-explicit",
            "--limit",
            "5",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["note_id"], "note-1");

    let requests = server.requests();
    assert!(
        !requests.iter().any(|line| line.contains("/explore/note-1")),
        "显式 xsec_token 不应触发 HTML 兜底: {requests:?}"
    );

    // 与批量模式互斥
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "track",
            "--all",
            "--xsec-token",
            "tok-explicit",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 2, "{json}");
    assert!(
        json["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("--xsec-token")),
        "{json}"
    );
}

#[test]
fn mock_share_text_and_short_link_refs() {
    let home = temp_home();
    let server = common::MockServer::start();
    common::write_mock_session(&home);
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];

    // 1) 整段分享文案 + xhslink 短链 → 解析 302 → 笔记详情
    let share_text =
        "74 咖啡探店指南 http://xhslink.com/a/short，复制本条信息，打开【小红书】App查看精彩内容！";
    let (code, json, _) = run_env(&["--format", "json", "note", share_text], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["id"], "note-3");
    let requests = server.requests();
    assert!(
        requests.iter().any(|line| line == "GET /a/short"),
        "应请求短链地址: {requests:?}"
    );

    // 2) 整段分享文案 + 直链（带 xsec_token 与 xsec_source）
    let direct = "看看这个 https://www.xiaohongshu.com/explore/note-1?xsec_token=tok-1&xsec_source=pc_share 不错";
    let (code, json, _) = run_env(&["--format", "json", "comments", direct], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["note_id"], "note-1");

    // 3) track 也接受分享文案 + 短链，并写入指标库
    let (code, json, _) = run_env(&["--format", "json", "track", share_text], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["tracked"], true);
    assert_eq!(json["data"]["note_id"], "note-3");

    // 4) user / collect user / benchmark 接受含用户主页链接的分享文案
    let user_text = "推荐关注 https://www.xiaohongshu.com/user/profile/u1 的主页";
    let (code, json, _) = run_env(&["--format", "json", "user", user_text], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["user_id"], "u1");
    let collect_user_out = format!("{home}/collect-user-share");
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "collect",
            "user",
            user_text,
            "--no-detail",
            "--limit",
            "2",
            "--out",
            &collect_user_out,
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["kind"], "user");
    assert_eq!(json["data"]["user_id"], "u1");
    assert_eq!(json["data"]["items"].as_array().expect("items").len(), 2);
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "benchmark",
            "analyze",
            user_text,
            "--limit",
            "2",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["user_id"], "u1");
    assert_eq!(json["data"]["analysis"]["count"], 2);
}

#[test]
fn mock_benchmark_analyze_end_to_end() {
    let home = temp_home();
    let server = common::MockServer::start();
    common::write_mock_session(&home);
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];
    let md_path = format!("{home}/benchmark-brief.md");
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "benchmark",
            "analyze",
            "https://www.xiaohongshu.com/user/profile/u1",
            "--limit",
            "5",
            "--md",
            &md_path,
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["user_id"], "u1");
    assert_eq!(json["data"]["md_out"], md_path);
    let brief = std::fs::read_to_string(&md_path).expect("对标简报");
    assert!(brief.starts_with("# 对标分析：u1"), "{brief}");
    assert!(brief.contains("## 互动分布"), "{brief}");
    assert!(brief.contains("咖啡探店指南"), "{brief}");
    assert_eq!(json["data"]["analysis"]["count"], 2);
    assert_eq!(json["data"]["analysis"]["liked"]["max"], 12000);
    assert_eq!(json["data"]["top_notes"][0]["note_id"], "note-1");
    assert_eq!(json["data"]["top_notes"][0]["liked"], 12000);
    assert_eq!(json["meta"]["count"], 2);
    let requests = server.requests();
    assert!(
        requests
            .iter()
            .any(|line| line.contains("/api/sns/web/v1/user/otherinfo"))
    );
    assert!(
        requests
            .iter()
            .any(|line| line.contains("/api/sns/web/v1/user_posted"))
    );

    // 也可直接传 user_id；非法链接用法错误
    let (code, json, _) = run_env(
        &["--format", "json", "benchmark", "analyze", "u1"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["analysis"]["count"], 2);
}

#[test]
fn mock_pgy_and_qf_read_commands_end_to_end() {
    let home = temp_home();
    let server = common::MockServer::start();
    common::write_mock_session(&home);
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];

    let (code, json, _) = run_env(&["--format", "json", "pgy", "categories"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["name"], "美妆");
    assert_eq!(json["data"]["items"][1]["children"][0], "探店");

    let (code, json, _) = run_env(
        &["--format", "json", "pgy", "users", "--limit", "2"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["meta"]["count"], 2);
    assert_eq!(json["data"]["items"][0]["userId"], "k1");

    let (code, json, _) = run_env(&["--format", "json", "pgy", "user", "k1"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["data"]["nickname"], "博主A");
    let (code, json, _) = run_env(&["--format", "json", "pgy", "fans", "k1"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["data"]["fans"], 1000);
    let (code, json, _) = run_env(
        &["--format", "json", "pgy", "fans-history", "k1"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["data"]["list"][0]["value"], 12);
    let (code, json, _) = run_env(&["--format", "json", "pgy", "notes", "k1"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["data"]["notes"][0]["noteId"], "n1");
    let (code, json, _) = run_env(&["--format", "json", "pgy", "self-info"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["data"]["userId"], "brand-1");

    let (code, json, _) = run_env(&["--format", "json", "qf", "categories"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["first_category"], "美食");
    let (code, json, _) = run_env(
        &["--format", "json", "qf", "users", "--limit", "2"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["meta"]["count"], 2);
    assert_eq!(json["data"]["items"][0]["buyer_id"], "d1");
    for (sub, key) in [
        ("user", "buyer_id"),
        ("cooperation", "list"),
        ("shop", "list"),
        ("item", "list"),
        ("fans", "fans"),
    ] {
        let (code, json, _) = run_env(&["--format", "json", "qf", sub, "d1"], &home, &env);
        assert_eq!(code, 0, "{sub}: {json}");
        assert!(!json["data"]["data"][key].is_null(), "{sub}: {json}");
    }

    let requests = server.requests();
    assert!(
        requests
            .iter()
            .any(|line| line.contains("/api/solar/user/info"))
    );
    assert!(
        requests
            .iter()
            .any(|line| line.contains("/api/solar/cooperator/blogger/track"))
    );
    assert!(
        requests
            .iter()
            .any(|line| line.contains("/api/solar/cooperator/blogger/v2"))
    );
    assert!(
        requests
            .iter()
            .any(|line| line.contains("/api/draco/distributor-square/distributors"))
    );
    assert!(
        requests
            .iter()
            .any(|line| line.contains("/api/draco/distributor-square/distribuitor/detail/fans"))
    );
}

#[test]
fn asset_scan_collects_supported_files_and_reports_skips() {
    let home = temp_home();
    let root = std::path::Path::new(&home).join("assets");
    std::fs::create_dir_all(root.join("nested")).expect("建素材目录");
    let png = temp_png(&home);
    std::fs::copy(&png, root.join("a.png")).expect("复制 png");
    std::fs::copy(&png, root.join("nested/b.png")).expect("复制 nested png");
    std::fs::write(root.join("bad.png"), b"not an image").expect("写坏 png");
    std::fs::write(root.join("ignore.txt"), b"text").expect("写 txt");

    // 非递归只扫当前目录（a.png 成功、bad.png 跳过；nested 不进入）
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "asset",
            "scan",
            &root.display().to_string(),
            "--tags",
            "批量",
        ],
        &home,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["meta"]["count"], 1, "{json}");
    assert_eq!(json["meta"]["skipped"], 1, "{json}");
    assert!(
        json["data"]["skipped"][0]["path"]
            .as_str()
            .unwrap_or("")
            .ends_with("bad.png")
    );

    // 递归扫描补上 nested/b.png，并去重（a.png 已登记）
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "asset",
            "scan",
            &root.display().to_string(),
            "--recursive",
        ],
        &home,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"].as_array().expect("items").len(), 2);
    let (_, json, _) = run(&["--format", "json", "asset", "list"], &home);
    assert_eq!(json["data"]["items"].as_array().expect("items").len(), 2);
}

#[test]
fn creator_publish_checklist_reports_and_blocks_yes() {
    let home = temp_home();
    let png = temp_png(&home);
    let long_title = "这是一个超过二十个字符限制的非常非常长的标题用来测试检查清单";
    let (code, json, _) = run(
        &[
            "--format", "json", "creator", "publish", "--title", long_title, "--images", &png,
        ],
        &home,
    );
    assert_eq!(code, 0, "预览仍然成功并展示检查结果");
    assert_eq!(json["data"]["dry_run"], true);
    assert_eq!(json["data"]["checklist_ok"], false);
    let checks = json["data"]["checks"].as_array().expect("checks");
    let title_check = checks
        .iter()
        .find(|check| check["name"] == "title")
        .expect("title check");
    assert_eq!(title_check["ok"], false);

    // 检查未通过时 --yes 被拦截（不发送请求）
    let (code, json, _) = run(
        &[
            "--format", "json", "creator", "publish", "--title", long_title, "--images", &png,
            "--yes",
        ],
        &home,
    );
    assert_eq!(code, 8, "发布前检查未通过 → write-blocked");
    assert_eq!(json["error"]["kind"], "write-blocked");
    assert!(
        json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("发布前检查未通过")
    );

    // 被拦截的写操作也落审计：state=blocked、ok=false
    let (code, audit, _) = run(&["--format", "json", "audit", "list"], &home);
    assert_eq!(code, 0, "{audit}");
    let blocked = audit["data"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|entry| entry["action"] == "creator_publish")
        .expect("应写入 blocked 审计");
    assert_eq!(blocked["state"], "blocked");
    assert_eq!(blocked["ok"], false);
    assert!(
        blocked["detail"]
            .as_str()
            .unwrap_or("")
            .contains("发布前检查未通过"),
        "{blocked}"
    );

    // 合法标题的预览 checklist_ok 为 true
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "creator",
            "publish",
            "--title",
            "合规标题",
            "--images",
            &png,
        ],
        &home,
    );
    assert_eq!(code, 0);
    assert_eq!(json["data"]["checklist_ok"], true);
}

#[test]
fn creator_history_empty_and_login_cookie_validation() {
    let home = temp_home();
    let (code, json, _) = run(&["--format", "json", "creator", "history"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["items"], serde_json::json!([]));

    // 不完整的 Cookie 被本地校验拦截（不发请求）
    let (code, json, _) = run(&["--format", "json", "login", "--cookie", "a1=only"], &home);
    assert_eq!(code, 3);
    assert_eq!(json["error"]["kind"], "not-logged-in");
    // 空 Cookie 在解析阶段被拦截（用法错误）
    let (code, json, _) = run(&["--format", "json", "login", "--cookie", "   "], &home);
    assert_eq!(code, 2);
    assert_eq!(json["error"]["kind"], "usage");
}

#[test]
fn interaction_commands_require_login() {
    let home = temp_home();
    for args in [
        vec!["--format", "json", "notify", "unread"],
        vec!["--format", "json", "notify", "mentions"],
        vec!["--format", "json", "notify", "inbox"],
        vec!["--format", "json", "im", "inbox"],
        vec!["--format", "json", "im", "chats"],
        vec![
            "--format",
            "json",
            "live",
            "listen",
            "123",
            "--seconds",
            "1",
        ],
        vec![
            "--format",
            "json",
            "comments",
            "https://www.xiaohongshu.com/explore/abc?xsec_token=t",
        ],
    ] {
        let (code, json, _) = run(&args, &home);
        assert_eq!(code, 3, "{args:?} 未登录应退出 3");
        assert_eq!(json["error"]["kind"], "not-logged-in", "{args:?}");
    }
}

#[test]
fn config_show_and_doctor_local_fields() {
    let home = temp_home();
    let (code, json, _) = run(&["--format", "json", "config", "show"], &home);
    assert_eq!(code, 0);
    assert_eq!(json["data"]["rate_limit"]["daily_budget"], 800);
    assert_eq!(json["data"]["rate_limit"]["burst"], 3);
    assert_eq!(json["data"]["retry"]["max_retries"], 3);
    assert!(
        json["data"]["files"]["risk"]
            .as_str()
            .unwrap_or("")
            .ends_with("risk.json")
    );

    let (code, json, _) = run(&["--format", "json", "doctor"], &home);
    assert_eq!(code, 0);
    let data = json["data"].as_object().expect("doctor data");
    for key in [
        "budget_remaining_today",
        "risk_triggered_at",
        "risk_recovered_at",
        "tracked_notes",
        "db_bytes",
        "skill_installed",
        "mcp_clients",
    ] {
        assert!(data.contains_key(key), "doctor 缺字段 {key}");
    }
}

#[test]
fn invalid_sign_format_is_usage_error() {
    let home = temp_home();
    let output = Command::new(env!("CARGO_BIN_EXE_xhsctl"))
        .args(["--sign-format", "bogus", "status"])
        .env("XHSCTL_HOME", &home)
        .output()
        .expect("运行 xhsctl");
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn creator_retry_requires_yes_and_history_record() {
    let home = temp_home();
    let (code, json, _) = run(&["--format", "json", "creator", "retry", "1"], &home);
    assert_eq!(code, 8, "重试发布未确认 → write-blocked");
    assert_eq!(json["error"]["kind"], "write-blocked");
    assert!(
        json["error"]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("--yes")
    );

    let (code, json, _) = run(
        &["--format", "json", "creator", "retry", "1", "--yes"],
        &home,
    );
    assert_eq!(code, 5, "不存在的发布历史 → not-found");
    assert_eq!(json["error"]["kind"], "not-found");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "端到端覆盖 me/搜索/详情/评论/追踪/报表/用户/通知/调研"
)]
fn mock_endpoints_end_to_end_flow() {
    let home = temp_home();
    common::write_mock_session(&home);
    let server = common::MockServer::start();
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];

    // 1) user/me
    let (code, json, _) = run_env(&["--format", "json", "me"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["user_id"], "u1");

    // 2) 搜索（limit 前置）
    let (code, json, _) = run_env(
        &["--format", "json", "search", "咖啡", "--limit", "2"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["meta"]["count"], 2);
    assert_eq!(json["data"]["items"][0]["id"], "note-1");

    // 3) 笔记详情
    let note_url = "https://www.xiaohongshu.com/explore/note-1?xsec_token=tok-1";
    let (code, json, _) = run_env(&["--format", "json", "note", note_url], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["id"], "note-1");

    // 4) 评论只读聚合（短序号：最近一次 search 的第 1 条）+ Markdown 简报
    let comments_md = format!("{home}/comments-brief.md");
    let (code, json, _) = run_env(
        &["--format", "json", "comments", "1", "--md", &comments_md],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["md_out"], comments_md);
    let brief = std::fs::read_to_string(&comments_md).expect("评论简报");
    assert!(brief.starts_with("# 评论分析：note-1"), "{brief}");
    assert!(brief.contains("## 高频词"), "{brief}");
    assert!(brief.contains("咖啡豆推荐"), "{brief}");
    assert!(brief.contains("## 待回复（1）"), "{brief}");
    assert_eq!(json["data"]["analysis"]["top_comments"], 1);
    assert_eq!(json["data"]["analysis"]["author_reply_rate"], 0.0);
    assert_eq!(
        json["data"]["analysis"]["pending_replies"]
            .as_array()
            .expect("pending")
            .len(),
        1
    );
    // 短序号 note 与 sub-comments
    let (code, json, _) = run_env(&["--format", "json", "note", "1"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["id"], "note-1");
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "sub-comments",
            "1",
            "c1",
            "--limit",
            "10",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["meta"]["count"], 1);
    assert_eq!(json["data"]["items"][0]["id"], "c1-1");

    // 4.5) 无 token 且本地无缓存：抓取笔记页 HTML 解析 xsec_token 后读取
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "note",
            "https://www.xiaohongshu.com/explore/note-3",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["id"], "note-3");
    assert!(
        server
            .requests()
            .iter()
            .any(|request| request.starts_with("GET /explore/note-3"))
    );

    // 5) track / track --file 批量 / track --all / report
    let (code, json, _) = run_env(&["--format", "json", "track", note_url], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["metrics"]["liked"], 12000);
    let list_path = format!("{home}/track-list.txt");
    std::fs::write(
        &list_path,
        format!("# 批量追踪清单\n\n{note_url}\nftp://example.com/not-a-note\n"),
    )
    .expect("写批量追踪文件");
    let (code, json, _) = run_env(
        &["--format", "json", "track", "--file", &list_path],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["batch"], true);
    assert_eq!(json["data"]["ok_count"], 1, "{json}");
    assert_eq!(json["data"]["failed_count"], 1, "{json}");
    assert_eq!(json["meta"]["ok"], 1);
    assert_eq!(json["meta"]["failed"], 1);
    assert_eq!(json["data"]["items"][0]["status"], "ok");
    assert_eq!(json["data"]["items"][0]["note_id"], "note-1");
    assert_eq!(json["data"]["items"][1]["status"], "failed");
    let (code, json, _) = run_env(
        &["--format", "json", "track", "--file", &list_path, "--all"],
        &home,
        &env,
    );
    assert_eq!(code, 2);
    assert_eq!(json["error"]["kind"], "usage");
    let (code, json, _) = run_env(&["--format", "json", "track", "--all"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["ok_count"], 1);
    // --stale-hours：刚采样过的笔记跳过（不再发请求）
    let requests_before_stale = server.requests().len();
    let (code, json, _) = run_env(
        &["--format", "json", "track", "--all", "--stale-hours", "24"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["ok_count"], 0);
    assert_eq!(json["data"]["skipped_fresh"], 1);
    assert_eq!(json["data"]["items"].as_array().expect("items").len(), 0);
    assert_eq!(server.requests().len(), requests_before_stale);
    let (code, json, _) = run_env(
        &["--format", "json", "track", "--all", "--stale-hours", "0"],
        &home,
        &env,
    );
    assert_eq!(code, 2);
    assert_eq!(json["error"]["kind"], "usage");
    let (code, json, _) = run_env(&["--format", "json", "report", "--days", "7"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["notes"][0]["note_id"], "note-1");
    assert!(json["data"]["notes"][0]["previous"].is_object(), "{json}");
    let html_path = format!("{home}/report.html");
    let (code, json, _) = run_env(
        &[
            "--format", "json", "report", "--days", "7", "--html", &html_path,
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["html_out"], html_path);
    let html = std::fs::read_to_string(&html_path).expect("HTML 报告");
    assert!(html.contains("xhsctl 复盘报告 · 近 7 天"));
    assert!(html.contains("咖啡探店指南"));
    assert!(html.contains("较上期"), "{html}");
    // XLSX 复盘工作簿：Summary / Notes / Daily 三个工作表
    let xlsx_path = format!("{home}/report.xlsx");
    let (code, json, _) = run_env(
        &[
            "--format", "json", "report", "--days", "7", "--xlsx", &xlsx_path,
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["xlsx_out"], xlsx_path);
    let xlsx_bytes = std::fs::read(&xlsx_path).expect("XLSX 报告");
    assert_eq!(&xlsx_bytes[..4], b"PK\x03\x04");
    let xlsx_text = String::from_utf8_lossy(&xlsx_bytes);
    assert!(xlsx_text.contains("xl/worksheets/sheet3.xml"), "三工作表");
    assert!(xlsx_text.contains("engagement_per_hour"));
    assert!(xlsx_text.contains("previous_engagement"));
    assert!(xlsx_text.contains("咖啡探店指南"));
    // 终端表格输出可读
    let (code, table, _) =
        run_raw_env(&["--format", "table", "report", "--days", "7"], &home, &env);
    assert_eq!(code, 0);
    assert!(table.contains("近 7 天"), "{table}");
    assert!(table.contains("咖啡探店指南"), "{table}");
    let (code, table, _) = run_raw_env(
        &["--format", "table", "overview", "--days", "7", "--offline"],
        &home,
        &env,
    );
    assert_eq!(code, 0);
    assert!(table.contains("追踪"), "{table}");
    assert!(table.contains("运维:"), "{table}");
    let overview_md = format!("{home}/overview-brief.md");
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "overview",
            "--days",
            "7",
            "--offline",
            "--md",
            &overview_md,
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["md_out"], overview_md);
    let brief = std::fs::read_to_string(&overview_md).expect("运营概览简报");
    assert!(brief.starts_with("# 账号运营概览（近 7 天）"), "{brief}");
    assert!(brief.contains("## 追踪表现"), "{brief}");
    assert!(brief.contains("咖啡探店指南"), "{brief}");
    assert!(brief.contains("## 运维状态"), "{brief}");
    assert!(brief.contains("- 风控: 正常"), "{brief}");

    // 风控触发后已恢复（status=461 保留用于追溯，但 recovered_at 已写入）：
    // overview 表格与 Markdown 均不能误报为“暂停”
    std::fs::write(
        format!("{home}/risk.json"),
        r#"{"triggered_at":1700000000000,"status":461,"recovered_at":1700000060000,"rate_halved":true,"trigger_count":1}"#,
    )
    .expect("写已恢复风控状态");
    let (code, table, _) = run_raw_env(
        &["--format", "table", "overview", "--days", "7", "--offline"],
        &home,
        &env,
    );
    assert_eq!(code, 0);
    assert!(table.contains("风控=正常(限流减半)"), "{table}");
    assert!(!table.contains("暂停(461)"), "{table}");
    let recovered_md = format!("{home}/overview-recovered.md");
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "overview",
            "--days",
            "7",
            "--offline",
            "--md",
            &recovered_md,
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    let recovered_brief = std::fs::read_to_string(&recovered_md).expect("已恢复概览简报");
    assert!(
        recovered_brief.contains("- 风控: 正常 · 限流减半: 是"),
        "{recovered_brief}"
    );
    std::fs::remove_file(format!("{home}/risk.json")).expect("清理测试风控状态");
    // 不带 xsec_token 的链接复用本地已追踪笔记缓存的 token
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "note",
            "https://www.xiaohongshu.com/explore/note-1",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["id"], "note-1");

    // 6) 用户信息 + 笔记列表（limit 截断）；user me 走会话 user_id
    let user_url = "https://www.xiaohongshu.com/user/profile/u1";
    let (code, json, _) = run_env(
        &["--format", "json", "user", "me", "--notes", "--limit", "1"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["kind"], "notes");
    assert_eq!(json["data"]["items"].as_array().expect("items").len(), 1);
    assert_eq!(json["meta"]["truncated"], true);
    let _ = user_url;

    // 7) 通知只读
    let (code, json, _) = run_env(&["--format", "json", "notify", "unread"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["count"], 3);
    let (code, json, _) = run_env(&["--format", "json", "notify", "mentions"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["meta"]["count"], 1);

    // 7.5) collect note（短序号）→ 目录 + info.json + detail.txt + CSV
    let collect_out = format!("{home}/collect-note");
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "collect",
            "note",
            "1",
            "--out",
            &collect_out,
            "--xlsx",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["kind"], "note");
    let items = json["data"]["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    let note_dir = items[0]["dir"].as_str().expect("dir");
    assert!(std::path::Path::new(note_dir).join("info.json").exists());
    assert!(std::path::Path::new(note_dir).join("detail.txt").exists());
    let note_md =
        std::fs::read_to_string(std::path::Path::new(note_dir).join("note.md")).expect("note.md");
    assert!(note_md.starts_with("# 咖啡探店指南"), "{note_md}");
    assert!(note_md.contains("## 正文"), "{note_md}");
    assert!(
        note_md.contains("UTC"),
        "note.md 应包含可读采集时间: {note_md}"
    );
    assert!(
        std::path::Path::new(&collect_out)
            .join("notes.csv")
            .exists()
    );
    let xlsx_path = json["data"]["xlsx"].as_str().expect("xlsx 路径");
    assert!(xlsx_path.ends_with("notes.xlsx"), "{xlsx_path}");
    let xlsx_bytes = std::fs::read(xlsx_path).expect("notes.xlsx");
    assert_eq!(&xlsx_bytes[..4], b"PK\x03\x04");
    let xlsx_text = String::from_utf8_lossy(&xlsx_bytes);
    assert!(xlsx_text.contains("咖啡探店指南"), "xlsx 应含标题");
    assert!(xlsx_text.contains("note_id"), "xlsx 应含表头");

    // 8) research --save → 选题库；--md → Markdown 调研简报
    let research_md = format!("{home}/research-brief.md");
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "research",
            "咖啡",
            "--limit",
            "2",
            "--save",
            "--md",
            &research_md,
            "--sort",
            "2",
            "--note-time",
            "2",
            "--note-type",
            "2",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["analysis"]["count"], 2);
    assert_eq!(json["data"]["filters"]["sort"], 2, "{json}");
    assert_eq!(json["data"]["filters"]["note_time"], 2, "{json}");
    assert_eq!(json["data"]["filters"]["note_type"], 2, "{json}");
    assert!(json["data"]["saved_topic_id"].is_i64());
    assert_eq!(json["data"]["md_out"], research_md);
    let brief = std::fs::read_to_string(&research_md).expect("调研简报");
    assert!(brief.starts_with("# 选题调研：咖啡"), "{brief}");
    assert!(brief.contains("## 互动分布"), "{brief}");
    assert!(brief.contains("| 点赞 |"), "{brief}");
    assert!(brief.contains("咖啡探店指南"), "{brief}");
    let (code, json, _) = run_env(&["--format", "json", "topic", "list"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["keyword"], "咖啡");

    // 确认请求确实打到了 mock 的各个端点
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
    assert!(
        requests
            .iter()
            .any(|request| request.contains("/api/sns/web/v1/user_posted"))
    );
}

#[test]
fn creator_publish_from_topic_prefills_title_and_desc() {
    let home = temp_home();
    let png = temp_png(&home);
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "topic",
            "add",
            "选题标题",
            "--conclusion",
            "选题结论",
            "--status",
            "drafted",
            "--plan-date",
            "2026-12-31",
        ],
        &home,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["id"], 1);

    // dry-run 预览：未给 --title/--desc 时从选题带入，并自动关联 topic_id
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "creator",
            "publish",
            "--from-topic",
            "1",
            "--images",
            &png,
        ],
        &home,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["dry_run"], true);
    assert_eq!(json["data"]["title"], "选题标题");
    assert_eq!(json["data"]["desc"], "选题结论");
    assert_eq!(json["data"]["topic_id"], 1);
    assert_eq!(json["data"]["checklist_ok"], true, "{json}");

    // 显式 --title/--desc 优先
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "creator",
            "publish",
            "--from-topic",
            "1",
            "--title",
            "覆盖标题",
            "--desc",
            "覆盖正文",
            "--images",
            &png,
        ],
        &home,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["title"], "覆盖标题");
    assert_eq!(json["data"]["desc"], "覆盖正文");
    assert_eq!(json["data"]["topic_id"], 1);

    // 既无 --title 也无 --from-topic → 用法错误；不存在的选题 → 5
    let (code, json, _) = run(
        &["--format", "json", "creator", "publish", "--images", &png],
        &home,
    );
    assert_eq!(code, 2);
    assert_eq!(json["error"]["kind"], "usage");
    let (code, json, _) = run(
        &[
            "--format",
            "json",
            "creator",
            "publish",
            "--from-topic",
            "99",
            "--images",
            &png,
        ],
        &home,
    );
    assert_eq!(code, 5);
    assert_eq!(json["error"]["kind"], "not-found");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "端到端覆盖发布成功、历史/审计/指标库联动与失败重试复用 fileIds"
)]
fn mock_creator_publish_and_retry_flow() {
    // ---- 1) 正常发布：检查 → 上传 → 提交 → 历史/审计/指标库 ----
    let home = temp_home();
    common::write_mock_creator_session(&home);
    common::write_mock_session(&home);
    let server = common::MockServer::start();
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];
    let png = temp_png(&home);
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "topic",
            "add",
            "端到端标题",
            "--status",
            "planned",
            "--plan-date",
            "2026-12-31",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    let topic_id = json["data"]["id"].as_i64().expect("topic id");

    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "creator",
            "publish",
            "--title",
            "端到端标题",
            "--desc",
            "端到端正文",
            "--topics",
            "测试",
            "--images",
            &png,
            "--yes",
            "--topic-id",
            &topic_id.to_string(),
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["note_id"], "note-xyz");
    assert_eq!(json["data"]["topic_id"], topic_id);
    let history_id = json["data"]["history_id"].as_i64().expect("history_id");
    let (code, json, _) = run_env(&["--format", "json", "topic", "list"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["status"], "published", "{json}");
    assert_eq!(json["data"]["items"][0]["note_id"], "note-xyz", "{json}");
    assert_eq!(
        json["data"]["items"][0]["note_title"], "端到端标题",
        "{json}"
    );
    // overview（离线）显示待发选题
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "topic",
            "add",
            "下期选题",
            "--status",
            "planned",
            "--plan-date",
            "2026-12-31",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    let (code, json, _) = run_env(&["--format", "json", "overview", "--offline"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(
        json["data"]["ops"]["upcoming_topics"][0]["keyword"], "下期选题",
        "{json}"
    );

    let (code, json, _) = run_env(&["--format", "json", "creator", "history"], &home, &env);
    assert_eq!(code, 0, "{json}");
    let record = &json["data"]["items"][0];
    assert_eq!(record["id"], history_id);
    assert_eq!(record["status"], "success");
    assert_eq!(record["note_id"], "note-xyz");
    assert!(
        record["uploads"].as_str().unwrap_or("").contains("fid-1"),
        "上传产物应落库: {record}"
    );
    assert!(
        record["options"]
            .as_str()
            .unwrap_or("")
            .contains("\"privacy_type\":0"),
        "options 应落库（默认公开）: {record}"
    );

    // 发布成功自动入指标库
    let (code, json, _) = run_env(&["--format", "json", "report", "--days", "7"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert!(
        json["data"]["notes"]
            .as_array()
            .expect("notes")
            .iter()
            .any(|note| note["note_id"] == "note-xyz"),
        "发布成功应写入 notes 指标库: {json}"
    );

    // 发布写入的笔记没有 xsec_token：track --all 应先解析笔记页 HTML 再拉数据并回写 token
    let (code, json, _) = run_env(&["--format", "json", "track", "--all"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["ok_count"], 1, "{json}");
    assert_eq!(json["data"]["items"][0]["note_id"], "note-xyz");
    assert_eq!(json["data"]["items"][0]["metrics"]["liked"], 88);
    assert!(
        server
            .requests()
            .iter()
            .any(|line| line.contains("GET /explore/note-xyz")),
        "应抓取笔记页解析 xsec_token"
    );

    // 审计 attempt + success
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "audit",
            "list",
            "--action",
            "creator_publish",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    let states: Vec<&str> = json["data"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["state"].as_str())
        .collect();
    assert!(states.contains(&"attempt"), "审计缺 attempt: {states:?}");
    assert!(states.contains(&"success"), "审计缺 success: {states:?}");

    // ---- 2) 失败发布 → creator retry 复用 fileIds ----
    let home2 = temp_home();
    common::write_mock_creator_session(&home2);
    let server2 = common::MockServer::start();
    server2.set_fail_note_submit(true);
    let endpoints2 = server2.endpoints_json();
    let env2 = [("XHSCTL_TEST_ENDPOINTS", endpoints2.as_str())];
    let png2 = temp_png(&home2);
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "topic",
            "add",
            "重试标题",
            "--status",
            "planned",
        ],
        &home2,
        &env2,
    );
    assert_eq!(code, 0, "{json}");
    let retry_topic = json["data"]["id"].as_i64().expect("topic id");

    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "creator",
            "publish",
            "--title",
            "重试标题",
            "--desc",
            "重试正文",
            "--images",
            &png2,
            "--yes",
            "--topic-id",
            &retry_topic.to_string(),
        ],
        &home2,
        &env2,
    );
    assert_eq!(code, 1, "模拟提交失败应退出 1");
    assert!(
        json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("模拟提交失败"),
        "{json}"
    );

    let (code, json, _) = run_env(&["--format", "json", "creator", "history"], &home2, &env2);
    assert_eq!(code, 0, "{json}");
    let record = &json["data"]["items"][0];
    assert_eq!(record["status"], "failed");
    let retry_id = record["id"].as_i64().expect("history id");
    let uploads = record["uploads"].as_str().expect("uploads");
    assert!(
        uploads.contains("fid-1"),
        "失败记录应保留上传产物: {uploads}"
    );
    let permits_before = server2
        .requests()
        .iter()
        .filter(|request| request.contains("/api/media/v1/upload/creator/permit"))
        .count();
    assert_eq!(permits_before, 1);

    server2.set_fail_note_submit(false);
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "creator",
            "retry",
            &retry_id.to_string(),
            "--yes",
        ],
        &home2,
        &env2,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["note_id"], "note-xyz");
    let requests = server2.requests();
    let permits_after = requests
        .iter()
        .filter(|request| request.contains("/api/media/v1/upload/creator/permit"))
        .count();
    assert_eq!(permits_after, permits_before, "重试不应重新申请上传许可");
    let spectrum_puts = requests
        .iter()
        .filter(|request| request.starts_with("PUT /spectrum/"))
        .count();
    assert_eq!(spectrum_puts, 1, "重试不应重新上传媒体");

    let (code, json, _) = run_env(&["--format", "json", "creator", "history"], &home2, &env2);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["status"], "success");
    assert_eq!(json["data"]["items"][0]["note_id"], "note-xyz");
    // 重试成功同样把关联选题标记为已发布
    let (code, json, _) = run_env(&["--format", "json", "topic", "list"], &home2, &env2);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["status"], "published", "{json}");
    assert_eq!(json["data"]["items"][0]["note_id"], "note-xyz", "{json}");
}

#[test]
fn mcp_http_token_auth_enforced() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;

    let home = temp_home();
    let mut child = Command::new(env!("CARGO_BIN_EXE_xhsctl"))
        .args(["mcp", "--http", "127.0.0.1:0", "--token", "test-token-123"])
        .env("XHSCTL_HOME", &home)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("启动 mcp --http");
    let stderr = child.stderr.take().expect("stderr");
    let mut reader = BufReader::new(stderr);
    let mut address = String::new();
    let mut line = String::new();
    for _ in 0..30 {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if let Some(start) = line.find("http://127.0.0.1:") {
            let rest = &line[start..];
            if let Some(end) = rest.find("/mcp") {
                address = rest[..end].to_owned();
                break;
            }
        }
    }
    assert!(!address.is_empty(), "应打印监听地址");
    let addr = address.trim_start_matches("http://");

    // 无 token → 401
    let mut stream = TcpStream::connect(addr).expect("连接 mcp http");
    let body = "{}";
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).expect("写请求");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("读响应");
    assert!(
        response.starts_with("HTTP/1.1 401"),
        "无 token 应 401: {}",
        response.lines().next().unwrap_or("")
    );

    // 带正确 token → 通过鉴权（不再是 401；空 JSON 由 MCP 协议层报 4xx）
    let mut stream = TcpStream::connect(addr).expect("连接 mcp http 2");
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token-123\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).expect("写请求 2");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("读响应 2");
    let status = response.lines().next().unwrap_or("");
    assert!(
        !status.starts_with("HTTP/1.1 401"),
        "正确 token 不应 401: {status}"
    );

    let _ = child.kill();
    let _ = child.wait();
}

/// 输出信封形状护栏：键集合恰好是 5 个（不多不少），键序固定。
#[test]
fn envelope_shape_is_stable() {
    let home = temp_home();

    // 成功信封
    let (code, json, _) = run(&["--format", "json", "status"], &home);
    assert_eq!(code, 0);
    let keys: Vec<&str> = json
        .as_object()
        .expect("信封是对象")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        vec!["ok", "schema_version", "data", "error", "meta"],
        "信封键集合或键序漂移"
    );
    assert_eq!(json["ok"], true);
    assert_eq!(json["schema_version"], 1);
    assert!(json["data"].is_object());
    assert_eq!(json["error"], Value::Null);
    assert!(json["meta"].is_object(), "meta 必须是对象");

    // 失败信封
    let (code, json, _) = run(&["--format", "json", "me"], &home);
    assert_eq!(code, 3);
    let keys: Vec<&str> = json
        .as_object()
        .expect("信封是对象")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, vec!["ok", "schema_version", "data", "error", "meta"]);
    assert_eq!(json["ok"], false);
    assert_eq!(json["data"], Value::Null, "失败时 data 必须是 null");
    assert_eq!(json["error"]["kind"], "not-logged-in");
    assert!(json["meta"].is_object());
}

/// CLI 层请求等价性护栏：用 mock 记录的完整请求钉住线上头序与 body 键序。
#[test]
fn mock_request_shapes_are_pinned() {
    let home = temp_home();
    let server = common::MockServer::start();
    common::write_mock_session(&home);
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];

    let (code, json, _) = run_env(&["--format", "json", "search", "咖啡"], &home, &env);
    assert_eq!(code, 0, "{json}");

    let searches = server.requests_matching("/api/sns/web/v1/search/notes");
    assert_eq!(
        searches.len(),
        1,
        "应恰好一次搜索请求: {:?}",
        server.requests()
    );
    let search = &searches[0];
    assert_eq!(search.method, "POST");

    // 线上头序 = PC_BUSINESS_POST（无 RAP / xy-direction）。
    let names = search.header_names();
    assert_eq!(
        names,
        vec![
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
        ],
        "CLI 搜索请求的线上头序漂移"
    );
    assert!(search.header("x-s").is_some_and(|v| v.starts_with("XYS_")));
    assert!(search.header("x-t").is_some());
    assert!(search.header("x-s-common").is_some());
    assert!(search.header("x-rap-param").is_none());
    assert!(search.header("xy-direction").is_none());

    // body 键序（preserve_order 下即线上字节）。
    let body = &search.body;
    let keys: Vec<&str> = [
        "keyword",
        "page",
        "page_size",
        "search_id",
        "sort",
        "note_type",
        "ext_flags",
        "filters",
        "geo",
        "image_formats",
    ]
    .into_iter()
    .filter(|key| body.contains(&format!("\"{key}\"")))
    .collect();
    assert_eq!(
        keys,
        vec![
            "keyword",
            "page",
            "page_size",
            "search_id",
            "sort",
            "note_type",
            "ext_flags",
            "filters",
            "geo",
            "image_formats",
        ],
        "搜索 body 键序漂移: {body}"
    );
    assert!(
        body.contains(r#""keyword":"咖啡""#),
        "关键词应原样进入 body: {body}"
    );
}

#[test]
fn budget_exhausted_exits_4_without_network_requests() {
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
    std::fs::write(
        &budget_path,
        serde_json::json!({"day": day, "used": 800}).to_string(),
    )
    .expect("写入预算状态");

    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];
    let (code, json, _) = run_env(&["--format", "json", "me"], &home, &env);
    assert_eq!(code, 4, "预算耗尽 → rate-limited: {json}");
    assert_eq!(json["ok"], false);
    assert_eq!(json["error"]["kind"], "rate-limited");
    assert!(
        json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("预算"),
        "{json}"
    );
    assert!(
        server.requests().is_empty(),
        "预算耗尽时不应发出网络请求: {:?}",
        server.requests()
    );
    let budget: Value =
        serde_json::from_str(&std::fs::read_to_string(&budget_path).expect("读预算"))
            .expect("JSON");
    assert_eq!(budget["used"], 800, "预算耗尽不应改写已用次数");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "覆盖 Creator 资料/统计/逐篇指标/表格与单篇详情端到端验证"
)]
fn mock_creator_analytics_commands_end_to_end() {
    let home = temp_home();
    common::write_mock_creator_session(&home);
    let server = common::MockServer::start();
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];

    let (code, json, _) = run_env(&["--format", "json", "creator", "profile"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["name"], "测试创作者");
    assert_eq!(json["data"]["followers"], 1200);
    assert_eq!(json["data"]["level"], 4);
    assert_eq!(json["data"]["bio"], "简介一 | 简介二");

    let (code, json, _) = run_env(
        &["--format", "json", "creator", "stats", "--period", "seven"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["period"], "seven");
    assert_eq!(json["data"]["metric_count"], 15);
    assert_eq!(json["data"]["metrics"][0]["key"], "views");
    assert_eq!(json["data"]["metrics"][0]["total"], 70);
    assert_eq!(
        json["data"]["metrics"][0]["series"],
        serde_json::json!([1, 2])
    );
    assert_eq!(json["meta"]["count"], 15);

    let (code, json, _) = run_env(
        &["--format", "json", "creator", "stats", "--period", "thirty"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["metrics"][0]["total"], 300);

    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "creator",
            "notes",
            "--with-metrics",
            "--limit",
            "2",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    let items = json["data"]["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], "aaaaaaaaaaaaaaaaaaaaaaaa");
    assert_eq!(items[0]["date"], "2026-01-01 08:00");
    assert_eq!(items[0]["views"], 1200);
    assert_eq!(items[0]["cover_ctr"], 18.2);
    assert_eq!(json["data"]["total"], 2);
    assert_eq!(json["meta"]["truncated"], false);

    let (code, metrics_table, _) = run_raw_env(
        &[
            "--format",
            "table",
            "creator",
            "notes",
            "--with-metrics",
            "--limit",
            "2",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0);
    assert!(metrics_table.contains("观看:1200"), "{metrics_table}");
    assert!(metrics_table.contains("CTR:18.2%"), "{metrics_table}");

    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "creator",
            "note-detail",
            "https://creator.xiaohongshu.com/statistics/note-detail?noteId=aaaaaaaaaaaaaaaaaaaaaaaa",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["note_id"], "aaaaaaaaaaaaaaaaaaaaaaaa");
    assert_eq!(json["data"]["note"]["title"], "示例笔记");
    assert_eq!(json["data"]["stats"]["full_view_rate"], 8.2);
    assert_eq!(json["data"]["audience"]["sources"][0]["title"], "首页推荐");
    assert_eq!(json["data"]["audience"]["gender"][0]["title"], "男性");
    assert_eq!(json["data"]["trends"]["hour"]["views"][0]["value"], 54);

    let (code, json, _) = run_env(
        &["--format", "json", "creator", "note-detail", "bad id"],
        &home,
        &env,
    );
    assert_eq!(code, 2, "非法笔记 ID 用法错误: {json}");
    assert_eq!(json["error"]["kind"], "usage");

    let requests = server.requests();
    for endpoint in [
        "/api/galaxy/creator/home/personal_info",
        "/api/galaxy/v2/creator/datacenter/account/base",
        "/api/galaxy/creator/datacenter/note/analyze/list",
        "/api/galaxy/creator/datacenter/note/base",
        "/api/galaxy/creator/datacenter/note/audience/source",
    ] {
        assert!(
            requests.iter().any(|request| request.contains(endpoint)),
            "未命中 mock 端点 {endpoint}: {requests:?}"
        );
    }
}

#[test]
fn mock_search_rows_offer_flat_info_view() {
    let home = temp_home();
    let server = common::MockServer::start();
    common::write_mock_session(&home);
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];
    let (code, json, _) = run_env(
        &["--format", "json", "search", "咖啡", "--limit", "2"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    let rows = json["data"]["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["rank"], 1);
    assert_eq!(rows[0]["id"], "note-1");
    assert_eq!(rows[0]["title"], "咖啡探店指南");
    assert_eq!(rows[0]["author"], "测试用户");
    assert_eq!(rows[0]["likes"], 12000);
    assert_eq!(rows[0]["collects"], 300);
    assert_eq!(rows[0]["comments"], 45);
    assert!(
        rows[0]["url"]
            .as_str()
            .unwrap_or("")
            .contains("xsec_token=tok-1")
    );
    // 原始 items 仍然保留，供深度分析
    assert_eq!(json["data"]["items"].as_array().expect("items").len(), 2);
}

#[test]
fn mock_note_summary_and_comment_rows_are_flat() {
    let home = temp_home();
    let server = common::MockServer::start();
    common::write_mock_session(&home);
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];

    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "note",
            "note-1",
            "--xsec-token",
            "tok-1",
            "--xsec-source",
            "pc_search",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["summary"]["id"], "note-1");
    assert_eq!(json["data"]["summary"]["title"], "咖啡探店指南");
    assert_eq!(json["data"]["summary"]["author"], "测试用户");
    assert_eq!(json["data"]["summary"]["likes"], 12000);
    assert_eq!(json["data"]["summary"]["tags"], serde_json::json!(["咖啡"]));
    assert_eq!(
        json["data"]["summary"]["url"],
        "https://www.xiaohongshu.com/explore/note-1?xsec_token=tok-1&xsec_source=pc_search"
    );

    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "comments",
            "note-1",
            "--xsec-token",
            "tok-1",
            "--limit",
            "10",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["analysis"]["top_comments"], 1);
    let rows = json["data"]["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["author"], "读者");
    assert_eq!(rows[0]["text"], "咖啡豆推荐");
    assert_eq!(rows[0]["likes"], 5);
    assert_eq!(rows[0]["is_reply"], false);
    assert_eq!(json["data"]["items"].as_array().expect("items").len(), 1);
}

#[cfg(unix)]
#[test]
fn opencli_bridge_whitelists_read_commands_and_wraps_envelope() {
    use std::os::unix::fs::PermissionsExt as _;

    let home = temp_home();
    let log = format!("{home}/opencli.log");
    let bin = format!("{home}/fake-opencli");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\nif [ \"$1\" = \"--version\" ]; then echo '1.2.3'; exit 0; fi\nif [ \"$3\" = \"boom\" ]; then printf '%s' '{{\"ok\":false,\"error\":{{\"code\":\"AUTH_REQUIRED\",\"message\":\"需要登录\",\"hint\":\"登录网页版\"}}}}'; exit 1; fi\nprintf '%s' '{{\"ok\":true,\"data\":{{\"answer\":\"bridge answer\",\"sources\":[{{\"title\":\"来源\"}}]}}}}'\n"
    );
    std::fs::write(&bin, script).expect("写 fake opencli");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let env = [("XHSCTL_OPENCLI_BIN", bin.as_str())];

    let (code, json, _) = run_env(&["--format", "json", "ext", "status"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["opencli_installed"], true);
    assert_eq!(json["data"]["version"], "1.2.3");
    assert!(
        json["data"]["bridge_commands"]
            .as_array()
            .expect("commands")
            .iter()
            .any(|value| value == "ask")
    );

    let (code, json, _) = run_env(
        &["--format", "json", "ask", "什么是小红书", "--timeout", "30"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["answer"], "bridge answer");
    assert_eq!(json["meta"]["provider"], "opencli");
    let logged = std::fs::read_to_string(&log).expect("log");
    let ask_line = logged
        .lines()
        .find(|line| line.starts_with("xiaohongshu ask"))
        .expect("ask 应被记录");
    assert!(ask_line.contains("什么是小红书"));
    assert!(ask_line.contains("--timeout 30"));
    assert!(ask_line.contains("-f json"), "{ask_line}");

    // 写入/互动命令被白名单拒绝，且不会执行 OpenCLI
    let count_before = logged.lines().count();
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "ext",
            "opencli",
            "xiaohongshu",
            "comment",
            "note-1",
            "hi",
            "--execute",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 2, "{json}");
    assert_eq!(json["error"]["kind"], "usage");
    let logged_after = std::fs::read_to_string(&log).expect("log");
    assert_eq!(logged_after.lines().count(), count_before);

    // OpenCLI 的 AUTH_REQUIRED 映射为未登录退出码 3，并保留 hint
    let (code, json, _) = run_env(
        &[
            "--format",
            "json",
            "ext",
            "opencli",
            "xiaohongshu",
            "ask",
            "boom",
        ],
        &home,
        &env,
    );
    assert_eq!(code, 3, "{json}");
    assert_eq!(json["error"]["kind"], "not-logged-in");
    assert!(
        json["error"]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("登录网页版")
    );

    // 本地风控暂停时拒绝调用外部小红书桥
    std::fs::write(
        format!("{home}/risk.json"),
        serde_json::json!({"triggered_at": 1, "status": 461}).to_string(),
    )
    .expect("写 risk");
    let (code, json, _) = run_env(&["--format", "json", "ask", "测试"], &home, &env);
    assert_eq!(code, 6, "{json}");
    assert_eq!(json["error"]["kind"], "risk-verify");

    // 未安装 OpenCLI 时给出可选安装提示（先移除风控状态，确保走到可执行文件探测）
    std::fs::remove_file(format!("{home}/risk.json")).expect("清理 risk");
    let env_missing = [("XHSCTL_OPENCLI_BIN", "/nonexistent/xhsctl-opencli")];
    let (code, json, _) = run_env(&["--format", "json", "ask", "测试"], &home, &env_missing);
    assert_eq!(code, 1, "{json}");
    assert!(
        json["error"]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("npm install -g @jackwener/opencli")
    );
}

#[test]
fn status_stays_offline_and_verify_confirms_live_session() {
    let home = temp_home();
    let server = common::MockServer::start();
    common::write_mock_session(&home);
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];

    // 默认只读本地会话文件，不联网。
    let (code, json, _) = run_env(&["--format", "json", "status"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["logged_in"], true);
    assert_eq!(json["data"]["session_valid"], Value::Null);
    assert!(server.requests().is_empty(), "默认 status 不应发请求");

    // --verify 联网验收：mock 的 user/me 返回成功。
    let (code, json, _) = run_env(&["--format", "json", "status", "--verify"], &home, &env);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["logged_in"], true);
    assert_eq!(json["data"]["session_valid"], true);
    assert!(!server.requests().is_empty(), "--verify 应发验收请求");
}

#[test]
fn status_verify_flags_expired_local_session() {
    let home = temp_home();
    // 本地会话文件存在但缺 web_session：status 仍报 logged_in，--verify 才判定失效。
    std::fs::write(
        std::path::Path::new(&home).join("session.json"),
        r#"{"cookies":"a1=abc123; webId=wid; loadts=1760000000000; webBuild=6.57.6","user_id":"u1","login_source":"qrcode","dsl":"1792000000123;1792000000123"}"#,
    )
    .expect("写入会话");

    let (code, json, _) = run(&["--format", "json", "status"], &home);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["logged_in"], true);

    let (code, json, _) = run(&["--format", "json", "status", "--verify"], &home);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["logged_in"], false);
    assert_eq!(json["data"]["session_valid"], false);
    assert!(json["data"]["verify_error"].is_string(), "{json}");
}

#[test]
fn creator_topics_returns_items_like_mcp() {
    let home = temp_home();
    let server = common::MockServer::start();
    common::write_mock_creator_session(&home);
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];

    let (code, json, _) = run_env(
        &["--format", "json", "creator", "topics", "测试"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["name"], "测试");
    assert_eq!(json["data"]["items"][0]["id"], "t1");
    // 上游字段名不再直接暴露。
    assert_eq!(json["data"]["topic_info_dtos"], Value::Null);
    assert_eq!(json["meta"]["count"], 1);
}

#[test]
fn discover_suggest_returns_items_like_mcp() {
    let home = temp_home();
    let server = common::MockServer::start();
    common::write_mock_session(&home);
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];

    let (code, json, _) = run_env(
        &["--format", "json", "discover", "suggest", "密码学"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["data"]["items"][0]["text"], "密码学被ai冲击");
    // 上游字段名不再直接暴露。
    assert_eq!(json["data"]["sug_items"], Value::Null);
    assert_eq!(json["meta"]["count"], 2);
}

#[test]
fn get_retries_on_transport_failure() {
    let home = temp_home();
    let server = common::MockServer::start();
    common::write_mock_session(&home);
    let endpoints = server.endpoints_json();
    let env = [("XHSCTL_TEST_ENDPOINTS", endpoints.as_str())];
    // 第一个连接在响应前断开：GET 应按重试策略重试，而不是直接失败。
    server.set_drop_next(true);

    // 走 request_response_with 的普通只读 GET（user/me 为避免 bootstrap 递归绕过了该路径）。
    let (code, json, _) = run_env(
        &["--format", "json", "discover", "suggest", "密码学"],
        &home,
        &env,
    );
    assert_eq!(code, 0, "GET 传输失败应有界重试成功: {json}");
    let attempts = server
        .requests_matching("/api/sns/web/v1/search/recommend")
        .len();
    assert!(attempts >= 2, "应至少请求两次，实际 {attempts} 次");
}
