//! `x-s` 信封、webSsk 扩展字段，以及把各部分拼起来的完整签名入口 [`sign_full`]。

use base64::Engine as _;
use serde_json::{Map, Value};

use crate::sign::encoding::{ALPHABET_XS, custom_b64};
use crate::sign::hash::{md5, md5_two, sha1};
use crate::sign::mns::{DsSig, Keystreams, MnsError, MnsInput, Tier, sign_tier};
use crate::sign::xs_common::{XsCommonOptions, xs_common};

/// 请求体的三种形态。它决定信封里 `x4` 的取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Body<'a> {
    /// 没有请求体（GET 或空 POST），`x4` 为空串。
    None,
    /// JSON 对象或数组，`x4` 为 `"object"`。传入的字符串必须是实际发送的字节。
    Object(&'a str),
    /// 纯文本，`x4` 为 `"string"`。
    Raw(&'a str),
}

impl Body<'_> {
    /// 参与签名的内容字符串。
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Body::None => "",
            Body::Object(text) | Body::Raw(text) => text,
        }
    }

    fn x4_label(&self) -> &'static str {
        match self {
            Body::None => "",
            Body::Object(_) => "object",
            Body::Raw(_) => "string",
        }
    }
}

/// 信封里除 `x3`、`x4` 之外的字段。
#[derive(Debug, Clone, Default)]
pub struct XsOptions<'a> {
    /// `x0`，签名算法版本。
    pub sign_version: &'a str,
    /// `x1`，应用标识。
    pub app_id: &'a str,
    /// `x2`，平台名。
    pub platform: &'a str,
    /// `x5`，仅 PC 应用携带。
    pub x5: Option<&'a str>,
    /// `x6`，仅 PC 应用在 webSsk 就绪后携带。
    pub x6: Option<Value>,
    /// `x7`，仅 PC 应用在 webSsk 就绪后携带。
    pub x7: Option<Value>,
}

/// 生成 `XYS_` 开头的 `x-s`。
#[must_use]
pub fn encode_xs(x3: &str, x4: &str, options: &XsOptions<'_>) -> String {
    let mut object = Map::with_capacity(8);
    object.insert("x0".into(), options.sign_version.into());
    object.insert("x1".into(), options.app_id.into());
    object.insert("x2".into(), options.platform.into());
    object.insert("x3".into(), x3.into());
    object.insert("x4".into(), x4.into());
    if let Some(x5) = options.x5 {
        object.insert("x5".into(), x5.into());
    }
    if let Some(x6) = &options.x6 {
        object.insert("x6".into(), x6.clone());
    }
    if let Some(x7) = &options.x7 {
        object.insert("x7".into(), x7.clone());
    }
    let json = Value::Object(object).to_string();
    let encoded = custom_b64(json.as_bytes(), ALPHABET_XS);
    let mut out = String::with_capacity("XYS_".len() + encoded.len());
    out.push_str("XYS_");
    out.push_str(&encoded);
    out
}

/// webSsk：登录后经 X25519 协商得到的会话密钥，按应用标识存放。
#[derive(Debug, Clone)]
pub struct WebSsk {
    secret: Vec<u8>,
}

impl WebSsk {
    /// 从 `localStorage.webSsk` 形态的 JSON 文本里取出指定应用的密钥。
    ///
    /// 文本形如 `{"xhs-pc-web":"<Base64>"}`，解码后至少 32 字节才算有效。
    #[must_use]
    pub fn from_storage_json(text: &str, app_id: &str) -> Option<Self> {
        let storage: Value = serde_json::from_str(text).ok()?;
        let encoded = storage.get(app_id)?.as_str()?;
        Self::from_base64(encoded)
    }

    /// 从 Base64 文本构造，解码后至少 32 字节才算有效。
    #[must_use]
    pub fn from_base64(encoded: &str) -> Option<Self> {
        let secret = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()?;
        (secret.len() >= 32).then_some(Self { secret })
    }
}

/// webSsk 就绪后追加到信封里的两个字段，都是 Base64 文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncSsk {
    /// `x6` 的值。
    pub enc_ssk_sign: String,
    /// `x7` 的值。
    pub enc_ssk: String,
}

/// 由 webSsk 派生 `x6` / `x7`。
///
/// `nonce_random` 与 `timestamp` 相加后作为 4 字节小端随机数使用，由调用方提供以保证确定性。
#[must_use]
pub fn build_enc_ssk_sign(
    md5_full: &[u8],
    web_ssk: &WebSsk,
    nonce_random: u32,
    timestamp: u32,
) -> EncSsk {
    let nonce = timestamp.wrapping_add(nonce_random).to_le_bytes();

    let mut digest_input = web_ssk.secret.clone();
    digest_input.extend_from_slice(&nonce);
    let digest = sha1(&digest_input);

    let mut enc_ssk = nonce.to_vec();
    enc_ssk.extend_from_slice(&digest);
    enc_ssk.extend_from_slice(&web_ssk.secret[32..]);

    let mut sign_input = md5_full.to_vec();
    sign_input.extend_from_slice(&enc_ssk);
    let sign = sha1(&sign_input);

    EncSsk {
        enc_ssk_sign: base64::engine::general_purpose::STANDARD.encode(sign),
        enc_ssk: base64::engine::general_purpose::STANDARD.encode(&enc_ssk),
    }
}

