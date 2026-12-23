//! 小红书 Web 签名算法的纯 Rust 实现。
//!
//! 模块划分与产物一一对应：
//!
//! | 模块 | 产物 |
//! |---|---|
//! | [`encoding`] | 自定义字母表的 Base64 / Base58 |
//! | [`hash`] | MD5、SHA-1、CRC 变体、四通道 ARX 哈希 |
//! | [`mns`] | MNS 三档签名（`mns0101_` / `mns0201_` / `mns0301_`） |
//! | [`xs`] | `x-s` 信封与 webSsk 扩展字段 |
//! | [`xs_common`] | `x-s-common` |
//! | [`b1`] | `b1` 环境快照 |
//! | [`ids`] | `a1`、`webId`、trace id、搜索 id、`xy-direction` |
//! | [`ssk`] | 账号 SSK 握手（X25519 + AES-256-GCM） |
//! | [`profile`] | `profileData` 设备档案 |
//! | [`rap`] | `x-rap-param` 风控指纹（移植自 xhshow，MIT） |
//!
//! 所有函数都是确定性变换：时间、随机量、会话计数一律由调用方显式传入。

// 这些算法逐位复现参考实现的 32 位运算语义，整数强转时的截断、回绕与符号变化
// 都是有意为之；正确性由 tests/kat.rs 的已知答案测试兜底，不逐行散落标注。
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

pub mod b1;
pub mod creator;
pub mod encoding;
pub mod hash;
pub mod ids;
pub mod mns;
pub mod profile;
pub mod rap;
pub mod ssk;
pub mod xs;
pub mod xs_common;

pub use mns::{DsSig, MnsInput, Tier};
pub use xs::{EncSsk, SignFullInput, SignFullOutput, WebSsk, XsOptions, sign_full};
pub use xs_common::{XsCommonOptions, xs_common};
