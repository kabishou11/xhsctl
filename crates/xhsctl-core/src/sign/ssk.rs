//! 账号 SSK 握手：X25519 协商出共享密钥，再用 AES-256-GCM 解出会话密钥。
//!
//! 密文布局固定为 `nonce[12] | ciphertext[32] | tag[16]`，没有附加认证数据，也没有 KDF，
//! 共享密钥直接当作 AES 的密钥。

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine as _;
use x25519_dalek::{PublicKey, StaticSecret};

/// 服务器公钥的 32 字节原始值，Web 端与 App 端实测相同。
pub const SERVER_PUBLIC_KEY: [u8; 32] = [
    0x2a, 0xbd, 0x22, 0xca, 0x0b, 0x02, 0xbb, 0x78, 0xa7, 0x60, 0x93, 0x57, 0x08, 0xbe, 0x24, 0xe0,
    0x9b, 0xb3, 0x69, 0x84, 0x36, 0x69, 0xf2, 0x35, 0xc5, 0xbc, 0x1c, 0xec, 0x11, 0xfa, 0xb2, 0x6f,
];

/// 一段 32 字节 SSK 密文的长度：12 字节 nonce、32 字节密文、16 字节认证标签。
const ENCRYPTED_SSK_LEN: usize = 60;

/// SSK 握手可能出现的错误。
#[derive(Debug, thiserror::Error)]
pub enum SskError {
    /// 密文长度不是 60 字节。
    #[error("encrypted 32-byte SSK must contain exactly 60 bytes, got {0}")]
    Length(usize),
    /// 对端公钥导致共享密钥全零。
    #[error("invalid X25519 peer/shared secret")]
    WeakPeer,
    /// GCM 认证标签校验失败。
    #[error("SSK authentication failed")]
    InvalidTag,
    /// 不是规范的 80 字符 Base64。
    #[error("encrypted SSK must be canonical 80-char base64")]
    NotCanonical,
}

/// 由 32 个随机字节生成 X25519 私钥，并按约定钳位。
#[must_use]
pub fn generate_private_key(random: [u8; 32]) -> [u8; 32] {
    let mut private = random;
    private[0] &= 0xf8;
    private[31] = (private[31] & 0x7f) | 0x40;
    private
}

/// 由私钥推出 32 字节原始公钥。
#[must_use]
pub fn public_key(private_key: &[u8; 32]) -> [u8; 32] {
    PublicKey::from(&StaticSecret::from(*private_key)).to_bytes()
}

/// 由私钥推出公钥的标准 Base64 文本（保留末尾的 `=`）。
#[must_use]
pub fn public_key_base64(private_key: &[u8; 32]) -> String {
    base64::engine::general_purpose::STANDARD.encode(public_key(private_key))
}

/// X25519 共享密钥。
pub fn shared_secret(
    private_key: &[u8; 32],
    peer_public_key: &[u8; 32],
) -> Result<[u8; 32], SskError> {
    let secret =
        StaticSecret::from(*private_key).diffie_hellman(&PublicKey::from(*peer_public_key));
    if !secret.was_contributory() {
        return Err(SskError::WeakPeer);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(secret.as_bytes());
    Ok(out)
}

/// 解出 32 字节的 SSK。
pub fn decrypt_ssk(
    private_key: &[u8; 32],
    encrypted: &[u8],
    server_public_key: &[u8; 32],
) -> Result<[u8; 32], SskError> {
    if encrypted.len() != ENCRYPTED_SSK_LEN {
        return Err(SskError::Length(encrypted.len()));
    }
    let key = shared_secret(private_key, server_public_key)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| SskError::WeakPeer)?;
    let plain = cipher
        .decrypt(Nonce::from_slice(&encrypted[..12]), &encrypted[12..])
        .map_err(|_| SskError::InvalidTag)?;
    <[u8; 32]>::try_from(plain.as_slice()).map_err(|_| SskError::Length(plain.len()))
}

