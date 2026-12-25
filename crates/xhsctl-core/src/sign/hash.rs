//! 签名用到的哈希与校验函数：MD5、SHA-1、CRC 变体、四通道 ARX 哈希。

use std::sync::LazyLock;

use md5::{Digest, Md5};

/// MD5 摘要，16 字节。
#[must_use]
pub fn md5(data: &[u8]) -> [u8; 16] {
    let mut hasher = Md5::new();
    hasher.update(data);
    hasher.finalize().into()
}

/// 两段字节直接拼接后的 MD5（等价于 `md5(first ++ second)`，不构造中间字符串）。
#[must_use]
pub fn md5_two(first: &[u8], second: &[u8]) -> [u8; 16] {
    let mut hasher = Md5::new();
    hasher.update(first);
    hasher.update(second);
    hasher.finalize().into()
}

/// SHA-1 摘要，20 字节。
#[must_use]
pub fn sha1(data: &[u8]) -> [u8; 20] {
    use sha1::Sha1;
    let mut hasher = Sha1::new();
    hasher.update(data);
    hasher.finalize().into()
}

static CRC_TABLE: LazyLock<[u32; 256]> = LazyLock::new(|| {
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

/// `x9` 字段用的 CRC32 变体。
///
/// 与标准 CRC32 的区别在结尾：不取反，而是再与多项式异或，并以有符号 32 位整数输出。
/// 输入按 UTF-16 码元逐个处理。
#[must_use]
pub fn crc32_variant(text: &str) -> i32 {
    let mut crc: u32 = u32::MAX;
    for unit in text.encode_utf16() {
        let index = usize::try_from((crc & 0xff) ^ u32::from(unit)).unwrap_or(usize::MAX);
        crc = CRC_TABLE[index] ^ (crc >> 8);
    }
    (!crc ^ 0xedb8_8320) as i32
}

#[inline]
fn read_le32(data: &[u8], offset: usize) -> u32 {
    u32::from(data[offset])
        | u32::from(data[offset + 1]) << 8
        | u32::from(data[offset + 2]) << 16
        | u32::from(data[offset + 3]) << 24
}

/// DS 就绪前使用的设备签名：一个自定义的四通道 ARX 哈希，输出 16 字节。
#[must_use]
pub fn dsf(data: &[u8]) -> [u8; 16] {
    let len = data.len() as u32;
    let mut h1 = 0x6d2b_79f5 ^ len;
    let mut h2 = 0x1b87_3593 ^ len.wrapping_shl(8);
    let mut h3 = 0x85eb_ca6b ^ len.wrapping_shl(16);
    let mut h4 = 0xc2b2_ae35 ^ len.wrapping_shl(24);

    let mut offset = 0;
    while offset + 8 <= data.len() {
        let w0 = read_le32(data, offset);
        let w1 = read_le32(data, offset + 4);
        h1 = (h1.wrapping_add(w0) ^ h3).rotate_left(7);
        h2 = ((h2 ^ w0).wrapping_add(h4)).rotate_left(11);
        h3 = (h3.wrapping_add(w1) ^ h1).rotate_left(13);
        h4 = ((h4 ^ w1).wrapping_add(h2)).rotate_left(17);
        offset += 8;
    }

    h1 ^= len;
    h2 ^= h1;
    h3 = h3.wrapping_add(h2);
    h4 ^= h3;
    h1 = h1.rotate_left(9);
    h2 = h2.rotate_left(13);
    h3 = h3.rotate_left(17);
    h4 = h4.rotate_left(19);
    h1 = h1.wrapping_add(h3);
    h2 ^= h4;
    h3 = h3.wrapping_add(h1);
    h4 ^= h2;

    let mut out = [0u8; 16];
    for (index, word) in [h1, h2, h3, h4].iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// xxHash32（小端读取，标准素数与终结混合）。
#[must_use]
pub fn xxh32(data: &[u8], seed: u32) -> u32 {
    const PRIME1: u32 = 0x9E37_79B1;
    const PRIME2: u32 = 0x85EB_CA77;
    const PRIME3: u32 = 0xC2B2_AE3D;
    const PRIME4: u32 = 0x27D4_EB2F;
    const PRIME5: u32 = 0x1656_67B1;

    let read_u32 = |offset: usize| -> u32 {
        u32::from(data[offset])
            | u32::from(data[offset + 1]) << 8
            | u32::from(data[offset + 2]) << 16
            | u32::from(data[offset + 3]) << 24
    };

    let mut position = 0usize;
    let digest = if data.len() >= 16 {
        let mut accs = [
            seed.wrapping_add(PRIME1).wrapping_add(PRIME2),
            seed.wrapping_add(PRIME2),
            seed,
            seed.wrapping_sub(PRIME1),
        ];
        let end = data.len() - 16;
        while position <= end {
            for acc in &mut accs {
                let word = read_u32(position);
                position += 4;
                *acc = acc
                    .wrapping_add(word.wrapping_mul(PRIME2))
                    .rotate_left(13)
                    .wrapping_mul(PRIME1);
            }
        }
        accs[0]
            .rotate_left(1)
            .wrapping_add(accs[1].rotate_left(7))
            .wrapping_add(accs[2].rotate_left(12))
            .wrapping_add(accs[3].rotate_left(18))
    } else {
        seed.wrapping_add(PRIME5)
    };

    let mut digest = digest.wrapping_add(data.len() as u32);
    while position + 4 <= data.len() {
        digest = digest
            .wrapping_add(read_u32(position).wrapping_mul(PRIME3))
            .rotate_left(17)
            .wrapping_mul(PRIME4);
        position += 4;
    }
    while position < data.len() {
        digest = digest
            .wrapping_add(u32::from(data[position]).wrapping_mul(PRIME5))
            .rotate_left(11)
            .wrapping_mul(PRIME1);
        position += 1;
    }
    digest ^= digest >> 15;
    digest = digest.wrapping_mul(PRIME2);
    digest ^= digest >> 13;
    digest = digest.wrapping_mul(PRIME3);
    digest ^= digest >> 16;
    digest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_known_vectors() {
        assert_eq!(md5(b"").to_vec(), hex("d41d8cd98f00b204e9800998ecf8427e"));
        assert_eq!(
            md5(b"abc").to_vec(),
            hex("900150983cd24fb0d6963f7d28e17f72")
        );
    }

    #[test]
    fn md5_two_matches_concatenation() {
        for (first, second) in [
            ("", ""),
            ("api", ""),
            ("", "body"),
            (
                "/api/sns/web/v1/search/notes",
                r#"{"keyword":"咖啡","page":1}"#,
            ),
        ] {
            let concatenated = format!("{first}{second}");
            assert_eq!(
                md5_two(first.as_bytes(), second.as_bytes()),
                md5(concatenated.as_bytes()),
                "first={first:?} second={second:?}"
            );
        }
    }

    #[test]
    fn xxh32_known_values() {
        // 空输入、种子 0 的规范值；与 xhshow 实测一致
        assert_eq!(xxh32(b"", 0), 0x02CC_5D05);
    }

    #[test]
    fn sha1_known_vectors() {
        assert_eq!(
            sha1(b"").to_vec(),
            hex("da39a3ee5e6b4b0d3255bfef95601890afd80709")
        );
        assert_eq!(
            sha1(b"abc").to_vec(),
            hex("a9993e364706816aba3e25717850c26c9cd0d89d")
        );
    }

    #[test]
    fn crc32_variant_is_pure_function() {
        // 空串：c 保持 -1，结尾 (-1 ^ -1 ^ a) 等于多项式本身，按有符号 32 位解释
        assert_eq!(crc32_variant(""), 0xedb8_8320u32 as i32);
        // 多次调用结果稳定，且不同输入结果不同
        assert_eq!(crc32_variant("null"), crc32_variant("null"));
        assert_ne!(crc32_variant("null"), crc32_variant("nul"));
    }

    #[test]
    fn dsf_handles_every_length_without_panicking() {
        for len in [0usize, 1, 7, 8, 9, 15, 16, 24, 100] {
            let data: Vec<u8> = (0..len).map(|index| (index * 37 + 11) as u8).collect();
            let first = dsf(&data);
            assert_eq!(first, dsf(&data), "len={len} 应当稳定");
            assert_ne!(first, [0u8; 16], "len={len} 不应全零");
        }
    }

    fn hex(text: &str) -> Vec<u8> {
        text.as_bytes()
            .chunks(2)
            .map(|pair| {
                u8::from_str_radix(std::str::from_utf8(pair).expect("hex"), 16).expect("hex")
            })
            .collect()
    }
}
