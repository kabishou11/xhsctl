//! 微基准：签名核心与线上装配的每请求开销。
//!
//! 计划里「更快」的口径是**开销**（不是绕过限流）：上游每个签名要 spawn 一个
//! Node 子进程（约 200ms 量级），这里量纯 Rust 签名 / 头装配 / Cookie 视图 /
//! b1 的单项耗时与堆分配次数。
//!
//! 运行：`cargo test -q -p xhsctl-core --release --test bench_sign -- --ignored --nocapture`
//!
//! 回归判据：`tests/bench_baseline.json` 保存各基准的 release 基线（µs/次），
//! 当前值超过基线 4 倍即失败（机器噪声容忍窗口），不再使用固定绝对阈值。

#![allow(
    unsafe_code,
    reason = "微基准使用计数 GlobalAlloc；生产代码仍由 workspace lints 禁止 unsafe"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashMap;
use std::hint::black_box;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use indexmap::IndexMap;
use xhsctl_core::http::cookies::url_host;
use xhsctl_core::http::tables;
use xhsctl_core::http::{
    ACCEPT_ENCODING, ACCEPT_LANGUAGE_BUSINESS, ACCEPT_XHR, CONTENT_TYPE_PC, HostCookieStore,
    PC_ORIGIN, PC_REFERER, PRIORITY_XHR, ordered_wire_headers,
};
use xhsctl_core::params::{Body, SignedRequestInput, generate_request_params};
use xhsctl_core::profile::PcReleaseProfile;
use xhsctl_core::session::{
    PcB1RuntimeState, PcDeviceProfile, PcMnsStages, PcSessionState, pc_next_sign_context,
};
use xhsctl_core::sign::b1::generate_b1;
use xhsctl_core::sign::ids::{
    generate_search_id, generate_x_b3_traceid, generate_xray_traceid, xy_direction,
};
use xhsctl_core::sign::mns::{DsSig, Keystreams, MnsInput, Tier, sign_tier};
use xhsctl_core::sign::profile::{
    ProfileOptions, ProfileTemplate, build_profile_fields, encode_profile_data,
};
use xhsctl_core::sign::rap::{RapBody, RapInput, XRAP_SDK_VERSION, x_rap_param};
use xhsctl_core::sign::{XsCommonOptions, xs_common};

// ---------------------------------------------------------------------------
// 计数分配器
// ---------------------------------------------------------------------------

struct CountingAllocator;

static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);

// SAFETY: 转发到系统分配器，并维护只增计数；不改变内存布局或生命周期。
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: layout 由调用方保证合法。
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: ptr 必须来自同一分配器的 alloc。
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(new_size, Ordering::Relaxed);
        // SAFETY: ptr 来自同一分配器，new_size 由调用方保证合法。
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

// ---------------------------------------------------------------------------
// 基准工具
// ---------------------------------------------------------------------------

struct BenchResult {
    us: f64,
    allocs: usize,
}

fn bench<T>(name: &str, iterations: u32, mut f: impl FnMut() -> T) -> BenchResult {
    for _ in 0..20 {
        black_box(f());
    }
    let allocs_before = ALLOC_COUNT.load(Ordering::Relaxed);
    let bytes_before = ALLOC_BYTES.load(Ordering::Relaxed);
    let started = Instant::now();
    for _ in 0..iterations {
        black_box(f());
    }
    let elapsed = started.elapsed();
    let allocs = ALLOC_COUNT.load(Ordering::Relaxed) - allocs_before;
    let bytes = ALLOC_BYTES.load(Ordering::Relaxed) - bytes_before;
    let denom = f64::from(iterations.max(1));
    let us = elapsed.as_secs_f64() * 1e6 / denom;
    let iterations_usize = usize::try_from(iterations.max(1)).unwrap_or(1);
    let allocs_per_call = allocs / iterations_usize;
    let bytes_per_call = bytes / iterations_usize;
    println!(
        "{name:<34} {us:>9.2} µs/次   allocs {allocs_per_call:>4}/次   {bytes_per_call:>7} B/次"
    );
    BenchResult {
        us,
        allocs: allocs_per_call,
    }
}

fn load_baseline() -> HashMap<String, f64> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/bench_baseline.json");
    let text = std::fs::read_to_string(&path).expect("读取 tests/bench_baseline.json");
    serde_json::from_str(&text).expect("解析基准基线 JSON")
}

// ---------------------------------------------------------------------------
// 基准主体
// ---------------------------------------------------------------------------

const API: &str = "/api/sns/web/v1/search/notes";
const BODY: &str = r#"{"keyword":"咖啡","page":1}"#;
const A1: &str = "1111111111111111111111111111111111111111111111111111";
const DSL_PAIR: &str = "1760000000000;1792000000123";
const COOKIES: &str = "a1=1900000000000abcdefghijklmnopqrstuvwxyz123450; web_session=s; webId=w";
const DOC_COOKIE: &str = "a1=1900000000000abcdefghijklmnopqrstuvwxyz123450; webId=w";
const NOW_MS: i64 = 1_760_000_123_456;
const LOADTS: i64 = 1_760_000_000_000;

