//! Creator 发布链的辅助签名：上传 `q-sign-algorithm`、上传头与 `urlSing`。
//!
//! 对应 `docs/spec/07-api-creator.md` §5.1 / §5.2 / §5.3。

use std::fmt::Write as _;

use crate::http::{ACCEPT_ENCODING, ACCEPT_LANGUAGE_BUSINESS, CREATOR_ORIGIN, CREATOR_REFERER};
use crate::session::now_ms;
use crate::sign::hash::{md5, sha1};

/// 上传 `q-signature` 的 `message` 分段分隔符与固定 HMAC 初始密钥。
const UPLOAD_HMAC_KEY: &[u8] = b"null";

fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// HMAC-SHA1（无外部依赖；RFC 2104 定义）。
fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let digest = sha1(key);
        block[..digest.len()].copy_from_slice(&digest);
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(BLOCK + message.len());
    inner.extend(block.iter().map(|byte| byte ^ 0x36));
    inner.extend_from_slice(message);
    let inner_hash = sha1(&inner);
    let mut outer = Vec::with_capacity(BLOCK + inner_hash.len());
    outer.extend(block.iter().map(|byte| byte ^ 0x5c));
    outer.extend_from_slice(&inner_hash);
    sha1(&outer)
}

/// 上传签名 `getSignature(message, fileId, contentLength, host)`（`xhs_creator_signature.js`）。
///
/// 注意第 2 段 HMAC 的密钥是首段 HMAC 的 40 字符十六进制**字符串的 ASCII 字节**。
#[must_use]
pub fn upload_media_signature(
    message: &str,
    file_id: &str,
    content_length: usize,
    host: &str,
) -> String {
    let key2 = hex_lower(&hmac_sha1(UPLOAD_HMAC_KEY, message.as_bytes()));
    let s1 = format!("put\n/spectrum/{file_id}\n\ncontent-length={content_length}&host={host}\n");
    let params = hex_lower(&sha1(s1.as_bytes()));
    let s2 = format!("sha1\n{message}\n{params}\n");
    hex_lower(&hmac_sha1(key2.as_bytes(), s2.as_bytes()))
}

/// 上传请求头（13 项，键序逐字；`cache-control`/`content-type` 为空串）。
#[must_use]
pub fn upload_media_headers(
    message: &str,
    signature: &str,
    token: &str,
    user_agent: &str,
    upload_host: &str,
) -> Vec<(String, String)> {
    let sec_fetch_site = if upload_host.contains("xhscdn.com") {
        "cross-site"
    } else {
        "same-site"
    };
    let pairs = [
        ("accept", "*/*".to_owned()),
        ("accept-encoding", ACCEPT_ENCODING.to_owned()),
        ("accept-language", ACCEPT_LANGUAGE_BUSINESS.to_owned()),
        (
            "authorization",
            format!(
                "q-sign-algorithm=sha1&q-ak=null&q-sign-time={message}&q-key-time={message}&q-header-list=content-length;host&q-url-param-list=&q-signature={signature}"
            ),
        ),
        ("cache-control", String::new()),
        ("content-type", String::new()),
        ("origin", CREATOR_ORIGIN.to_owned()),
        ("referer", CREATOR_REFERER.to_owned()),
        ("sec-fetch-dest", "empty".to_owned()),
        ("sec-fetch-mode", "cors".to_owned()),
        ("sec-fetch-site", sec_fetch_site.to_owned()),
        ("user-agent", user_agent.to_owned()),
        ("x-cos-security-token", token.to_owned()),
    ];
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

/// `dec2hex`（`xhs_creator_sign.js`）：小写、无前导零；0 返回空串。
fn dec2hex(mut value: u32) -> String {
    if value == 0 {
        return String::new();
    }
    let mut buf = Vec::new();
    while value != 0 {
        let digit = (value & 15) as u8;
        buf.push(if digit > 9 {
            digit - 10 + b'a'
        } else {
            digit + b'0'
        });
        value >>= 4;
    }
    buf.reverse();
    String::from_utf8(buf).unwrap_or_default()
}

/// `urlSing(value, timestampMs)`：`md5("hIJXulBFYcGRQjrz" + value + dec2hex(秒))`。
#[must_use]
pub fn url_sign(value: &str, timestamp_ms: Option<i64>) -> String {
    let now = timestamp_ms.unwrap_or_else(now_ms);
    let seconds = if now <= 0 {
        0u32
    } else {
        u32::try_from(now / 1000).unwrap_or(0)
    };
    let text = format!("hIJXulBFYcGRQjrz{value}{}", dec2hex(seconds));
    hex_lower(&md5(text.as_bytes()))
}

/// XYW 签名（xhshow 旧版 Creator 协议；Spider_XHS 发布链未用，保留兼容面）。
pub const XYW_PREFIX: &str = "XYW_";
/// `signSvn`。
pub const XYW_SIGN_SVN: &str = "56";
/// `signType`。
pub const XYW_SIGN_TYPE: &str = "x2";
/// `signVersion`。
pub const XYW_SIGN_VERSION: &str = "1";
/// AES-128 密钥。
pub const XYW_AES_KEY: &[u8; 16] = b"7cc4adla5ay0701v";
/// AES-128-CBC IV。
pub const XYW_AES_IV: &[u8; 16] = b"4uzjr7mbsibcaldp";
/// 环境位串默认值（`x2`）。
pub const XYW_ENV_FLAGS_DEFAULT: &str = "0|0|0|1|0|0|1|0|0|0|1|0|0|0|0|1|0|0|1";

fn quote_safe_comma(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-' | b'~' | b',') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn python_str(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Number(number) => number.to_string(),
        serde_json::Value::Bool(flag) => if *flag { "True" } else { "False" }.to_owned(),
        serde_json::Value::Null => String::new(),
        serde_json::Value::Array(items) => {
            items.iter().map(python_str).collect::<Vec<_>>().join(",")
        }
        serde_json::Value::Object(_) => value.to_string(),
    }
}

