//! M10-A 合规护栏的 mock 契约测试：Creator/直播 461/471 风控识别、
//! 日预算跨进程持久化、聚合翻页上限与下载上限。

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use xhsctl_core::api::{
    AggregateLimits, ApiError, CreatorApi, CreatorProfile, LiveApi, PcApi, PcAuth, PcAuthInput,
    PgyClient, QfClient,
};
use xhsctl_core::download::{DownloadLimits, download_media_to_dir_with};
use xhsctl_core::policy::{RateLimitConfig, RateLimiter, unix_day_from_ms};
use xhsctl_core::profile::Endpoints;
use xhsctl_core::session::now_ms;
use xhsctl_core::store::{BudgetState, BudgetStore};

const DS_PROGRAM: &str =
    "function _dsf(u, input){ var out=[]; for (var i=0;i<16;i++) out.push(0); return out; }";

type Respond = Arc<dyn Fn(&str) -> (u16, Vec<(String, String)>, String) + Send + Sync>;

fn fast_rate_limit() -> RateLimitConfig {
    RateLimitConfig {
        requests_per_second: 1000.0,
        burst: 1000,
        daily_budget: 100_000,
        jitter_fraction: 0.0,
    }
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
}

async fn serve(listener: TcpListener, hits: Arc<Mutex<usize>>, respond: Respond) {
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        let hits = Arc::clone(&hits);
        let respond = Arc::clone(&respond);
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
            let request_line = lines.next().unwrap_or_default();
            let path = request_line.split(' ').nth(1).unwrap_or("").to_owned();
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
                if read == 0 {
                    break;
                }
                body.extend_from_slice(&chunk[..read]);
            }
            *hits.lock().expect("锁") += 1;
            let (status, extra_headers, body_out) = respond(&path);
            let reason = match status {
                200 => "OK",
                461 | 471 => "Unauthorized",
                429 => "Too Many Requests",
                500 => "Internal Server Error",
                _ => "Status",
            };
            let mut response =
                format!("HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\n");
            for (name, value) in extra_headers {
                let _ = write!(response, "{name}: {value}\r\n");
            }
            let _ = write!(
                response,
                "content-length: {}\r\nconnection: close\r\n\r\n{}",
                body_out.len(),
                body_out
            );
            let _ = stream.write_all(response.as_bytes()).await;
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
        live: api_base.to_owned(),
        ..Endpoints::default()
    }
}

fn temp_budget_store() -> BudgetStore {
    let dir = std::env::temp_dir().join(format!("xhsctl-budget-test-{}", uuid::Uuid::new_v4()));
    BudgetStore::new(dir.join("budget.json"))
}

fn creator_profile() -> CreatorProfile {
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

fn pc_auth() -> PcAuth {
    let input = PcAuthInput {
        cookies: "a1=abc; web_session=ws; webId=wid; loadts=1760000000000; gid=g1".to_owned(),
        dsl: "1792000000123;1792000000123".to_owned(),
        ..PcAuthInput::default()
    };
    PcAuth::new(&input).expect("auth")
}

#[tokio::test]
async fn creator_461_returns_risk_verify_without_retry_and_persists_budget() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let hits = Arc::new(Mutex::new(0usize));
    let respond: Respond = Arc::new(|_path| {
        (
            461,
            vec![
                ("verifyuuid".to_owned(), "vu-creator".to_owned()),
                ("verifytype".to_owned(), "slide".to_owned()),
            ],
            r#"{"code":-1,"msg":"risk"}"#.to_owned(),
        )
    });
    tokio::spawn(serve(listener, Arc::clone(&hits), respond));

    let budget = temp_budget_store();
    let mut api = CreatorApi::new(creator_profile())
        .expect("客户端")
        .with_rate_limit(fast_rate_limit())
        .with_budget_store(budget.clone());
    api.endpoints = endpoints(&api_base);

    let error = api
        .get_user_info()
        .await
        .expect_err("461 应返回 RiskVerify");
    match error {
        ApiError::RiskVerify {
            status,
            verify_uuid,
            verify_type,
            ..
        } => {
            assert_eq!(status, 461);
            assert_eq!(verify_uuid.as_deref(), Some("vu-creator"));
            assert_eq!(verify_type.as_deref(), Some("slide"));
        }
        other => panic!("期望 RiskVerify，实际: {other}"),
    }
    assert_eq!(*hits.lock().expect("锁"), 1, "461 不应重试");
    let saved = budget.load().expect("读取预算").expect("已写入");
    assert_eq!(saved.used, 1, "Creator 请求计入日预算并落盘");
}

