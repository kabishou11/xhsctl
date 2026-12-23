//! `x-rap-param`：风控指纹请求头。
//!
//! 生成链：TLV 明文（前 16 字节明文、其余与混淆字节异或）→ gzip（OS 字节改 3）→
//! 与 16 字节密钥循环异或 → 自定义 S-box 的分组密码按 16 字节 ECB 加密 →
//! 加上会话密钥块与长度尾 → 前置头部 → 标准 Base64。
//!
//! 实现移植自 xhshow（MIT License, © 2024 Cloxl），密钥流与 S-box 同上游；
//! 向量由 `spikes/sign/gen_rap_vectors.py` 产出。

use std::io::Write as _;

use base64::Engine as _;
use serde_json::Value;

use crate::sign::hash::xxh32;

/// 协议版本号（xhshow 的 `XRAP_SDK_VERSION`）。
pub const XRAP_SDK_VERSION: u32 = 10300;

/// 随机 ASCII（会话密钥、加密密钥、盐）的字符表。
pub const ASCII_CHARSET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// 预展开的轮密钥，共 10 组。
const ROUND_KEYS: [[u32; 4]; 10] = [
    [0x6B71_4931, 0x4454_6377, 0x4B58_3930, 0x5A74_4179],
    [0x8931_4C98, 0xCD65_2FEF, 0x863D_16DF, 0xDC49_57A6],
    [0xC205_330C, 0x0F60_1CE3, 0x895D_0A3C, 0x5514_5D9A],
    [0xD205_006E, 0xDD65_1C8D, 0x5438_16B1, 0x012C_4B2B],
    [0x770C_2B6F, 0xAA69_37E2, 0xFE51_2153, 0xFF7D_6A78],
    [0x7866_FBF4, 0xD20F_CC16, 0x2C5E_ED45, 0xD323_873D],
    [0x90E9_C67E, 0x42E6_0A68, 0x6EB8_E72D, 0xBD9B_6010],
    [0xE9C5_2BEE, 0xAB23_2186, 0xC59B_C6AB, 0x7800_A6BB],
    [0x13BA_9A3E, 0xB899_BBB8, 0x7D02_7D13, 0x0502_DBA8],
    [0x5061_3270, 0xE8F8_89C8, 0x95FA_F4DB, 0x90F8_2F73],
];

/// 末轮密钥，以字节形式参与输出。
const LAST_ROUND_KEY_BYTES: [u8; 16] = [
    0xF3, 0x96, 0xB4, 0x4F, 0x1B, 0x6E, 0x3D, 0x87, 0x8E, 0x94, 0xC9, 0x5C, 0x1E, 0x6C, 0xE6, 0x2F,
];

