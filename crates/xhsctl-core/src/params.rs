//! 签名请求参数装配：把签名上下文变成一组请求头与线上 body。
//!
//! 对应上游 `xhs_utils/xhs_pc/params.py` 的 `generate_request_params` /
//! `generate_headers`（`docs/spec/02c-ids-and-params.md` §4.1/§4.2、
//! `docs/spec/04-login-pc.md` §2.2）。头模板的最终顺序由
//! [`crate::http::ordered_wire_headers`] 的顺序表决定，本模块只产出头的
//! 集合与取值。

use std::borrow::Cow;

use crate::http::{
    ACCEPT_XHR, CONTENT_TYPE_PC, PC_ORIGIN, PC_REFERER, PRIORITY_XHR, SEC_CH_UA_MOBILE,
    SEC_CH_UA_PLATFORM,
};
use crate::session::{PC_DSN_STATIC, PcSignContext};
use crate::sign::ids::{generate_x_b3_traceid, generate_xray_traceid, xy_direction};
use crate::sign::mns::{DsSig, Keystreams};
use crate::sign::xs::{SignFullInput, SignProfile, WebSsk, sign_full};

pub use crate::sign::xs::Body;

/// 参数装配错误。
#[derive(Debug, thiserror::Error)]
pub enum ParamsError {
    /// Cookie 串不含 `a1=`。
    #[error("generate_request_params: cookies 须含 a1（Network Cookie 或 document.cookie）")]
    MissingA1,
    /// `b1` 未显式传入（允许空字符串，不允许缺省）。
    #[error("generate_request_params: b1 必须显式传入（允许空字符串）")]
    MissingB1,
    /// `dsl_pair` 缺失或不含 `;`。
    #[error("generate_request_params: dsl_pair 必传")]
    MissingDslPair,
    /// 请求 `xy-direction` 但没有 `user_id`。
    #[error("generate_request_params: 该接口需要 xy-direction，user_id 必传")]
    XyDirectionRequiresUser,
    /// `X-S-Common` 生成失败（缺 b1/dsl_pair 或运行时异常）。
    #[error("JS X-S-Common 生成失败（缺 b1/dsl_pair 或运行时异常）")]
    MissingXsCommon,
    /// 签名器未达硬门禁。
    #[error("JS mnsv2 签名失败或未达到硬门禁: {0}")]
    Sign(#[from] crate::sign::mns::MnsError),
}

/// 一次签名请求的输入。
#[derive(Debug, Clone, Copy)]
pub struct SignedRequestInput<'a> {
    /// 线上 Cookie 串（`trans_cookies` 语义校验 `a1`）。
    pub cookies: &'a str,
    /// 接口路径（含查询串；GET 用拼接后的路径签名）。
    pub api: &'a str,
    /// 请求体：`Object` 的字符串必须与实际发送的字节逐字一致。
    pub body: Body<'a>,
    /// b1 环境快照；冷链传 `Some("")`（`x8` 落到 JSON `null`），`None` 报错。
    pub b1: Option<&'a str>,
    /// `"dsllt;_dsl"` 对。
    pub dsl_pair: &'a str,
    /// 签名用 Cookie 串（PC 的 `document_cookie`）；空串回落 `cookies`。
    pub doc_cookie: &'a str,
    /// 签名上下文（档位、材料、版本组）。
    pub context: &'a PcSignContext,
    /// 会话累计签名次数（`X-S-Common.x10`）。
    pub sign_count: u32,
    /// webSsk 就绪后传入，派生 `x6` / `x7`。
    pub web_ssk: Option<&'a WebSsk>,
    /// 是否带追踪头（`x-xray-traceid` / `x-b3-traceid`）。
    pub trace_headers: bool,
    /// 是否带 client hints（`sec-ch-ua` 三件套）。
    pub client_hints: bool,
    /// `accept-language`：登录链短表 / 业务长表由调用方决定。
    pub accept_language: &'a str,
    /// 是否需要 `xy-direction` 头。
    pub with_xy_direction: bool,
    /// 用户 ID（`xy-direction` 的输入）。
    pub user_id: &'a str,
}

