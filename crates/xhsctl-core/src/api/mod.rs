//! 接口域客户端：登录链、业务读写等。
//!
//! 按上游的六个接口域分子模块（`docs/spec/06`–`09`）。

pub mod creator;
pub mod creator_login;
pub mod im;
pub mod live;
pub mod pc;
pub mod pc_auth;
pub mod pc_login;
pub mod pgy;
pub mod push;
pub mod qf;
pub mod video;

pub use creator::{
    CreatorApi, CreatorProfile, CreatorRequestOptions, CreatorSignOptions, FileIdsResult,
    PostNoteInput, UploadMediaResult,
};
pub use creator_login::{
    CreatorLoginClient, CreatorLoginError, CreatorQrCode, CreatorQrStatus, CreatorSessionProbe,
    CreatorUserInfo,
};
pub use live::LiveApi;
pub use pc::{
    AggregateLimits, ApiError, ApiResult, Collected, HomefeedParams, MAX_ITEMS_LIMIT, PcApi,
    RequestBody, SearchNoteParams, SignFormat, TrendingQueriesParams, extract_first_url,
    fetch_note_video_url, is_short_link, no_water_img_url, parse_note_url, resolve_short_link,
};
pub use pc_auth::{AuthError, LoginSource, PcAuth, PcAuthInput};
pub use pc_login::{PcLoginClient, PcLoginError, WebsectigaRuntime};
pub use pgy::{CapturedPgyHeaders, PgyCategory, PgyClient};
pub use push::PushClient;
pub use qf::QfClient;

/// 取一个限流令牌并把 `(day, used)` 写回预算文件（PC / Creator / 蒲公英 / 千帆共用）。
pub(crate) async fn acquire_with_budget(
    limiter: &mut crate::policy::RateLimiter,
    budget: Option<&crate::store::BudgetStore>,
) -> Result<(), ApiError> {
    limiter
        .acquire()
        .await
        .map_err(|err| ApiError::RateLimited(err.to_string()))?;
    if let Some(store) = budget {
        store.persist(limiter);
    }
    Ok(())
}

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

/// 拉取 Creator 的 DS 文档并返回 `(getdss 锚点, 全文)`（GET `{security}/api/sec/v1/ds?appId=ugc`）。
pub(crate) async fn fetch_ds_bundle_document(
    http: &crate::http::client::WireClient,
    security_base: &str,
    app_id: &str,
    referer: &str,
    user_agent: &str,
) -> Result<(String, String), String> {
    use crate::http::client::{DS_TIMEOUT, WireRequest};

    let url = format!("{security_base}/api/sec/v1/ds?appId={app_id}");
    let request = WireRequest {
        method: "GET".to_owned(),
        url,
        headers: vec![
            ("user-agent".to_owned(), user_agent.to_owned()),
            ("referer".to_owned(), referer.to_owned()),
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
    if !(200..300).contains(&response.status) {
        return Err(format!("HTTP {}", response.status));
    }
    let text = String::from_utf8_lossy(&response.body).into_owned();
    let Some(dsl) = pc_login::extract_getdss(&text) else {
        return Err("ds response does not contain getdss()".to_owned());
    };
    if !text.contains("_dsf") && !text.contains("__$c") {
        return Err("ds response does not contain the DS runtime program".to_owned());
    }
    Ok((dsl, text))
}