/// `_build_content_string`：GET 用 `uri?k=quote(v,safe=",")&…`，POST 用 `uri + 紧凑 JSON`。
#[must_use]
pub fn xyw_content_string(method: &str, uri: &str, payload: Option<&serde_json::Value>) -> String {
    if method.eq_ignore_ascii_case("POST") {
        let body = payload.cloned().unwrap_or_else(|| serde_json::json!({}));
        return format!("{uri}{body}");
    }
    let Some(map) = payload.and_then(serde_json::Value::as_object) else {
        return uri.to_owned();
    };
    if map.is_empty() {
        return uri.to_owned();
    }
    let params: Vec<String> = map
        .iter()
        .map(|(key, value)| match value {
            serde_json::Value::Array(items) => {
                let joined = items.iter().map(python_str).collect::<Vec<_>>().join(",");
                format!("{key}={}", quote_safe_comma(&joined))
            }
            other => format!("{key}={}", quote_safe_comma(&python_str(other))),
        })
        .collect();
    format!("{uri}?{}", params.join("&"))
}

/// `build_xyw_payload_hex`：`md5(url=content)` → `x1..x4` → Base64 → PKCS#7 → AES-128-CBC → hex。
#[must_use]
pub fn xyw_payload_hex(content_string: &str, a1: &str, timestamp_ms: &str) -> String {
    use aes::cipher::{BlockEncrypt, KeyInit};
    use base64::Engine as _;

    let x1 = hex_lower(&md5(format!("url={content_string}").as_bytes()));
    let message = format!("x1={x1};x2={XYW_ENV_FLAGS_DEFAULT};x3={a1};x4={timestamp_ms};");
    let mut padded = base64::engine::general_purpose::STANDARD
        .encode(message.as_bytes())
        .into_bytes();
    let pad = 16 - (padded.len() % 16);
    padded.extend(std::iter::repeat_n(u8::try_from(pad).unwrap_or(16), pad));
    let cipher = aes::Aes128::new_from_slice(XYW_AES_KEY).expect("16 字节密钥");
    let mut previous = *XYW_AES_IV;
    let mut out = Vec::with_capacity(padded.len());
    for block in padded.chunks(16) {
        let mut buffer = [0u8; 16];
        for (index, byte) in block.iter().enumerate() {
            buffer[index] = byte ^ previous[index];
        }
        cipher.encrypt_block((&mut buffer).into());
        out.extend_from_slice(&buffer);
        previous = buffer;
    }
    hex_lower(&out)
}

