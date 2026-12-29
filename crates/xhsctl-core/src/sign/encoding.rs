//! 自定义字母表的 Base64 / Base58 编码。
//!
//! 小红书的三套字母表互不相同，但位布局与标准 Base64 一致，填充用 `=`。

/// `x-s`、`x-s-common`、`b1` 共用的 64 字符字母表。
pub const ALPHABET_XS: &[u8; 64] =
    b"ZmserbBoHQtNP+wOcza/LpngG8yJq42KWYj0DSfdikx3VT16IlUAFM97hECvuRX5";
/// MNS `0201` / `0301` 档使用的 64 字符字母表。
pub const ALPHABET_MNS: &[u8; 64] =
    b"MfgqrsbcyzPQRStuvC7mn501HIJBo2DEFTKdeNOwxWXYZap89+/A4UVLhijkl63G";
/// MNS `0101` 档使用的 58 字符字母表。
pub const ALPHABET_MNS_0101: &[u8; 58] =
    b"NOPQRStuvwxWXYZabcyz012DEFTKLMdefghijkl4563GHIJBC7mnop89+/";

/// 标准 Base64 位布局，把结果直接追加到已有的 `String`（省去调用方再 `format!` 拼接前缀）。
pub fn custom_b64_into(bytes: &[u8], alphabet: &[u8; 64], out: &mut String) {
    out.reserve(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied();
        let c = chunk.get(2).copied();
        out.push(alphabet[usize::from(a >> 2)] as char);
        out.push(alphabet[usize::from(((a & 0x03) << 4) | (b.unwrap_or(0) >> 4))] as char);
        match b {
            Some(b) => {
                out.push(alphabet[usize::from(((b & 0x0f) << 2) | (c.unwrap_or(0) >> 6))] as char);
            }
            None => out.push('='),
        }
        match c {
            Some(c) => out.push(alphabet[usize::from(c & 0x3f)] as char),
            None => out.push('='),
        }
    }
}

/// 标准 Base64 位布局，字母表可替换，末尾用 `=` 补齐到 4 的倍数。
#[must_use]
pub fn custom_b64(bytes: &[u8], alphabet: &[u8; 64]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    custom_b64_into(bytes, alphabet, &mut out);
    out
}

/// 大端整数转 Base58：把字节串看成一个 256 进制的大数，按 `58^4` 批量短除。
///
/// 输入的前导零字节每个记为一个 `1`。
#[must_use]
pub fn custom_b58(bytes: &[u8], alphabet: &[u8; 58]) -> String {
    const BASE4: u64 = 58 * 58 * 58 * 58; // 11_316_496，乘以 256 远小于 u64::MAX

    let leading_zeros = bytes.iter().take_while(|&&byte| byte == 0).count();
    let tail = &bytes[leading_zeros..];
    if tail.is_empty() {
        return "1".repeat(leading_zeros);
    }

    // 用游标 `start` 代替 `drain(..)` 消除每轮 memmove；每轮除以 58^4 一次产出 4 位，
    // 把短除轮数压缩到原来的 1/4。
    let mut value = tail.to_vec();
    let mut start = 0usize;
    let mut digits: Vec<u8> = Vec::with_capacity(tail.len() * 138 / 100 + 4);
    while start < value.len() {
        let mut remainder: u64 = 0;
        for slot in &mut value[start..] {
            let current = (remainder << 8) | u64::from(*slot);
            *slot = u8::try_from(current / BASE4).unwrap_or(u8::MAX);
            remainder = current % BASE4;
        }
        while start < value.len() && value[start] == 0 {
            start += 1;
        }
        let mut rem = u32::try_from(remainder).unwrap_or(u32::MAX);
        if start < value.len() {
            // 商仍非零：低位组必须补满 4 位（含组内前导 0）
            for _ in 0..4 {
                digits.push(u8::try_from(rem % 58).unwrap_or(u8::MAX));
                rem /= 58;
            }
        } else {
            // 最后一组（最高位）：只输出非零有效位
            while rem > 0 {
                digits.push(u8::try_from(rem % 58).unwrap_or(u8::MAX));
                rem /= 58;
            }
        }
    }

    let mut out = String::with_capacity(leading_zeros + digits.len());
    out.extend(std::iter::repeat_n('1', leading_zeros));
    for &digit in digits.iter().rev() {
        out.push(alphabet[usize::from(digit)] as char);
    }
    out
}

