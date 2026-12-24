//! 请求头顺序表：全部 28 张（27 张命名静态 + 1 张运行时拼接）。
//!
//! 逐字移植自上游 `xhs_utils/xhs_pc/params.py`、`xhs_utils/xhs_creator/params.py`
//! 与 `apis/xhs_creator_apis.py`（出处见 `docs/spec/01-http-wire.md` §3.7）。
//! 其中四对表内容相同，用别名共享。

/// P01 `PC_NAVIGATION_HEADER_ORDER`，14 项。
pub const PC_NAVIGATION: &[&str] = &[
    "upgrade-insecure-requests",
    "user-agent",
    "sec-ch-ua",
    "sec-ch-ua-mobile",
    "sec-ch-ua-platform",
    "accept",
    "accept-encoding",
    "accept-language",
    "cookie",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
    "sec-fetch-user",
];

/// P02 `PC_HONEYPOT_HEADER_ORDER`，15 项。
pub const PC_HONEYPOT: &[&str] = &[
    "sec-ch-ua-platform",
    "referer",
    "user-agent",
    "accept",
    "sec-ch-ua",
    "content-type",
    "sec-ch-ua-mobile",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// P03 `PC_SECURITY_HEADER_ORDER`，18 项。
pub const PC_SECURITY: &[&str] = &[
    "sec-ch-ua-platform",
    "referer",
    "sec-ch-ua",
    "sec-ch-ua-mobile",
    "x-t",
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
];

/// P04 `PC_SEM_HEADER_ORDER`，16 项（无 Cookie 头）。
pub const PC_SEM: &[&str] = &[
    "sec-ch-ua-platform",
    "referer",
    "sec-ch-ua",
    "sec-ch-ua-mobile",
    "x-t",
    "x-s-common",
    "user-agent",
    "accept",
    "x-s",
    "accept-encoding",
    "accept-language",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// P05 `PC_SIGNED_POST_HEADER_ORDER`，20 项。
pub const PC_SIGNED_POST: &[&str] = &[
    "sec-ch-ua-platform",
    "referer",
    "sec-ch-ua",
    "x-xray-traceid",
    "sec-ch-ua-mobile",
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
];

/// P06 `PC_SIGNED_GET_HEADER_ORDER`，19 项。
pub const PC_SIGNED_GET: &[&str] = &[
    "sec-ch-ua-platform",
    "referer",
    "sec-ch-ua",
    "x-xray-traceid",
    "sec-ch-ua-mobile",
    "x-t",
    "x-b3-traceid",
    "x-s-common",
    "user-agent",
    "accept",
    "x-s",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// P07 `get-login-mode` 运行时拼接表，20 项。
#[must_use]
pub fn pc_signed_get_login_mode() -> Vec<&'static str> {
    let mut order = vec!["sec-ch-ua-platform", "x-login-mode"];
    order.extend_from_slice(&PC_SIGNED_GET[1..]);
    order
}

/// P08 `PC_BUSINESS_SIGNED_POST_HEADER_ORDER`，17 项。
pub const PC_BUSINESS_POST: &[&str] = &[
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
];

/// P09 `PC_BUSINESS_SIGNED_GET_HEADER_ORDER`，16 项。
pub const PC_BUSINESS_GET: &[&str] = &[
    "referer",
    "x-xray-traceid",
    "x-t",
    "x-b3-traceid",
    "x-s-common",
    "user-agent",
    "accept",
    "x-s",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// P10 `PC_BUSINESS_CDEVICE_GET_HEADER_ORDER`，17 项。
pub const PC_CDEVICE_GET: &[&str] = &[
    "referer",
    "x-xray-traceid",
    "c_device_id",
    "x-t",
    "x-b3-traceid",
    "x-s-common",
    "user-agent",
    "accept",
    "x-s",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// P11 `PC_LIVE_POST_HEADER_ORDER`，17 项（`xy-common-params`、`x-ratelimit-meta` 可选）。
pub const PC_LIVE_POST: &[&str] = &[
    "referer",
    "xy-common-params",
    "x-t",
    "x-s-common",
    "x-ratelimit-meta",
    "accept",
    "content-type",
    "x-s",
    "user-agent",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// P12 `PC_LIVE_GET_HEADER_ORDER`，16 项。注意 `accept` 在 `user-agent` 之前。
pub const PC_LIVE_GET: &[&str] = &[
    "referer",
    "xy-common-params",
    "x-t",
    "x-s-common",
    "x-ratelimit-meta",
    "accept",
    "x-s",
    "user-agent",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// P13 `PC_RAP_POST_HEADER_ORDER`，18 项。`user-agent` 排在 `x-s` 之后。
pub const PC_RAP_POST: &[&str] = &[
    "referer",
    "x-xray-traceid",
    "x-t",
    "x-b3-traceid",
    "x-s-common",
    "x-rap-param",
    "accept",
    "content-type",
    "x-s",
    "user-agent",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// P14 `PC_XY_RAP_POST_HEADER_ORDER`，19 项。`xy-direction` 在最前。
pub const PC_XY_RAP_POST: &[&str] = &[
    "xy-direction",
    "referer",
    "x-xray-traceid",
    "x-t",
    "x-b3-traceid",
    "x-s-common",
    "x-rap-param",
    "accept",
    "content-type",
    "x-s",
    "user-agent",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// P15 `PC_RAP_GET_HEADER_ORDER`，17 项。
pub const PC_RAP_GET: &[&str] = &[
    "referer",
    "x-xray-traceid",
    "x-t",
    "x-b3-traceid",
    "x-s-common",
    "x-rap-param",
    "user-agent",
    "accept",
    "x-s",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// C01 `CREATOR_NAVIGATION_HEADER_ORDER` —— 与 P01 相同。
pub const CREATOR_NAVIGATION: &[&str] = PC_NAVIGATION;

/// C02 `CREATOR_HONEYPOT_HEADER_ORDER`，12 项。
pub const CREATOR_HONEYPOT: &[&str] = &[
    "referer",
    "user-agent",
    "accept",
    "content-type",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// C03 `CREATOR_REDCAPTCHA_HEADER_ORDER` —— 与 P08 相同。
pub const CREATOR_REDCAPTCHA: &[&str] = PC_BUSINESS_POST;

/// C04 `CREATOR_SECURITY_HEADER_ORDER`，16 项。`authorization` 在最前。
pub const CREATOR_SECURITY: &[&str] = &[
    "authorization",
    "referer",
    "x-t",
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
];

/// C05 `CREATOR_SIGNED_GET_HEADER_ORDER`，16 项（无 `origin`）。
pub const CREATOR_SIGNED_GET: &[&str] = &[
    "authorization",
    "referer",
    "x-xray-traceid",
    "x-t",
    "x-b3-traceid",
    "x-s-common",
    "user-agent",
    "accept",
    "x-s",
    "accept-encoding",
    "accept-language",
    "cookie",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// C06 `CREATOR_SIGNED_POST_HEADER_ORDER`，18 项。
pub const CREATOR_SIGNED_POST: &[&str] = &[
    "authorization",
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
];

/// C07 `CREATOR_CAS_GET_HEADER_ORDER`，16 项。
pub const CREATOR_CAS_GET: &[&str] = &[
    "authorization",
    "referer",
    "x-t",
    "x-s-common",
    "user-agent",
    "accept",
    "x-ratelimit-meta",
    "x-s",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// C08 `CREATOR_CAS_POST_HEADER_ORDER`，17 项。
pub const CREATOR_CAS_POST: &[&str] = &[
    "authorization",
    "referer",
    "x-t",
    "x-s-common",
    "user-agent",
    "accept",
    "x-ratelimit-meta",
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
];

/// C09 `CREATOR_CAS_GET_NO_RATE_HEADER_ORDER`，15 项。
pub const CREATOR_CAS_GET_NO_RATE: &[&str] = &[
    "authorization",
    "referer",
    "x-t",
    "x-s-common",
    "user-agent",
    "accept",
    "x-s",
    "accept-encoding",
    "accept-language",
    "cookie",
    "origin",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// C10 `CREATOR_CAS_POST_NO_RATE_HEADER_ORDER` —— 与 C04 相同。
pub const CREATOR_CAS_POST_NO_RATE: &[&str] = CREATOR_SECURITY;

/// C11 `CREATOR_LOGIN_USER_INFO_HEADER_ORDER`，17 项。GET 却带 `content-type`。
pub const CREATOR_LOGIN_USER_INFO: &[&str] = &[
    "authorization",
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
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

/// C12 `CREATOR_NOTE_MANAGER_HEADER_ORDER` —— 与 C05 相同（现有调用路径未命中）。
pub const CREATOR_NOTE_MANAGER: &[&str] = CREATOR_SIGNED_GET;

/// C13 `CREATOR_NOTE_MANAGER_USER_INFO_HEADER_ORDER`，18 项。
/// `cache-control`/`pragma` 是写死在表里的（非动态插入）。
pub const CREATOR_NOTE_MANAGER_USER_INFO: &[&str] = &[
    "authorization",
    "referer",
    "x-xray-traceid",
    "x-t",
    "x-b3-traceid",
    "x-s-common",
    "user-agent",
    "accept",
    "x-s",
    "accept-encoding",
    "accept-language",
    "cache-control",
    "cookie",
    "pragma",
    "priority",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "逐表字面量快照：纵向列出全部 28 张表便于对照规格复核"
    )]
    fn table_contents_match_spec() {
        // 27 张命名表 + 1 张运行时表（`get-login-mode`）的完整成员与顺序。
        // 头顺序是对抗风控的核心契约：改动任何一项或顺序都会让本测试失败，
        // 必须对照 `docs/spec/01-http-wire.md` §3.7 显式复核后再改。
        let cases: &[(&str, &[&str], &[&str])] = &[
            (
                "P01 PC_NAVIGATION",
                PC_NAVIGATION,
                &[
                    "upgrade-insecure-requests",
                    "user-agent",
                    "sec-ch-ua",
                    "sec-ch-ua-mobile",
                    "sec-ch-ua-platform",
                    "accept",
                    "accept-encoding",
                    "accept-language",
                    "cookie",
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                    "sec-fetch-user",
                ],
            ),
            (
                "P02 PC_HONEYPOT",
                PC_HONEYPOT,
                &[
                    "sec-ch-ua-platform",
                    "referer",
                    "user-agent",
                    "accept",
                    "sec-ch-ua",
                    "content-type",
                    "sec-ch-ua-mobile",
                    "accept-encoding",
                    "accept-language",
                    "cookie",
                    "origin",
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                ],
            ),
            (
                "P03 PC_SECURITY",
                PC_SECURITY,
                &[
                    "sec-ch-ua-platform",
                    "referer",
                    "sec-ch-ua",
                    "sec-ch-ua-mobile",
                    "x-t",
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
            ),
            (
                "P04 PC_SEM",
                PC_SEM,
                &[
                    "sec-ch-ua-platform",
                    "referer",
                    "sec-ch-ua",
                    "sec-ch-ua-mobile",
                    "x-t",
                    "x-s-common",
                    "user-agent",
                    "accept",
                    "x-s",
                    "accept-encoding",
                    "accept-language",
                    "origin",
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                ],
            ),
            (
                "P05 PC_SIGNED_POST",
                PC_SIGNED_POST,
                &[
                    "sec-ch-ua-platform",
                    "referer",
                    "sec-ch-ua",
                    "x-xray-traceid",
                    "sec-ch-ua-mobile",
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
            ),
            (
                "P06 PC_SIGNED_GET",
                PC_SIGNED_GET,
                &[
                    "sec-ch-ua-platform",
                    "referer",
                    "sec-ch-ua",
                    "x-xray-traceid",
                    "sec-ch-ua-mobile",
                    "x-t",
                    "x-b3-traceid",
                    "x-s-common",
                    "user-agent",
                    "accept",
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
            ),
            (
                "P08 PC_BUSINESS_POST",
                PC_BUSINESS_POST,
                &[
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
            ),
            (
                "P09 PC_BUSINESS_GET",
                PC_BUSINESS_GET,
                &[
                    "referer",
                    "x-xray-traceid",
                    "x-t",
                    "x-b3-traceid",
                    "x-s-common",
                    "user-agent",
                    "accept",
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
            ),
            (
                "P10 PC_CDEVICE_GET",
                PC_CDEVICE_GET,
                &[
                    "referer",
                    "x-xray-traceid",
                    "c_device_id",
                    "x-t",
                    "x-b3-traceid",
                    "x-s-common",
                    "user-agent",
                    "accept",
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
            ),
            (
                "P11 PC_LIVE_POST",
                PC_LIVE_POST,
                &[
                    "referer",
                    "xy-common-params",
                    "x-t",
                    "x-s-common",
                    "x-ratelimit-meta",
                    "accept",
                    "content-type",
                    "x-s",
                    "user-agent",
                    "accept-encoding",
                    "accept-language",
                    "cookie",
                    "origin",
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                ],
            ),
            (
                "P12 PC_LIVE_GET",
                PC_LIVE_GET,
                &[
                    "referer",
                    "xy-common-params",
                    "x-t",
                    "x-s-common",
                    "x-ratelimit-meta",
                    "accept",
                    "x-s",
                    "user-agent",
                    "accept-encoding",
                    "accept-language",
                    "cookie",
                    "origin",
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                ],
            ),
            (
                "P13 PC_RAP_POST",
                PC_RAP_POST,
                &[
                    "referer",
                    "x-xray-traceid",
                    "x-t",
                    "x-b3-traceid",
                    "x-s-common",
                    "x-rap-param",
                    "accept",
                    "content-type",
                    "x-s",
                    "user-agent",
                    "accept-encoding",
                    "accept-language",
                    "cookie",
                    "origin",
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                ],
            ),
            (
                "P14 PC_XY_RAP_POST",
                PC_XY_RAP_POST,
                &[
                    "xy-direction",
                    "referer",
                    "x-xray-traceid",
                    "x-t",
                    "x-b3-traceid",
                    "x-s-common",
                    "x-rap-param",
                    "accept",
                    "content-type",
                    "x-s",
                    "user-agent",
                    "accept-encoding",
                    "accept-language",
                    "cookie",
                    "origin",
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                ],
            ),
            (
                "P15 PC_RAP_GET",
                PC_RAP_GET,
                &[
                    "referer",
                    "x-xray-traceid",
                    "x-t",
                    "x-b3-traceid",
                    "x-s-common",
                    "x-rap-param",
                    "user-agent",
                    "accept",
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
            ),
            (
                "C01 CREATOR_NAVIGATION（别名 → PC_NAVIGATION）",
                CREATOR_NAVIGATION,
                &[
                    "upgrade-insecure-requests",
                    "user-agent",
                    "sec-ch-ua",
                    "sec-ch-ua-mobile",
                    "sec-ch-ua-platform",
                    "accept",
                    "accept-encoding",
                    "accept-language",
                    "cookie",
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                    "sec-fetch-user",
                ],
            ),
            (
                "C02 CREATOR_HONEYPOT",
                CREATOR_HONEYPOT,
                &[
                    "referer",
                    "user-agent",
                    "accept",
                    "content-type",
                    "accept-encoding",
                    "accept-language",
                    "cookie",
                    "origin",
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                ],
            ),
            (
                "C03 CREATOR_REDCAPTCHA（别名 → PC_BUSINESS_POST）",
                CREATOR_REDCAPTCHA,
                &[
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
            ),
            (
                "C04 CREATOR_SECURITY",
                CREATOR_SECURITY,
                &[
                    "authorization",
                    "referer",
                    "x-t",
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
            ),
            (
                "C05 CREATOR_SIGNED_GET",
                CREATOR_SIGNED_GET,
                &[
                    "authorization",
                    "referer",
                    "x-xray-traceid",
                    "x-t",
                    "x-b3-traceid",
                    "x-s-common",
                    "user-agent",
                    "accept",
                    "x-s",
                    "accept-encoding",
                    "accept-language",
                    "cookie",
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                ],
            ),
            (
                "C06 CREATOR_SIGNED_POST",
                CREATOR_SIGNED_POST,
                &[
                    "authorization",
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
            ),
            (
                "C07 CREATOR_CAS_GET",
                CREATOR_CAS_GET,
                &[
                    "authorization",
                    "referer",
                    "x-t",
                    "x-s-common",
                    "user-agent",
                    "accept",
                    "x-ratelimit-meta",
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
            ),
            (
                "C08 CREATOR_CAS_POST",
                CREATOR_CAS_POST,
                &[
                    "authorization",
                    "referer",
                    "x-t",
                    "x-s-common",
                    "user-agent",
                    "accept",
                    "x-ratelimit-meta",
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
            ),
            (
                "C09 CREATOR_CAS_GET_NO_RATE",
                CREATOR_CAS_GET_NO_RATE,
                &[
                    "authorization",
                    "referer",
                    "x-t",
                    "x-s-common",
                    "user-agent",
                    "accept",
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
            ),
            (
                "C10 CREATOR_CAS_POST_NO_RATE（别名 → CREATOR_SECURITY）",
                CREATOR_CAS_POST_NO_RATE,
                &[
                    "authorization",
                    "referer",
                    "x-t",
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
            ),
            (
                "C11 CREATOR_LOGIN_USER_INFO",
                CREATOR_LOGIN_USER_INFO,
                &[
                    "authorization",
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
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                ],
            ),
            (
                "C12 CREATOR_NOTE_MANAGER（别名 → CREATOR_SIGNED_GET）",
                CREATOR_NOTE_MANAGER,
                &[
                    "authorization",
                    "referer",
                    "x-xray-traceid",
                    "x-t",
                    "x-b3-traceid",
                    "x-s-common",
                    "user-agent",
                    "accept",
                    "x-s",
                    "accept-encoding",
                    "accept-language",
                    "cookie",
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                ],
            ),
            (
                "C13 CREATOR_NOTE_MANAGER_USER_INFO",
                CREATOR_NOTE_MANAGER_USER_INFO,
                &[
                    "authorization",
                    "referer",
                    "x-xray-traceid",
                    "x-t",
                    "x-b3-traceid",
                    "x-s-common",
                    "user-agent",
                    "accept",
                    "x-s",
                    "accept-encoding",
                    "accept-language",
                    "cache-control",
                    "cookie",
                    "pragma",
                    "priority",
                    "sec-fetch-dest",
                    "sec-fetch-mode",
                    "sec-fetch-site",
                ],
            ),
        ];
        for (name, actual, expected) in cases {
            assert_eq!(actual, expected, "{name} 内容或顺序漂移");
        }

        // P07：运行时拼接表 = `sec-ch-ua-platform` + `x-login-mode` + PC_SIGNED_GET[1..]
        let expected_login_mode: Vec<&str> = vec![
            "sec-ch-ua-platform",
            "x-login-mode",
            "referer",
            "sec-ch-ua",
            "x-xray-traceid",
            "sec-ch-ua-mobile",
            "x-t",
            "x-b3-traceid",
            "x-s-common",
            "user-agent",
            "accept",
            "x-s",
            "accept-encoding",
            "accept-language",
            "cookie",
            "origin",
            "priority",
            "sec-fetch-dest",
            "sec-fetch-mode",
            "sec-fetch-site",
        ];
        assert_eq!(
            pc_signed_get_login_mode(),
            expected_login_mode,
            "P07 get-login-mode 运行时表漂移"
        );

        // 别名表必须与基表逐项相同（防止别名被改成独立表）
        assert_eq!(
            CREATOR_NAVIGATION, PC_NAVIGATION,
            "CREATOR_NAVIGATION 应与 PC_NAVIGATION 共享同一张表"
        );
        assert_eq!(
            CREATOR_REDCAPTCHA, PC_BUSINESS_POST,
            "CREATOR_REDCAPTCHA 应与 PC_BUSINESS_POST 共享同一张表"
        );
        assert_eq!(
            CREATOR_CAS_POST_NO_RATE, CREATOR_SECURITY,
            "CREATOR_CAS_POST_NO_RATE 应与 CREATOR_SECURITY 共享同一张表"
        );
        assert_eq!(
            CREATOR_NOTE_MANAGER, CREATOR_SIGNED_GET,
            "CREATOR_NOTE_MANAGER 应与 CREATOR_SIGNED_GET 共享同一张表"
        );
    }
    #[test]
    fn table_lengths_match_spec() {
        let checks: &[(&str, &[&str], usize)] = &[
            ("P01", PC_NAVIGATION, 14),
            ("P02", PC_HONEYPOT, 15),
            ("P03", PC_SECURITY, 18),
            ("P04", PC_SEM, 16),
            ("P05", PC_SIGNED_POST, 20),
            ("P06", PC_SIGNED_GET, 19),
            ("P08", PC_BUSINESS_POST, 17),
            ("P09", PC_BUSINESS_GET, 16),
            ("P10", PC_CDEVICE_GET, 17),
            ("P11", PC_LIVE_POST, 17),
            ("P12", PC_LIVE_GET, 16),
            ("P13", PC_RAP_POST, 18),
            ("P14", PC_XY_RAP_POST, 19),
            ("P15", PC_RAP_GET, 17),
            ("C02", CREATOR_HONEYPOT, 12),
            ("C04", CREATOR_SECURITY, 16),
            ("C05", CREATOR_SIGNED_GET, 16),
            ("C06", CREATOR_SIGNED_POST, 18),
            ("C07", CREATOR_CAS_GET, 16),
            ("C08", CREATOR_CAS_POST, 17),
            ("C09", CREATOR_CAS_GET_NO_RATE, 15),
            ("C11", CREATOR_LOGIN_USER_INFO, 17),
            ("C13", CREATOR_NOTE_MANAGER_USER_INFO, 18),
        ];
        for (name, table, expected) in checks {
            assert_eq!(table.len(), *expected, "{name}");
        }
        assert_eq!(pc_signed_get_login_mode().len(), 20);
        assert_eq!(pc_signed_get_login_mode()[1], "x-login-mode");
    }

    #[test]
    fn no_duplicate_entries_within_tables() {
        let tables: Vec<(&str, &[&str])> = vec![
            ("P01", PC_NAVIGATION),
            ("P03", PC_SECURITY),
            ("P05", PC_SIGNED_POST),
            ("P08", PC_BUSINESS_POST),
            ("P13", PC_RAP_POST),
            ("P14", PC_XY_RAP_POST),
            ("C06", CREATOR_SIGNED_POST),
            ("C13", CREATOR_NOTE_MANAGER_USER_INFO),
        ];
        for (name, table) in tables {
            let mut seen = std::collections::HashSet::new();
            for entry in table {
                assert!(seen.insert(*entry), "{name} 重复项 {entry}");
            }
        }
    }

    #[test]
    fn distinctive_positions() {
        // RAP 表的 user-agent 在 x-s 之后；业务表在 accept 之前
        let rap = PC_RAP_POST.iter().position(|k| *k == "user-agent").unwrap();
        let rap_xs = PC_RAP_POST.iter().position(|k| *k == "x-s").unwrap();
        assert!(rap > rap_xs);
        let biz = PC_BUSINESS_POST
            .iter()
            .position(|k| *k == "user-agent")
            .unwrap();
        let biz_accept = PC_BUSINESS_POST
            .iter()
            .position(|k| *k == "accept")
            .unwrap();
        assert!(biz < biz_accept);
        // 直播 GET 表 accept 在 user-agent 之前
        let live_accept = PC_LIVE_GET.iter().position(|k| *k == "accept").unwrap();
        let live_ua = PC_LIVE_GET.iter().position(|k| *k == "user-agent").unwrap();
        assert!(live_accept < live_ua);
        // xy-direction 永远在最前
        assert_eq!(PC_XY_RAP_POST[0], "xy-direction");
    }
}