/// 非线性替换表。
const SBOX: [u8; 256] = [
    0x7A, 0x01, 0x58, 0xE0, 0x50, 0x4E, 0x02, 0x79, 0x1D, 0x4B, 0x53, 0xDA, 0x6B, 0x48, 0xD4, 0x52,
    0xED, 0x77, 0x12, 0x21, 0x14, 0x15, 0xEC, 0x10, 0x18, 0xE5, 0xB9, 0xF1, 0x0C, 0x08, 0xFC, 0x7D,
    0xF9, 0xCD, 0xB5, 0xC8, 0xE6, 0x37, 0x26, 0x87, 0x56, 0xBA, 0xB8, 0x2B, 0xAD, 0xF0, 0x68, 0xF7,
    0x8B, 0x8D, 0xD3, 0x5E, 0x36, 0x4D, 0x2E, 0x92, 0x31, 0x82, 0xF2, 0x29, 0x70, 0x3D, 0x2D, 0xD7,
    0xB6, 0x40, 0xB2, 0x43, 0x44, 0x80, 0x78, 0xD2, 0x0D, 0x49, 0x4A, 0x09, 0x63, 0x6C, 0x07, 0x3A,
    0x9E, 0xD5, 0x06, 0xC6, 0xE1, 0x62, 0xF4, 0x34, 0x24, 0x59, 0xA9, 0x57, 0x2A, 0x00, 0x3E, 0x17,
    0x2C, 0x0A, 0x1A, 0x42, 0xFA, 0x93, 0xBE, 0xDC, 0xF5, 0xB3, 0x6A, 0x13, 0xE8, 0x03, 0xC7, 0x97,
    0xBB, 0x73, 0x76, 0x86, 0xE3, 0x46, 0x72, 0x47, 0xD0, 0x05, 0x4C, 0x38, 0x7C, 0x1F, 0x81, 0xAB,
    0x75, 0x51, 0xEB, 0xF3, 0x32, 0x74, 0x11, 0x8F, 0x84, 0x89, 0x9C, 0x71, 0x22, 0x7E, 0x9D, 0xCF,
    0x3F, 0x91, 0x69, 0x65, 0x3C, 0x6D, 0x96, 0xA2, 0x98, 0x99, 0x33, 0x39, 0x9A, 0xCA, 0xC3, 0x9F,
    0xA0, 0xBC, 0xE4, 0xA3, 0xA4, 0x54, 0x7F, 0xA7, 0xA8, 0x04, 0x6F, 0x5D, 0xAC, 0xB7, 0x27, 0xAF,
    0xB0, 0x28, 0x41, 0xAE, 0xB4, 0x6E, 0x0B, 0x1B, 0xDF, 0x8E, 0x30, 0xB1, 0xFE, 0x90, 0x61, 0x60,
    0xC0, 0xCB, 0x5C, 0x0E, 0xEF, 0x16, 0x83, 0xEA, 0x20, 0xE9, 0xC9, 0x55, 0xC4, 0x45, 0x85, 0xCC,
    0x1E, 0xAA, 0x67, 0x8A, 0x7B, 0x35, 0xD6, 0x19, 0xD8, 0xD9, 0xC2, 0xDB, 0x94, 0xDD, 0x1C, 0xDE,
    0xA6, 0xFF, 0xF8, 0xBF, 0x5B, 0x5A, 0x0F, 0xE7, 0xC1, 0xBD, 0xD1, 0x66, 0xC5, 0x25, 0xEE, 0x8C,
    0xE2, 0x5F, 0x88, 0xA1, 0x3B, 0xA5, 0xF6, 0xCE, 0x95, 0x2F, 0x64, 0x23, 0xFB, 0xFD, 0x4F, 0x9B,
];

/// 默认交互轨迹快照。
pub const DEFAULT_INTERACTION_TRACE: &[u8] = &[
    0x00, 0x02, 0x00, 0x02, 0x00, 0x00, 0x47, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0xff, 0xd9,
    0xff, 0xa8, 0x00, 0x5c, 0x23, 0xff, 0xf1, 0xff, 0xff, 0x00, 0x15, 0x01, 0xff, 0x90, 0xff, 0xf9,
    0x00, 0x00, 0x22, 0xff, 0xf2, 0xff, 0xff, 0x00, 0x15, 0x01, 0xff, 0xb8, 0x00, 0x77, 0x00, 0x61,
    0xa5, 0xff, 0xe3, 0xff, 0xff, 0x00, 0x2a, 0x01, 0xff, 0xfc, 0xff, 0xe7, 0x00, 0x00, 0xf0, 0xff,
    0xe4, 0xff, 0xff, 0x00, 0x2a, 0x01, 0xff, 0xd3, 0x00, 0x00, 0x00, 0x3e, 0x01, 0xff, 0xd4, 0x00,
    0x00, 0x00, 0x3e, 0x01, 0xff, 0xc8, 0xff, 0xff, 0x00, 0x53, 0x01, 0xff, 0xbd, 0xff, 0xfa, 0x00,
    0x69, 0x01, 0xff, 0xbe, 0xff, 0xfb, 0x00, 0x69, 0x01, 0xff, 0xb1, 0xff, 0xf4, 0x00, 0x7d, 0x01,
    0xff, 0xa6, 0xff, 0xee, 0x00, 0x93, 0x01, 0xff, 0xa8, 0xff, 0xef, 0x00, 0x93, 0x01, 0xff, 0x9e,
    0xff, 0xe9, 0x00, 0xa8, 0x01, 0xff, 0x96, 0xff, 0xe6, 0x00, 0xbe, 0x01, 0xff, 0x97, 0xff, 0xe6,
    0x00, 0xbe, 0x01, 0xff, 0x93, 0xff, 0xe5, 0x00, 0xd3, 0x01, 0xff, 0x92, 0xff, 0xe5, 0x00, 0xea,
    0x01, 0xff, 0x92, 0xff, 0xe4, 0x01, 0x05, 0x01, 0xff, 0x92, 0xff, 0xe3, 0x01, 0x1b, 0x01, 0xff,
    0x92, 0xff, 0xe4, 0x02, 0xd1, 0x01, 0xff, 0x93, 0xff, 0xe5, 0x02, 0xf2, 0x01, 0xff, 0x94, 0xff,
    0xe6, 0x04, 0x05, 0x01,
];

