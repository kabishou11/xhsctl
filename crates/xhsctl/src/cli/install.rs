//! 配置展示、MCP/Skill 安装器与 OpenCLI 只读桥接。

use std::io::Write as _;
use std::path::Path;

use serde_json::{Value, json};

use xhsctl_core::error::{CtlError, ErrorKind};

use super::args::{ConfigAction, ExtAction};
use super::auth::{check_risk_guard, write_audit};
use super::browse::write_text_file;

#[expect(
    clippy::unnecessary_wraps,
    reason = "与其它命令函数保持统一签名，便于 run() 分发"
)]
pub(crate) fn cmd_config(action: &ConfigAction) -> Result<(Value, Value), CtlError> {
    match action {
        ConfigAction::Show => {
            let rate = xhsctl_core::policy::RateLimitConfig::default();
            let retry = xhsctl_core::policy::RetryPolicy::default();
            let dir = xhsctl_core::store::app_dir();
            Ok((
                json!({
                    "rate_limit": {
                        "requests_per_second": rate.requests_per_second,
                        "burst": rate.burst,
                        "daily_budget": rate.daily_budget,
                        "jitter_fraction": rate.jitter_fraction,
                    },
                    "retry": {
                        "max_retries": retry.max_retries,
                        "base_delay_ms": retry.base_delay_ms,
                        "max_delay_ms": retry.max_delay_ms,
                    },
                    "overrides": {
                        "env": [
                            "XHSCTL_HOME：会话 / 指标库 / 预算 / 封面缓存目录（默认 ~/.xhsctl）",
                            "XHSCTL_LIVE=1：允许运行真实账号只读冒烟测试",
                        ],
                        "note": "限流与重试为内置保守默认值，不提供在线调大参数的命令",
                    },
                    "files": {
                        "home": dir.display().to_string(),
                        "session": dir.join("session.json").display().to_string(),
                        "creator_session": dir.join("creator_session.json").display().to_string(),
                        "risk": dir.join("risk.json").display().to_string(),
                        "budget": dir.join("budget.json").display().to_string(),
                        "db": dir.join("xhsctl.db").display().to_string(),
                        "covers": dir.join("covers").display().to_string(),
                    },
                }),
                json!({}),
            ))
        }
    }
}

/// 内嵌的技能文件；`skill install` 与 MCP Resources 共用仓库源文件。
pub(crate) const SKILL_FILES: &[(&str, &str)] = &[
    ("xhsctl", include_str!("../../../../skills/xhsctl/SKILL.md")),
    (
        "xhs-operations",
        include_str!("../../../../skills/xhs-operations/SKILL.md"),
    ),
    (
        "xhs-research",
        include_str!("../../../../skills/xhs-research/SKILL.md"),
    ),
    (
        "xhs-strategy",
        include_str!("../../../../skills/xhs-strategy/SKILL.md"),
    ),
    (
        "xhs-voice",
        include_str!("../../../../skills/xhs-voice/SKILL.md"),
    ),
    (
        "xhs-visual",
        include_str!("../../../../skills/xhs-visual/SKILL.md"),
    ),
    (
        "xhs-publishing",
        include_str!("../../../../skills/xhs-publishing/SKILL.md"),
    ),
    (
        "xhs-review",
        include_str!("../../../../skills/xhs-review/SKILL.md"),
    ),
];
pub(crate) const OPERATOR_PROFILE_TEMPLATE: &str =
    include_str!("../../../../skills/xhs-operations/profile-template.md");

pub(crate) fn home_dir() -> std::path::PathBuf {
    std::env::var("HOME").map_or_else(|_| std::path::PathBuf::from("."), std::path::PathBuf::from)
}

pub(crate) fn xhsctl_bin() -> String {
    std::env::current_exe().map_or_else(|_| "xhsctl".to_owned(), |path| path.display().to_string())
}

pub(crate) fn mcp_config_targets(client: &str) -> Vec<(&'static str, std::path::PathBuf)> {
    let home = home_dir();
    let claude_code = home.join(".claude.json");
    let claude_desktop = home.join("Library/Application Support/Claude/claude_desktop_config.json");
    let cursor = home.join(".cursor/mcp.json");
    let gemini = home.join(".gemini/settings.json");
    let codex = home.join(".codex/config.toml");
    match client {
        "claude-code" => vec![("claude-code", claude_code)],
        "claude-desktop" => vec![("claude-desktop", claude_desktop)],
        "cursor" => vec![("cursor", cursor)],
        "gemini" => vec![("gemini", gemini)],
        "codex" => vec![("codex", codex)],
        "auto" => {
            let mut targets = Vec::new();
            if claude_code.exists() || home.join(".claude").exists() {
                targets.push(("claude-code", claude_code));
            }
            if home.join("Library/Application Support/Claude").exists() {
                targets.push(("claude-desktop", claude_desktop));
            }
            if home.join(".cursor").exists() {
                targets.push(("cursor", cursor));
            }
            if home.join(".gemini").exists() {
                targets.push(("gemini", gemini));
            }
            if home.join(".codex").exists() {
                targets.push(("codex", codex));
            }
            targets
        }
        _ => Vec::new(),
    }
}

