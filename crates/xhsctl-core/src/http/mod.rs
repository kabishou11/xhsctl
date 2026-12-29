//! HTTP 线上形态：有序头的校验与装配、固定头常量、业务请求的选表逻辑。
//!
//! 上游的 `ordered_wire_headers` 把“请求头集合 + 顺序表”变成最终线上顺序，
//! 缺头或多头都会直接报错——这是它对抗风控的核心契约，本模块逐条复刻
//! （`docs/spec/01-http-wire.md` §3.2/§3.5/§3.6）。

pub mod cookies;
pub mod tables;

#[cfg(feature = "transport")]
pub mod client;

pub use cookies::{
    HostCookieStore, OrderState, creator_document_cookie, normalize_cookie_input,
    pc_document_cookie, url_host,
};
use cookies::{cookie_header, parse_cookie_kv};

/// XHR 的 `accept`。
pub const ACCEPT_XHR: &str = "application/json, text/plain, */*";
/// 导航的 `accept`。
pub const ACCEPT_NAVIGATION: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7";
/// XHR / 导航的 `priority`。
pub const PRIORITY_XHR: &str = "u=1, i";
/// 导航的 `priority`。
pub const PRIORITY_NAVIGATION: &str = "u=0, i";
/// 登录链的 `accept-language`（短列表）。
pub const ACCEPT_LANGUAGE_LOGIN: &str = "zh-CN,zh;q=0.9";
/// 业务链的 `accept-language`（长列表）。
pub const ACCEPT_LANGUAGE_BUSINESS: &str = "zh-CN,zh;q=0.9,en;q=0.8,zh-TW;q=0.7,ja;q=0.6";
/// PC 业务的 `content-type`。
pub const CONTENT_TYPE_PC: &str = "application/json;charset=UTF-8";
/// Creator 业务的 `content-type`。
pub const CONTENT_TYPE_CREATOR: &str = "application/json";
/// PC XHR 的 `referer` / `origin`。
pub const PC_REFERER: &str = "https://www.xiaohongshu.com/";
/// PC XHR 的 `origin`。
pub const PC_ORIGIN: &str = "https://www.xiaohongshu.com";
/// Creator XHR 的 `referer` / `origin`。
pub const CREATOR_REFERER: &str = "https://creator.xiaohongshu.com/";
/// Creator XHR 的 `origin`。
pub const CREATOR_ORIGIN: &str = "https://creator.xiaohongshu.com";
/// 默认 `accept-encoding`（含 zstd 与 br）。
pub const ACCEPT_ENCODING: &str = "gzip, deflate, br, zstd";
/// `sec-ch-ua-mobile` / `sec-ch-ua-platform` 的固定值。
pub const SEC_CH_UA_MOBILE: &str = "?0";
/// `sec-ch-ua-platform` 的固定值。
pub const SEC_CH_UA_PLATFORM: &str = "\"Windows\"";
/// IM 已读上报的 `content-type`（带空格）。
pub const CONTENT_TYPE_IM_READ: &str = "application/json; charset=UTF-8";

/// 线上头契约被破坏。
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum WireHeaderError {
    /// 顺序表要求的头缺失。
    #[error("wire header contract drifted: missing={missing:?}, unexpected={unexpected:?}")]
    Drift {
        /// 缺失的头名，按表顺序。
        missing: Vec<String>,
        /// 多出的头名，按字母序。
        unexpected: Vec<String>,
    },
}