/// 默认环境快照。
pub const DEFAULT_ENVIRONMENT_SNAPSHOT: &[u8] = &[
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xfe, 0xff, 0xff,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x39, 0x00, 0x01, 0xff, 0xff, 0x00, 0xbc, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x6e, 0x00, 0x02, 0x00, 0x01, 0x01, 0x34, 0x00, 0x00, 0x00, 0x00, 0x01, 0x2f,
    0x00, 0x00, 0x00, 0x02, 0x01, 0x1a, 0x00, 0x00, 0x00, 0x00, 0x01, 0x61, 0x00, 0x00, 0x00, 0x00,
    0x01, 0x9f, 0x00, 0x00, 0x00, 0x00, 0x02, 0x47, 0x00, 0x00, 0x00, 0x00, 0x02, 0x79, 0x00, 0x00,
    0x00, 0x00, 0x02, 0xb1,
];

/// GF(2^8) 乘 2。
const fn gf_double(x: u8) -> u8 {
    let doubled = (x as u16) << 1;
    if doubled & 0x100 != 0 {
        (doubled as u8) ^ 0x1B
    } else {
        doubled as u8
    }
}

/// 由 S-box 预生成的四张移位查找表。
struct LookupTables {
    col0: [u32; 256],
    col1: [u32; 256],
    col2: [u32; 256],
    col3: [u32; 256],
}

static LUTS: std::sync::LazyLock<LookupTables> = std::sync::LazyLock::new(|| {
    let mut tables = LookupTables {
        col0: [0; 256],
        col1: [0; 256],
        col2: [0; 256],
        col3: [0; 256],
    };
    for (index, &s) in SBOX.iter().enumerate() {
        let a = u32::from(gf_double(s));
        let d = u32::from(gf_double(s) ^ s);
        let s = u32::from(s);
        tables.col0[index] = (a << 24) | (s << 16) | (s << 8) | d;
        tables.col1[index] = (d << 24) | (a << 16) | (s << 8) | s;
        tables.col2[index] = (s << 24) | (d << 16) | (a << 8) | s;
        tables.col3[index] = (s << 24) | (s << 16) | (d << 8) | a;
    }
    tables
});

fn read_u32_be(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(data[offset..offset + 4].try_into().expect("4 字节"))
}

/// 加密单个 16 字节块，不足处在右侧补零。
#[must_use]
pub fn encrypt_block16(block: &[u8]) -> [u8; 16] {
    let mut padded = [0u8; 16];
    let length = block.len().min(16);
    padded[..length].copy_from_slice(&block[..length]);

    let mut state = [
        read_u32_be(&padded, 0) ^ ROUND_KEYS[0][0],
        read_u32_be(&padded, 4) ^ ROUND_KEYS[0][1],
        read_u32_be(&padded, 8) ^ ROUND_KEYS[0][2],
        read_u32_be(&padded, 12) ^ ROUND_KEYS[0][3],
    ];
    for rk in ROUND_KEYS.iter().skip(1) {
        let rk = *rk;
        let [s0, s1, s2, s3] = state;
        state = [
            LUTS.col0[usize::from((s0 >> 24) as u8)]
                ^ LUTS.col1[usize::from((s1 >> 16) as u8)]
                ^ LUTS.col2[usize::from((s2 >> 8) as u8)]
                ^ LUTS.col3[usize::from(s3 as u8)]
                ^ rk[0],
            LUTS.col0[usize::from((s1 >> 24) as u8)]
                ^ LUTS.col1[usize::from((s2 >> 16) as u8)]
                ^ LUTS.col2[usize::from((s3 >> 8) as u8)]
                ^ LUTS.col3[usize::from(s0 as u8)]
                ^ rk[1],
            LUTS.col0[usize::from((s2 >> 24) as u8)]
                ^ LUTS.col1[usize::from((s3 >> 16) as u8)]
                ^ LUTS.col2[usize::from((s0 >> 8) as u8)]
                ^ LUTS.col3[usize::from(s1 as u8)]
                ^ rk[2],
            LUTS.col0[usize::from((s3 >> 24) as u8)]
                ^ LUTS.col1[usize::from((s0 >> 16) as u8)]
                ^ LUTS.col2[usize::from((s1 >> 8) as u8)]
                ^ LUTS.col3[usize::from(s2 as u8)]
                ^ rk[3],
        ];
    }

    let mut out = [0u8; 16];
    for row in 0..4 {
        for col in 0..4 {
            let byte = (state[(row + col) & 3] >> (24 - 8 * col)) as u8;
            out[4 * row + col] = SBOX[usize::from(byte)] ^ LAST_ROUND_KEY_BYTES[4 * row + col];
        }
    }
    out
}