/// 写入 Codex CLI 的 TOML 配置：`[mcp_servers.xhsctl] command/args`（写前备份）。
pub(crate) fn install_mcp_toml_entry(path: &Path, entry: &Value) -> Result<(), String> {
    let existed = path.exists();
    let mut doc = if existed {
        let text = std::fs::read_to_string(path)
            .map_err(|err| format!("读取 {} 失败: {err}", path.display()))?;
        text.parse::<toml_edit::DocumentMut>()
            .map_err(|err| format!("解析 {} 失败: {err}", path.display()))?
    } else {
        toml_edit::DocumentMut::new()
    };
    if existed {
        let backup = path.with_extension("xhsctl.bak");
        std::fs::copy(path, &backup)
            .map_err(|err| format!("备份 {} 失败: {err}", backup.display()))?;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("创建目录失败: {err}"))?;
    }
    let command = entry["command"]
        .as_str()
        .ok_or_else(|| "MCP 配置缺少 command".to_owned())?;
    let args: Vec<String> = entry["args"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let servers = doc
        .as_table_mut()
        .entry("mcp_servers")
        .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
    let Some(servers_table) = servers.as_table_mut() else {
        return Err(format!("{} 的 mcp_servers 不是表", path.display()));
    };
    let mut server = toml_edit::Table::new();
    server.insert("command", toml_edit::value(command));
    let mut args_array = toml_edit::Array::new();
    for arg in args {
        args_array.push(arg);
    }
    server.insert("args", toml_edit::value(args_array));
    servers_table.insert("xhsctl", toml_edit::Item::Table(server));
    std::fs::write(path, doc.to_string())
        .map_err(|err| format!("写入 {} 失败: {err}", path.display()))?;
    Ok(())
}

pub(crate) fn install_mcp_entry(path: &Path, entry: &Value) -> Result<(), String> {
    if path.extension().is_some_and(|ext| ext == "toml") {
        return install_mcp_toml_entry(path, entry);
    }
    let existed = path.exists();
    let mut root: Value = if existed {
        let text = std::fs::read_to_string(path)
            .map_err(|err| format!("读取 {} 失败: {err}", path.display()))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|err| format!("解析 {} 失败: {err}", path.display()))?;
        if !value.is_object() {
            return Err(format!("{} 不是 JSON 对象", path.display()));
        }
        value
    } else {
        json!({})
    };
    if existed {
        let backup = path.with_extension("xhsctl.bak");
        std::fs::copy(path, &backup)
            .map_err(|err| format!("备份 {} 失败: {err}", backup.display()))?;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("创建目录失败: {err}"))?;
    }
    let root_map = root.as_object_mut().expect("已校验为对象");
    let servers = root_map
        .entry("mcpServers".to_owned())
        .or_insert_with(|| json!({}));
    let Some(servers_map) = servers.as_object_mut() else {
        return Err(format!("{} 的 mcpServers 不是对象", path.display()));
    };
    servers_map.insert("xhsctl".to_owned(), entry.clone());
    let text = serde_json::to_string_pretty(&root).map_err(|err| format!("序列化失败: {err}"))?;
    std::fs::write(path, text).map_err(|err| format!("写入 {} 失败: {err}", path.display()))?;
    Ok(())
}

pub(crate) fn cmd_mcp_install(client: &str) -> Result<(Value, Value), CtlError> {
    let targets = mcp_config_targets(client);
    if targets.is_empty() {
        return Err(
            CtlError::usage(format!("未知客户端或未检测到可安装的客户端: {client}"))
                .with_hint("可用：auto | claude-code | claude-desktop | cursor | gemini | codex"),
        );
    }
    let entry = json!({"command": xhsctl_bin(), "args": ["mcp"], "env": {}});
    let mut results = Vec::new();
    for (name, path) in targets {
        let record = match install_mcp_entry(&path, &entry) {
            Ok(()) => {
                json!({"client": name, "path": path.display().to_string(), "installed": true})
            }
            Err(err) => {
                json!({"client": name, "path": path.display().to_string(), "installed": false, "error": err})
            }
        };
        results.push(record);
    }
    let count = results.len();
    let state = if results
        .iter()
        .all(|record| record.get("installed").and_then(Value::as_bool) == Some(true))
    {
        "success"
    } else {
        "failed"
    };
    write_audit(
        "mcp_install",
        client,
        &json!({"clients": results}).to_string(),
        state,
        "MCP 配置写入（写前备份 *.xhsctl.bak）",
    )?;
    Ok((json!({"clients": results}), json!({"count": count})))
}

