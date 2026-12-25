//! PC 鉴权层（`XHSPcAuth` 的 Rust 版）：Cookie 校验、主机 Cookie 抽离、用户 ID 与快照。
//!
//! 对应 `docs/spec/03-session-state.md` §3.13：构造时抽离 `acw_tc`（host 隔离）、
//! 建立设备档案并校验 `a1` 与 `web_session`；后续由业务层（M2 的 `pc/` 接口）
//! 取用 `PcAuth` 的 Cookie、签名视图与设备档案。

use indexmap::IndexMap;
use serde_json::{Value, json};

use crate::http::cookies::{
    HOST_ONLY_COOKIE_NAMES, HostCookieStore, OrderState, cookie_header, parse_cookie_kv_strict,
    url_host,
};
use crate::params::ParamsError;
use crate::profile::Endpoints;
use crate::session::{PcDeviceProfile, PcDeviceProfileInput, SessionError, now_ms};

/// 登录来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoginSource {
    /// Cookie 导入。
    Cookie,
    /// 二维码登录。
    Qrcode,
    /// 手机号登录。
    Phone,
}

impl LoginSource {
    /// 解析登录来源：空串与 `"cookie"` 都视为 Cookie（上游 `_bind_platform` 的
    /// 真值语义）；未知值返回 `None`。
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "" | "cookie" => Some(Self::Cookie),
            "qrcode" => Some(Self::Qrcode),
            "phone" => Some(Self::Phone),
            _ => None,
        }
    }

    /// 名称（进入 `state_snapshot` 的 `loginSource`）。
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cookie => "cookie",
            Self::Qrcode => "qrcode",
            Self::Phone => "phone",
        }
    }
}

/// 鉴权错误（文案逐字对应上游 §3.13）。
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AuthError {
    /// 登录来源非法。
    #[error("login_source must be cookie, qrcode, or phone")]
    InvalidLoginSource,
    /// Cookie 缺 `a1`。
    #[error(
        "XHSPcAuth.cookies must contain a1; use a saved local login Cookie or \
         XHSPcAuth.from_qrcode_login()/from_phone_login()"
    )]
    MissingA1,
    /// Cookie 缺 `web_session`。
    #[error(
        "XHSPcAuth.cookies must contain server-issued web_session; use qrcode/phone login \
         when no saved session is available"
    )]
    MissingWebSession,
    /// 需要 `user_id` 时它为空。
    #[error("user_id is missing; call XHS_Apis(auth).bootstrap() first")]
    MissingUserId,
    /// `set_user_id` 收到空串。
    #[error("user_id is empty")]
    EmptyUserId,
    /// 设备档案构造失败（数值字段非法）。
    #[error(transparent)]
    Session(#[from] SessionError),
}

/// 构造 [`PcAuth`] 的输入（对应上游 `XHSPcAuth` 的构造字段）。
#[derive(Debug, Clone, Default)]
pub struct PcAuthInput {
    /// Cookie 头串（可能含 `acw_tc`，构造时会抽离到主机集合）。
    pub cookies: String,
    /// 登录来源：`""` / `"cookie"` / `"qrcode"` / `"phone"`。
    pub login_source: String,
    /// 已保存的主机级 Cookie（`host → "name=value; ..."`）。
    pub host_cookies: IndexMap<String, String>,
    /// 主机级 Cookie 的登记序（为空则按 `host_cookies` 顺序登记）。
    pub host_cookie_order: OrderState,
    /// 抽离 `acw_tc` 时用的来源 URL；空则用 PC api origin。
    pub cookie_source_url: String,
    /// localStorage。
    pub local_storage: IndexMap<String, String>,
    /// sessionStorage。
    pub session_storage: IndexMap<String, String>,
    /// DS 锚点（可带 `"dsllt;dsl"` 前缀）。
    pub dsl: String,
    /// 固定 b1（重放用）。
    pub fixed_b1: String,
    /// 指定 webBuild（空则取 Cookie `webBuild` 再退模板值）。
    pub web_build: String,
}

/// PC 鉴权对象：一个已通过 `a1` + `web_session` 校验的会话。
#[derive(Debug, Clone)]
pub struct PcAuth {
    /// 登录来源。
    pub login_source: LoginSource,
    /// 当前完整 Cookie 头串（不含 `acw_tc`）。
    pub cookies: String,
    /// 设备档案（状态机 / 签名材料）。
    pub profile: PcDeviceProfile,
    /// 主机级 Cookie 存储（`acw_tc` 按 host 隔离）。
    pub cookie_store: HostCookieStore,
    /// 主机级 Cookie 快照。
    pub host_cookies: IndexMap<String, String>,
    /// 抽离 `acw_tc` 时用的来源 URL（默认 PC api origin）。
    pub cookie_source_url: String,
    /// 用户 ID（`bootstrap` 后填充）。
    pub user_id: String,
    /// DS 锚点值（与 `profile.dsl` 同步）。
    pub dsl: String,
    /// Web 构建号（与 `profile.web_build` 同步）。
    pub web_build: String,
}