fn steady_context() -> xhsctl_core::session::PcSignContext {
    let mut session = PcSessionState::cold_start(LOADTS);
    session.mark_fingerprint_ready(true);
    let stages = PcMnsStages::reference();
    let release = std::sync::Arc::new(PcReleaseProfile::v6_57_6());
    pc_next_sign_context(
        API,
        None,
        None,
        Some(NOW_MS),
        Some(42),
        &mut session,
        &stages,
        &release,
        "6.57.6",
        Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="),
    )
    .expect("上下文")
}

fn bench_sign_and_context() -> Vec<(&'static str, BenchResult)> {
    let context = steady_context();
    let body = Body::Object(BODY);
    let input = SignedRequestInput {
        cookies: COOKIES,
        api: API,
        body,
        b1: Some("b1-value"),
        dsl_pair: DSL_PAIR,
        doc_cookie: DOC_COOKIE,
        context: &context,
        sign_count: 0,
        web_ssk: None,
        trace_headers: true,
        client_hints: false,
        accept_language: ACCEPT_LANGUAGE_BUSINESS,
        with_xy_direction: false,
        user_id: "",
    };
    let sign = bench("sign_full + 头模板", 2_000, || {
        generate_request_params(&input).expect("签名")
    });

    let mut session = PcSessionState::cold_start(LOADTS);
    let stages = PcMnsStages::reference();
    let release = std::sync::Arc::new(PcReleaseProfile::v6_57_6());
    let ctx = bench("next_sign_context", 500, || {
        pc_next_sign_context(
            API,
            None,
            None,
            Some(NOW_MS),
            None,
            &mut session,
            &stages,
            &release,
            "6.57.6",
            Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="),
        )
        .expect("上下文")
    });
    vec![("sign_full", sign), ("next_sign_context", ctx)]
}

fn bench_mns() -> Vec<(&'static str, BenchResult)> {
    let keystreams = Keystreams::embedded();
    let input = MnsInput {
        api: API,
        data: BODY,
        a1: A1,
        app_id: "xhs-pc-web",
        device_tag: "a3",
        version: 42,
        ts: u64::try_from(NOW_MS).unwrap_or(0),
        loadts: u64::try_from(LOADTS).unwrap_or(0),
        seq: 7,
        env_const: 1352,
        env_fp_tail: [0u8; 14],
        full_len: None,
        md5_full: None,
        md5_url: None,
        ds_sig: DsSig::Static,
    };
    vec![
        (
            "mns_0301",
            bench("mns 0301", 3_000, || {
                sign_tier(&input, Tier::T0301, keystreams).expect("mns0301")
            }),
        ),
        (
            "mns_0201",
            bench("mns 0201", 3_000, || {
                sign_tier(&input, Tier::T0201, keystreams).expect("mns0201")
            }),
        ),
        (
            "mns_0101",
            bench("mns 0101", 3_000, || {
                sign_tier(&input, Tier::T0101, keystreams).expect("mns0101")
            }),
        ),
    ]
}

fn bench_xs_common_and_full() -> Vec<(&'static str, BenchResult)> {
    let options = XsCommonOptions {
        b1b1: Some("1"),
        sign_version: Some("4.4.3"),
        platform: Some("Windows"),
        app_id: Some("xhs-pc-web"),
        web_build: "6.57.6",
        sign_count: 3,
    };
    let common = bench("xs_common", 5_000, || {
        xs_common(A1, DSL_PAIR, "b1-value", &options)
    });
    vec![("xs_common", common)]
}

fn bench_b1_and_profile() -> Vec<(&'static str, BenchResult)> {
    let state = PcB1RuntimeState::reference(Some(LOADTS), "").expect("b1 状态");
    let b1_options = state.to_b1_options(NOW_MS);
    let b1 = bench("b1 (generate_b1)", 1_000, || generate_b1(&b1_options));
    let mut profile = PcDeviceProfile::cold_start(LOADTS);
    let current_b1 = bench("current_b1 (默认分支)", 500, || {
        profile.current_b1(Some(NOW_MS), None)
    });

    let template = ProfileTemplate::embedded_pc();
    let options = ProfileOptions {
        timestamp_ms: Some(NOW_MS),
        ets: Some(LOADTS),
        i12_seed: None,
        telemetry_fi: None,
        document_cookie: Some(DOC_COOKIE),
        time_origin: Some("1760000000000"),
        fields_overrides: Vec::new(),
        exact_fields: None,
    };
    let profile_us = bench("profileData (build+encode)", 500, || {
        let fields = build_profile_fields(&template, &options).expect("profile fields");
        encode_profile_data(&fields)
    });
    vec![
        ("b1", b1),
        ("current_b1", current_b1),
        ("profile", profile_us),
    ]
}