pub(crate) fn create_private_profile_template(path: &Path) -> Result<bool, CtlError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| CtlError::failure(format!("创建本机资料目录失败: {err}")))?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(mut file) => {
            file.write_all(OPERATOR_PROFILE_TEMPLATE.as_bytes())
                .map_err(|err| CtlError::failure(format!("写本机账号资料模板失败: {err}")))?;
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(CtlError::failure(format!(
            "创建本机账号资料模板失败: {err}"
        ))),
    }
}

pub(crate) fn cmd_skill_install(dir: Option<&str>) -> Result<(Value, Value), CtlError> {
    let target_root = match dir {
        Some(dir) => std::path::PathBuf::from(dir),
        None => home_dir().join(".agents/skills"),
    };
    let mut installed = Vec::with_capacity(SKILL_FILES.len());
    for (name, contents) in SKILL_FILES {
        let skill_dir = target_root.join(name);
        std::fs::create_dir_all(&skill_dir)
            .map_err(|err| CtlError::failure(format!("创建技能目录失败: {err}")))?;
        let path = skill_dir.join("SKILL.md");
        write_text_file(&path, contents, "写 SKILL.md ")?;
        installed.push(json!({"name": name, "path": path.display().to_string()}));
    }

    let profile_home = std::env::var_os("XHSCTL_HOME")
        .map_or_else(|| home_dir().join(".xhsctl"), std::path::PathBuf::from);
    let profile_template = profile_home.join("operator-profile.template.md");
    let template_created = create_private_profile_template(&profile_template)?;
    let audit_target = target_root.display().to_string();
    write_audit(
        "skill_install",
        &audit_target,
        &json!({"skills": installed.len(), "profile_template_created": template_created})
            .to_string(),
        "success",
        "built-in skills installed",
    )?;
    Ok((
        json!({
            "installed": true,
            "skills": installed,
            "profile_template": profile_template.display().to_string(),
            "profile_template_created": template_created,
            "note": "账号资料模板仅在本机创建；填入个人信息后请勿提交到 GitHub"
        }),
        json!({"count": SKILL_FILES.len()}),
    ))
}

/// 经 OpenCLI 桥接的只读/问答命令白名单（写入/互动命令刻意不桥接）。
pub(crate) const OPENCLI_READ_COMMANDS: &[&str] = &[
    "ask",
    "suggest",
    "search",
    "note",
    "comments",
    "user",
    "user-info",
    "feed",
    "notifications",
    "saved",
    "liked",
    "live-comments",
    "user-following",
    "creator-notes",
    "creator-note-detail",
    "creator-notes-summary",
    "creator-profile",
    "creator-stats",
];

pub(crate) fn opencli_bin() -> String {
    std::env::var("XHSCTL_OPENCLI_BIN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "opencli".to_owned())
}

pub(crate) fn opencli_error(value: &Value) -> CtlError {
    let error = value.get("error").unwrap_or(&Value::Null);
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| error.as_str())
        .filter(|text| !text.is_empty())
        .unwrap_or("OpenCLI 执行失败")
        .to_owned();
    let kind = match code.to_ascii_uppercase().as_str() {
        "AUTH_REQUIRED" | "AUTH" => ErrorKind::NotLoggedIn,
        "SECURITY_BLOCK" => ErrorKind::RiskVerify,
        "ARGUMENT" | "ARGUMENT_ERROR" => ErrorKind::Usage,
        "NOT_FOUND" | "EMPTY_RESULT" => ErrorKind::NotFound,
        _ => ErrorKind::Failure,
    };
    let mut ctl = CtlError::new(kind, message);
    if let Some(hint) = error
        .get("hint")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    {
        ctl = ctl.with_hint(hint);
    }
    ctl
}

pub(crate) fn validate_opencli_args(args: &[String]) -> Result<(), CtlError> {
    if args.is_empty() {
        return Err(CtlError::usage(
            "缺少 OpenCLI 子命令，例如: xhsctl ext opencli xiaohongshu ask \"问题\"",
        ));
    }
    if args.first().map(String::as_str) != Some("xiaohongshu") {
        return Err(CtlError::usage(format!(
            "ext opencli 仅桥接小红书只读命令（xiaohongshu <command>）；站点 `{}` 请直接运行 opencli",
            args.first().map(String::as_str).unwrap_or_default()
        ))
        .with_hint("xhsctl 的定位是小红书控制面；其他站点请继续使用 OpenCLI 原生 CLI"));
    }
    let Some(command) = args.get(1) else {
        return Err(CtlError::usage(
            "缺少 OpenCLI 命令，例如: xhsctl ext opencli xiaohongshu ask \"问题\"",
        ));
    };
    if !OPENCLI_READ_COMMANDS.contains(&command.as_str()) {
        return Err(CtlError::usage(format!(
            "OpenCLI 命令 `xiaohongshu {command}` 不在只读白名单中（写入/互动命令不桥接）"
        ))
        .with_hint("只桥接小红书只读/问答命令；互动、发布、删除等请遵循 xhsctl 的合规边界"));
    }
    Ok(())
}