/// 按 16 字节块做 ECB 加密，末块右侧补零。
#[must_use]
pub fn encrypt_blocks(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len().div_ceil(16) * 16);
    for block in data.chunks(16) {
        out.extend_from_slice(&encrypt_block16(block));
    }
    out
}

/// 加密 16 字节会话密钥并附上其长度。
#[must_use]
pub fn encrypt_session_key(key: &[u8; 16]) -> Vec<u8> {
    let mut out = encrypt_block16(key).to_vec();
    out.extend_from_slice(&16u32.to_be_bytes());
    out
}

fn field_byte(out: &mut Vec<u8>, tag: u16) {
    out.extend_from_slice(&tag.to_be_bytes());
    out.push(0);
}

fn field_u32(out: &mut Vec<u8>, tag: u16, value: u32) {
    out.extend_from_slice(&tag.to_be_bytes());
    out.extend_from_slice(&value.to_be_bytes());
}

fn field_u64(out: &mut Vec<u8>, tag: u16, value: u64) {
    out.extend_from_slice(&tag.to_be_bytes());
    out.extend_from_slice(&value.to_be_bytes());
}

fn field_blob(out: &mut Vec<u8>, tag: u16, data: &[u8]) {
    out.extend_from_slice(&tag.to_be_bytes());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
}

/// `x-rap-param` 的全部注入量。产品层负责生成随机部分，保证本模块确定性。
#[derive(Debug, Clone)]
pub struct RapInput<'a> {
    /// 接口路径（含 `//edith.xiaohongshu.com` 形式的前缀）。
    pub api: &'a str,
    /// 请求体：JSON 字符串或已序列化的对象。
    pub body: RapBody<'a>,
    /// 签名时间戳，毫秒。
    pub timestamp_ms: u64,
    /// 32 位随机数。
    pub nonce: u32,
    /// 混淆字节（1–255）。
    pub mask: u8,
    /// 16 字节会话密钥。
    pub inner_key: &'a [u8; 16],
    /// 16 字节加密密钥。
    pub aes_key: &'a [u8; 16],
    /// 盐（ASCII，长度不超过 255）。
    pub salt: &'a str,
    /// gzip 的 mtime（秒）。
    pub gzip_mtime: u32,
    /// 处理耗时字段。
    pub enc_time: u32,
    /// 协议版本。
    pub sdk_version: u32,
    /// 交互轨迹，缺省用 [`DEFAULT_INTERACTION_TRACE`]。
    pub interaction_trace: Option<&'a [u8]>,
    /// 环境快照，缺省用 [`DEFAULT_ENVIRONMENT_SNAPSHOT`]。
    pub environment_snapshot: Option<&'a [u8]>,
}

/// 请求体的两种形态。
#[derive(Debug, Clone, Copy)]
pub enum RapBody<'a> {
    /// 已经序列化好的 JSON 字符串或纯文本。
    Raw(&'a str),
    /// JSON 值，用紧凑形式序列化（键序保持、非 ASCII 不转义）。
    Json(&'a Value),
}

impl RapBody<'_> {
    fn as_str(&self) -> String {
        match self {
            RapBody::Raw(text) => (*text).to_owned(),
            RapBody::Json(value) => value.to_string(),
        }
    }
}

