//! MNS 三档签名：`mns0101_` / `mns0201_` / `mns0301_`。
//!
//! 三档共用同一种 144 字节的明文打包（[`pack_plaintext`]），区别只在加密与编码：
//!
//! | 档位 | 使用时机 | 加密 | 编码 |
//! |---|---|---|---|
//! | `0301` | 设备指纹就绪后的全部请求 | 与固定密钥流异或 | 自定义 Base64 |
//! | `0201` | 未就绪时的安全类接口 | XXTEA（自定义 delta 与密钥） | 自定义 Base64 |
//! | `0101` | 未就绪时的内容类接口 | 与另一条固定密钥流异或 | 自定义 Base58 |

use base64::Engine as _;

use crate::sign::encoding::{ALPHABET_MNS, ALPHABET_MNS_0101, custom_b58, custom_b64_into};
use crate::sign::hash::{dsf, md5};

/// 签名档位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tier {
    /// 未就绪时的内容类接口。
    T0101,
    /// 未就绪时的安全类接口。
    T0201,
    /// 设备指纹就绪后的全部请求。
    T0301,
}

impl Tier {
    /// 从 `"0101"` / `"0201"` / `"0301"` 解析。
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "0101" => Some(Self::T0101),
            "0201" => Some(Self::T0201),
            "0301" => Some(Self::T0301),
            _ => None,
        }
    }

    /// 签名结果的前缀，不含下划线之后的负载。
    #[must_use]
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::T0101 => "mns0101_",
            Self::T0201 => "mns0201_",
            Self::T0301 => "mns0301_",
        }
    }

    /// 档位代码本身：`"0101"` / `"0201"` / `"0301"`。
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::T0101 => "0101",
            Self::T0201 => "0201",
            Self::T0301 => "0301",
        }
    }
}

/// 明文末尾 16 字节设备签名的来源。
#[derive(Debug, Clone, Copy)]
pub enum DsSig<'a> {
    /// 用静态 ARX 哈希计算：`dsf(le64(ts) ++ md5(api))`。
    Static,
    /// 调用方已经算好，例如执行过服务端下发的 DS 程序。
    Provided(&'a [u8]),
}

/// 一次 MNS 签名的全部输入。
#[derive(Debug, Clone, Copy)]
pub struct MnsInput<'a> {
    /// 接口路径（含 query），参与 `md5(api)`。
    pub api: &'a str,
    /// 与签名相关的请求内容字符串，与 `api` 拼接后参与 `md5`。
    pub data: &'a str,
    /// 52 位的 `a1` cookie 值。
    pub a1: &'a str,
    /// 应用标识，PC 为 `xhs-pc-web`，创作者平台为 `ugc`。
    pub app_id: &'a str,
    /// 设备标签：PC 为 `a3`，创作者平台为 `a1`，DS 未就绪时为 `nop`。
    pub device_tag: &'a str,
    /// 每个会话随机生成的 32 位版本号。
    pub version: u32,
    /// 签名时间戳，毫秒。
    pub ts: u64,
    /// 页面加载时间戳，毫秒。
    pub loadts: u64,
    /// 会话内自增的请求序号。
    pub seq: u32,
    /// 环境常量，随页面状态变化。
    pub env_const: u32,
    /// 环境指纹尾部，14 字节。
    pub env_fp_tail: [u8; 14],
    /// `api + data` 的字节长度；为 `None` 时现场计算。
    pub full_len: Option<u32>,
    /// 已算好的 `md5(api + data)`；为 `None` 时现场计算。
    pub md5_full: Option<[u8; 16]>,
    /// 已算好的 `md5(api)`；为 `None` 时现场计算。
    pub md5_url: Option<[u8; 16]>,
    /// 设备签名的来源。
    pub ds_sig: DsSig<'a>,
}