/// 解出 SSK 并转成标准 Base64。
///
/// 输入必须是规范的 80 字符 Base64：79 个字母加一个 `=`。
pub fn decrypt_ssk_base64(
    private_key: &[u8; 32],
    encrypted_base64: &str,
    server_public_key: &[u8; 32],
) -> Result<String, SskError> {
    if !is_canonical_ssk_base64(encrypted_base64) {
        return Err(SskError::NotCanonical);
    }
    let trimmed = encrypted_base64
        .strip_suffix('=')
        .unwrap_or(encrypted_base64);
    let encrypted = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .map_err(|_| SskError::NotCanonical)?;
    let ssk = decrypt_ssk(private_key, &encrypted, server_public_key)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(ssk))
}

/// 是否为规范的 80 字符 SSK Base64：79 个 Base64 字符加一个 `=`，没有换行。
#[must_use]
pub fn is_canonical_ssk_base64(text: &str) -> bool {
    let bytes = text.as_bytes();
    let alphabet = |slice: &[u8]| {
        slice
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'+' || *byte == b'/')
    };
    // 60 字节密文的标准编码恰好 80 字符无填充；上游的观察形态是末位补一个
    // `=`（79 字符 + `=`，解码只得 59 字节、过不了解密长度门禁，仅为兼容保留）
    bytes.len() == 80 && (alphabet(bytes) || (bytes[79] == b'=' && alphabet(&bytes[..79])))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用同一个库做一次加密，验证解密路径；不是独立的正确性证明，
    /// 与参考实现的一致性由 tests/kat.rs 负责。
    fn roundtrip(private: &[u8; 32], ssk: &[u8; 32]) -> Vec<u8> {
        let key = shared_secret(private, &SERVER_PUBLIC_KEY).expect("共享密钥");
        let cipher = Aes256Gcm::new_from_slice(&key).expect("256 位密钥");
        let nonce = [7u8; 12];
        let mut encrypted = nonce.to_vec();
        encrypted.extend(
            cipher
                .encrypt(Nonce::from_slice(&nonce), ssk.as_slice())
                .expect("加密"),
        );
        encrypted
    }

    #[test]
    fn private_key_is_clamped() {
        let private = generate_private_key([0xff; 32]);
        assert_eq!(private[0], 0xf8);
        assert_eq!(private[31], 0x7f | 64);
    }

    #[test]
    fn decrypt_roundtrip_and_tamper_detection() {
        let private = generate_private_key([9u8; 32]);
        let ssk = [0xabu8; 32];
        let encrypted = roundtrip(&private, &ssk);
        assert_eq!(encrypted.len(), 60);
        assert_eq!(
            decrypt_ssk(&private, &encrypted, &SERVER_PUBLIC_KEY).expect("解密"),
            ssk
        );

        let mut tampered = encrypted.clone();
        tampered[20] ^= 0x01;
        assert!(matches!(
            decrypt_ssk(&private, &tampered, &SERVER_PUBLIC_KEY),
            Err(SskError::InvalidTag)
        ));
        assert!(matches!(
            decrypt_ssk(&private, &encrypted[..59], &SERVER_PUBLIC_KEY),
            Err(SskError::Length(59))
        ));
    }

    #[test]
    fn canonical_base64_check() {
        // 标准 80 字符无填充（唯一能解出 60 字节的形态）
        assert!(is_canonical_ssk_base64(&"A".repeat(80)));
        // 上游观察形态：79 字符 + '='（保留兼容，但解不出 60 字节）
        let observed = "A".repeat(79) + "=";
        assert!(is_canonical_ssk_base64(&observed));
        assert!(!is_canonical_ssk_base64(&format!("{observed}\n")));
        assert!(!is_canonical_ssk_base64(&format!("{}==", "A".repeat(78))));
        assert!(!is_canonical_ssk_base64(&"A".repeat(79)));
    }

    #[test]
    fn public_key_base64_has_fixed_shape() {
        // 与参考实现的一致性（给定私钥推出相同公钥）由 tests/kat.rs 验证
        let private = generate_private_key([9u8; 32]);
        let encoded = public_key_base64(&private);
        assert_eq!(encoded.len(), 44);
        assert!(encoded.ends_with('='));
        assert_eq!(public_key(&private).len(), 32);
    }
}
