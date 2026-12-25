//! 签名请求装配的等价性护栏（KAT 覆盖不到的「装配层」）。
//!
//! `tests/kat.rs` 逐字节钉住签名算法本身（mns / xs / xs_common / b1 …），但
//! `params::generate_request_params` 把签名头、追踪头、client hints、
//! `content-type` 与 `xy-direction` 组装成最终头集合的这一层没有字节级断言。
//! 本文件用**固定注入**（now / version / seq 全部写死）钉住：
//!
//! - 头名序列与出现条件（trace / client hints / content-type / xy-direction）；
//! - `x-s` 前缀与长度、`x-t` 形态、`x-s-common` 存在性、追踪头长度；
//! - 线上 body 与参与签名的字节逐字一致；
//! - 四个校验错误分支（缺 a1 / 缺 b1 / 缺 dsl_pair / xy-direction 缺 user_id）。
//!
//! 签名值本身含随机量（`sskRandom`、追踪头随机段），因此这里只钉**结构**，
//! 字节级判据仍以 KAT 为准。

use xhsctl_core::http::ACCEPT_LANGUAGE_BUSINESS;
use xhsctl_core::params::{Body, ParamsError, SignedRequestInput, generate_request_params};
use xhsctl_core::profile::PcReleaseProfile;
use xhsctl_core::session::{PcMnsStages, PcSessionState, PcSignContext, pc_next_sign_context};

const COOKIES: &str = "a1=1900000000000abcdefghijklmnopqrstuvwxyz123450; web_session=s; webId=w";
const DOC_COOKIE: &str = "a1=1900000000000abcdefghijklmnopqrstuvwxyz123450; webId=w";
const API: &str = "/api/sns/web/v1/search/notes";
const DSL_PAIR: &str = "1760000000000;1792000000123";

/// 稳态业务上下文（指纹就绪 → 0301 档），now / version 固定。
fn steady_context() -> PcSignContext {
    let mut session = PcSessionState::cold_start(1_760_000_000_000);
    session.mark_fingerprint_ready(true);
    let stages = PcMnsStages::reference();
    let release = std::sync::Arc::new(PcReleaseProfile::v6_57_6());
    pc_next_sign_context(
        API,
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
    .expect("上下文")
}

/// 业务 POST 形态（与 `api/pc.rs` 的调用一致：无 client hints、无 xy-direction、带追踪头）。
fn business_post_input<'a>(context: &'a PcSignContext, body: Body<'a>) -> SignedRequestInput<'a> {
    SignedRequestInput {
        cookies: COOKIES,
        api: API,
        body,
        b1: Some("b1-value"),
        dsl_pair: DSL_PAIR,
        doc_cookie: DOC_COOKIE,
        context,
        sign_count: 7,
        web_ssk: None,
        trace_headers: true,
        client_hints: false,
        accept_language: ACCEPT_LANGUAGE_BUSINESS,
        with_xy_direction: false,
        user_id: "",
    }
}

fn header_names<'a>(signed: &'a xhsctl_core::params::SignedRequest<'_>) -> Vec<&'a str> {
    signed
        .headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect()
}

fn header_value<'a>(
    signed: &'a xhsctl_core::params::SignedRequest<'_>,
    name: &str,
) -> Option<&'a str> {
    signed
        .headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

