//! wreq 传输层：把线上形态层拼好的有序头按序发出去，收回响应与 Set-Cookie。
//!
//! 对应上游 `BrowserHttpClient`（`docs/spec/01-http-wire.md` §2.1/§2.2）：
//! TLS/HTTP2 指纹来自 Chrome 模拟档案，默认头一律关掉，请求头 100% 由调用方
//! （经 [`super::ordered_wire_headers`] 校验排序）控制；不跟随重定向、不用
//! 内建 Cookie 罐——Cookie 由 `HostCookieStore` 自管，Set-Cookie 原样交回。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use wreq::header::{HeaderMap, HeaderName, HeaderValue};
use wreq::redirect::Policy;
use wreq_util::{Emulation, Platform, Profile};

/// 业务请求默认超时（上游 `REQUEST_TIMEOUT = 15`）。
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// DS 拉取超时（上游 8s）。
pub const DS_TIMEOUT: Duration = Duration::from_secs(8);

/// TLS 模拟档案名 → wreq 档案。
///
/// `ClientProfile::tls_emulation` 的取值域是上游的模拟名（`chrome146` /
/// `chrome150`）；wreq-util rc.14 止于 Chrome149，`chrome150` 暂映射到最近的
/// 149，升级依赖后改回。
#[must_use]
pub fn emulation_profile(name: &str) -> Option<Profile> {
    match name {
        "chrome146" => Some(Profile::Chrome146),
        "chrome150" => Some(Profile::Chrome149),
        _ => None,
    }
}

/// 一次线上请求：头已按表排好序、已过契约校验。
#[derive(Debug, Clone)]
pub struct WireRequest {
    /// HTTP 方法（大写）。
    pub method: String,
    /// 完整 URL。
    pub url: String,
    /// 有序头列表。
    pub headers: Vec<(String, String)>,
    /// 请求体（JSON 业务体 / 上传字节）。
    pub body: Option<Vec<u8>>,
    /// 覆盖客户端默认超时。
    pub timeout: Option<Duration>,
}

/// 一次线上响应。
#[derive(Debug, Clone)]
pub struct WireResponse {
    /// 状态码。
    pub status: u16,
    /// 响应头（保持接收顺序，重名如 `set-cookie` 会出现多行）。
    pub headers: Vec<(String, String)>,
    /// 已解压的响应体。
    pub body: Vec<u8>,
    /// 最终 URL（跟随重定向后的落点；本层不跟随，恒等于请求 URL）。
    pub final_url: String,
}

impl WireResponse {
    /// 首个匹配头的值（大小写不敏感）。
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// 全部 Set-Cookie 的 `name=value` 对，供 `HostCookieStore::merge_response`。
    #[must_use]
    pub fn set_cookie_pairs(&self) -> Vec<(String, String)> {
        self.headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case("set-cookie"))
            .filter_map(|(_, value)| parse_set_cookie(value))
            .collect()
    }
}

/// `Set-Cookie: name=value; Path=/; …` → `(name, value)`；解析不出返回 `None`。
#[must_use]
pub fn parse_set_cookie(value: &str) -> Option<(String, String)> {
    let first = value.split(';').next()?.trim();
    let (name, cookie_value) = first.split_once('=')?;
    if name.is_empty() {
        return None;
    }
    Some((name.to_owned(), cookie_value.to_owned()))
}

/// 传输层错误。
#[derive(Debug, thiserror::Error)]
pub enum WireClientError {
    /// `ClientProfile::tls_emulation` 不在支持列表里。
    #[error("不支持的 TLS 模拟档案: {0}")]
    UnsupportedEmulation(String),
    /// 头名或头值不是合法的 HTTP 字段。
    #[error("非法请求头 {name}: {reason}")]
    InvalidHeader {
        /// 头名。
        name: String,
        /// 原因。
        reason: String,
    },
    /// 发送 / 接收 / 解压失败（外层 Transport 错误负责加“传输失败”前缀）。
    #[error("{0}")]
    Transport(String),
}