/// 校验并按表排序。
///
/// - `headers` 保持调用方的插入顺序（可选项追加时沿用该顺序）；
/// - `cookie` 头由 `cookies` 参数覆盖：Cookie 为空时连显式的也删除；
/// - `accept-encoding` 缺省时补 [`ACCEPT_ENCODING`]；
/// - `authority` 头一律忽略（蒲公英模板带来的键）。
///
/// # Errors
/// 缺头（且非可选）或多余头（`strict` 时）返回 [`WireHeaderError::Drift`]。
pub fn ordered_wire_headers(
    headers: &[(String, String)],
    order: &[&str],
    cookies: &str,
    accept_encoding: &str,
    strict: bool,
    optional: &[&str],
) -> Result<Vec<(String, String)>, WireHeaderError> {
    // 1) 借用输入头（忽略 authority 与显式 cookie，后者统一由 `cookies` 覆盖），避免无谓深拷贝。
    let cookie_value = if cookies.is_empty() {
        String::new()
    } else {
        cookie_header(&parse_cookie_kv(cookies))
    };

    let mut values: Vec<(&str, &str)> = Vec::with_capacity(headers.len() + 2);
    let mut has_accept_encoding = false;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("authority") || name.eq_ignore_ascii_case("cookie") {
            continue;
        }
        if name.eq_ignore_ascii_case("accept-encoding") {
            has_accept_encoding = true;
        }
        values.push((name.as_str(), value.as_str()));
    }
    // 2) 缺省补 accept-encoding
    if !has_accept_encoding {
        values.push(("accept-encoding", accept_encoding));
    }
    // 3) 非空 Cookie 注入
    if !cookie_value.is_empty() {
        values.push(("cookie", cookie_value.as_str()));
    }

    let lookup = |name: &str| -> Option<&str> {
        values
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| *value)
    };
    let in_optional = |name: &str| optional.iter().any(|item| item.eq_ignore_ascii_case(name));
    let in_order = |name: &str| order.iter().any(|item| item.eq_ignore_ascii_case(name));

    // 5/6) 契约检查：热路径零分配，只在发现缺失或多余头时构造报错集合
    let has_missing = order
        .iter()
        .any(|name| lookup(name).is_none() && !in_optional(name));
    let has_unexpected = strict
        && values
            .iter()
            .any(|(name, _)| !in_order(name) && !in_optional(name));
    if has_missing || has_unexpected {
        let missing: Vec<String> = order
            .iter()
            .filter(|name| lookup(name).is_none() && !in_optional(name))
            .map(|name| name.to_ascii_lowercase())
            .collect();
        let mut unexpected: Vec<String> = values
            .iter()
            .filter(|(name, _)| !in_order(name) && !in_optional(name))
            .map(|(name, _)| name.to_ascii_lowercase())
            .collect();
        unexpected.sort();
        unexpected.dedup();
        return Err(WireHeaderError::Drift {
            missing,
            unexpected,
        });
    }

    // 8) 按表输出（表项均小写 ASCII，直接 clone 值一次）
    let mut result: Vec<(String, String)> = Vec::with_capacity(values.len());
    for name in order {
        if let Some(value) = lookup(name) {
            let key = if name.bytes().any(|byte| byte.is_ascii_uppercase()) {
                name.to_ascii_lowercase()
            } else {
                (*name).to_owned()
            };
            result.push((key, value.to_owned()));
        }
    }
    // 9) 可选项若不在表里则按插入序追加（空 optional 跳过整轮扫描）
    if !optional.is_empty() {
        for (name, value) in &values {
            if in_optional(name) && !in_order(name) {
                result.push((name.to_ascii_lowercase(), (*value).to_owned()));
            }
        }
    }
    Ok(result)
}

/// PC 业务请求的表选择（`build_pc_business_headers` 的选表逻辑）。
///
/// 按出现的头与请求方法选表；随后按规则把 `cache-control` / `pragma`
/// 动态插进表里（返回的表可能含这两项）。
#[must_use]
pub fn select_pc_business_order(
    header_names: &[&str],
    method: &str,
    has_body_content_type: bool,
) -> Vec<&'static str> {
    let has = |name: &str| header_names.contains(&name);
    let get = method.eq_ignore_ascii_case("GET");

    let base: &[&str] = if !has("sec-ch-ua-platform") && has("c_device_id") {
        tables::PC_CDEVICE_GET
    } else if !has("sec-ch-ua-platform") && has("xy-direction") {
        tables::PC_XY_RAP_POST
    } else if !has("sec-ch-ua-platform") && has("x-rap-param") && get {
        tables::PC_RAP_GET
    } else if !has("sec-ch-ua-platform") && has("x-rap-param") {
        tables::PC_RAP_POST
    } else if !has("sec-ch-ua-platform") && !has("x-rap-param") && !has("xy-direction") {
        if get {
            tables::PC_BUSINESS_GET
        } else {
            tables::PC_BUSINESS_POST
        }
    } else if has("xy-direction") {
        tables::PC_XY_RAP_POST
    } else if has("x-rap-param") && get {
        tables::PC_RAP_GET
    } else if has("x-rap-param") {
        tables::PC_RAP_POST
    } else if get {
        tables::PC_SIGNED_GET
    } else {
        tables::PC_SIGNED_POST
    };

    let mut order: Vec<&'static str> = base.to_vec();
    // 无 content-type 头则从表中删除
    if !has_body_content_type {
        order.retain(|name| *name != "content-type");
    }
    // cache-control 紧贴 cookie 之前（无 cookie 则 origin 之前）
    if has("cache-control") && !order.contains(&"cache-control") {
        let anchor = order
            .iter()
            .position(|name| *name == "cookie")
            .or_else(|| order.iter().position(|name| *name == "origin"))
            .unwrap_or(order.len());
        order.insert(anchor, "cache-control");
    }
    // pragma 紧贴 priority 之前（无 priority 则末尾）
    if has("pragma") && !order.contains(&"pragma") {
        let anchor = order
            .iter()
            .position(|name| *name == "priority")
            .unwrap_or(order.len());
        order.insert(anchor, "pragma");
    }
    order
}