/// MNS 计算可能出现的错误。
#[derive(Debug, thiserror::Error)]
pub enum MnsError {
    /// `appId` 超过一个字节的长度前缀能表示的范围。
    #[error("mns appId too long")]
    AppIdTooLong,
    /// `deviceTag` 超过一个字节的长度前缀能表示的范围。
    #[error("mns deviceTag too long")]
    DeviceTagTooLong,
    /// `a1` 超过一个字节的长度前缀能表示的范围。
    #[error("mns a1 too long")]
    A1TooLong,
    /// 设备签名必须是 16 字节。
    #[error("mns dsSigBytes must be 16 bytes, got {0}")]
    DsSigLength(usize),
    /// `0101` 档的密钥流比明文短。
    #[error("mns0101 keystream too short: {0} < {1}")]
    KeystreamTooShort(usize, usize),
    /// 密钥流的 Base64 文本无法解码。
    #[error("keystream base64 decode failed: {0}")]
    Base64(#[from] base64::DecodeError),
}

/// 两档异或加密各自使用的固定密钥流。
#[derive(Debug, Clone)]
pub struct Keystreams {
    /// `0301` 档的密钥流。
    pub main: Vec<u8>,
    /// `0101` 档的密钥流。
    pub mns_0101: Vec<u8>,
}

impl Keystreams {
    /// 从两段标准 Base64 文本构造。
    pub fn from_base64(main: &str, mns_0101: &str) -> Result<Self, MnsError> {
        Ok(Self {
            main: base64::engine::general_purpose::STANDARD.decode(main)?,
            mns_0101: base64::engine::general_purpose::STANDARD.decode(mns_0101)?,
        })
    }

    /// 内嵌的线上密钥流（`data/mns_keystreams.json` 与 `data/mns_0101_keystream.json`）。
    ///
    /// 与上游 `xhs_core/js` 下的同名文件逐字节一致；`parse` 失败视为程序错误。
    /// 返回 `&'static` 共享引用：每次签名不再克隆两份密钥流（每次请求省 ~2KB 分配）。
    #[must_use]
    pub fn embedded() -> &'static Self {
        static EMBEDDED: std::sync::LazyLock<Keystreams> = std::sync::LazyLock::new(|| {
            fn read(name: &str) -> String {
                let text = match name {
                    "main" => include_str!("data/mns_keystreams.json"),
                    _ => include_str!("data/mns_0101_keystream.json"),
                };
                let parsed: serde_json::Value = serde_json::from_str(text)
                    .unwrap_or_else(|err| panic!("内嵌密钥流 {name} 损坏: {err}"));
                parsed["b64"]
                    .as_str()
                    .unwrap_or_else(|| panic!("内嵌密钥流 {name} 缺少 b64 字段"))
                    .to_owned()
            }
            Keystreams::from_base64(&read("main"), &read("0101"))
                .unwrap_or_else(|err| panic!("内嵌密钥流解析失败: {err}"))
        });
        &EMBEDDED
    }
}

fn le32(value: u32) -> [u8; 4] {
    value.to_le_bytes()
}

fn le64(value: u64) -> [u8; 8] {
    value.to_le_bytes()
}

