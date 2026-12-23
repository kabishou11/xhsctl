//! 各类标识符与追踪头的生成：`a1`、`webId`、trace id、搜索 id、`xy-direction`。
//!
//! 所有需要随机性的函数都把随机量作为显式参数，保证可测试、可复现。

/// `a1` 随机部分使用的字符表。
use std::fmt::Write as _;

pub const A1_CHARSET: &[u8] = b"abcdefghijklmnopqrstuvwxyz1234567890";

/// `x-b3-traceid` 使用的十六进制字符表。
const B3_CHARSET: &[u8] = b"abcdef0123456789";

const BASE36_CHARS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// 标准 CRC32（zlib 用的多项式），用于 `a1` 末尾的校验。
#[must_use]
pub fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::LazyLock<[u32; 256]> = std::sync::LazyLock::new(|| {
        let mut table = [0u32; 256];
        for (index, slot) in table.iter_mut().enumerate() {
            let mut value = u32::try_from(index).unwrap_or(u32::MAX);
            for _ in 0..8 {
                value = if value & 1 == 1 {
                    (value >> 1) ^ 0xedb8_8320
                } else {
                    value >> 1
                };
            }
            *slot = value;
        }
        table
    });
    let mut crc = u32::MAX;
    for &byte in data {
        let index = usize::try_from((crc ^ u32::from(byte)) & 0xff).unwrap_or(usize::MAX);
        crc = TABLE[index] ^ (crc >> 8);
    }
    crc ^ u32::MAX
}

/// 生成 52 位的 `a1` cookie 值。
///
/// 结构是“毫秒时间戳的十六进制 + 30 个随机字符 + `5` + `0` + `000` + CRC32 十进制”，
/// 最后截断到 52 位。`random` 的每个字节对 36 取模后索引 [`A1_CHARSET`]。
#[must_use]
pub fn generate_a1(now_ms: u64, random: &[u8; 30]) -> String {
    let timestamp_hex = format!("{now_ms:x}");
    let random_part: String = random
        .iter()
        .map(|&byte| A1_CHARSET[usize::from(byte % 36)] as char)
        .collect();
    let a_part = format!("{timestamp_hex}{random_part}5000");
    let checksum = crc32(a_part.as_bytes());
    let full = format!("{a_part}{checksum}");
    full.chars().take(52).collect()
}