/// 把 0–255 的字节串当作 Latin-1 字符串再做 UTF-8 编码。
///
/// 参考实现里 RC4 的输出先被当成“二进制字符串”，再用 UTF-8 落成字节，
/// 所以 0x80 及以上的每个字节都会变成两个字节。必须逐字节复现这个行为。
#[must_use]
pub fn latin1_as_utf8(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        if byte < 0x80 {
            out.push(byte);
        } else {
            out.push(0xc0 | (byte >> 6));
            out.push(0x80 | (byte & 0x3f));
        }
    }
    out
}

/// RC4，密钥与明文都是字节。
#[must_use]
pub fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut state = [0u8; 256];
    for (index, slot) in state.iter_mut().enumerate() {
        *slot = u8::try_from(index).unwrap_or(u8::MAX);
    }
    let mut j: u8 = 0;
    for index in 0..256 {
        j = j
            .wrapping_add(state[index])
            .wrapping_add(key[index % key.len()]);
        state.swap(index, usize::from(j));
    }

    let mut out = Vec::with_capacity(data.len());
    let (mut i, mut j) = (0u8, 0u8);
    for &byte in data {
        i = i.wrapping_add(1);
        j = j.wrapping_add(state[usize::from(i)]);
        state.swap(usize::from(i), usize::from(j));
        let stream = state[usize::from(state[usize::from(i)].wrapping_add(state[usize::from(j)]))];
        out.push(byte ^ stream);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_b64_matches_standard_layout() {
        // 用标准字母表对照 well-known 向量
        const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        assert_eq!(custom_b64(b"", STD), "");
        assert_eq!(custom_b64(b"f", STD), "Zg==");
        assert_eq!(custom_b64(b"fo", STD), "Zm8=");
        assert_eq!(custom_b64(b"foo", STD), "Zm9v");
        assert_eq!(custom_b64(b"foob", STD), "Zm9vYg==");
        assert_eq!(custom_b64(b"fooba", STD), "Zm9vYmE=");
        assert_eq!(custom_b64(b"foobar", STD), "Zm9vYmFy");
        // 0xff 需要用到字母表最后两位
        assert_eq!(custom_b64(&[0xff, 0xff, 0xff], STD), "////");
    }

    #[test]
    fn custom_b58_handles_leading_zeros_and_empty() {
        assert_eq!(custom_b58(&[], ALPHABET_MNS_0101), "");
        assert_eq!(custom_b58(&[0], ALPHABET_MNS_0101), "1");
        assert_eq!(custom_b58(&[0, 0], ALPHABET_MNS_0101), "11");
        // 单字节 1 → 字母表下标 1
        let one = custom_b58(&[1], ALPHABET_MNS_0101);
        assert_eq!(one.len(), 1);
        assert_eq!(one.as_bytes()[0], ALPHABET_MNS_0101[1]);
        assert_eq!(
            custom_b58(&[0, 0, 1], ALPHABET_MNS_0101),
            format!("11{one}")
        );
    }

    #[test]
    fn latin1_expands_high_bytes() {
        assert_eq!(latin1_as_utf8(&[0x00, 0x7f]), vec![0x00, 0x7f]);
        assert_eq!(latin1_as_utf8(&[0x80]), vec![0xc2, 0x80]);
        assert_eq!(latin1_as_utf8(&[0xff]), vec![0xc3, 0xbf]);
    }

    #[test]
    fn rc4_is_symmetric() {
        let key = b"xhswebmplfbt";
        let plain = b"hello, xhsctl";
        let cipher = rc4(key, plain);
        assert_ne!(cipher.as_slice(), plain);
        assert_eq!(rc4(key, &cipher), plain);
        // RFC 6229 风格的公开向量：Key/Plaintext 全零的首字节为 0xde
        assert_eq!(rc4(&[0; 16], &[0])[0], 0xde);
    }
}