/// 把一次签名的输入打包成 144 字节的 TLV 明文。
pub fn pack_plaintext(input: &MnsInput<'_>) -> Result<Vec<u8>, MnsError> {
    let version_key = (input.version & 0xff) as u8;
    // 调用方（如 sign_full）通常已算好摘要与长度：只有缺字段时才拼接 `api + data`。
    let (md5_full, full_len) = match (input.md5_full, input.full_len) {
        (Some(md5_full), Some(full_len)) => (md5_full, full_len),
        (md5_full_opt, full_len_opt) => {
            let full = format!("{}{}", input.api, input.data);
            (
                md5_full_opt.unwrap_or_else(|| md5(full.as_bytes())),
                full_len_opt.unwrap_or_else(|| u32::try_from(full.len()).unwrap_or(u32::MAX)),
            )
        }
    };
    let md5_url = input.md5_url.unwrap_or_else(|| md5(input.api.as_bytes()));

    // 设备签名：DS 未就绪时直接用 md5(api)；否则取调用方给的，或用静态哈希算（全栈分配，固定 16 字节）
    let mut raw_ds_sig: [u8; 16] = if input.device_tag == "nop" {
        md5_url
    } else {
        match input.ds_sig {
            DsSig::Provided(bytes) => {
                let Ok(fixed): Result<[u8; 16], _> = bytes.try_into() else {
                    return Err(MnsError::DsSigLength(bytes.len()));
                };
                fixed
            }
            DsSig::Static => {
                let mut material = [0u8; 24];
                material[..8].copy_from_slice(&le64(input.ts));
                material[8..].copy_from_slice(&md5_url);
                dsf(&material)
            }
        }
    };
    for byte in &mut raw_ds_sig {
        *byte ^= version_key;
    }

    let app_id = input.app_id.as_bytes();
    if app_id.len() > 255 {
        return Err(MnsError::AppIdTooLong);
    }
    let device_tag = input.device_tag.as_bytes();
    if device_tag.len() > 255 {
        return Err(MnsError::DeviceTagTooLong);
    }
    if input.a1.len() > 255 {
        return Err(MnsError::A1TooLong);
    }

    let mut out = Vec::with_capacity(144);
    out.extend_from_slice(&[121, 104, 96, 41]);
    out.extend_from_slice(&le32(input.version));
    out.extend_from_slice(&le64(input.ts));
    out.extend_from_slice(&le64(input.loadts));
    out.extend_from_slice(&le32(input.seq));
    out.extend_from_slice(&le32(input.env_const));
    out.extend_from_slice(&le32(full_len));
    out.extend(md5_full[..8].iter().map(|byte| byte ^ version_key));
    out.push(u8::try_from(input.a1.len()).unwrap_or(u8::MAX));
    out.extend_from_slice(input.a1.as_bytes());
    out.push(u8::try_from(app_id.len()).unwrap_or(u8::MAX));
    out.extend_from_slice(app_id);
    out.push(1);
    out.push(version_key ^ 0x73);
    out.extend_from_slice(&input.env_fp_tail);
    out.push(u8::try_from(device_tag.len()).unwrap_or(u8::MAX));
    out.extend_from_slice(device_tag);
    out.push(16);
    out.extend_from_slice(&raw_ds_sig);
    Ok(out)
}

// ---------- `0201` 档：XXTEA ----------

const XXTEA_DELTA: u32 = 1_013_904_243; // 0x3c6e_f372，不是标准的黄金分割常数
const XXTEA_KEY: &[u8; 16] = b"e6483ca2a1eed5e3";
const XXTEA_KEY_WORDS: [u32; 4] = [
    u32::from_le_bytes([XXTEA_KEY[0], XXTEA_KEY[1], XXTEA_KEY[2], XXTEA_KEY[3]]),
    u32::from_le_bytes([XXTEA_KEY[4], XXTEA_KEY[5], XXTEA_KEY[6], XXTEA_KEY[7]]),
    u32::from_le_bytes([XXTEA_KEY[8], XXTEA_KEY[9], XXTEA_KEY[10], XXTEA_KEY[11]]),
    u32::from_le_bytes([XXTEA_KEY[12], XXTEA_KEY[13], XXTEA_KEY[14], XXTEA_KEY[15]]),
];

fn xxtea_mx(sum: u32, y: u32, z: u32, p: usize, e: usize, key: &[u32; 4]) -> u32 {
    ((z >> 5) ^ (y << 2)).wrapping_add((y >> 3) ^ (z << 4))
        ^ ((sum ^ y).wrapping_add(key[(p & 3) ^ e] ^ z))
}

/// 就地加密一组小端字。
pub fn xxtea_encrypt(words: &mut [u32], key: &[u32; 4]) {
    let count = words.len();
    if count < 2 {
        return;
    }
    let last = count - 1;
    let rounds = 6 + 52 / count;
    let mut sum = 0u32;
    let mut z = words[last];
    for _ in 0..rounds {
        sum = sum.wrapping_add(XXTEA_DELTA);
        let e = usize::try_from((sum >> 2) & 3).unwrap_or(usize::MAX);
        for p in 0..last {
            let y = words[p + 1];
            words[p] = words[p].wrapping_add(xxtea_mx(sum, y, z, p, e, key));
            z = words[p];
        }
        let y = words[0];
        words[last] = words[last].wrapping_add(xxtea_mx(sum, y, z, last, e, key));
        z = words[last];
    }
}