impl PcAuth {
    /// 按上游 `__post_init__` 流程构造并校验（§3.13）。
    ///
    /// # Errors
    /// 登录来源非法、Cookie 缺 `a1`/`web_session` 或档案数值字段非法。
    pub fn new(input: &PcAuthInput) -> Result<Self, AuthError> {
        let login_source =
            LoginSource::parse(&input.login_source).ok_or(AuthError::InvalidLoginSource)?;
        let mut cookie_map = parse_cookie_kv_strict(&input.cookies);
        let mut cookie_store = if input.host_cookie_order.is_empty() {
            HostCookieStore::from_cookies(&input.host_cookies)
        } else {
            HostCookieStore::from_state(&input.host_cookies, &input.host_cookie_order)
        };
        // 抽离 acw_tc 到来源主机（默认 api origin）
        let source_url = if input.cookie_source_url.is_empty() {
            Endpoints::default().api
        } else {
            input.cookie_source_url.clone()
        };
        cookie_store.extract_host_only(&mut cookie_map, &source_url);
        let host_cookies = cookie_store.host_cookies_snapshot();
        let cookies = cookie_header(&cookie_map);
        let profile = PcDeviceProfile::new(&PcDeviceProfileInput {
            cookies: cookies.clone(),
            local_storage: input.local_storage.clone(),
            session_storage: input.session_storage.clone(),
            fixed_b1: input.fixed_b1.clone(),
            web_build: input.web_build.clone(),
            dsl: input.dsl.clone(),
        })?;
        let web_build = profile.web_build.to_string();
        let dsl = profile.dsl.clone();
        let auth = Self {
            login_source,
            cookies,
            profile,
            cookie_store,
            host_cookies,
            cookie_source_url: source_url,
            user_id: String::new(),
            dsl,
            web_build,
        };
        auth.validate(false)?;
        Ok(auth)
    }

    /// 校验（§3.13 `validate`）。
    ///
    /// # Errors
    /// 缺 `a1` → [`AuthError::MissingA1`]；缺 `web_session` →
    /// [`AuthError::MissingWebSession`]；`require_user_id` 且 `user_id` 为空 →
    /// [`AuthError::MissingUserId`]。
    pub fn validate(&self, require_user_id: bool) -> Result<(), AuthError> {
        if self
            .profile
            .cookie_map
            .get("a1")
            .is_none_or(String::is_empty)
        {
            return Err(AuthError::MissingA1);
        }
        if self
            .profile
            .cookie_map
            .get("web_session")
            .is_none_or(String::is_empty)
        {
            return Err(AuthError::MissingWebSession);
        }
        if require_user_id && self.user_id.is_empty() {
            return Err(AuthError::MissingUserId);
        }
        Ok(())
    }

    /// `a1`（Cookie 视图）。
    #[must_use]
    pub fn a1(&self) -> &str {
        self.profile.cookie_map.get("a1").map_or("", String::as_str)
    }

    /// 签名用 Cookie 视图（`document_cookie`，黑名单剔除后）。
    #[must_use]
    pub fn sign_cookie(&self) -> String {
        self.profile.document_cookie()
    }

    /// 主机级 Cookie 快照。
    #[must_use]
    pub fn host_cookies_snapshot(&self) -> IndexMap<String, String> {
        self.cookie_store.host_cookies_snapshot()
    }

    /// 设置用户 ID（空串报错）。
    ///
    /// # Errors
    /// 空串返回 [`AuthError::EmptyUserId`]。
    pub fn set_user_id(&mut self, user_id: &str) -> Result<(), AuthError> {
        if user_id.is_empty() {
            return Err(AuthError::EmptyUserId);
        }
        user_id.clone_into(&mut self.user_id);
        Ok(())
    }

    /// 合并 Cookie（只增改不删除）：`acw_tc` 按 `source_url`（默认 `cookie_source_url`）
    /// 归入主机集合，其余进档案；随后回写 `cookies` 与 `host_cookies`。
    pub fn update_cookies(&mut self, cookies: &str, source_url: &str) {
        let url = if source_url.is_empty() {
            self.cookie_source_url.clone()
        } else {
            source_url.to_owned()
        };
        let mut incoming = parse_cookie_kv_strict(cookies);
        for &name in HOST_ONLY_COOKIE_NAMES {
            if let Some(value) = incoming.shift_remove(name)
                && !url_host(&url).is_empty()
            {
                let _ = self.cookie_store.update(&url, &format!("{name}={value}"));
            }
        }
        if !incoming.is_empty() {
            self.profile.update_cookies(&cookie_header(&incoming));
        }
        self.cookies = self.profile.cookie_header();
        self.host_cookies = self.cookie_store.host_cookies_snapshot();
    }