/// 直播域请求的表选择。
#[must_use]
pub fn select_pc_live_order(method: &str) -> &'static [&'static str] {
    if method.eq_ignore_ascii_case("GET") {
        tables::PC_LIVE_GET
    } else {
        tables::PC_LIVE_POST
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn orders_and_validates() {
        let input = headers(&[
            ("x-s", "sig"),
            ("content-type", CONTENT_TYPE_PC),
            ("referer", PC_REFERER),
            ("user-agent", "UA"),
            ("accept", ACCEPT_XHR),
            ("x-t", "1"),
            ("x-s-common", "c"),
            ("x-b3-traceid", "b3"),
            ("x-xray-traceid", "xy"),
            ("accept-language", ACCEPT_LANGUAGE_BUSINESS),
            ("origin", PC_ORIGIN),
            ("priority", PRIORITY_XHR),
            ("sec-fetch-dest", "empty"),
            ("sec-fetch-mode", "cors"),
            ("sec-fetch-site", "same-site"),
        ]);
        let cookie = "a1=x; web_session=s";
        let result = ordered_wire_headers(
            &input,
            tables::PC_BUSINESS_POST,
            cookie,
            ACCEPT_ENCODING,
            true,
            &[],
        )
        .expect("契约成立");
        let names: Vec<&str> = result.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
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
            ]
        );
        // accept-encoding 自动补上，cookie 由参数注入
        assert!(
            result
                .iter()
                .any(|(name, value)| name == "accept-encoding" && value == ACCEPT_ENCODING)
        );
        assert!(
            result
                .iter()
                .any(|(name, value)| name == "cookie" && value == "a1=x; web_session=s")
        );
    }

    #[test]
    fn reports_drift() {
        let input = headers(&[("x-s", "sig"), ("x-foo", "bar")]);
        let error = ordered_wire_headers(&input, tables::PC_SEM, "", ACCEPT_ENCODING, true, &[])
            .expect_err("缺一堆头");
        let WireHeaderError::Drift { unexpected, .. } = error;
        assert!(unexpected.contains(&"x-foo".to_owned()));
        // x-s 在 PC_SEM 表内，属于 missing 而非 unexpected
        assert!(!unexpected.contains(&"x-s".to_owned()));

        // strict=false 时多余头不再报错（只查 missing）
        assert!(
            ordered_wire_headers(&input, tables::PC_SEM, "", ACCEPT_ENCODING, false, &[]).is_err()
        );
    }

    #[test]
    fn empty_cookies_remove_explicit_cookie_header() {
        let input = headers(&[("cookie", "stale=1")]);
        let result = ordered_wire_headers(
            &input,
            &["cookie"],
            "",
            ACCEPT_ENCODING,
            true,
            &["cookie", "accept-encoding"],
        )
        .expect("cookie 可选");
        // 空 Cookie 连显式的也删掉
        assert!(!result.iter().any(|(name, _)| name == "cookie"));
    }

    #[test]
    fn optional_names_append_at_end() {
        let input = headers(&[("x-ratelimit-meta", "roomId=1"), ("referer", PC_REFERER)]);
        let result = ordered_wire_headers(
            &input,
            &["referer"],
            "",
            ACCEPT_ENCODING,
            true,
            &["x-ratelimit-meta", "accept-encoding"],
        )
        .expect("契约成立");
        let names: Vec<&str> = result.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["referer", "x-ratelimit-meta", "accept-encoding"]);
    }

    #[test]
    fn business_order_selection_branches() {
        let plain = ["x-s", "x-t"];
        assert_eq!(
            select_pc_business_order(&plain, "POST", true),
            tables::PC_BUSINESS_POST
        );
        assert_eq!(
            select_pc_business_order(&plain, "GET", false),
            tables::PC_BUSINESS_GET
        );

        let rap = ["x-s", "x-rap-param"];
        assert_eq!(
            select_pc_business_order(&rap, "POST", true),
            tables::PC_RAP_POST
        );
        assert_eq!(
            select_pc_business_order(&rap, "GET", false),
            tables::PC_RAP_GET
        );

        let xy_rap = ["x-s", "x-rap-param", "xy-direction"];
        assert_eq!(
            select_pc_business_order(&xy_rap, "POST", true),
            tables::PC_XY_RAP_POST
        );

        let no_hints_rap = ["x-s", "x-rap-param"];
        // 无 client hints 的分支与有 hints 的落在同表
        assert_eq!(
            select_pc_business_order(&no_hints_rap, "POST", true),
            tables::PC_RAP_POST
        );

        let cdevice = ["x-s", "c_device_id"];
        assert_eq!(
            select_pc_business_order(&cdevice, "GET", false),
            tables::PC_CDEVICE_GET
        );

        // 无 content-type 时从表里删掉
        let no_ct = select_pc_business_order(&plain, "POST", false);
        assert!(!no_ct.contains(&"content-type"));

        // cache-control / pragma 的插入位置
        let with_cache = ["x-s", "cache-control", "pragma"];
        let order = select_pc_business_order(&with_cache, "GET", false);
        let cc = order
            .iter()
            .position(|name| *name == "cache-control")
            .unwrap();
        let cookie_at = order.iter().position(|name| *name == "cookie").unwrap();
        let pragma = order.iter().position(|name| *name == "pragma").unwrap();
        let priority_at = order.iter().position(|name| *name == "priority").unwrap();
        assert_eq!(cc + 1, cookie_at, "cache-control 紧贴 cookie 之前");
        assert_eq!(pragma + 1, priority_at, "pragma 紧贴 priority 之前");
    }

    #[test]
    fn live_order_selection() {
        assert_eq!(select_pc_live_order("GET"), tables::PC_LIVE_GET);
        assert_eq!(select_pc_live_order("POST"), tables::PC_LIVE_POST);
    }

    #[test]
    fn mixed_case_duplicate_and_missing_headers_match_contract() {
        let input = headers(&[
            ("X-S", "sig-first"),
            ("x-s", "sig-second"),
            ("REFERER", PC_REFERER),
            ("Accept-Encoding", "gzip"),
            ("X-Optional", "v1"),
            ("x-optional", "v2"),
        ]);
        let result = ordered_wire_headers(
            &input,
            &["referer", "x-s", "accept-encoding"],
            "",
            ACCEPT_ENCODING,
            true,
            &["X-OPTIONAL"],
        )
        .expect("契约成立");
        let names: Vec<&str> = result.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "referer",
                "x-s",
                "accept-encoding",
                "x-optional",
                "x-optional"
            ],
            "输出名统一小写，可选项重复保留"
        );
        assert_eq!(result[1].1, "sig-first", "同名头首值生效");
        assert_eq!(result[2].1, "gzip", "已有 accept-encoding 保留原值");
        assert_eq!(result[3].1, "v1");
        assert_eq!(result[4].1, "v2");

        // 缺头 + 意外头：missing / unexpected 均为小写，unexpected 排序去重
        let input = headers(&[
            ("X-S", "sig"),
            ("X-Foo", "a"),
            ("x-foo", "b"),
            ("X-Zed", "z"),
        ]);
        let error = ordered_wire_headers(
            &input,
            &["referer", "x-s"],
            "",
            ACCEPT_ENCODING,
            true,
            &["accept-encoding"],
        )
        .expect_err("缺 referer");
        let WireHeaderError::Drift {
            missing,
            unexpected,
        } = error;
        assert_eq!(missing, ["referer"]);
        assert_eq!(unexpected, ["x-foo", "x-zed"]);
    }

    #[test]
    fn authority_header_is_ignored() {
        let input = headers(&[
            ("authority", "pgy.xiaohongshu.com"),
            ("referer", PC_REFERER),
        ]);
        let result = ordered_wire_headers(
            &input,
            &["referer"],
            "",
            ACCEPT_ENCODING,
            true,
            &["accept-encoding"],
        )
        .expect("authority 不参与契约");
        assert!(!result.iter().any(|(name, _)| name == "authority"));
    }
}
