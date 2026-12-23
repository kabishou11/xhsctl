//! 接口域客户端：登录链、业务读写等。
//!
//! 按上游的六个接口域分子模块（`docs/spec/06`–`09`）。

pub mod creator;
pub mod pc;
pub mod pc_auth;
pub mod pc_login;
pub mod pgy;
pub mod qf;

pub use creator::{CreatorApi, CreatorProfile, CreatorRequestOptions};
pub use pc::{
    ApiError, ApiResult, Collected, HomefeedParams, PcApi, RequestBody, SearchNoteParams,
    TrendingQueriesParams, fetch_note_video_url, no_water_img_url, parse_note_url,
};
pub use pc_auth::{AuthError, LoginSource, PcAuth, PcAuthInput};
pub use pc_login::{PcLoginClient, PcLoginError, WebsectigaRuntime};
pub use pgy::{CapturedPgyHeaders, PgyCategory, PgyClient};
pub use qf::QfClient;

/// 拉取 DS 锚点文档并提取 `getdss()` 值（GET `{security}/api/sec/v1/ds?appId=xhs-pc-web`，8 秒超时，无 Cookie）。
pub(crate) async fn fetch_dsl(
    http: &crate::http::client::WireClient,
    security_base: &str,
    user_agent: &str,
) -> Result<String, String> {
    use crate::http::client::{DS_TIMEOUT, WireRequest};

    let url = format!("{security_base}/api/sec/v1/ds?appId=xhs-pc-web");
    let request = WireRequest {
        method: "GET".to_owned(),
        url,
        headers: vec![
            ("user-agent".to_owned(), user_agent.to_owned()),
            ("referer".to_owned(), crate::http::PC_REFERER.to_owned()),
            ("accept".to_owned(), "*/*".to_owned()),
            (
                "accept-encoding".to_owned(),
                crate::http::ACCEPT_ENCODING.to_owned(),
            ),
        ],
        body: None,
        timeout: Some(DS_TIMEOUT),
    };
    let response = http
        .execute(&request)
        .await
        .map_err(|err| err.to_string())?;
    let text = String::from_utf8_lossy(&response.body).into_owned();
    pc_login::extract_getdss(&text).ok_or_else(|| "ds 响应未匹配 getdss() 模式".to_owned())
}