#[test]
fn business_post_header_sequence_and_shapes() {
    let context = steady_context();
    let body_text = r#"{"keyword":"咖啡","page":1}"#;
    let signed = generate_request_params(&business_post_input(&context, Body::Object(body_text)))
        .expect("装配");

    // 头名序列：与 params.rs 的模板逐项一致（顺序由 ordered_wire_headers 再裁决）。
    assert_eq!(
        header_names(&signed),
        vec![
            "referer",
            "x-t",
            "x-s-common",
            "user-agent",
            "accept",
            "x-s",
            "accept-language",
            "origin",
            "priority",
            "sec-fetch-dest",
            "sec-fetch-mode",
            "sec-fetch-site",
            "x-xray-traceid",
            "x-b3-traceid",
            "content-type",
        ],
        "业务 POST 的头集合或顺序漂移"
    );

    // body 必须与参与签名的字节逐字一致。
    assert_eq!(signed.body, body_text, "线上 body 与签名输入不一致");

    // x-s：XYS_ 前缀 + 自定义 base64。
    let xs = header_value(&signed, "x-s").expect("x-s");
    assert!(xs.starts_with("XYS_"), "x-s 前缀漂移: {xs}");
    assert!(xs.len() > 40, "x-s 长度异常: {}", xs.len());

    // x-t：13 位毫秒时间戳（注入的 now）。
    let xt = header_value(&signed, "x-t").expect("x-t");
    assert_eq!(xt, "1760000123456", "x-t 应等于注入的 now");

    // x-s-common：非空且为 base64 形态。
    let xs_common = header_value(&signed, "x-s-common").expect("x-s-common");
    assert_ne!(xs_common, "", "x-s-common 不应为空");
    assert!(
        xs_common
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '=' | '-' | '_')),
        "x-s-common 含意外字符: {xs_common}"
    );

    // 追踪头长度：x-b3-traceid 16 字符、x-xray-traceid 32 位小写十六进制。
    assert_eq!(header_value(&signed, "x-b3-traceid").expect("b3").len(), 16);
    let xray = header_value(&signed, "x-xray-traceid").expect("xray");
    assert_eq!(xray.len(), 32);
    assert!(
        xray.chars()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase()),
        "x-xray-traceid 应为小写十六进制: {xray}"
    );

    // 不带 client hints、不带 xy-direction。
    assert!(header_value(&signed, "sec-ch-ua").is_none());
    assert!(header_value(&signed, "sec-ch-ua-mobile").is_none());
    assert!(header_value(&signed, "sec-ch-ua-platform").is_none());
    assert!(header_value(&signed, "xy-direction").is_none());
}

#[test]
fn get_without_body_omits_content_type() {
    let context = steady_context();
    let signed = generate_request_params(&business_post_input(&context, Body::None)).expect("装配");
    let names = header_names(&signed);
    assert!(
        !names.contains(&"content-type"),
        "无请求体不应带 content-type: {names:?}"
    );
    assert!(signed.body.is_empty(), "Body::None 的线上 body 应为空");
    // 其余头集合不变（仅少 content-type）。
    assert_eq!(
        names,
        vec![
            "referer",
            "x-t",
            "x-s-common",
            "user-agent",
            "accept",
            "x-s",
            "accept-language",
            "origin",
            "priority",
            "sec-fetch-dest",
            "sec-fetch-mode",
            "sec-fetch-site",
            "x-xray-traceid",
            "x-b3-traceid",
        ]
    );
}