#[tokio::test]
async fn live_471_returns_risk_verify_without_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let hits = Arc::new(Mutex::new(0usize));
    let respond: Respond = Arc::new(|_path| {
        (
            471,
            vec![("verifyuuid".to_owned(), "vu-live".to_owned())],
            r#"{"ok":0}"#.to_owned(),
        )
    });
    tokio::spawn(serve(listener, Arc::clone(&hits), respond));

    let budget = temp_budget_store();
    let mut live = LiveApi::new(pc_auth())
        .expect("客户端")
        .with_rate_limit(fast_rate_limit())
        .with_budget_store(budget.clone())
        .with_endpoints(endpoints(&api_base));

    let error = live
        .list_categories()
        .await
        .expect_err("471 应返回 RiskVerify");
    match error {
        ApiError::RiskVerify {
            status,
            verify_uuid,
            verify_type,
            ..
        } => {
            assert_eq!(status, 471);
            assert_eq!(verify_uuid.as_deref(), Some("vu-live"));
            assert_eq!(verify_type, None);
        }
        other => panic!("期望 RiskVerify，实际: {other}"),
    }
    assert_eq!(*hits.lock().expect("锁"), 1, "471 不应重试");
    let saved = budget.load().expect("读取预算").expect("已写入");
    assert_eq!(saved.used, 1, "直播请求计入日预算并落盘");
}

#[tokio::test]
async fn daily_budget_is_restored_from_store_and_blocks_without_request() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let hits = Arc::new(Mutex::new(0usize));
    let respond: Respond = Arc::new(|_path| {
        (
            200,
            vec![],
            r#"{"success":true,"msg":"","data":{}}"#.to_owned(),
        )
    });
    tokio::spawn(serve(listener, Arc::clone(&hits), respond));

    let store = temp_budget_store();
    let today = unix_day_from_ms(now_ms());
    store
        .save(&BudgetState {
            day: today,
            used: 800,
        })
        .expect("写入已用满预算");

    let mut api = PcApi::new(pc_auth())
        .expect("客户端")
        .with_endpoints(endpoints(&api_base))
        .with_rate_limit(RateLimitConfig::default())
        .with_budget_store(store.clone());
    let error = api.get_user_me().await.expect_err("预算耗尽应被拦截");
    assert!(
        matches!(error, ApiError::RateLimited(_)),
        "期望 RateLimited，实际: {error}"
    );
    assert_eq!(*hits.lock().expect("锁"), 0, "预算耗尽不应发出请求");

    // 跨日自动重置并写回新一天的使用计数
    store
        .save(&BudgetState {
            day: today - 1,
            used: 800,
        })
        .expect("写入昨天状态");
    let mut api = PcApi::new(pc_auth())
        .expect("客户端")
        .with_endpoints(endpoints(&api_base))
        .with_rate_limit(RateLimitConfig::default())
        .with_budget_store(store.clone());
    api.get_user_me().await.expect("次日应放行");
    let saved = store.load().expect("读取预算").expect("已写入");
    assert_eq!(saved.day, today);
    assert_eq!(saved.used, 1);
}

#[tokio::test]
async fn aggregation_stops_at_max_pages_and_marks_truncated() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let hits = Arc::new(Mutex::new(0usize));
    let respond: Respond = Arc::new(|_path| {
        (
            200,
            vec![],
            r#"{"success":true,"msg":"","data":{"message_list":[{"id":"m1"},{"id":"m2"}],"cursor":"c1","has_more":true}}"#
                .to_owned(),
        )
    });
    tokio::spawn(serve(listener, Arc::clone(&hits), respond));

    let mut api = PcApi::new(pc_auth())
        .expect("客户端")
        .with_endpoints(endpoints(&api_base))
        .with_rate_limit(fast_rate_limit())
        .with_aggregate_limits(AggregateLimits {
            max_pages: 2,
            max_items: 100,
        });
    let collected = api.get_all_metions().await.expect("聚合");
    assert!(collected.success);
    assert_eq!(collected.items.len(), 4);
    assert!(collected.truncated, "达到 max_pages 应标记 truncated");
    assert_eq!(*hits.lock().expect("锁"), 2, "最多翻 max_pages 页");
}

#[tokio::test]
async fn download_limits_reject_oversized_batch() {
    let dir = std::env::temp_dir().join(format!("xhsctl-dl-test-{}", uuid::Uuid::new_v4()));
    let mut limiter = RateLimiter::new(fast_rate_limit());
    let urls = vec![
        "https://ci.xiaohongshu.com/a.jpg".to_owned(),
        "https://ci.xiaohongshu.com/b.jpg".to_owned(),
    ];
    let error = download_media_to_dir_with(
        &urls,
        &dir,
        &DownloadLimits {
            max_files: 1,
            max_total_bytes: 1024,
        },
        &mut limiter,
        None,
    )
    .await
    .expect_err("超出张数上限");
    assert!(error.contains("上限"), "{error}");
    assert!(!dir.exists(), "超限时不应创建目录");
}

