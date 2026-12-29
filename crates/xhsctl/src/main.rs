//! `xhsctl` 命令行入口：登录、状态、读接口与输出信封。
//!
//! 输出约定（计划 §5.4）：
//! - `--format auto`：tty → 表格/摘要；管道 → JSON；
//! - 成功：`{ok:true, schema_version:1, data, error:null, meta}` 写 stdout；
//! - 失败：按退出码 0–8 退出，JSON 模式下 error 也走信封，提示写 stderr。

use std::io::IsTerminal;

use clap::Parser;
use serde_json::{Value, json};
use xhsctl_core::api::SignFormat;
use xhsctl_core::error::{CtlError, ErrorKind};
use xhsctl_core::store::SessionStore;

mod cli;
mod mcp;

// 供 `mcp` 模块复用的 crate 级共享能力
pub(crate) use cli::analytics::{
    analyze_user_notes, asset_list_data, benchmark_list_data, cmd_report, publish_history_data,
    topic_calendar, topic_list_data,
};
pub(crate) use cli::auth::{
    audit_list_data, budget_status_data, cmd_doctor, cmd_status, risk_rate_halved,
    risk_status_data, test_endpoints_override, tracked_list_data,
};
pub(crate) use cli::browse::{
    cached_xsec_token, load_session_cookies, normalize_feed_category, normalize_user_ref,
    resolve_note_ref,
};
pub(crate) use cli::creator::{
    cmd_creator_publish, creator_note_detail_data, creator_notes_metrics_data,
    creator_profile_data, creator_stats_data, load_creator_api,
};
pub(crate) use cli::engage::{
    cmd_notify_inbox, cmd_notify_list, comments_analysis_data, normalize_im_items,
};

use cli::analytics::{
    cmd_benchmark, cmd_db, cmd_export, cmd_overview, cmd_research, cmd_topic, cmd_track,
};
use cli::args::{Cli, Command, McpAction, SkillAction, generate_completions};
use cli::auth::{
    api_err, cmd_audit, cmd_login, cmd_risk, ensure_success, load_api, store_err, write_audit,
};
use cli::browse::{
    SearchRequest, cmd_discover, cmd_feed, cmd_note, cmd_pgy, cmd_qf, cmd_search, cmd_user,
    ensure_data,
};
use cli::collect::{cmd_collect, cmd_download};
use cli::creator::{cmd_asset, cmd_creator};
use cli::engage::{cmd_comments, cmd_im, cmd_live, cmd_notify, cmd_sub_comments};
use cli::install::{cmd_ask, cmd_config, cmd_ext, cmd_mcp_install, cmd_skill_install};
use cli::output::{print_envelope, print_table};

pub(crate) const SCHEMA_VERSION: u32 = 1;

static SIGN_FORMAT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// 是否运行在 MCP 常驻服务模式（跨工具调用共享限流桶）。
static MCP_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// MCP 进程内共享的令牌桶（跨工具调用保持 1 rps / 突发 3 / 日预算）。
static MCP_SHARED_LIMITER: std::sync::OnceLock<xhsctl_core::policy::RateLimiter> =
    std::sync::OnceLock::new();

/// MCP 模式下复用进程级共享限流器；CLI 单次进程保持独立限流器。
pub(crate) fn mcp_share_limiter(
    limiter: xhsctl_core::policy::RateLimiter,
) -> xhsctl_core::policy::RateLimiter {
    if MCP_MODE.load(std::sync::atomic::Ordering::SeqCst) {
        MCP_SHARED_LIMITER.get_or_init(|| limiter).clone()
    } else {
        limiter
    }
}

fn selected_sign_format() -> SignFormat {
    if SIGN_FORMAT.get().is_some_and(|value| value == "xyw") {
        SignFormat::Xyw
    } else {
        SignFormat::Xys
    }
}