pub(crate) fn run_opencli_bridge(args: Vec<String>) -> Result<(Value, Value), CtlError> {
    validate_opencli_args(&args)?;
    check_risk_guard()?;
    let bin = opencli_bin();
    let mut final_args = args;
    let has_format = final_args.iter().skip(2).any(|arg| {
        matches!(arg.as_str(), "-f" | "--format")
            || arg.starts_with("--format=")
            || arg.starts_with("-f=")
    });
    if !has_format {
        final_args.push("-f".to_owned());
        final_args.push("json".to_owned());
    }
    let output = match std::process::Command::new(&bin).args(&final_args).output() {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(CtlError::failure(format!(
                "未找到 OpenCLI 可执行文件 `{bin}`"
            ))
            .with_hint(
                "可选安装 OpenCLI 浏览器桥：npm install -g @jackwener/opencli，并在 Chrome 安装 OpenCLI Browser Bridge 扩展（详见 README「与 OpenCLI 共存」）",
            ));
        }
        Err(err) => return Err(CtlError::failure(format!("启动 OpenCLI 失败: {err}"))),
    };
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let parsed = serde_json::from_str::<Value>(&stdout).ok();
    if let Some(value) = &parsed
        && value.get("ok") == Some(&Value::Bool(false))
    {
        return Err(opencli_error(value));
    }
    if !output.status.success() {
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(CtlError::failure(format!(
            "OpenCLI 执行失败（退出码 {:?}）: {detail}",
            output.status.code()
        )));
    }
    let Some(value) = parsed else {
        if stdout.is_empty() {
            return Err(CtlError::failure("OpenCLI 没有返回 JSON 输出"));
        }
        return Ok((
            json!({"raw": stdout, "provider": "opencli"}),
            json!({"provider": "opencli"}),
        ));
    };
    let data = if value.get("ok") == Some(&Value::Bool(true)) {
        value.get("data").cloned().unwrap_or(Value::Null)
    } else {
        value
    };
    Ok((data, json!({"provider": "opencli"})))
}

pub(crate) fn cmd_ask(
    query: &str,
    timeout: Option<u32>,
    source_limit: Option<u32>,
) -> Result<(Value, Value), CtlError> {
    if query.trim().is_empty() {
        return Err(CtlError::usage("问题不能为空"));
    }
    let mut args = vec!["xiaohongshu".to_owned(), "ask".to_owned(), query.to_owned()];
    if let Some(timeout) = timeout {
        if !(1..=180).contains(&timeout) {
            return Err(CtlError::usage("--timeout 必须在 1–180 秒之间"));
        }
        args.push("--timeout".to_owned());
        args.push(timeout.to_string());
    }
    if let Some(limit) = source_limit {
        if !(1..=50).contains(&limit) {
            return Err(CtlError::usage("--source-limit 必须在 1–50 之间"));
        }
        args.push("--source-limit".to_owned());
        args.push(limit.to_string());
    }
    run_opencli_bridge(args)
}

pub(crate) fn cmd_ext(action: ExtAction) -> Result<(Value, Value), CtlError> {
    match action {
        ExtAction::Status => {
            let bin = opencli_bin();
            match std::process::Command::new(&bin).arg("--version").output() {
                Ok(output) if output.status.success() => {
                    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                    Ok((
                        json!({
                            "opencli_installed": true,
                            "opencli_bin": bin,
                            "version": version,
                            "bridge_commands": OPENCLI_READ_COMMANDS,
                            "note": "浏览器命令需要 OpenCLI Browser Bridge 扩展并登录小红书网页版；写入/互动命令不在桥接白名单中"
                        }),
                        json!({}),
                    ))
                }
                Ok(output) => {
                    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                    Ok((
                        json!({
                            "opencli_installed": false,
                            "opencli_bin": bin,
                            "error": stderr,
                        }),
                        json!({}),
                    ))
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok((
                    json!({
                        "opencli_installed": false,
                        "opencli_bin": bin,
                        "hint": "可选安装：npm install -g @jackwener/opencli，并在 Chrome 安装 OpenCLI Browser Bridge 扩展"
                    }),
                    json!({}),
                )),
                Err(err) => Err(CtlError::failure(format!("检测 OpenCLI 失败: {err}"))),
            }
        }
        ExtAction::Opencli { args } => run_opencli_bridge(args),
    }
}