impl<'a> SignedRequestInput<'a> {
    /// 登录链默认形态：短语言表 + 追踪头 + client hints + 无 `xy-direction`。
    #[must_use]
    pub fn login(
        cookies: &'a str,
        api: &'a str,
        body: Body<'a>,
        b1: Option<&'a str>,
        dsl_pair: &'a str,
        doc_cookie: &'a str,
        context: &'a PcSignContext,
    ) -> Self {
        Self {
            cookies,
            api,
            body,
            b1,
            dsl_pair,
            doc_cookie,
            context,
            sign_count: 0,
            web_ssk: None,
            trace_headers: true,
            client_hints: true,
            accept_language: crate::http::ACCEPT_LANGUAGE_LOGIN,
            with_xy_direction: false,
            user_id: "",
        }
    }
}

/// 装配产物：请求头集合（顺序由头表裁决）与线上 body。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedRequest<'a> {
    /// 请求头（含签名头与追踪头）。
    pub headers: Vec<(String, String)>,
    /// 线上请求体（与参与签名的字节一致；借用输入，避免白拷贝）。
    pub body: Cow<'a, str>,
}

/// 从 Cookie 串里取 `a1`（签名核心实际使用的值）。
fn extract_a1(cookie: &str) -> Option<&str> {
    cookie.split(';').find_map(|segment| {
        let segment = segment.trim();
        segment
            .strip_prefix("a1=")
            .filter(|value| !value.is_empty())
    })
}

/// 填充随机字节（getrandom；实践上不会失败）。
fn random_bytes(buffer: &mut [u8]) {
    getrandom::fill(buffer).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
}

/// 装配一次签名请求（`generate_request_params`）。
///
/// # Errors
/// 校验不过或签名器未达门禁返回 [`ParamsError`]。
pub fn generate_request_params<'a>(
    input: &SignedRequestInput<'a>,
) -> Result<SignedRequest<'a>, ParamsError> {
    // 1) 签名用 Cookie：doc_cookie 优先，须含 a1=
    let sign_cookie = if input.doc_cookie.is_empty() {
        input.cookies
    } else {
        input.doc_cookie
    };
    let a1 = extract_a1(sign_cookie).ok_or(ParamsError::MissingA1)?;
    // 2) b1 必须显式（允许空串）
    let b1 = input.b1.ok_or(ParamsError::MissingB1)?;
    // 3) dsl_pair 必传且含 ;
    if input.dsl_pair.is_empty() || !input.dsl_pair.contains(';') {
        return Err(ParamsError::MissingDslPair);
    }
    // 4) xy-direction 需要 user_id
    if input.with_xy_direction && input.user_id.is_empty() {
        return Err(ParamsError::XyDirectionRequiresUser);
    }
    // 5) 线上 Cookie 也必须能解析出 a1（校验用）
    if extract_a1(input.cookies).is_none() {
        return Err(ParamsError::MissingA1);
    }

    let (xs, xt, xs_common, xray_traceid, x_b3_traceid) = signed_headers(input, a1, b1)?;

    // 头模板（§4.5）：基础键 + 可选段
    let mut headers: Vec<(String, String)> = vec![
        ("referer".to_owned(), PC_REFERER.to_owned()),
        ("x-t".to_owned(), xt),
        ("x-s-common".to_owned(), xs_common),
        (
            "user-agent".to_owned(),
            input.context.release.user_agent.clone(),
        ),
        ("accept".to_owned(), ACCEPT_XHR.to_owned()),
        ("x-s".to_owned(), xs),
        (
            "accept-language".to_owned(),
            input.accept_language.to_owned(),
        ),
        ("origin".to_owned(), PC_ORIGIN.to_owned()),
        ("priority".to_owned(), PRIORITY_XHR.to_owned()),
        ("sec-fetch-dest".to_owned(), "empty".to_owned()),
        ("sec-fetch-mode".to_owned(), "cors".to_owned()),
        ("sec-fetch-site".to_owned(), "same-site".to_owned()),
    ];
    if input.trace_headers {
        headers.push(("x-xray-traceid".to_owned(), xray_traceid));
        headers.push(("x-b3-traceid".to_owned(), x_b3_traceid));
    }
    if input.client_hints {
        headers.push((
            "sec-ch-ua-platform".to_owned(),
            SEC_CH_UA_PLATFORM.to_owned(),
        ));
        headers.push((
            "sec-ch-ua".to_owned(),
            input.context.release.sec_ch_ua.clone(),
        ));
        headers.push(("sec-ch-ua-mobile".to_owned(), SEC_CH_UA_MOBILE.to_owned()));
    }
    // 有请求体才带 content-type（`{}` 也算）
    if !matches!(input.body, Body::None) {
        headers.push(("content-type".to_owned(), CONTENT_TYPE_PC.to_owned()));
    }
    if input.with_xy_direction {
        headers.push((
            "xy-direction".to_owned(),
            xy_direction(input.user_id).to_string(),
        ));
    }

    let body = match input.body {
        Body::None => Cow::Borrowed(""),
        Body::Object(text) | Body::Raw(text) => Cow::Borrowed(text),
    };
    Ok(SignedRequest { headers, body })
}