#[test]
fn login_shape_adds_client_hints() {
    let context = steady_context();
    let signed = generate_request_params(&SignedRequestInput::login(
        COOKIES,
        API,
        Body::Object(r#"{"qr_type":1}"#),
        Some(""),
        DSL_PAIR,
        DOC_COOKIE,
        &context,
    ))
    .expect("装配");
    let names = header_names(&signed);
    for expected in ["sec-ch-ua", "sec-ch-ua-mobile", "sec-ch-ua-platform"] {
        assert!(
            names.contains(&expected),
            "登录形态应带 {expected}: {names:?}"
        );
    }
    assert_eq!(
        header_value(&signed, "accept-language").expect("accept-language"),
        xhsctl_core::http::ACCEPT_LANGUAGE_LOGIN,
        "登录形态用短语言表"
    );
}

#[test]
fn optional_headers_follow_flags() {
    let context = steady_context();

    // 关掉追踪头
    let mut input = business_post_input(&context, Body::Object("{}"));
    input.trace_headers = false;
    let signed = generate_request_params(&input).expect("装配");
    assert!(header_value(&signed, "x-b3-traceid").is_none());
    assert!(header_value(&signed, "x-xray-traceid").is_none());

    // 打开 xy-direction（需要 user_id）
    let mut input = business_post_input(&context, Body::Object("{}"));
    input.with_xy_direction = true;
    input.user_id = "6a7f2b4d0000000013032801";
    let signed = generate_request_params(&input).expect("装配");
    let xy = header_value(&signed, "xy-direction").expect("xy-direction");
    assert_ne!(xy, "", "xy-direction 不应为空");
}

#[test]
fn validation_error_branches() {
    let context = steady_context();

    // 缺 a1（cookies 与 doc_cookie 都没有 a1）
    let mut input = business_post_input(&context, Body::Object("{}"));
    input.cookies = "web_session=s";
    input.doc_cookie = "web_session=s";
    assert!(
        matches!(generate_request_params(&input), Err(ParamsError::MissingA1)),
        "缺 a1 应报 MissingA1"
    );

    // 缺 b1（None）
    let mut input = business_post_input(&context, Body::Object("{}"));
    input.b1 = None;
    assert!(
        matches!(generate_request_params(&input), Err(ParamsError::MissingB1)),
        "b1=None 应报 MissingB1"
    );

    // dsl_pair 为空 / 不含分号
    for bad in ["", "1792000000123"] {
        let mut input = business_post_input(&context, Body::Object("{}"));
        input.dsl_pair = bad;
        assert!(
            matches!(
                generate_request_params(&input),
                Err(ParamsError::MissingDslPair)
            ),
            "dsl_pair={bad:?} 应报 MissingDslPair"
        );
    }

    // xy-direction 需要 user_id
    let mut input = business_post_input(&context, Body::Object("{}"));
    input.with_xy_direction = true;
    input.user_id = "";
    assert!(
        matches!(
            generate_request_params(&input),
            Err(ParamsError::XyDirectionRequiresUser)
        ),
        "xy-direction 缺 user_id 应报 XyDirectionRequiresUser"
    );
}

#[test]
fn body_variants_are_preserved_verbatim() {
    let context = steady_context();
    // Object / Raw / None 三种 body 的线上字节必须与输入逐字一致。
    let object = r#"{"a":1,"b":"中文"}"#;
    let signed = generate_request_params(&business_post_input(&context, Body::Object(object)))
        .expect("object");
    assert_eq!(signed.body, object);

    let raw = "a=1&b=2";
    let signed =
        generate_request_params(&business_post_input(&context, Body::Raw(raw))).expect("raw");
    assert_eq!(signed.body, raw);

    let signed = generate_request_params(&business_post_input(&context, Body::None)).expect("none");
    assert_eq!(signed.body, "");
}

#[test]
fn repeated_assembly_keeps_stable_shape() {
    // 随机量只影响取值，不影响结构：连续装配的头名序列与各头长度形态必须稳定。
    let context = steady_context();
    let mut previous: Option<Vec<String>> = None;
    for _ in 0..8 {
        let signed = generate_request_params(&business_post_input(&context, Body::Object("{}")))
            .expect("装配");
        let shape: Vec<String> = signed
            .headers
            .iter()
            .map(|(name, value)| format!("{name}:{}", value.len()))
            .collect();
        if let Some(first) = &previous {
            // x-s / x-s-common / 追踪头含随机量，长度可能变化；这里只要求头名序列稳定。
            let names_now: Vec<&str> = signed.headers.iter().map(|(n, _)| n.as_str()).collect();
            let names_first: Vec<&str> = first
                .iter()
                .map(|entry| entry.split(':').next().unwrap_or_default())
                .collect();
            assert_eq!(names_now, names_first, "头名序列应稳定");
        }
        previous = Some(shape);
    }
}