/// 一次完整签名的全部输入。
#[derive(Debug, Clone)]
pub struct SignFullInput<'a> {
    /// 接口路径（含 query）。
    pub api: &'a str,
    /// 请求体，字符串必须是实际发送的字节。
    pub body: Body<'a>,
    /// `a1` cookie 值。
    pub a1: &'a str,
    /// 页面加载时间戳，毫秒。
    pub loadts: u64,
    /// 签名时间戳，毫秒。
    pub now: u64,
    /// `x-t`；为 `None` 时取 `now`。
    pub xt: Option<&'a str>,
    /// 每个会话随机生成的 32 位版本号。
    pub version: u32,
    /// 会话内自增的请求序号。
    pub seq: u32,
    /// 环境常量。
    pub env_const: u32,
    /// 环境指纹尾部，14 字节。
    pub env_fp_tail: [u8; 14],
    /// 签名档位。
    pub tier: Tier,
    /// 设备标签：`a3`、`a1` 或 `nop`。
    pub device_tag: &'a str,
    /// 设备签名的来源。
    pub ds_sig: DsSig<'a>,
    /// `b1` 环境快照；冷启动阶段传空串。为 `None` 时也不产出 `x-s-common`。
    pub b1: Option<&'a str>,
    /// `dsllt;_dsl` 对；为空时不产出 `x-s-common`。
    pub dsl_pair: &'a str,
    /// 两档异或加密的密钥流。
    pub keystreams: &'a Keystreams,
    /// 会话内累计签名次数，进入 `x-s-common` 的 `x10`。
    pub sign_count: u32,
    /// Creator 的 `b1b1`（`x-s-common` 的 `x0`），缺省 `"1"`。
    pub b1b1: Option<&'a str>,
    /// webSsk 就绪后传入，用于派生 `x6` / `x7`。
    pub web_ssk: Option<&'a WebSsk>,
    /// 派生 webSsk 字段时使用的随机量。
    pub ssk_random: u32,
    /// 版本与标识，进入 `x-s` 与 `x-s-common`。
    pub profile: SignProfile<'a>,
}

/// 进入签名的版本与标识常量。
#[derive(Debug, Clone, Copy)]
pub struct SignProfile<'a> {
    /// 签名算法版本，例如 `4.4.3`。
    pub sign_version: &'a str,
    /// 应用标识，PC 为 `xhs-pc-web`，创作者平台为 `ugc`。
    pub app_id: &'a str,
    /// 平台名。
    pub platform: &'a str,
    /// Web 前端构建号。
    pub web_build: &'a str,
}

/// 完整签名的产物。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignFullOutput {
    /// MNS 签名，进入 `x-s` 的内层。
    pub x3: String,
    /// `x-s` 请求头。
    pub xs: String,
    /// `x-t` 请求头。
    pub xt: String,
    /// `x-s-common` 请求头；条件不满足时为 `None`。
    pub xs_common: Option<String>,
}