/// 组装 TLV 明文：前 16 字节明文，其余与 `mask` 异或。
#[must_use]
pub fn build_body_structure(input: &RapInput<'_>) -> Vec<u8> {
    let body_str = input.body.as_str();
    let hash_input = format!("{}{}", input.api, body_str);
    let key = input.inner_key;
    let ts = input.timestamp_ms;
    let trace = input.interaction_trace.unwrap_or(DEFAULT_INTERACTION_TRACE);
    let env = input
        .environment_snapshot
        .unwrap_or(DEFAULT_ENVIRONMENT_SNAPSHOT);

    let mut buf = Vec::with_capacity(560);
    field_u64(&mut buf, 1000, ts);
    field_u32(&mut buf, 1001, input.nonce);
    field_blob(&mut buf, 1002, key);
    field_u32(&mut buf, 1003, xxh32(hash_input.as_bytes(), 0));

    // 能力布尔位：1051–1065，随后 1070，再 1066–1069
    for tag in 1051..=1065 {
        field_byte(&mut buf, tag);
    }
    field_byte(&mut buf, 1070);
    for tag in 1066..=1069 {
        field_byte(&mut buf, tag);
    }
    field_u32(&mut buf, 1100, 0);
    for tag in 1071..=1073 {
        field_byte(&mut buf, tag);
    }

    field_u32(&mut buf, 1075, 0x564);
    field_u32(&mut buf, 1076, 0x2C);
    field_u64(&mut buf, 1077, ts.saturating_sub(0x434));
    field_blob(&mut buf, 1078, trace);

    field_u32(&mut buf, 1082, 0);
    field_u32(&mut buf, 1084, 0);
    field_u32(&mut buf, 1085, 0);
    field_u32(&mut buf, 1086, 100);
    field_u64(&mut buf, 1087, ts.saturating_sub(0x2D7));
    field_blob(&mut buf, 1088, env);

    field_u32(&mut buf, 1090, 0);
    field_u32(&mut buf, 1097, 0);
    field_u32(&mut buf, 1092, 0x566);
    field_u32(&mut buf, 1094, 0x519);
    field_u64(&mut buf, 1095, ts.saturating_sub(0x218C));
    field_u32(&mut buf, 1093, 0);
    field_byte(&mut buf, 1096);
    field_blob(&mut buf, 1091, &[0x00, 0x00, 0xff, 0xff]);
    for tag in 1151..=1156 {
        field_byte(&mut buf, tag);
    }

    for (index, byte) in buf.iter_mut().enumerate() {
        if index >= 16 {
            *byte ^= input.mask;
        }
    }
    buf
}

/// gzip 压缩并把 OS 字节改为浏览器运行时的 0x03。
#[must_use]
pub fn compress_body(raw: &[u8], mtime: u32, level: u32) -> Vec<u8> {
    let mut writer = flate2::GzBuilder::new()
        .mtime(mtime)
        .write(Vec::new(), flate2::Compression::new(level));
    writer.write_all(raw).expect("写入 Vec 不会失败");
    let mut out = writer.finish().expect("写入 Vec 不会失败");
    if out.len() >= 10 {
        out[9] = 0x03;
    }
    out
}

fn cyclic_xor(data: &[u8], key: &[u8; 16]) -> Vec<u8> {
    data.iter()
        .enumerate()
        .map(|(index, &byte)| byte ^ key[index % key.len()])
        .collect()
}

/// 打包最终信封并做标准 Base64。
#[must_use]
pub fn pack_envelope(
    compressed: &[u8],
    aes_key: &[u8; 16],
    salt: &str,
    enc_time: u32,
    protocol_version: u32,
) -> String {
    let xored = cyclic_xor(compressed, aes_key);
    let cipher_blocks = encrypt_blocks(&xored);
    let mut cipher_body = cipher_blocks;
    cipher_body.extend_from_slice(&(compressed.len() as u32).to_be_bytes());

    let mut content = salt.as_bytes().to_vec();
    content.extend_from_slice(&encrypt_session_key(aes_key));
    content.extend_from_slice(&cipher_body);
    let content_hash = xxh32(&content, 0);

    let mut out = vec![0x07, 0x24, 0x01, salt.len() as u8];
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&20u32.to_be_bytes());
    out.extend_from_slice(&(cipher_body.len() as u32).to_be_bytes());
    out.extend_from_slice(&content_hash.to_be_bytes());
    out.extend_from_slice(&protocol_version.to_be_bytes());
    out.extend_from_slice(&enc_time.to_be_bytes());
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(&content);
    base64::engine::general_purpose::STANDARD.encode(out)
}