#[test]
fn default_aggregate_and_download_limits_are_bounded() {
    let aggregate = AggregateLimits::default();
    assert!(aggregate.max_pages > 0 && aggregate.max_pages <= 100);
    assert!(aggregate.max_items > 0 && aggregate.max_items <= 500);
    let download = DownloadLimits::default();
    assert!(download.max_files > 0 && download.max_files <= 100);
    assert!(download.max_total_bytes > 0);
}

/// PC 域 461：立即返回 `RiskVerify`、不重试、预算落盘（此前无任何 mock 覆盖）。
#[tokio::test]
async fn pc_461_returns_risk_verify_without_retry_and_persists_budget() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let hits = Arc::new(Mutex::new(0usize));
    let respond: Respond = Arc::new(|_path| {
        (
            461,
            vec![
                ("verifyuuid".to_owned(), "vu-pc".to_owned()),
                ("verifytype".to_owned(), "124".to_owned()),
            ],
            r#"{"code":0,"success":true,"data":{}}"#.to_owned(),
        )
    });
    tokio::spawn(serve(listener, Arc::clone(&hits), respond));

    let budget = temp_budget_store();
    let mut api = PcApi::new(pc_auth())
        .expect("客户端")
        .with_rate_limit(fast_rate_limit())
        .with_budget_store(budget.clone())
        .with_endpoints(endpoints(&api_base));

    let error = api.get_user_me().await.expect_err("461 应返回 RiskVerify");
    match error {
        ApiError::RiskVerify {
            status,
            verify_uuid,
            verify_type,
            ..
        } => {
            assert_eq!(status, 461);
            assert_eq!(verify_uuid.as_deref(), Some("vu-pc"));
            assert_eq!(verify_type.as_deref(), Some("124"));
        }
        other => panic!("期望 RiskVerify，实际: {other}"),
    }
    assert_eq!(*hits.lock().expect("锁"), 1, "461 不应重试");
    let saved = budget.load().expect("读取预算").expect("已写入");
    assert_eq!(saved.used, 1, "PC 请求计入日预算并落盘");
}

/// 蒲公英 471：立即返回 `RiskVerify`、不重试、预算落盘。
#[tokio::test]
async fn pgy_471_returns_risk_verify_without_retry_and_persists_budget() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let hits = Arc::new(Mutex::new(0usize));
    let respond: Respond = Arc::new(|_path| {
        (
            471,
            vec![("verifyuuid".to_owned(), "vu-pgy".to_owned())],
            r#"{"success":false}"#.to_owned(),
        )
    });
    tokio::spawn(serve(listener, Arc::clone(&hits), respond));

    let budget = temp_budget_store();
    let mut client = PgyClient::from_cookie_str("a1=abc; web_session=ws")
        .expect("客户端")
        .with_rate_limit(fast_rate_limit())
        .with_base_url(&api_base)
        .with_budget_store(budget.clone());

    let error = client
        .get_all_categories()
        .await
        .expect_err("471 应返回 RiskVerify");
    assert!(
        matches!(error, ApiError::RiskVerify { status: 471, .. }),
        "期望 RiskVerify(471)，实际: {error}"
    );
    assert_eq!(*hits.lock().expect("锁"), 1, "471 不应重试");
    let saved = budget.load().expect("读取预算").expect("已写入");
    assert_eq!(saved.used, 1, "蒲公英请求计入日预算并落盘");
}

/// 千帆 461：立即返回 `RiskVerify`、不重试、预算落盘。
#[tokio::test]
async fn qf_461_returns_risk_verify_without_retry_and_persists_budget() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定端口");
    let address = listener.local_addr().expect("地址");
    let api_base = format!("http://{address}");
    let hits = Arc::new(Mutex::new(0usize));
    let respond: Respond = Arc::new(|_path| {
        (
            461,
            vec![("verifyuuid".to_owned(), "vu-qf".to_owned())],
            r#"{"success":false}"#.to_owned(),
        )
    });
    tokio::spawn(serve(listener, Arc::clone(&hits), respond));

    let budget = temp_budget_store();
    let mut client = QfClient::from_cookie_str("a1=abc; web_session=ws")
        .expect("客户端")
        .with_rate_limit(fast_rate_limit())
        .with_base_url(&api_base)
        .with_budget_store(budget.clone());

    let error = client
        .get_all_categories()
        .await
        .expect_err("461 应返回 RiskVerify");
    assert!(
        matches!(error, ApiError::RiskVerify { status: 461, .. }),
        "期望 RiskVerify(461)，实际: {error}"
    );
    assert_eq!(*hits.lock().expect("锁"), 1, "461 不应重试");
    let saved = budget.load().expect("读取预算").expect("已写入");
    assert_eq!(saved.used, 1, "千帆请求计入日预算并落盘");
}
