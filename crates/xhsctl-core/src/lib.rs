//! `xhsctl-core` 是 xhsctl 的核心库。
//!
//! 这里承载小红书 Web 协议的纯 Rust 实现：签名、会话状态机、
//! 各接口域（PC、创作者、直播、私信、蒲公英、千帆）、本地存储、限流与错误。
//! 版本常量外置在 [`profile`]，平台更新时改配置不改编译。
//!
//! 模块随里程碑逐步落地：签名层 [`sign`]、HTTP 线上形态 [`http`]、
//! 会话状态机 [`session`]、签名请求参数装配 [`params`]、登录链 [`api`]、
//! 限流与退避 [`policy`]、错误与退出码 [`error`]、JS 运行时 [`vm`]、会话存储 [`store`]、
//! 指标库 [`db`]、响应模型辅助 [`model`]、媒体下载 [`download`]。

pub mod analytics;
pub mod api;
pub mod calendar;
pub mod creator_analytics;
pub mod db;
pub mod download;
pub mod error;
pub mod http;
pub mod model;
pub mod params;
pub mod policy;
pub mod profile;
pub mod publish_check;
pub mod session;
pub mod sign;
pub mod store;
pub mod vm;
pub mod xlsx;
