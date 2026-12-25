//! `x-s-common` 请求头。
//!
//! 内容是一段 JSON 经自定义 Base64 编码后的结果，字段顺序固定。

use serde_json::{Map, Value};

use crate::sign::encoding::{ALPHABET_XS, custom_b64};
use crate::sign::hash::crc32_variant;

/// `x-s-common` 的可配置部分。
#[derive(Debug, Clone, Default)]
pub struct XsCommonOptions<'a> {
    /// `x0`，默认 `"1"`。
    pub b1b1: Option<&'a str>,
    /// `x1`，签名算法版本，默认 `"4.4.3"`。
    pub sign_version: Option<&'a str>,
    /// `x2`，平台名，默认 `"Windows"`。
    pub platform: Option<&'a str>,
    /// `x3`，应用标识，默认 `"xhs-pc-web"`。
    pub app_id: Option<&'a str>,
    /// `x4`，Web 前端构建号。
    pub web_build: &'a str,
    /// `x10`，会话内累计签名次数。
    pub sign_count: u32,
}

/// 生成 `x-s-common`。
///
/// `b1` 传空串表示冷启动阶段尚未采集到环境快照，此时 `x8` 为 JSON 的 `null`，
/// `x9` 取字符串 `"null"` 的校验值。
#[must_use]
pub fn xs_common(a1: &str, dsl_pair: &str, b1: &str, options: &XsCommonOptions<'_>) -> String {
    let cold = b1.is_empty();
    let mut object = Map::with_capacity(15);
    object.insert("s0".into(), 5.into());
    object.insert("s1".into(), "".into());
    object.insert("x0".into(), options.b1b1.unwrap_or("1").into());
    object.insert("x1".into(), options.sign_version.unwrap_or("4.4.3").into());
    object.insert("x2".into(), options.platform.unwrap_or("Windows").into());
    object.insert("x3".into(), options.app_id.unwrap_or("xhs-pc-web").into());
    object.insert("x4".into(), options.web_build.into());
    object.insert("x5".into(), a1.into());
    object.insert("x6".into(), "".into());
    object.insert("x7".into(), "".into());
    if cold {
        object.insert("x8".into(), Value::Null);
    } else {
        object.insert("x8".into(), b1.into());
    }
    object.insert(
        "x9".into(),
        crc32_variant(if cold { "null" } else { b1 }).into(),
    );
    object.insert("x10".into(), options.sign_count.into());
    object.insert("x11".into(), "normal".into());
    object.insert("x12".into(), dsl_pair.into());

    // `Map` 开启了 preserve_order，序列化顺序即插入顺序
    let json = Value::Object(object).to_string();
    custom_b64(json.as_bytes(), ALPHABET_XS)
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;

    use super::*;

    #[test]
    fn decodes_back_to_expected_json() {
        let options = XsCommonOptions {
            web_build: "6.57.6",
            sign_count: 3,
            ..XsCommonOptions::default()
        };
        let encoded = xs_common("abc", "123;456", "", &options);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(translate_alphabet(&encoded, ALPHABET_XS))
            .expect("标准 Base64");
        let json: Value = serde_json::from_slice(&bytes).expect("JSON");
        assert_eq!(json["s0"], 5);
        assert_eq!(json["x4"], "6.57.6");
        assert_eq!(json["x5"], "abc");
        assert_eq!(json["x8"], Value::Null);
        assert_eq!(json["x10"], 3);
        assert_eq!(json["x12"], "123;456");
        let keys: Vec<&str> = json
            .as_object()
            .expect("对象")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "s0", "s1", "x0", "x1", "x2", "x3", "x4", "x5", "x6", "x7", "x8", "x9", "x10",
                "x11", "x12"
            ]
        );
    }

    /// 把自定义字母表换回标准字母表，便于用标准解码器查看内容。
    fn translate_alphabet(text: &str, alphabet: &[u8; 64]) -> String {
        const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        text.chars()
            .map(|ch| {
                if ch == '=' {
                    '='
                } else {
                    let index = alphabet
                        .iter()
                        .position(|&byte| byte as char == ch)
                        .expect("字母表内");
                    STD[index] as char
                }
            })
            .collect()
    }
}