/// 生成完整的 `x-rap-param`。
#[must_use]
pub fn x_rap_param(input: &RapInput<'_>) -> String {
    let raw = build_body_structure(input);
    let compressed = compress_body(&raw, input.gzip_mtime, 6);
    pack_envelope(
        &compressed,
        input.aes_key,
        input.salt,
        input.enc_time,
        input.sdk_version,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// xhshow `tests/test_xrap.py` 的公开已知对（MIT）。
    #[test]
    fn encrypt_block16_known_pair() {
        let plain = hex("68ea78695e744b016d7a53a43a246167");
        assert_eq!(
            encrypt_block16(&plain),
            hex("d827df1c42d55ec61c0aec7d534fd817")
        );
    }

    #[test]
    fn encrypt_session_key_known_pair() {
        let key = hex("776170696c61626b6d797634776c3436"); // b"wapilabkmyv4wl46"
        let expected: Vec<u8> = hex_vec("fac980a920308a95885597eb7b8b150a00000010");
        assert_eq!(encrypt_session_key(&key), expected);
    }

    #[test]
    fn block16_pads_short_input() {
        let mut padded = [0u8; 16];
        padded[..5].copy_from_slice(b"short");
        assert_eq!(encrypt_block16(b"short"), encrypt_block16(&padded));
    }

    fn hex_vec(text: &str) -> Vec<u8> {
        text.as_bytes()
            .chunks(2)
            .map(|pair| {
                u8::from_str_radix(std::str::from_utf8(pair).expect("hex"), 16).expect("hex")
            })
            .collect()
    }

    fn hex(text: &str) -> [u8; 16] {
        hex_vec(text).try_into().expect("16 字节")
    }
}

/// Creator 发布指纹模板的协议版本（`0x283d` = 10301）。
pub const CREATOR_RAP_VERSION: u32 = 10301;
/// RAP 使用的字母表（`ALPHABET36`，数字在前）。
pub const ALPHABET36: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

fn random_alphabet36(length: usize, seed: &[u8]) -> String {
    let mut out = String::with_capacity(length);
    for index in 0..length {
        let byte = seed[index % seed.len()];
        out.push(char::from(ALPHABET36[usize::from(byte) % 36]));
    }
    out
}

fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// 内嵌的 Creator 发布指纹模板（436 字节，`rap_fingerprint_creator.json` 的 `bodyUnmaskedHex`）。
#[must_use]
pub fn creator_rap_fingerprint_template() -> Vec<u8> {
    let text = include_str!("data/creator_rap_fingerprint.json");
    let value: Value = serde_json::from_str(text)
        .unwrap_or_else(|err| panic!("内嵌 Creator RAP 指纹模板损坏: {err}"));
    let hex_text = value["bodyUnmaskedHex"]
        .as_str()
        .unwrap_or_else(|| panic!("内嵌 Creator RAP 指纹模板缺少 bodyUnmaskedHex"));
    hex_text
        .as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).expect("hex"), 16).expect("hex"))
        .collect()
}

/// `load_creator_rap_fingerprint_hex`：校验 `03ea` Uuid 段并把 `[6..22]` 随机化为 16 个 alphabet36 字符。
///
/// # Errors
/// 模板前 6 字节不是 `03ea00000010` 时返回原文错误。
pub fn load_creator_rap_fingerprint_hex() -> Result<String, String> {
    let mut raw = creator_rap_fingerprint_template();
    if raw.len() < 22 || raw[..6] != [0x03, 0xea, 0x00, 0x00, 0x00, 0x10] {
        return Err("creator rap fingerprint template 03ea Uuid section not found".to_owned());
    }
    let mut seed = [0u8; 16];
    getrandom::fill(&mut seed).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
    for (slot, byte) in raw[6..22].iter_mut().zip(seed) {
        *slot = ALPHABET36[usize::from(byte) % 36];
    }
    Ok(hex_encode(&raw))
}

/// 指纹模板 RequestHash 槽所在的 URL 形态（无 scheme 时退回 `//edith.xiaohongshu.com`）。
fn rap_url_for_hash(api: &str) -> String {
    if api.starts_with("http://") || api.starts_with("https://") || api.starts_with("//") {
        api.to_owned()
    } else {
        format!("//edith.xiaohongshu.com{api}")
    }
}

/// 组装指纹模板版 RAP 载荷：16 字节头 + (指纹 ⊕ mask)。
///
/// 先定位模板中第一处 `03 eb` 槽位并覆写 `XXH32(url + body)`。
#[must_use]
pub fn rap_pure_payload(
    api: &str,
    data: &str,
    fingerprint: &[u8],
    timestamp_ms: u64,
    mask: u8,
) -> Vec<u8> {
    let mut fp = fingerprint.to_vec();
    if fp.len() >= 6 {
        let hash = xxh32(format!("{}{}", rap_url_for_hash(api), data).as_bytes(), 0).to_be_bytes();
        for index in 0..=fp.len() - 6 {
            if fp[index] == 0x03 && fp[index + 1] == 0xeb {
                fp[index + 2..index + 6].copy_from_slice(&hash);
                break;
            }
        }
    }
    let mut payload = Vec::with_capacity(16 + fp.len());
    payload.extend_from_slice(&[0x03, 0xe8]);
    payload.extend_from_slice(&timestamp_ms.to_be_bytes());
    payload.extend_from_slice(&[0x03, 0xe9]);
    payload.extend_from_slice(&xxh32(&[mask], 0).to_be_bytes());
    payload.extend(fp.iter().map(|byte| byte ^ mask));
    payload
}