/// 生成 `XYW_` 签名（`sign_xyw`）：`x-t` 用毫秒时间戳字符串。
#[must_use]
pub fn sign_xyw(
    method: &str,
    uri: &str,
    a1: &str,
    xsec_appid: &str,
    payload: Option<&serde_json::Value>,
    timestamp_ms: u64,
) -> String {
    use base64::Engine as _;

    let content = xyw_content_string(method, uri, payload);
    let payload_hex = xyw_payload_hex(&content, a1, &timestamp_ms.to_string());
    let mut envelope = serde_json::Map::new();
    envelope.insert("signSvn".to_owned(), serde_json::json!(XYW_SIGN_SVN));
    envelope.insert("signType".to_owned(), serde_json::json!(XYW_SIGN_TYPE));
    envelope.insert("appId".to_owned(), serde_json::json!(xsec_appid));
    envelope.insert(
        "signVersion".to_owned(),
        serde_json::json!(XYW_SIGN_VERSION),
    );
    envelope.insert("payload".to_owned(), serde_json::json!(payload_hex));
    let text = serde_json::Value::Object(envelope).to_string();
    format!(
        "{XYW_PREFIX}{}",
        base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_signature_matches_upstream_vector() {
        // 上游 xhs_creator_signature.js 的注释样例（node 实算）。
        assert_eq!(
            upload_media_signature(
                "1709905283;1709912483",
                "UcaECZ-40xa7Uir1V8msV4XAq3bF6E8m16IT5eoR6Z12spg",
                13975,
                "ros-upload.xiaohongshu.com"
            ),
            "2a58152f23c263ecc8d9f6e9914667f75a83790c"
        );
    }

    #[test]
    fn url_sign_matches_upstream_vector() {
        assert_eq!(dec2hex(1_709_905_283), "65eb1583");
        assert_eq!(
            url_sign("abc123", Some(1_709_905_283_000)),
            "6b45b7e2322177d36ffdf17139408d3d"
        );
    }

    #[test]
    fn upload_headers_order_and_values() {
        let headers = upload_media_headers(
            "1709905283;1709912483",
            "sig",
            "tok",
            "UA/1",
            "ros-upload.xiaohongshu.com",
        );
        let names: Vec<&str> = headers.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "accept",
                "accept-encoding",
                "accept-language",
                "authorization",
                "cache-control",
                "content-type",
                "origin",
                "referer",
                "sec-fetch-dest",
                "sec-fetch-mode",
                "sec-fetch-site",
                "user-agent",
                "x-cos-security-token",
            ]
        );
        assert_eq!(headers[10].1, "same-site");
        let cdn = upload_media_headers("m", "s", "t", "u", "upload.xhscdn.com");
        assert_eq!(cdn[10].1, "cross-site");
        assert!(headers[3].1.contains("q-signature=sig"));
        assert!(headers[3].1.contains("q-sign-time=1709905283;1709912483"));
    }

    #[test]
    fn xyw_signature_matches_xhshow_vectors() {
        let get_sig = sign_xyw(
            "GET",
            "/api/sns/web/v1/user_posted",
            &"a".repeat(52),
            "custom-app-id",
            Some(&serde_json::json!({"num":"30","cursor":""})),
            1_764_896_636_081,
        );
        assert_eq!(
            get_sig,
            "XYW_eyJzaWduU3ZuIjoiNTYiLCJzaWduVHlwZSI6IngyIiwiYXBwSWQiOiJjdXN0b20tYXBwLWlkIiwic2lnblZlcnNpb24iOiIxIiwicGF5bG9hZCI6IjNlYWM1M2ZmYmI2OGU3MzZkNmU1NDU0NWRkZjFiNDY2MWZlMzVmMmI5ZTlhYjczMzRiZTRlOWY1MjlhMjhkNjhkMTk5ZTQ3OTVkYTBiNGYzOGI3ZTg4ZDYzYTYzYTc0NDMxODg5MDFhNzZkYzdkMzM4YTQzYzNjMTc4ZWE4MDEzMmExMWRkZTZlNzI4M2RiNmE2YWE4MDQyMDAyY2QyYTk5ZDQ1YjQ1NDY2YTE5YzFjY2QxMDM2ZGE0NTg2NWNjNTQ3MDU5ZDUyMjk5Y2YxZjk4ZWE2ZmYwYmU5YmZjY2NhZTA0Mjk1ODk1ZGIwODFkNWNmZWQ1NmRkODk5YTcwODQ5OWM3MmJmMjgyNDlhODVjNTY3ZDNjZTU2Y2VhNjljMjdjZTBlZDFmYTlkNWRlMjliYWFmMDFkYTFjMjc3ZWViOWJiZTUzZTMxMmE4NWU3YmUyNTU2NWM3OTgxMTQwZmE3ZWI1OWZkYzZlMGFjYjBjY2Q4NzVmY2YxOThjZmViMTUwOThhMmYyMDc0NDcyMjQ0NTAxNjM0MzBmZDlhY2Q5In0="
        );
        let post_sig = sign_xyw(
            "POST",
            "/api/sns/web/v1/comment/post",
            &"b".repeat(52),
            "xhs-pc-web",
            Some(&serde_json::json!({"note_id":"n1","content":"hi"})),
            1_764_896_637_500,
        );
        assert_eq!(
            post_sig,
            "XYW_eyJzaWduU3ZuIjoiNTYiLCJzaWduVHlwZSI6IngyIiwiYXBwSWQiOiJ4aHMtcGMtd2ViIiwic2lnblZlcnNpb24iOiIxIiwicGF5bG9hZCI6IjRlZGFkYWZkOTdmNzU2YWQ5MzExMWFkNTQwMDg5NjA1MjJlZDI0YmU4ODI4MGYyYTJlNTkyZTI3OTk1YTk0Mzc4ZDIxZWZjMWExZTA1MjUyYWYzMzhlYTkzZDQ1MGMzMTU4ZWY5NmU3YTFjMjk1YjJmNWU2NTU3YjZjNGMzYTkxZjgzZTQ2NmY2ODE0NWI2NzFjNGY4Nzg2NzkyMzExN2QxZDRmNzE1YWQxMmUwM2UzNDUwZDZiMjFkY2IzYzAzYjQyMDU2NGFlNDQ3MTBhODlkMmRjY2M0YWQ4MDcyOGE4ZGI1Y2VlMGZiOTdmNmI1NzQ2ZDZjNjU5MmI5ZTU4NWU1M2EwMTQ4ZjRjMjAxZDI5MjBhYjQ3OGY0MDcwZDk3YTg4YmVlYjY4Yzk3YmUxOTA4ZTQ4MDIzMjFmYjYwYWFmMTZjNjdjMWE5YzgzZGFkYjc1ZDYwMjg5OTdjNjE1MWEyMTZiMjhmY2FlZjE3MThmOTIxNzBhZTUxMzU2OTlmZDkzNDFmNjRkNTNmZTA2ODkxY2FkMzczMmQ4ZWJiZjIxIn0="
        );
    }

    #[test]
    fn xyw_content_string_encoding() {
        assert_eq!(
            xyw_content_string(
                "GET",
                "/api/x",
                Some(&serde_json::json!({"q": "a b/c,d", "n": 2}))
            ),
            "/api/x?q=a%20b%2Fc,d&n=2"
        );
        assert_eq!(
            xyw_content_string("GET", "/api/x", Some(&serde_json::json!({}))),
            "/api/x"
        );
        assert_eq!(
            xyw_content_string("POST", "/api/x", Some(&serde_json::json!({"a": 1}))),
            r#"/api/x{"a":1}"#
        );
        assert_eq!(xyw_content_string("POST", "/api/x", None), "/api/x{}");
    }
}