/// 线上客户端：一个 wreq `Client` 包一个 TLS 模拟档案。
#[derive(Clone)]
pub struct WireClient {
    http: wreq::Client,
}

/// 进程级 TLS 客户端缓存：同一模拟档案复用 `wreq::Client`（连接池与 BoringSSL 初始化开销只付一次）。
static CLIENT_CACHE: OnceLock<Mutex<HashMap<String, wreq::Client>>> = OnceLock::new();

impl WireClient {
    /// 按模拟档案名构建（`chrome146` / `chrome150`）。
    ///
    /// 同一进程内相同档案会复用缓存的底层 `wreq::Client`（MCP 常驻 / 批量命令）。
    ///
    /// # Errors
    /// 档案名不支持返回 [`WireClientError::UnsupportedEmulation`]。
    pub fn new(tls_emulation: &str) -> Result<Self, WireClientError> {
        let cache = CLIENT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Some(http) = cache
            .lock()
            .ok()
            .and_then(|map| map.get(tls_emulation).cloned())
        {
            return Ok(Self { http });
        }
        let profile = emulation_profile(tls_emulation)
            .ok_or_else(|| WireClientError::UnsupportedEmulation(tls_emulation.to_owned()))?;
        let http = wreq::Client::builder()
            .emulation(
                Emulation::builder()
                    .profile(profile)
                    .platform(Platform::Windows)
                    .http2(true)
                    // 默认头与重排表一律关掉：请求头 100% 由调用方控制
                    .headers(false)
                    .build(),
            )
            // Cookie 自管（HostCookieStore），重定向交给调用方逐跳决定
            .redirect(Policy::none())
            .no_proxy()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|err| WireClientError::Transport(err.to_string()))?;
        if let Ok(mut map) = cache.lock() {
            map.insert(tls_emulation.to_owned(), http.clone());
        }
        Ok(Self { http })
    }

    /// 构建客户端并把错误转成字符串，调用方可直接 `map_err(各 API 的 Transport)`。
    ///
    /// # Errors
    /// 档案名不支持或底层客户端构建失败时返回错误文案。
    pub fn open(tls_emulation: &str) -> Result<Self, String> {
        Self::new(tls_emulation).map_err(|err| err.to_string())
    }

    /// 建立 WebSocket 连接（传输层复用的 TLS 指纹；调用方给出全部头）。
    ///
    /// # Errors
    /// 头非法、握手失败或传输错误见 [`WireClientError::Transport`]。
    pub async fn connect_websocket(
        &self,
        url: &str,
        headers: &[(String, String)],
    ) -> Result<wreq::ws::WebSocket, WireClientError> {
        let mut builder = self.http.websocket(url);
        for (name, value) in headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        let response = builder
            .send()
            .await
            .map_err(|err| WireClientError::Transport(err.to_string()))?;
        response
            .into_websocket()
            .await
            .map_err(|err| WireClientError::Transport(err.to_string()))
    }

    /// 执行一次请求。
    ///
    /// # Errors
    /// 头非法或传输失败见 [`WireClientError`]。
    pub async fn execute(&self, request: &WireRequest) -> Result<WireResponse, WireClientError> {
        self.execute_inner(request, None).await
    }

    /// 执行一次请求，并对响应体施加流式字节上限（超出立即中止，避免先读爆内存再拒绝）。
    ///
    /// # Errors
    /// 头非法、传输失败或响应体超出 `max_bytes` 返回 [`WireClientError`]。
    pub async fn execute_bounded(
        &self,
        request: &WireRequest,
        max_bytes: usize,
    ) -> Result<WireResponse, WireClientError> {
        self.execute_inner(request, Some(max_bytes)).await
    }

    async fn execute_inner(
        &self,
        request: &WireRequest,
        max_bytes: Option<usize>,
    ) -> Result<WireResponse, WireClientError> {
        let method = wreq::Method::from_bytes(request.method.as_bytes()).map_err(|err| {
            WireClientError::InvalidHeader {
                name: request.method.clone(),
                reason: err.to_string(),
            }
        })?;
        let mut header_map = HeaderMap::new();
        for (name, value) in &request.headers {
            let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|err| {
                WireClientError::InvalidHeader {
                    name: name.clone(),
                    reason: err.to_string(),
                }
            })?;
            let header_value = HeaderValue::from_bytes(value.as_bytes()).map_err(|err| {
                WireClientError::InvalidHeader {
                    name: name.clone(),
                    reason: err.to_string(),
                }
            })?;
            header_map.append(header_name, header_value);
        }
        let mut builder = self.http.request(method, &request.url).headers(header_map);
        if let Some(timeout) = request.timeout {
            builder = builder.timeout(timeout);
        }
        if let Some(body) = &request.body {
            builder = builder.body(body.clone());
        }
        let response = builder
            .send()
            .await
            .map_err(|err| WireClientError::Transport(err.to_string()))?;
        let status = response.status().as_u16();
        // 本层不跟随重定向（Policy::none），最终 URL 恒等于请求 URL
        let final_url = request.url.clone();
        let headers: Vec<(String, String)> = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect();
        if let Some(limit) = max_bytes
            && let Some(len) = response.content_length()
            && len > u64::try_from(limit).unwrap_or(u64::MAX)
        {
            return Err(WireClientError::Transport(format!(
                "响应体过大（Content-Length {len} 字节，上限 {limit} 字节）"
            )));
        }
        let body = response
            .bytes()
            .await
            .map_err(|err| WireClientError::Transport(err.to_string()))?
            .to_vec();
        if let Some(limit) = max_bytes
            && body.len() > limit
        {
            return Err(WireClientError::Transport(format!(
                "响应体超出上限（实际 {} 字节，上限 {limit} 字节）",
                body.len()
            )));
        }
        Ok(WireResponse {
            status,
            headers,
            body,
            final_url,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emulation_names_map_to_profiles() {
        assert!(emulation_profile("chrome146").is_some());
        // rc.14 止于 149，chrome150 落到最近的可用档案
        assert!(emulation_profile("chrome150").is_some());
        assert!(emulation_profile("edge101").is_none());
        assert!(emulation_profile("").is_none());
    }

    #[test]
    fn set_cookie_parsing_takes_first_pair() {
        assert_eq!(
            parse_set_cookie("web_session=abc; Path=/; HttpOnly"),
            Some(("web_session".to_owned(), "abc".to_owned()))
        );
        assert_eq!(
            parse_set_cookie("acw_tc=Ac4x;Path=/;domain=.xiaohongshu.com"),
            Some(("acw_tc".to_owned(), "Ac4x".to_owned()))
        );
        assert_eq!(parse_set_cookie("novalue"), None);
        assert_eq!(parse_set_cookie(""), None);
    }

    #[test]
    fn set_cookie_pairs_collect_in_order() {
        let response = WireResponse {
            status: 200,
            headers: vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                ("set-cookie".to_owned(), "a1=first; Path=/".to_owned()),
                ("Set-Cookie".to_owned(), "acw_tc=second".to_owned()),
            ],
            body: Vec::new(),
            final_url: "https://edith.xiaohongshu.com/x".to_owned(),
        };
        assert_eq!(
            response.set_cookie_pairs(),
            vec![
                ("a1".to_owned(), "first".to_owned()),
                ("acw_tc".to_owned(), "second".to_owned())
            ]
        );
        assert_eq!(response.header("Content-Type"), Some("application/json"));
    }

    #[test]
    fn transport_error_does_not_double_prefix() {
        let error = WireClientError::Transport("connection reset".to_owned());
        assert_eq!(error.to_string(), "connection reset");
    }

    #[test]
    fn unsupported_emulation_is_rejected() {
        let Err(error) = WireClient::new("netscape") else {
            panic!("不支持的档案应报错")
        };
        assert!(matches!(
            error,
            WireClientError::UnsupportedEmulation(ref name) if name == "netscape"
        ));
        // chrome146 可以构建
        assert!(WireClient::new("chrome146").is_ok());
    }
}