/// 信封打包（`padded` 是补齐后的 gzip，`gzip_len` 是未补齐的 gzip 长度）。
#[must_use]
pub fn pack_envelope_padded(
    padded: &[u8],
    gzip_len: usize,
    xor_key: &[u8; 16],
    nonce: &str,
    enc_time: u32,
    protocol_version: u32,
) -> String {
    let xored = cyclic_xor(padded, xor_key);
    let cipher_blocks = encrypt_blocks(&xored);
    let mut cipher_body = cipher_blocks;
    cipher_body.extend_from_slice(&(gzip_len as u32).to_be_bytes());

    let mut content = nonce.as_bytes().to_vec();
    content.extend_from_slice(&encrypt_session_key(xor_key));
    content.extend_from_slice(&cipher_body);
    let content_hash = xxh32(&content, 0);

    let mut out = vec![0x07, 0x24, 0x01, nonce.len() as u8];
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&20u32.to_be_bytes());
    out.extend_from_slice(&(cipher_body.len() as u32).to_be_bytes());
    out.extend_from_slice(&content_hash.to_be_bytes());
    out.extend_from_slice(&protocol_version.to_be_bytes());
    out.extend_from_slice(&enc_time.to_be_bytes());
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(&content);
    base64::engine::general_purpose::STANDARD.encode(out)
}

/// 指纹模板版 RAP 的全部注入量（确定性入口）。
#[derive(Debug, Clone, Copy)]
pub struct RapPureInput<'a> {
    /// 接口路径或完整 URL。
    pub api: &'a str,
    /// 请求体文本。
    pub data: &'a str,
    /// 指纹模板原始字节（PC 219 B / Creator 436 B）。
    pub fingerprint: &'a [u8],
    /// 毫秒时间戳。
    pub timestamp_ms: u64,
    /// 混淆字节（alphabet36 ASCII）。
    pub mask: u8,
    /// 16 字节 XOR 密钥（alphabet36 ASCII）。
    pub xor_key: &'a [u8; 16],
    /// 信封 nonce（4–6 个 ASCII 字符）。
    pub nonce: &'a str,
    /// 显式填充字节（生产路径不传，随机 alphabet36 补齐到 16 的倍数）。
    pub pad: Option<&'a [u8]>,
    /// 信封 `bodyEncryTime`。
    pub enc_time: u32,
    /// 信封版本（Creator 为 10301）。
    pub protocol_version: u32,
}

/// 指纹模板版 RAP 生成（确定性：无随机源）。
#[must_use]
pub fn build_rap_pure_with(input: &RapPureInput<'_>) -> String {
    let payload = rap_pure_payload(
        input.api,
        input.data,
        input.fingerprint,
        input.timestamp_ms,
        input.mask,
    );
    let gzip = compress_body(&payload, 0, 6);
    let gzip_len = gzip.len();
    let padding = if let Some(pad) = input.pad {
        pad.to_vec()
    } else {
        let remainder = gzip_len % 16;
        let pad_len = if remainder == 0 { 16 } else { 16 - remainder };
        let mut seed = vec![0u8; pad_len];
        getrandom::fill(&mut seed).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
        seed.into_iter()
            .map(|byte| ALPHABET36[usize::from(byte) % 36])
            .collect()
    };
    let mut padded = gzip;
    padded.extend_from_slice(&padding);
    pack_envelope_padded(
        &padded,
        gzip_len,
        input.xor_key,
        input.nonce,
        input.enc_time,
        input.protocol_version,
    )
}

/// 指纹模板版 RAP 生成（随机源：mask / xorKey / nonce / pad / encTime）。
#[must_use]
pub fn build_rap_pure(api: &str, data: &str, fingerprint: &[u8]) -> String {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
    let mask = ALPHABET36[usize::from(seed[0]) % 36];
    let mut xor_key = [0u8; 16];
    for (index, slot) in xor_key.iter_mut().enumerate() {
        *slot = ALPHABET36[usize::from(seed[1 + index]) % 36];
    }
    let nonce_len = 4 + usize::from(seed[17]) / 86;
    let nonce = random_alphabet36(nonce_len, &seed[18..]);
    let timestamp_ms = u64::try_from(crate::session::now_ms()).unwrap_or(0);
    build_rap_pure_with(&RapPureInput {
        api,
        data,
        fingerprint,
        timestamp_ms,
        mask,
        xor_key: &xor_key,
        nonce: &nonce,
        pad: None,
        enc_time: 1 + u32::from(seed[24] % 8),
        protocol_version: CREATOR_RAP_VERSION,
    })
}