fn main() {
    let cli = Cli::parse();
    let _ = SIGN_FORMAT.set(cli.sign_format.clone());
    let json_mode = match cli.format.as_str() {
        "json" => true,
        "table" => false,
        _ => !std::io::stdout().is_terminal(),
    };
    let format = cli.format.clone();
    // 补全脚本直接写 stdout（不包 JSON 信封），便于重定向到 shell 配置
    if let Command::Completions { shell } = &cli.command {
        match generate_completions(shell) {
            Ok(script) => print!("{script}"),
            Err(err) => {
                eprintln!("错误: {}", err.message());
                std::process::exit(i32::from(err.exit_code().code()));
            }
        }
        return;
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("无法启动运行时: {err}");
            std::process::exit(i32::from(ErrorKind::Failure.exit_code().code()));
        }
    };
    // MCP 服务：stdout 是协议通道，日志只走 stderr
    if let Command::Mcp {
        http,
        token,
        action: None,
    } = &cli.command
    {
        MCP_MODE.store(true, std::sync::atomic::Ordering::SeqCst);
        let outcome = match http {
            Some(addr) => runtime.block_on(mcp::serve_http(addr, token.as_deref())),
            None => runtime.block_on(mcp::serve_stdio()),
        };
        if let Err(err) = outcome {
            eprintln!("错误: {}", err.message());
            eprintln!("提示: {}", err.hint_text());
            std::process::exit(i32::from(err.exit_code().code()));
        }
        return;
    }
    let outcome = runtime.block_on(run(cli));
    match outcome {
        Ok((data, meta)) => {
            if json_mode {
                print_envelope(true, &data, None, &meta);
            } else {
                print_table(&data, &meta);
            }
            let _ = format;
        }
        Err(err) => {
            let exit = err.exit_code();
            if json_mode {
                print_envelope(
                    false,
                    &Value::Null,
                    Some(&json!({
                        "kind": exit.name(),
                        "message": err.message(),
                        "hint": err.hint_text(),
                    })),
                    &json!({}),
                );
            }
            eprintln!("错误: {}", err.message());
            eprintln!("提示: {}", err.hint_text());
            std::process::exit(i32::from(exit.code()));
        }
    }
}

