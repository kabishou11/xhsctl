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