#[cfg(test)]
mod creator_rap_tests {
    use super::*;

    #[test]
    fn creator_template_shape_and_uuid_randomization() {
        let template = creator_rap_fingerprint_template();
        assert_eq!(template.len(), 436);
        assert_eq!(hex_encode(&template[..6]), "03ea00000010");
        let first = load_creator_rap_fingerprint_hex().expect("指纹");
        let second = load_creator_rap_fingerprint_hex().expect("指纹");
        assert_eq!(first.len(), 872);
        assert_ne!(first, second, "Uuid 段每次随机");
        let bytes: Vec<u8> = first
            .as_bytes()
            .chunks(2)
            .map(|pair| {
                u8::from_str_radix(std::str::from_utf8(pair).expect("hex"), 16).expect("hex")
            })
            .collect();
        assert!(
            bytes[6..22].iter().all(|byte| ALPHABET36.contains(byte)),
            "Uuid 段是 alphabet36 ASCII"
        );
    }

    /// 与上游 `rap.js` 的确定性对照（payload 明文逐字节一致；Envelope 结构一致）。
    #[test]
    fn payload_matches_upstream_node_vector() {
        let template = creator_rap_fingerprint_template();
        let payload = rap_pure_payload(
            "/web_api/sns/v2/note",
            r#"{"a":1}"#,
            &template,
            1_760_000_001_234,
            0x61,
        );
        assert_eq!(payload.len(), 452);
        let prefix: Vec<u8> = payload[..60].to_vec();
        assert_eq!(
            hex_encode(&prefix),
            "03e800000199c82cc4d203e9550d7456628b6161617159081357005757040b55100213581855628a52245f90657a61657d61657c61657f61657e6165"
        );
    }

    #[test]
    fn envelope_structure_and_enc_r_match_upstream() {
        let template = creator_rap_fingerprint_template();
        let out = build_rap_pure_with(&RapPureInput {
            api: "/web_api/sns/v2/note",
            data: r#"{"a":1}"#,
            fingerprint: &template,
            timestamp_ms: 1_760_000_001_234,
            mask: 0x61,
            xor_key: b"abcdefghijklmnop",
            nonce: "abcd",
            pad: Some(b"0123456789abcdef"),
            enc_time: 7,
            protocol_version: CREATOR_RAP_VERSION,
        });
        assert!(out.starts_with("ByQBBAAA"), "前缀: {}", &out[..12]);
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(out.as_bytes())
            .expect("base64");
        let gzip_len = {
            let mut len = [0u8; 4];
            len.copy_from_slice(&decoded[decoded.len() - 4..]);
            u32::from_be_bytes(len) as usize
        };
        // 固定 pad=16 字节；显式 pad 不负责对齐，分组密码对不足 16 字节补零。
        let body_len = decoded.len() - 60 - 4;
        assert_eq!(body_len % 16, 0);
        let unpadded = gzip_len + 16;
        assert_eq!(body_len, unpadded.div_ceil(16) * 16);
        assert!(body_len >= gzip_len);
        assert_eq!(
            hex_encode(&decoded[40..56]),
            "f78122a5061ab84cfe732cc27abe7d3f",
            "encR = AES(xorKey) 与上游一致"
        );
        assert_eq!(&decoded[36..40], b"abcd");
        assert_eq!(
            u32::from_be_bytes(decoded[20..24].try_into().expect("4")),
            0x283d
        );
        assert_eq!(
            u32::from_be_bytes(decoded[24..28].try_into().expect("4")),
            7
        );
        assert_eq!(decoded[28..36], [0u8; 8]);
        let mut chk = [0u8; 4];
        chk.copy_from_slice(&decoded[16..20]);
        assert_eq!(u32::from_be_bytes(chk), xxh32(&decoded[36..], 0));
        let body_len_field = u32::from_be_bytes(decoded[12..16].try_into().expect("4")) as usize;
        assert_eq!(body_len_field, body_len + 4);
    }

    #[test]
    fn build_rap_pure_is_random_and_well_formed() {
        let template = creator_rap_fingerprint_template();
        let first = build_rap_pure("/web_api/sns/v2/note", "{}", &template);
        let second = build_rap_pure("/web_api/sns/v2/note", "{}", &template);
        assert!(first.starts_with("ByQB"));
        assert_ne!(first, second);
    }
}