/// 小端字数组与字节数组的互转。
fn to_words_le(bytes: &[u8], include_length: bool) -> Vec<u32> {
    let count = bytes.len().div_ceil(4);
    let mut words = vec![0u32; if include_length { count + 1 } else { count }];
    if include_length {
        words[count] = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    }
    for (offset, &byte) in bytes.iter().enumerate() {
        words[offset >> 2] |= u32::from(byte) << ((offset & 3) << 3);
    }
    words
}

fn from_words_le(words: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(words.len() * 4);
    for word in words {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out
}

/// `0201` 档的加密：明文带上长度字一起过 XXTEA，得到 148 字节。
#[must_use]
pub fn encrypt_0201(plain: &[u8]) -> Vec<u8> {
    let mut words = to_words_le(plain, true);
    xxtea_encrypt(&mut words, &XXTEA_KEY_WORDS);
    from_words_le(&words)
}

// ---------- 统一入口 ----------

fn xor_in_place(plain: &mut [u8], keystream: &[u8]) {
    for (byte, &key) in plain.iter_mut().zip(keystream) {
        *byte ^= key;
    }
}

/// 按档位签名，返回带前缀的完整字符串。
pub fn sign_tier(
    input: &MnsInput<'_>,
    tier: Tier,
    keystreams: &Keystreams,
) -> Result<String, MnsError> {
    let mut plain = pack_plaintext(input)?;
    Ok(match tier {
        Tier::T0101 => {
            if plain.len() > keystreams.mns_0101.len() {
                return Err(MnsError::KeystreamTooShort(
                    keystreams.mns_0101.len(),
                    plain.len(),
                ));
            }
            xor_in_place(&mut plain, &keystreams.mns_0101);
            let encoded = custom_b58(&plain, ALPHABET_MNS_0101);
            let prefix = Tier::T0101.prefix();
            let mut out = String::with_capacity(prefix.len() + encoded.len());
            out.push_str(prefix);
            out.push_str(&encoded);
            out
        }
        Tier::T0201 => {
            let cipher = encrypt_0201(&plain);
            let prefix = Tier::T0201.prefix();
            let mut out = String::with_capacity(prefix.len() + cipher.len().div_ceil(3) * 4);
            out.push_str(prefix);
            custom_b64_into(&cipher, ALPHABET_MNS, &mut out);
            out
        }
        Tier::T0301 => {
            xor_in_place(&mut plain, &keystreams.main);
            let prefix = Tier::T0301.prefix();
            let mut out = String::with_capacity(prefix.len() + plain.len().div_ceil(3) * 4);
            out.push_str(prefix);
            custom_b64_into(&plain, ALPHABET_MNS, &mut out);
            out
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 52 位的 `a1` 测试值（6 组 8 个加 4 个，避免手数出错）。
    const A1: &str = concat!(
        "11111111", "11111111", "11111111", "11111111", "11111111", "11111111", "1111"
    );

    #[test]
    fn test_a1_has_reference_length() {
        assert_eq!(A1.len(), 52);
    }

    fn sample_input(device_tag: &str) -> MnsInput<'_> {
        MnsInput {
            api: "/api/sns/web/v1/feed",
            data: r#"{"source_note_id":"abc"}"#,
            a1: A1,
            app_id: "xhs-pc-web",
            device_tag,
            version: 0x1234_5678,
            ts: 1_760_000_001_234,
            loadts: 1_760_000_000_000,
            seq: 7,
            env_const: 1352,
            env_fp_tail: [
                0xf9, 0x41, 0x67, 0x67, 0xc9, 0xb5, 0x81, 0x63, 0x5e, 0x07, 0x44, 0xfa, 0x84, 0x15,
            ],
            full_len: None,
            md5_full: None,
            md5_url: None,
            ds_sig: DsSig::Static,
        }
    }

    #[test]
    fn precomputed_digest_and_length_match_lazy_path() {
        let mut input = sample_input("a3");
        let lazy = pack_plaintext(&input).expect("现场计算");
        let full = format!("{}{}", input.api, input.data);
        input.md5_full = Some(md5(full.as_bytes()));
        input.full_len = Some(u32::try_from(full.len()).expect("长度"));
        let precomputed = pack_plaintext(&input).expect("预计算");
        assert_eq!(precomputed, lazy);
        // 只给其中一项也要正确补齐另一项
        input.full_len = None;
        assert_eq!(pack_plaintext(&input).expect("只给 md5"), lazy);
        input.md5_full = None;
        input.full_len = Some(u32::try_from(full.len()).expect("长度"));
        assert_eq!(pack_plaintext(&input).expect("只给长度"), lazy);
    }

    #[test]
    fn plaintext_is_144_bytes() {
        let plain = pack_plaintext(&sample_input("a3")).expect("打包");
        assert_eq!(plain.len(), 144);
        assert_eq!(&plain[..4], &[121, 104, 96, 41]);
        assert_eq!(&plain[4..8], &0x1234_5678u32.to_le_bytes());
    }

    #[test]
    fn nop_tag_uses_md5_of_api_as_ds_signature() {
        let input = sample_input("nop");
        let nop = pack_plaintext(&input).expect("打包");
        let static_sig = pack_plaintext(&sample_input("a3")).expect("打包");
        // 明文里的设备签名与版本低字节异或后存放，位于最后 16 字节
        let version_key = (input.version & 0xff) as u8;
        let expected: Vec<u8> = md5(b"/api/sns/web/v1/feed")
            .iter()
            .map(|byte| byte ^ version_key)
            .collect();
        let offset = nop.len() - 16;
        assert_eq!(&nop[offset..], expected.as_slice());
        assert_ne!(&nop[offset..], &static_sig[static_sig.len() - 16..]);
    }

    #[test]
    fn provided_ds_signature_must_be_16_bytes() {
        let mut input = sample_input("a3");
        input.ds_sig = DsSig::Provided(&[1, 2, 3]);
        assert!(matches!(
            pack_plaintext(&input),
            Err(MnsError::DsSigLength(3))
        ));
    }

    #[test]
    fn xxtea_roundtrip_with_matching_decrypt() {
        let key = XXTEA_KEY_WORDS;
        let plain: Vec<u32> = (0..37u32)
            .map(|index| index.wrapping_mul(0x9e37_79b9))
            .collect();
        let mut words = plain.clone();
        xxtea_encrypt(&mut words, &key);
        assert_ne!(words, plain);
        // 解密是加密的逆运算：y 始终保存上一轮刚解出的字，初值为 v[0]
        let count = words.len();
        let last = count - 1;
        let rounds = 6 + 52 / count;
        let mut sum = (rounds as u32).wrapping_mul(XXTEA_DELTA);
        while sum != 0 {
            let e = usize::try_from((sum >> 2) & 3).unwrap_or(usize::MAX);
            let mut y = words[0];
            for p in (1..=last).rev() {
                let z = words[p - 1];
                words[p] = words[p].wrapping_sub(xxtea_mx(sum, y, z, p, e, &key));
                y = words[p];
            }
            let z = words[last];
            words[0] = words[0].wrapping_sub(xxtea_mx(sum, y, z, 0, e, &key));
            sum = sum.wrapping_sub(XXTEA_DELTA);
        }
        assert_eq!(words, plain);
    }

    #[test]
    fn word_conversion_roundtrip() {
        // 不带长度字时只有 4 的倍数长度能无损还原，其余只保证前缀一致、长度向上补齐到 4 的倍数
        for len in [0usize, 4, 8, 144] {
            let bytes: Vec<u8> = (0..len).map(|index| (index * 7) as u8).collect();
            assert_eq!(from_words_le(&to_words_le(&bytes, false)), bytes);
        }
        for len in [1usize, 3, 5] {
            let bytes: Vec<u8> = (0..len).map(|index| (index * 7) as u8).collect();
            let roundtrip = from_words_le(&to_words_le(&bytes, false));
            assert_eq!(roundtrip[..len], bytes[..len]);
            assert_eq!(roundtrip.len(), len.div_ceil(4) * 4);
        }
        let words = to_words_le(&[0xff, 0xee, 0xdd, 0xcc, 0xbb], true);
        assert_eq!(words, vec![0xccdd_eeff, 0x0000_00bb, 5]);
    }
}
