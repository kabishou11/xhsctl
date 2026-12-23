//! Creator 发布链的辅助签名：上传 `q-sign-algorithm`、上传头与 `urlSing`。
//!
//! 对应 `docs/spec/07-api-creator.md` §5.1 / §5.2 / §5.3。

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
}
