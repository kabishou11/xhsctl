//! 微基准：签名核心的每请求开销。
//!
//! 计划里「更快」的口径是**开销**（不是绕过限流）：上游每个签名要 spawn 一个
//! Node 子进程（约 200ms 量级），这里量纯 Rust 签名的单次耗时。
//!
//! 运行：`cargo test -q -p xhsctl-core --test bench_sign -- --ignored --nocapture`

use std::time::Instant;

use xhsctl_core::http::ACCEPT_LANGUAGE_BUSINESS;
use xhsctl_core::params::{Body, SignedRequestInput, generate_request_params};
use xhsctl_core::profile::PcReleaseProfile;
use xhsctl_core::session::{PcMnsStages, PcSessionState, pc_next_sign_context};

#[test]
#[ignore = "微基准，手动运行（--ignored --nocapture）"]
fn sign_cost_per_request() {
    let mut session = PcSessionState::cold_start(1_760_000_000_000);
    // 稳态档（指纹就绪）——最常见路径
    session.mark_fingerprint_ready(true);
    let stages = PcMnsStages::reference();
    let release = std::sync::Arc::new(PcReleaseProfile::v6_57_6());
    let context = pc_next_sign_context(
        "/api/sns/web/v1/search/notes",
        None,
        None,
        Some(1_760_000_123_456),
        Some(42),
        &mut session,
        &stages,
        &release,
        "6.57.6",
        Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="),
    )
    .expect("上下文");

    let cookies = "a1=1900000000000abcdefghijklmnopqrstuvwxyz123450; web_session=s; webId=w";
    let doc = "a1=1900000000000abcdefghijklmnopqrstuvwxyz123450; webId=w";
    let body = Body::Object(r#"{"keyword":"x","page":1}"#);
    let input = SignedRequestInput {
        cookies,
        api: "/api/sns/web/v1/search/notes",
        body,
        b1: Some("b1-value"),
        dsl_pair: "1760000000000;1792000000123",
        doc_cookie: doc,
        context: &context,
        sign_count: 0,
        web_ssk: None,
        trace_headers: true,
        client_hints: false,
        accept_language: ACCEPT_LANGUAGE_BUSINESS,
        with_xy_direction: false,
        user_id: "",
    };
    // 预热
    for _ in 0..50 {
        let _ = generate_request_params(&input).expect("签名");
    }

    let iterations = 2_000u32;
    let started = Instant::now();
    for _ in 0..iterations {
        let request = generate_request_params(&input).expect("签名");
        std::hint::black_box(&request);
    }
    let elapsed = started.elapsed();
    let per_call_us = elapsed.as_secs_f64() * 1e6 / f64::from(iterations);
    println!("sign_full + 头模板: {iterations} 次 / {elapsed:?} → 平均 {per_call_us:.1} µs/次");

    // 对照口径：不同档位/有无 webSsk 的差别很小（都是纯内存运算）
    let iterations = 200u32;
    let started = Instant::now();
    for _ in 0..iterations {
        let context = pc_next_sign_context(
            "/api/sns/web/v1/search/notes",
            None,
            None,
            Some(1_760_000_123_456),
            None,
            &mut session,
            &stages,
            &release,
            "6.57.6",
            Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="),
        )
        .expect("上下文");
        let _ = context.seq;
    }
    let per_ctx_us = started.elapsed().as_secs_f64() * 1e6 / f64::from(iterations);
    println!("next_sign_context: {iterations} 次 → 平均 {per_ctx_us:.1} µs/次");

    assert!(
        per_call_us < 5_000.0,
        "单次签名应在毫秒内: {per_call_us} µs"
    );
}
