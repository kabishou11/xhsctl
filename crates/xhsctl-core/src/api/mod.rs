//! 接口域客户端：登录链、业务读写等。
//!
//! 按上游的六个接口域分子模块（`docs/spec/06`–`09`）。

pub mod pc_auth;
pub mod pc_login;

pub use pc_auth::{AuthError, LoginSource, PcAuth, PcAuthInput};
pub use pc_login::{PcLoginClient, PcLoginError, WebsectigaRuntime};