    /// `"dsllt;dsl"`（`dsl` 为空时报错；`dsllt` 按阈值推进）。
    ///
    /// # Errors
    /// `dsl` 为空返回 [`ParamsError::MissingDslPair`]。
    pub fn dsl_pair(&mut self, timestamp_ms: Option<i64>) -> Result<String, ParamsError> {
        self.profile.dsl_pair(timestamp_ms, false)
    }

    /// websectiga 是否“该刷新”（仅可查询状态）。
    #[must_use]
    pub fn needs_tiga_refresh(&self, timestamp_ms: Option<i64>) -> bool {
        let ts = timestamp_ms.filter(|ts| *ts != 0).unwrap_or_else(now_ms);
        self.profile.session.needs_tiga_refresh(ts)
    }

    /// 状态快照（§3.13 `state_snapshot`）：档案快照 + `loginSource` +
    /// `transport` + `hostCookieKeys`；`include_tokens` 为假时 `RWP_LOGIN_TOKEN` 置空。
    #[must_use]
    pub fn state_snapshot(&mut self, include_tokens: bool) -> Value {
        let mut snapshot = self.profile.state_snapshot();
        if let Some(map) = snapshot.as_object_mut() {
            map.insert("loginSource".to_owned(), json!(self.login_source.name()));
            map.insert(
                "transport".to_owned(),
                json!({
                    "backend": "wreq",
                    "impersonate": "chrome146",
                    "httpVersion": "v2tls",
                    "defaultHeaders": false,
                    "cookieJarPersistence": false,
                }),
            );
            map.insert(
                "hostCookieKeys".to_owned(),
                json!(self.cookie_store.host_cookie_names()),
            );
            if !include_tokens {
                map.insert("RWP_LOGIN_TOKEN".to_owned(), json!({}));
            }
        }
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::cookies::parse_cookie_kv;

    fn cookie_input() -> PcAuthInput {
        PcAuthInput {
            cookies: "a1=abc123; web_session=sess-1; acw_tc=Ac4x; webId=wid; \
                      loadts=1760000000000"
                .to_owned(),
            ..PcAuthInput::default()
        }
    }

    #[test]
    fn login_source_parsing() {
        assert_eq!(LoginSource::parse(""), Some(LoginSource::Cookie));
        assert_eq!(LoginSource::parse("cookie"), Some(LoginSource::Cookie));
        assert_eq!(LoginSource::parse("qrcode"), Some(LoginSource::Qrcode));
        assert_eq!(LoginSource::parse("phone"), Some(LoginSource::Phone));
        assert_eq!(LoginSource::parse("wechat"), None);
        assert_eq!(LoginSource::Cookie.name(), "cookie");
        assert_eq!(LoginSource::Qrcode.name(), "qrcode");
    }

    #[test]
    fn constructor_extracts_acw_tc_and_validates() {
        let auth = PcAuth::new(&cookie_input()).expect("构造成功");
        assert_eq!(auth.login_source, LoginSource::Cookie);
        // acw_tc 被抽离到 api origin（edith）的主机集合
        assert!(!auth.cookies.contains("acw_tc"), "线上 Cookie 不含 acw_tc");
        assert_eq!(
            auth.host_cookies
                .get("edith.xiaohongshu.com")
                .map(String::as_str),
            Some("acw_tc=Ac4x")
        );
        assert!(!auth.profile.cookie_map.contains_key("acw_tc"));
        assert_eq!(auth.a1(), "abc123");
        assert_eq!(auth.cookie_source_url, "https://edith.xiaohongshu.com");
        // sign_cookie 是 document_cookie 视图（不含 web_session）
        let sign = auth.sign_cookie();
        assert!(sign.contains("a1=abc123"));
        assert!(!sign.contains("web_session"));
        // profile 的 loadts 来自 Cookie
        assert_eq!(auth.profile.session.loadts, 1_760_000_000_000);
        assert!(auth.profile.session.dsllt > 0);
    }

    #[test]
    fn constructor_rejects_bad_inputs() {
        let mut input = cookie_input();
        input.login_source = "wechat".to_owned();
        assert_eq!(
            PcAuth::new(&input).map(|_| ()),
            Err(AuthError::InvalidLoginSource)
        );

        let mut input = cookie_input();
        input.cookies = "web_session=sess; webId=w".to_owned();
        assert_eq!(PcAuth::new(&input).map(|_| ()), Err(AuthError::MissingA1));

        let mut input = cookie_input();
        input.cookies = "a1=abc; webId=w".to_owned();
        assert_eq!(
            PcAuth::new(&input).map(|_| ()),
            Err(AuthError::MissingWebSession)
        );
    }

    #[test]
    fn validate_requires_user_id_when_asked() {
        let mut auth = PcAuth::new(&cookie_input()).expect("构造成功");
        assert!(auth.validate(false).is_ok());
        assert_eq!(auth.validate(true), Err(AuthError::MissingUserId));
        assert_eq!(auth.set_user_id(""), Err(AuthError::EmptyUserId));
        auth.set_user_id("u-1").expect("设置");
        assert!(auth.validate(true).is_ok());
        assert_eq!(auth.user_id, "u-1");
    }

    #[test]
    fn update_cookies_routes_host_only_by_source() {
        let mut auth = PcAuth::new(&cookie_input()).expect("构造成功");
        auth.update_cookies(
            "acw_tc=NewAcw; web_session=sess-2; gid=g1",
            "https://as.xiaohongshu.com/x",
        );
        // acw_tc 进了 as 主机桶
        assert_eq!(
            auth.host_cookies
                .get("as.xiaohongshu.com")
                .map(String::as_str),
            Some("acw_tc=NewAcw")
        );
        assert!(!auth.cookies.contains("acw_tc"));
        // 其余进共享 Cookie 并回写
        assert_eq!(
            auth.profile
                .cookie_map
                .get("web_session")
                .map(String::as_str),
            Some("sess-2")
        );
        assert!(auth.cookies.contains("web_session=sess-2"));
        assert!(auth.cookies.contains("gid=g1"));
        // 原 edith 的 acw_tc 保留
        assert_eq!(
            auth.host_cookies
                .get("edith.xiaohongshu.com")
                .map(String::as_str),
            Some("acw_tc=Ac4x")
        );
    }

    #[test]
    fn host_cookie_order_survives_roundtrip() {
        let auth = PcAuth::new(&cookie_input()).expect("构造成功");
        let order = auth.cookie_store.order_state();
        let snapshot = auth.host_cookies_snapshot();
        let input = PcAuthInput {
            cookies: "a1=abc123; web_session=sess-1; webId=wid; loadts=1760000000000".to_owned(),
            host_cookies: snapshot,
            host_cookie_order: order,
            ..PcAuthInput::default()
        };
        let restored = PcAuth::new(&input).expect("恢复");
        assert_eq!(
            restored
                .host_cookies
                .get("edith.xiaohongshu.com")
                .map(String::as_str),
            Some("acw_tc=Ac4x")
        );
    }

    #[test]
    fn dsl_pair_and_tiga_query() {
        let mut input = cookie_input();
        input.dsl = "1792000000123;dslval".to_owned();
        let mut auth = PcAuth::new(&input).expect("构造成功");
        assert_eq!(auth.dsl, "dslval");
        let pair = auth.dsl_pair(Some(1_792_000_000_123)).expect("配对");
        assert_eq!(pair, "1792000000123;dslval");
        assert!(
            auth.needs_tiga_refresh(Some(1_792_000_000_123)),
            "从未更新过"
        );
    }

    #[test]
    fn state_snapshot_shape() {
        let mut auth = PcAuth::new(&cookie_input()).expect("构造成功");
        auth.set_user_id("u-1").expect("设置");
        let snapshot = auth.state_snapshot(false);
        assert_eq!(snapshot["loginSource"], "cookie");
        assert_eq!(snapshot["transport"]["backend"], "wreq");
        assert_eq!(snapshot["transport"]["impersonate"], "chrome146");
        assert_eq!(
            snapshot["hostCookieKeys"]["edith.xiaohongshu.com"][0],
            "acw_tc"
        );
        assert_eq!(snapshot["RWP_LOGIN_TOKEN"], json!({}), "不导出令牌");
        assert_eq!(snapshot["webBuild"], "6.57.6");
        let with_tokens = auth.state_snapshot(true);
        assert!(
            with_tokens
                .as_object()
                .expect("对象")
                .contains_key("RWP_LOGIN_TOKEN")
        );
    }

    #[test]
    fn strict_cookie_parse_matches_profile() {
        // 构造后的 profile.cookie_map 与严格解析一致（无 '=' 段丢弃）
        let mut input = cookie_input();
        input.cookies.push_str("; bare");
        let auth = PcAuth::new(&input).expect("构造成功");
        assert_eq!(
            auth.profile.cookie_map,
            parse_cookie_kv("a1=abc123; web_session=sess-1; webId=wid; loadts=1760000000000")
        );
    }
}