fn bench_rap_and_ids() -> Vec<(&'static str, BenchResult)> {
    let inner_key = [7u8; 16];
    let aes_key = [9u8; 16];
    let rap_input = RapInput {
        api: "//edith.xiaohongshu.com/api/sns/web/v1/search/notes",
        body: RapBody::Raw(BODY),
        timestamp_ms: u64::try_from(NOW_MS).unwrap_or(0),
        nonce: 123_456_789,
        mask: 7,
        inner_key: &inner_key,
        aes_key: &aes_key,
        salt: "xhs_rap_salt",
        gzip_mtime: 0,
        enc_time: 12,
        sdk_version: XRAP_SDK_VERSION,
        interaction_trace: None,
        environment_snapshot: None,
    };
    let rap = bench("x_rap_param", 200, || x_rap_param(&rap_input));

    let trace_random = [7u8; 16];
    let ids = bench("ids (trace+search+xy)", 5_000, || {
        (
            generate_x_b3_traceid(&trace_random),
            generate_xray_traceid(u64::try_from(NOW_MS).unwrap_or(0), 7, 0xdead_beef_cafe_babe),
            generate_search_id(u64::try_from(NOW_MS).unwrap_or(0), 123_456_789),
            xy_direction("6a7f2b4d0000000013032801"),
        )
    });
    vec![("rap", rap), ("ids", ids)]
}

fn bench_wire_and_cookies() -> Vec<(&'static str, BenchResult)> {
    let headers: Vec<(String, String)> = [
        ("referer", PC_REFERER),
        ("x-t", "1760000123456"),
        ("x-s-common", "common"),
        ("user-agent", "UA"),
        ("accept", ACCEPT_XHR),
        ("x-s", "XYS_sig"),
        ("accept-language", ACCEPT_LANGUAGE_BUSINESS),
        ("origin", PC_ORIGIN),
        ("priority", PRIORITY_XHR),
        ("sec-fetch-dest", "empty"),
        ("sec-fetch-mode", "cors"),
        ("sec-fetch-site", "same-site"),
        ("x-xray-traceid", "0123456789abcdef0123456789abcdef"),
        ("x-b3-traceid", "0123456789abcdef"),
        ("content-type", CONTENT_TYPE_PC),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .collect();
    let ordered = bench("ordered_wire_headers", 5_000, || {
        ordered_wire_headers(
            &headers,
            tables::PC_BUSINESS_POST,
            COOKIES,
            ACCEPT_ENCODING,
            true,
            &[],
        )
        .expect("头契约")
    });

    let shared: IndexMap<String, String> = [
        ("a1", "1900000000000abcdefghijklmnopqrstuvwxyz123450"),
        ("abRequestId", "req-1"),
        ("web_session", "sess"),
        ("webId", "wid"),
        ("gid", "gid-value"),
        ("websectiga", "tiga"),
        ("sec_poison_id", "poison"),
        ("loadts", "1760000000000"),
        ("ets", "1760000000000"),
        ("webBuild", "6.57.6"),
        ("acw_tc", "edge-token"),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .collect();
    let mut shared = shared;
    let mut store = HostCookieStore::new();
    store.extract_host_only(&mut shared, "https://edith.xiaohongshu.com/api");
    let url = "https://edith.xiaohongshu.com/api/sns/web/v1/search/notes";
    let cookies = bench("cookies_for_url", 5_000, || {
        store.cookies_for_url(url, &shared)
    });
    let host = bench("url_host", 5_000, || url_host(url));
    vec![
        ("ordered_wire_headers", ordered),
        ("cookies_for_url", cookies),
        ("url_host", host),
    ]
}

#[test]
#[ignore = "微基准，手动运行（--ignored --nocapture）"]
fn sign_cost_per_request() {
    let mut results = Vec::new();
    results.extend(bench_sign_and_context());
    results.extend(bench_mns());
    results.extend(bench_xs_common_and_full());
    results.extend(bench_b1_and_profile());
    results.extend(bench_rap_and_ids());
    results.extend(bench_wire_and_cookies());

    // 基线回归：超过基线 4 倍视为回退（容忍机器噪声；绝对阈值仅作极端兜底）。
    let baseline = load_baseline();
    for (key, result) in &results {
        let base = baseline
            .get(*key)
            .unwrap_or_else(|| panic!("基线缺少 {key}"));
        let ratio = result.us / base;
        assert!(
            ratio <= 4.0,
            "{key} 相对基线回退 {ratio:.2}x：{:.2} µs/次（基线 {base} µs/次）",
            result.us
        );
    }
    let sign = &results[0].1;
    assert!(sign.us < 5_000.0, "单次签名应在毫秒内: {:.2} µs", sign.us);
    println!(
        "基线检查通过：{} 项均在 4.0x 内（sign_full {:.2} µs, allocs {}/次）",
        results.len(),
        sign.us,
        sign.allocs
    );
}