/// 把 MNS、信封、`x-s-common` 拼成一组完整的签名头。
pub fn sign_full(input: &SignFullInput<'_>) -> Result<SignFullOutput, MnsError> {
    let data_str = input.body.as_str();
    let md5_full = md5_two(input.api.as_bytes(), data_str.as_bytes());
    let md5_url = md5(input.api.as_bytes());

    // 设备签名的优先级（nop 最先，其次调用方给的，最后静态哈希）由 pack_plaintext 统一裁决
    let x3 = sign_tier(
        &MnsInput {
            api: input.api,
            data: data_str,
            a1: input.a1,
            app_id: input.profile.app_id,
            device_tag: input.device_tag,
            version: input.version,
            ts: input.now,
            loadts: input.loadts,
            seq: input.seq,
            env_const: input.env_const,
            env_fp_tail: input.env_fp_tail,
            full_len: Some(
                u32::try_from(input.api.len().saturating_add(data_str.len())).unwrap_or(u32::MAX),
            ),
            md5_full: Some(md5_full),
            md5_url: Some(md5_url),
            ds_sig: input.ds_sig,
        },
        input.tier,
        input.keystreams,
    )?;

    let is_pc = input.profile.app_id == "xhs-pc-web";
    let (x5, x6, x7) = if is_pc {
        const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";
        let mut x5 = String::with_capacity(32);
        for byte in &md5_full {
            x5.push(char::from(HEX_LOWER[usize::from(byte >> 4)]));
            x5.push(char::from(HEX_LOWER[usize::from(byte & 0x0f)]));
        }
        match input.web_ssk {
            Some(web_ssk) => {
                let enc =
                    build_enc_ssk_sign(&md5_full, web_ssk, input.ssk_random, input.now as u32);
                let key = input.profile.app_id.to_owned();
                let mut x6 = Map::with_capacity(1);
                x6.insert(key.clone(), Value::String(enc.enc_ssk_sign));
                let mut x7 = Map::with_capacity(1);
                x7.insert(key, Value::String(enc.enc_ssk));
                (Some(x5), Some(Value::Object(x6)), Some(Value::Object(x7)))
            }
            None => (Some(x5), None, None),
        }
    } else {
        (None, None, None)
    };

    let xs = encode_xs(
        &x3,
        input.body.x4_label(),
        &XsOptions {
            sign_version: input.profile.sign_version,
            app_id: input.profile.app_id,
            platform: input.profile.platform,
            x5: x5.as_deref(),
            x6,
            x7,
        },
    );
    let xt = input
        .xt
        .map_or_else(|| input.now.to_string(), ToOwned::to_owned);

    let xs_common_value = match input.b1 {
        Some(b1) if !input.dsl_pair.is_empty() => Some(xs_common(
            input.a1,
            input.dsl_pair,
            b1,
            &XsCommonOptions {
                b1b1: input.b1b1,
                sign_version: Some(input.profile.sign_version),
                platform: Some(input.profile.platform),
                app_id: Some(input.profile.app_id),
                web_build: input.profile.web_build,
                sign_count: input.sign_count,
            },
        )),
        _ => None,
    };

    Ok(SignFullOutput {
        x3,
        xs,
        xt,
        xs_common: xs_common_value,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_labels() {
        assert_eq!(Body::None.as_str(), "");
        assert_eq!(Body::None.x4_label(), "");
        assert_eq!(Body::Object("{}").as_str(), "{}");
        assert_eq!(Body::Object("{}").x4_label(), "object");
        assert_eq!(Body::Raw("abc").x4_label(), "string");
    }

    #[test]
    fn encode_xs_prefix_and_order() {
        let xs = encode_xs(
            "mns0301_abc",
            "",
            &XsOptions {
                sign_version: "4.4.3",
                app_id: "xhs-pc-web",
                platform: "Windows",
                x5: Some("00"),
                x6: None,
                x7: None,
            },
        );
        assert!(xs.starts_with("XYS_"));
        let mut map = Map::new();
        map.insert("x0".into(), "4.4.3".into());
        map.insert("x1".into(), "xhs-pc-web".into());
        map.insert("x2".into(), "Windows".into());
        map.insert("x3".into(), "mns0301_abc".into());
        map.insert("x4".into(), "".into());
        map.insert("x5".into(), "00".into());
        assert_eq!(
            xs,
            format!(
                "XYS_{}",
                custom_b64(Value::Object(map).to_string().as_bytes(), ALPHABET_XS)
            )
        );
    }

    #[test]
    fn web_ssk_requires_32_bytes() {
        assert!(WebSsk::from_base64("AAAA").is_none());
        let ok = WebSsk::from_base64("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=")
            .expect("32 字节有效");
        assert_eq!(ok.secret.len(), 32);
        let storage = format!(
            "{{\"xhs-pc-web\":\"{}\"}}",
            "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="
        );
        assert!(WebSsk::from_storage_json(&storage, "xhs-pc-web").is_some());
        assert!(WebSsk::from_storage_json(&storage, "ugc").is_none());
        assert!(WebSsk::from_storage_json("not json", "xhs-pc-web").is_none());
    }

    #[test]
    fn enc_ssk_sign_uses_timestamp_plus_random_as_nonce() {
        let secret: Vec<u8> = (0..33).map(|index| (index * 7 + 3) as u8).collect();
        let web_ssk =
            WebSsk::from_base64(&base64::engine::general_purpose::STANDARD.encode(&secret))
                .expect("有效");
        let md5_full = md5(b"abc");
        let enc = build_enc_ssk_sign(
            &md5_full,
            &web_ssk,
            0x0d0c_0b0a,
            1_760_000_001_234u64 as u32,
        );
        // nonce 是 (timestamp + random) 的小端 4 字节
        let nonce = (1_760_000_001_234u64 as u32).wrapping_add(0x0d0c_0b0a);
        let mut expected = nonce.to_le_bytes().to_vec();
        let mut digest_input = secret.clone();
        digest_input.extend_from_slice(&nonce.to_le_bytes());
        expected.extend_from_slice(&sha1(&digest_input));
        expected.extend_from_slice(&secret[32..]);
        assert_eq!(
            enc.enc_ssk,
            base64::engine::general_purpose::STANDARD.encode(&expected)
        );
    }
}