/// 签名并生成追踪头（`generate_headers` 的 1–4 步）。
fn signed_headers(
    input: &SignedRequestInput<'_>,
    a1: &str,
    b1: &str,
) -> Result<(String, String, String, String, String), ParamsError> {
    let context = input.context;
    // sskRandom：每次签名随机
    let mut ssk_random_bytes = [0u8; 4];
    random_bytes(&mut ssk_random_bytes);
    let ssk_random = u32::from_le_bytes(ssk_random_bytes);

    let output = sign_full(&SignFullInput {
        api: input.api,
        body: input.body,
        a1,
        loadts: u64::try_from(context.loadts).expect("loadts 非负"),
        now: u64::try_from(context.now).expect("now 非负"),
        xt: None,
        version: context.version,
        seq: u32::try_from(context.seq).expect("seq 非负"),
        env_const: context.env_const,
        env_fp_tail: context.env_fp_tail,
        tier: context.tier,
        device_tag: PC_DSN_STATIC,
        ds_sig: DsSig::Static,
        b1: Some(b1),
        dsl_pair: input.dsl_pair,
        keystreams: Keystreams::embedded(),
        sign_count: input.sign_count,
        b1b1: None,
        web_ssk: input.web_ssk,
        ssk_random,
        profile: SignProfile {
            sign_version: &context.release.sign_version,
            app_id: &context.release.app_id,
            platform: &context.release.platform,
            web_build: context.web_build.as_ref(),
        },
    })?;
    let xs_common = output.xs_common.ok_or(ParamsError::MissingXsCommon)?;

    // 追踪头随机量
    let mut trace_random = [0u8; 16];
    random_bytes(&mut trace_random);
    let x_b3_traceid = generate_x_b3_traceid(&trace_random);
    let mut xray_random = [0u8; 8];
    random_bytes(&mut xray_random);
    let xray_random64 = u64::from_le_bytes(xray_random);
    let xray_traceid = generate_xray_traceid(
        u64::try_from(context.now).expect("now 非负"),
        u32::try_from(context.seq).expect("seq 非负"),
        xray_random64,
    );
    Ok((output.xs, output.xt, xs_common, xray_traceid, x_b3_traceid))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::profile::PcReleaseProfile;
    use crate::session::{PcMnsStages, PcSessionState, pc_next_sign_context};

    fn context() -> PcSignContext {
        let mut session = PcSessionState::cold_start(1_760_000_000_000);
        let stages = PcMnsStages::reference();
        let release = Arc::new(PcReleaseProfile::v6_57_6());
        pc_next_sign_context(
            "/api/sns/web/v1/login/qrcode/create",
            None,
            None,
            Some(1_760_000_123_456),
            Some(42),
            &mut session,
            &stages,
            &release,
            "6.57.6",
            None,
        )
        .expect("上下文")
    }

    #[test]
    fn assembles_login_shaped_request() {
        let context = context();
        let input = SignedRequestInput::login(
            "a1=1900000000000abcdefghijklmnopqrstuvwxyz123450; web_session=s",
            "/api/sns/web/v1/login/qrcode/create",
            Body::Object(r#"{"qr_type":1}"#),
            Some(""),
            "1760000000000;dslvalue",
            "a1=1900000000000abcdefghijklmnopqrstuvwxyz123450",
            &context,
        );
        let request = generate_request_params(&input).expect("装配");
        // 签名头三件套
        let get = |name: &str| {
            request
                .headers
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        };
        let xs = get("x-s").expect("x-s");
        assert!(xs.starts_with("XYS_"), "信封形态: {xs}");
        assert!(get("x-t").is_some());
        assert!(get("x-s-common").is_some());
        // 追踪头与 client hints
        assert_eq!(get("x-b3-traceid").map(|value| value.len()), Some(16));
        assert_eq!(get("x-xray-traceid").map(|value| value.len()), Some(32));
        assert_eq!(get("sec-ch-ua-platform").as_deref(), Some("\"Windows\""));
        // 有 body → content-type；语言表为登录短表
        assert_eq!(
            get("content-type").as_deref(),
            Some("application/json;charset=UTF-8")
        );
        assert_eq!(get("accept-language").as_deref(), Some("zh-CN,zh;q=0.9"));
        assert_eq!(request.body, r#"{"qr_type":1}"#);
    }

    #[test]
    fn flags_control_optional_segments() {
        let context = context();
        let mut input = SignedRequestInput::login(
            "a1=x",
            "/api/sns/web/v1/feed",
            Body::None,
            Some("b1value"),
            "1;a",
            "",
            &context,
        );
        input.trace_headers = false;
        input.client_hints = false;
        input.accept_language = crate::http::ACCEPT_LANGUAGE_BUSINESS;
        let request = generate_request_params(&input).expect("装配");
        assert!(!request.headers.iter().any(|(key, _)| key == "x-b3-traceid"));
        assert!(
            !request
                .headers
                .iter()
                .any(|(key, _)| key == "x-xray-traceid")
        );
        assert!(!request.headers.iter().any(|(key, _)| key == "sec-ch-ua"));
        // 无 body → 无 content-type
        assert!(!request.headers.iter().any(|(key, _)| key == "content-type"));
        assert_eq!(request.body, "");
        // b1 带值时 x-s-common 仍然生成（x8 非 null 由签名层保证）
        assert!(request.headers.iter().any(|(key, _)| key == "x-s-common"));
    }

    #[test]
    fn xy_direction_header_present_when_requested() {
        let context = context();
        let mut input = SignedRequestInput::login(
            "a1=x",
            "/api/sns/web/v1/homefeed",
            Body::None,
            Some(""),
            "1;a",
            "",
            &context,
        );
        input.with_xy_direction = true;
        input.user_id = "6590d7m30000000012038e9b";
        let request = generate_request_params(&input).expect("装配");
        let xy = request
            .headers
            .iter()
            .find(|(key, _)| key == "xy-direction")
            .map(|(_, value)| value.clone())
            .expect("xy-direction");
        assert_eq!(xy, xy_direction("6590d7m30000000012038e9b").to_string());

        // 要 xy-direction 但没 user_id → 报错
        let mut missing = input;
        missing.user_id = "";
        assert!(matches!(
            generate_request_params(&missing),
            Err(ParamsError::XyDirectionRequiresUser)
        ));
    }

    fn bare<'a>(
        context: &'a PcSignContext,
        cookies: &'a str,
        b1: Option<&'a str>,
        dsl_pair: &'a str,
        doc: &'a str,
    ) -> SignedRequestInput<'a> {
        let mut input =
            SignedRequestInput::login(cookies, "/api/x", Body::None, b1, dsl_pair, doc, context);
        input.trace_headers = false;
        input.client_hints = false;
        input
    }

    #[test]
    fn validation_errors() {
        let context = context();
        // doc_cookie 与 cookies 都缺 a1
        assert!(matches!(
            generate_request_params(&bare(&context, "", Some(""), "1;a", "")),
            Err(ParamsError::MissingA1)
        ));
        // b1 未显式
        assert!(matches!(
            generate_request_params(&bare(&context, "a1=x", None, "1;a", "")),
            Err(ParamsError::MissingB1)
        ));
        // dsl_pair 缺 ;
        assert!(matches!(
            generate_request_params(&bare(&context, "a1=x", Some(""), "1a", "")),
            Err(ParamsError::MissingDslPair)
        ));
        // 线上 Cookie 缺 a1（签名用 doc_cookie 有也不行）
        assert!(matches!(
            generate_request_params(&bare(&context, "", Some(""), "1;a", "a1=y")),
            Err(ParamsError::MissingA1)
        ));
    }
}