/// `webId` cookie 值：`md5(a1)` 的小写十六进制。
#[must_use]
pub fn generate_web_id(a1: &str) -> String {
    let digest = crate::sign::hash::md5(a1.as_bytes());
    let mut out = String::with_capacity(32);
    for byte in digest {
        // 写入 String 的格式化不会失败
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// `x-b3-traceid`：16 个十六进制字符，`random` 的每个字节对 16 取模后索引字符表。
#[must_use]
pub fn generate_x_b3_traceid(random: &[u8; 16]) -> String {
    random
        .iter()
        .map(|&byte| B3_CHARSET[usize::from(byte % 16)] as char)
        .collect()
}

/// `x-xray-traceid`：高 64 位是“毫秒时间戳左移 23 位或上 23 位序号”，低 64 位是随机数。
///
/// 两段都是补零到 16 位的小写十六进制，拼接而成。不参与签名校验。
#[must_use]
pub fn generate_xray_traceid(now_ms: u64, seq: u32, random64: u64) -> String {
    let seq = u64::from(seq & 0x7f_ffff);
    let part1 = (now_ms << 23) | seq;
    format!("{part1:016x}{random64:016x}")
}

/// 无符号整数转小写 base36。
#[must_use]
pub fn to_base36(mut value: u128) -> String {
    if value == 0 {
        return "0".to_owned();
    }
    let mut digits = Vec::new();
    while value > 0 {
        let digit = usize::try_from(value % 36).unwrap_or(usize::MAX);
        digits.push(BASE36_CHARS[digit]);
        value /= 36;
    }
    digits.reverse();
    digits.iter().map(|&byte| byte as char).collect()
}

/// `search_id`：`(毫秒时间戳 << 64) + 随机部分` 的 base36。
///
/// `random_part` 的取值范围是 1 到 `0x7ffffffe`。
#[must_use]
pub fn generate_search_id(now_ms: u64, random_part: u64) -> String {
    to_base36((u128::from(now_ms) << 64) + u128::from(random_part))
}

/// 搜索接口的 `request_id`：`随机部分-毫秒时间戳`。
#[must_use]
pub fn generate_search_request_id(random_part: u64, now_ms: u64) -> String {
    format!("{random_part}-{now_ms}")
}

/// MurmurHash3 的 32 位 x86 变体。
#[must_use]
pub fn murmur_hash3_32(data: &[u8], seed: u32) -> u32 {
    let mut hash = seed;
    let blocks = data.len() / 4;
    for index in 0..blocks {
        let offset = index * 4;
        let mut word = u32::from(data[offset])
            | u32::from(data[offset + 1]) << 8
            | u32::from(data[offset + 2]) << 16
            | u32::from(data[offset + 3]) << 24;
        word = word.wrapping_mul(0xcc9e_2d51);
        word = word.rotate_left(15);
        word = word.wrapping_mul(0x1b87_3593);
        hash ^= word;
        hash = hash.rotate_left(13);
        hash = hash.wrapping_mul(5).wrapping_add(0xe654_6b64);
    }

    let tail = &data[blocks * 4..];
    if !tail.is_empty() {
        let mut word = 0u32;
        for (position, &byte) in tail.iter().enumerate().rev() {
            word ^= u32::from(byte) << (8 * u32::try_from(position).unwrap_or(u32::MAX));
        }
        word = word.wrapping_mul(0xcc9e_2d51);
        word = word.rotate_left(15);
        word = word.wrapping_mul(0x1b87_3593);
        hash ^= word;
    }

    hash ^= u32::try_from(data.len()).unwrap_or(u32::MAX);
    hash ^= hash >> 16;
    hash = hash.wrapping_mul(0x85eb_ca6b);
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(0xc2b2_ae35);
    hash ^= hash >> 16;
    hash
}

/// `xy-direction`：用户 ID 的 MurmurHash3 对 100 取模再加 1，结果在 1 到 100 之间。
///
/// 空用户 ID 返回 0，表示不带这个头。
#[must_use]
pub fn xy_direction(user_id: &str) -> u32 {
    if user_id.is_empty() {
        return 0;
    }
    murmur_hash3_32(user_id.as_bytes(), 151_488) % 100 + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_known_vectors() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn a1_is_52_chars_with_expected_shape() {
        // 7 % 36 = 7，对应字符表的第 8 个字符
        let a1 = generate_a1(1_760_000_001_234, &[7; 30]);
        assert_eq!(a1.len(), 52);
        let timestamp_hex = format!("{:x}", 1_760_000_001_234u64);
        // 11 位时间戳 + 30 个 'h' + '5000'，共 46 位；其余是校验值的前 4 位十进制数字
        assert!(a1.starts_with(&format!("{timestamp_hex}{}5000", "h".repeat(30))));
        assert!(a1[46..].bytes().all(|byte| byte.is_ascii_digit()), "{a1}");
    }

    #[test]
    fn web_id_is_md5_hex() {
        assert_eq!(generate_web_id("abc"), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn base36_roundtrips() {
        assert_eq!(to_base36(0), "0");
        assert_eq!(to_base36(35), "z");
        assert_eq!(to_base36(36), "10");
        for value in [1u128, 1234, u64::MAX as u128, u128::MAX - 1] {
            let text = to_base36(value);
            let parsed = text.bytes().fold(0u128, |acc, byte| {
                acc * 36
                    + BASE36_CHARS
                        .iter()
                        .position(|&candidate| candidate == byte)
                        .unwrap_or(0) as u128
            });
            assert_eq!(parsed, value, "{text}");
        }
    }

    #[test]
    fn murmur3_basic_properties() {
        // 空、种子 0：每一步都是零，结果必为零（可从定义推导）
        assert_eq!(murmur_hash3_32(b"", 0), 0);
        // 与公开参考实现的一致性由 tests/kat.rs 的已知答案测试负责
        assert_ne!(murmur_hash3_32(b"hello", 0), murmur_hash3_32(b"hellp", 0));
        assert_ne!(murmur_hash3_32(b"hello", 0), murmur_hash3_32(b"hello", 1));
        // 覆盖尾部 1/2/3 字节的路径都不应崩溃
        for text in ["a", "ab", "abc", "abcd"] {
            let _ = murmur_hash3_32(text.as_bytes(), 0);
        }
    }

    #[test]
    fn xy_direction_range() {
        assert_eq!(xy_direction(""), 0);
        for user in ["5ff0e6a1000000000101", "0", "a"] {
            let value = xy_direction(user);
            assert!((1..=100).contains(&value), "{user} → {value}");
        }
    }

    #[test]
    fn xray_traceid_is_32_hex_chars() {
        let id = generate_xray_traceid(1_760_000_001_234, 5, 0xdead_beef_cafe_babe);
        assert_eq!(id.len(), 32);
        assert!(id.ends_with("deadbeefcafebabe"));
    }
}