#[expect(clippy::too_many_lines, reason = "CLI 命令分发中心，按命令逐项列出")]
async fn run(cli: Cli) -> Result<(Value, Value), CtlError> {
    match cli.command {
        Command::Login {
            phone,
            code,
            zone,
            cookie,
            qr_out,
        } => {
            cmd_login(
                phone.as_deref(),
                code.as_deref(),
                &zone,
                cookie.as_deref(),
                qr_out.as_deref(),
            )
            .await
        }
        Command::Logout => {
            SessionStore::default_location()
                .clear()
                .map_err(store_err)?;
            write_audit("session_logout", "pc", "{}", "success", "session cleared")?;
            Ok((json!({"cleared": true}), json!({})))
        }
        Command::Status { verify } => {
            if !verify {
                return cmd_status();
            }
            let (mut data, meta) = cmd_status()?;
            if data.get("logged_in").and_then(Value::as_bool) != Some(true) {
                data["session_valid"] = json!(false);
                return Ok((data, meta));
            }
            // 联网验收：只有会话类错误才判定为失效；限流/风控等不能推断会话状态。
            let verified = match load_api() {
                Ok(mut api) => match api.get_user_me().await {
                    Ok(result) => ensure_success(&result),
                    Err(err) => Err(api_err(err)),
                },
                Err(err) => Err(err),
            };
            match verified {
                Ok(()) => data["session_valid"] = json!(true),
                Err(err) if err.kind() == ErrorKind::NotLoggedIn => {
                    data["logged_in"] = json!(false);
                    data["session_valid"] = json!(false);
                    data["verify_error"] = json!(err.message());
                }
                Err(err) => {
                    data["session_valid"] = Value::Null;
                    data["verify_error"] = json!(err.message());
                }
            }
            Ok((data, meta))
        }
        Command::Me => {
            let mut api = load_api()?;
            Ok((ensure_data(api.get_user_me().await)?, json!({})))
        }
        Command::Search {
            query,
            page,
            sort,
            note_type,
            note_time,
            note_range,
            pos_distance,
            geo,
            limit,
            users,
        } => {
            let geo_value =
                geo.map(|text| serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text)));
            cmd_search(SearchRequest {
                query,
                page,
                sort,
                note_type,
                note_time,
                note_range,
                pos_distance,
                geo: geo_value,
                limit,
                users,
            })
            .await
        }
        Command::Comments {
            url,
            limit,
            md,
            xsec_token,
            xsec_source,
        } => {
            cmd_comments(
                &url,
                limit,
                md.as_deref(),
                xsec_token.as_deref(),
                xsec_source.as_deref(),
            )
            .await
        }
        Command::SubComments {
            note,
            comment_id,
            limit,
            xsec_token,
            xsec_source,
        } => {
            cmd_sub_comments(
                &note,
                &comment_id,
                limit,
                xsec_token.as_deref(),
                xsec_source.as_deref(),
            )
            .await
        }
        Command::Notify { action } => cmd_notify(action).await,
        Command::Note {
            url,
            comments,
            limit,
            xsec_token,
            xsec_source,
        } => {
            cmd_note(
                &url,
                comments,
                limit,
                xsec_token.as_deref(),
                xsec_source.as_deref(),
            )
            .await
        }
        Command::User {
            url,
            notes,
            likes,
            collects,
            limit,
        } => cmd_user(&url, notes, likes, collects, limit).await,
        Command::Feed { category, limit } => cmd_feed(&category, limit).await,
        Command::Doctor => cmd_doctor(),
        Command::Completions { shell } => {
            let _ = generate_completions(&shell)?;
            Ok((json!({"shell": shell}), json!({})))
        }
        Command::Mcp {
            action: Some(McpAction::Install { client }),
            ..
        } => cmd_mcp_install(&client),
        Command::Mcp { action: None, .. } => unreachable!("mcp 服务在 main 中特判"),
        Command::Skill {
            action: SkillAction::Install { dir },
        } => cmd_skill_install(dir.as_deref()),
        Command::Track {
            url,
            all,
            limit,
            stale_hours,
            file,
            xsec_token,
            xsec_source,
        } => {
            cmd_track(
                url.as_deref(),
                all,
                limit,
                stale_hours,
                file.as_deref(),
                xsec_token.as_deref(),
                xsec_source.as_deref(),
            )
            .await
        }
        Command::Report { days, html, xlsx } => cmd_report(days, html.as_deref(), xlsx.as_deref()),
        Command::Export {
            out,
            series,
            json,
            xlsx,
        } => cmd_export(&out, series, json, xlsx),
        Command::Overview { days, offline, md } => cmd_overview(days, offline, md.as_deref()).await,
        Command::Db { action } => cmd_db(&action),
        Command::Config { action } => cmd_config(&action),
        Command::Research {
            keyword,
            limit,
            save,
            md,
            sort,
            note_time,
            note_type,
        } => {
            cmd_research(
                &keyword,
                limit,
                save,
                md.as_deref(),
                sort,
                note_time,
                note_type,
            )
            .await
        }
        Command::Topic { action } => cmd_topic(&action),
        Command::Benchmark { action } => cmd_benchmark(&action).await,
        Command::Discover { action } => cmd_discover(action).await,
        Command::Pgy { action } => cmd_pgy(action).await,
        Command::Qf { action } => cmd_qf(action).await,
        Command::Collect { action } => cmd_collect(action).await,
        Command::Download {
            url,
            out,
            xsec_token,
            xsec_source,
        } => cmd_download(&url, &out, xsec_token.as_deref(), xsec_source.as_deref()).await,
        Command::Creator { action } => cmd_creator(action).await,
        Command::Asset { action } => cmd_asset(&action),
        Command::Live { action } => cmd_live(action).await,
        Command::Risk { action } => cmd_risk(&action).await,
        Command::Audit { action } => cmd_audit(&action),
        Command::Im { action } => cmd_im(action).await,
        Command::Ask {
            query,
            timeout,
            source_limit,
        } => cmd_ask(&query, timeout, source_limit),
        Command::Ext { action } => cmd_ext(action),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::analytics::csv_field;
    use crate::cli::auth::{qr_svg_string, write_qr_image};
    use crate::cli::browse::XsecTokenCache;
    use crate::cli::output::Envelope;
    use xhsctl_core::api::{ApiError, ApiResult};
    use xhsctl_core::db::{Db, TrackedNote};
    use xhsctl_core::store::IndexEntry;

    #[test]
    fn qr_svg_string_is_scaled_svg_document() {
        let svg = qr_svg_string("https://www.xiaohongshu.com/mobile/login?qrId=1&ruleId=4")
            .expect("登录链接应能生成二维码 SVG");
        assert!(svg.contains("<svg"), "应为 SVG 文档: {svg}");
        let width: u32 = svg
            .split("width=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .and_then(|text| text.parse().ok())
            .expect("SVG 应带 width 属性");
        assert!(width >= 480, "应按 min_dimensions 放大，实际 width={width}");
        assert!(svg.contains("</svg>"), "SVG 应闭合: {svg}");
    }

    #[test]
    fn write_qr_image_creates_parent_dirs_and_file() {
        let base = std::env::temp_dir().join(format!("xhsctl-qr-out-test-{}", std::process::id()));
        let path = base.join("nested").join("login.svg");
        let _ = std::fs::remove_dir_all(&base);
        write_qr_image("https://example.com/login?qrId=2", &path)
            .expect("应能创建父目录并写入 SVG");
        let content = std::fs::read_to_string(&path).expect("写入后应可读");
        assert!(content.contains("<svg"));
        std::fs::remove_dir_all(&base).expect("清理测试目录");
    }

    #[test]
    fn csv_field_escapes_quotes_and_formulas() {
        assert_eq!(csv_field("正常标题"), "\"正常标题\"");
        assert_eq!(csv_field("a\"b"), "\"a\"\"b\"");
        assert_eq!(csv_field("=1+1"), "\"'=1+1\"");
        assert_eq!(csv_field("+SUM(A1)"), "\"'+SUM(A1)\"");
        assert_eq!(csv_field("@cmd"), "\"'@cmd\"");
    }

    #[test]
    fn ensure_success_maps_login_expired_to_not_logged_in() {
        let expired = ApiResult {
            success: false,
            msg: "登录已过期".to_owned(),
            json: serde_json::json!({"success": false, "code": -100, "msg": "登录已过期"}),
        };
        let err = ensure_success(&expired).expect_err("过期");
        assert_eq!(err.exit_code().code(), 3);
        assert!(err.hint_text().contains("xhsctl login"));

        let code_only = ApiResult {
            success: false,
            msg: "unknown".to_owned(),
            json: serde_json::json!({"success": false, "code": -100}),
        };
        assert_eq!(
            ensure_success(&code_only)
                .expect_err("code -100")
                .exit_code()
                .code(),
            3
        );

        let generic = ApiResult {
            success: false,
            msg: "参数错误".to_owned(),
            json: serde_json::json!({"success": false, "code": -1, "msg": "参数错误"}),
        };
        assert_eq!(
            ensure_success(&generic)
                .expect_err("generic")
                .exit_code()
                .code(),
            1
        );

        let ok = ApiResult {
            success: true,
            msg: String::new(),
            json: serde_json::json!({"success": true}),
        };
        assert!(ensure_success(&ok).is_ok());
    }

    #[test]
    fn token_cache_prefers_db_then_index_and_reports_source() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("xhsctl-token-cache-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建目录");
        let db = Db::open(&dir.join("xhsctl.db")).expect("打开测试库");
        db.upsert_note(&TrackedNote {
            note_id: "n1".to_owned(),
            xsec_token: "db-token".to_owned(),
            title: "已追踪".to_owned(),
            user_id: "u1".to_owned(),
            user_name: "作者".to_owned(),
            updated_at: 1,
        })
        .expect("写入已追踪笔记");
        let mut cache = XsecTokenCache {
            db: Some(db),
            db_loaded: true,
            index: Some(vec![
                IndexEntry {
                    note_id: "n1".to_owned(),
                    xsec_token: "index-token-should-lose".to_owned(),
                    xsec_source: "pc_search".to_owned(),
                    ..IndexEntry::default()
                },
                IndexEntry {
                    note_id: "n2".to_owned(),
                    xsec_token: "index-token".to_owned(),
                    xsec_source: "pc_feed".to_owned(),
                    ..IndexEntry::default()
                },
                IndexEntry {
                    note_id: "n3".to_owned(),
                    xsec_token: String::new(),
                    ..IndexEntry::default()
                },
            ]),
            index_loaded: true,
        };
        assert_eq!(cache.token("n1").as_deref(), Some("db-token"));
        assert_eq!(cache.token("n2").as_deref(), Some("index-token"));
        assert_eq!(cache.token("n3"), None, "空 token 视为未命中");
        assert_eq!(cache.token("missing"), None);
        assert_eq!(
            cache.token_with_source("n1"),
            Some(("db-token".to_owned(), "pc_search".to_owned())),
            "数据库命中时仍从索引补 xsec_source"
        );
        assert_eq!(
            cache.token_with_source("n2"),
            Some(("index-token".to_owned(), "pc_feed".to_owned()))
        );
        assert_eq!(cache.token_with_source("missing"), None);
    }

    #[test]
    fn envelope_struct_serializes_byte_identically_to_json_macro() {
        let data = json!({
            "b": 1,
            "a": [{"x": "中文"}, {"nested": {"z": null, "y": true}}],
            "empty": [],
        });
        let meta = json!({"count": 2, "limit": 10});
        let error = json!({"kind": "usage", "message": "参数错误", "hint": "试运行 xhsctl --help"});
        for (ok, error_ref) in [(true, None), (false, Some(&error))] {
            let borrowed = serde_json::to_string_pretty(&Envelope {
                ok,
                schema_version: SCHEMA_VERSION,
                data: &data,
                error: error_ref,
                meta: &meta,
            })
            .expect("序列化借用信封");
            let legacy = serde_json::to_string_pretty(&json!({
                "ok": ok,
                "schema_version": SCHEMA_VERSION,
                "data": &data,
                "error": error_ref,
                "meta": &meta,
            }))
            .expect("序列化旧信封");
            assert_eq!(borrowed, legacy, "信封输出必须逐字节一致");
        }
    }

    #[test]
    fn api_err_maps_wire_drift_to_exit_7_and_rate_limit_to_exit_4() {
        let drift = ApiError::WireHeader(xhsctl_core::http::WireHeaderError::Drift {
            missing: vec!["x-s".to_owned()],
            unexpected: vec![],
        });
        let err = api_err(drift);
        assert_eq!(err.kind(), ErrorKind::ProtocolDrift);
        assert_eq!(err.exit_code().code(), 7, "协议漂移 → 退出码 7");

        let limited = ApiError::RateLimited("每日请求预算已用完（800/800）".to_owned());
        let err = api_err(limited);
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.exit_code().code(), 4, "限流/预算耗尽 → 退出码 4");
    }

    #[test]
    fn feed_category_aliases_map_to_channel_names() {
        assert_eq!(normalize_feed_category("food"), "homefeed.food_v3");
        assert_eq!(normalize_feed_category("movie"), "homefeed.movie_and_tv_v3");
        assert_eq!(
            normalize_feed_category("home"),
            "homefeed.household_product_v3"
        );
        assert_eq!(
            normalize_feed_category("homefeed_recommend"),
            "homefeed_recommend"
        );
        assert_eq!(
            normalize_feed_category("homefeed.custom_v1"),
            "homefeed.custom_v1"
        );
    }
}
