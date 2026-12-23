//! 会话持久化：`~/.xhsctl/session.json`（权限 0600）。
//!
//! 保存的是 [`PcAuthInput`] 的全部字段 + `user_id`，文件格式是 JSON；
//! 目录可用 `XHSCTL_HOME` 覆盖（测试 / 多档案用）。

use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::api::PcAuth;
use crate::http::OrderState;

/// 默认主目录名。
pub const APP_DIR: &str = ".xhsctl";

/// 会话存储目录：`XHSCTL_HOME` 或 `$HOME/.xhsctl`。
#[must_use]
pub fn app_dir() -> PathBuf {
    app_dir_from(
        std::env::var("XHSCTL_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    )
}

/// `app_dir` 的纯函数核心（便于测试）。
#[must_use]
pub fn app_dir_from(xhsctl_home: Option<&str>, home: Option<&str>) -> PathBuf {
    if let Some(dir) = xhsctl_home.filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir);
    }
    PathBuf::from(home.unwrap_or(".")).join(APP_DIR)
}

/// 持久化的会话（与 [`crate::api::PcAuthInput`] 一一对应，另存 `user_id`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SavedSession {
    /// Cookie 头串（不含 `acw_tc`）。
    pub cookies: String,
    /// 主机级 Cookie 快照（`host → "name=value; ..."`）。
    #[serde(default)]
    pub host_cookies: IndexMap<String, String>,
    /// 主机级 Cookie 登记序。
    #[serde(default)]
    pub host_cookie_order: OrderState,
    /// localStorage。
    #[serde(default)]
    pub local_storage: IndexMap<String, String>,
    /// sessionStorage。
    #[serde(default)]
    pub session_storage: IndexMap<String, String>,
    /// DS 锚点。
    #[serde(default)]
    pub dsl: String,
    /// Web 构建号。
    #[serde(default)]
    pub web_build: String,
    /// 用户 ID。
    #[serde(default)]
    pub user_id: String,
    /// 登录来源（cookie / qrcode / phone）。
    #[serde(default)]
    pub login_source: String,
}

impl SavedSession {
    /// 从已构造的鉴权对象导出。
    #[must_use]
    pub fn from_auth(auth: &PcAuth) -> Self {
        Self {
            cookies: auth.cookies.clone(),
            host_cookies: auth.host_cookies.clone(),
            host_cookie_order: auth.cookie_store.order_state(),
            local_storage: auth.profile.local_storage.clone(),
            session_storage: auth.profile.session_storage.clone(),
            dsl: auth.dsl.clone(),
            web_build: auth.web_build.clone(),
            user_id: auth.user_id.clone(),
            login_source: auth.login_source.name().to_owned(),
        }
    }

    /// 还原为 [`crate::api::PcAuthInput`]。
    #[must_use]
    pub fn to_input(&self) -> crate::api::PcAuthInput {
        crate::api::PcAuthInput {
            cookies: self.cookies.clone(),
            login_source: self.login_source.clone(),
            host_cookies: self.host_cookies.clone(),
            host_cookie_order: self.host_cookie_order.clone(),
            cookie_source_url: String::new(),
            local_storage: self.local_storage.clone(),
            session_storage: self.session_storage.clone(),
            dsl: self.dsl.clone(),
            fixed_b1: String::new(),
            web_build: self.web_build.clone(),
        }
    }
}

/// 会话文件读写。
#[derive(Debug, Clone)]
pub struct SessionStore {
    path: PathBuf,
}

impl SessionStore {
    /// 默认位置：`<app_dir>/session.json`。
    #[must_use]
    pub fn default_location() -> Self {
        Self {
            path: app_dir().join("session.json"),
        }
    }

    /// 指定路径（测试用）。
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// 会话文件路径。
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取会话；文件不存在返回 `Ok(None)`。
    ///
    /// # Errors
    /// IO 或 JSON 解析失败。
    pub fn load(&self) -> Result<Option<SavedSession>, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|err| format!("会话文件解析失败: {err}")),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!("读取会话文件失败: {err}")),
        }
    }

    /// 写入会话（创建目录；Unix 下文件权限 0600）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn save(&self, session: &SavedSession) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| format!("创建目录失败: {err}"))?;
        }
        let text = serde_json::to_string_pretty(session)
            .map_err(|err| format!("会话序列化失败: {err}"))?;
        std::fs::write(&self.path, text).map_err(|err| format!("写入会话文件失败: {err}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    /// 删除会话文件（不存在视为成功）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn clear(&self) -> Result<(), String> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("删除会话文件失败: {err}")),
        }
    }
}

/// 持久化的 Creator 会话（`~/.xhsctl/creator_session.json`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SavedCreatorSession {
    /// 共享 Cookie 头串。
    pub cookies: String,
    /// 主机级 Cookie 快照（`host → "name=value; ..."`）。
    #[serde(default)]
    pub host_cookies: IndexMap<String, String>,
    /// 主机级 Cookie 登记序。
    #[serde(default)]
    pub host_cookie_order: OrderState,
    /// localStorage。
    #[serde(default)]
    pub local_storage: IndexMap<String, String>,
    /// sessionStorage。
    #[serde(default)]
    pub session_storage: IndexMap<String, String>,
    /// DS 锚点（`getdss()`）。
    #[serde(default)]
    pub dsl: String,
    /// 服务端下发的 `_dsf` 程序。
    #[serde(default)]
    pub ds_program: String,
    /// 创作者昵称（user/info 验收时记录）。
    #[serde(default)]
    pub user_name: String,
    /// 小红书号。
    #[serde(default)]
    pub red_id: String,
    /// 登录来源。
    #[serde(default)]
    pub login_source: String,
}

/// Creator 会话文件读写（`<app_dir>/creator_session.json`）。
#[derive(Debug, Clone)]
pub struct CreatorSessionStore {
    path: PathBuf,
}

impl CreatorSessionStore {
    /// 默认位置：`<app_dir>/creator_session.json`。
    #[must_use]
    pub fn default_location() -> Self {
        Self {
            path: app_dir().join("creator_session.json"),
        }
    }

    /// 指定路径（测试用）。
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// 会话文件路径。
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取会话；文件不存在返回 `Ok(None)`。
    ///
    /// # Errors
    /// IO 或 JSON 解析失败。
    pub fn load(&self) -> Result<Option<SavedCreatorSession>, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|err| format!("Creator 会话文件解析失败: {err}")),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!("读取 Creator 会话文件失败: {err}")),
        }
    }

    /// 写入会话（创建目录；Unix 下文件权限 0600）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn save(&self, session: &SavedCreatorSession) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| format!("创建目录失败: {err}"))?;
        }
        let text = serde_json::to_string_pretty(session)
            .map_err(|err| format!("Creator 会话序列化失败: {err}"))?;
        std::fs::write(&self.path, text)
            .map_err(|err| format!("写入 Creator 会话文件失败: {err}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    /// 删除会话文件（不存在视为成功）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn clear(&self) -> Result<(), String> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("删除 Creator 会话文件失败: {err}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{PcAuth, PcAuthInput};

    fn temp_store() -> SessionStore {
        let dir = std::env::temp_dir().join(format!("xhsctl-test-{}", uuid::Uuid::new_v4()));
        SessionStore::new(dir.join("session.json"))
    }

    #[test]
    fn roundtrip_saves_and_loads() {
        let input = PcAuthInput {
            cookies: "a1=abc123; web_session=sess-1; webId=wid; loadts=1760000000000".to_owned(),
            host_cookies: IndexMap::from([(
                "edith.xiaohongshu.com".to_owned(),
                "acw_tc=Ac4x".to_owned(),
            )]),
            dsl: "1792000000123;dslval".to_owned(),
            ..PcAuthInput::default()
        };
        let mut auth = PcAuth::new(&input).expect("auth");
        auth.set_user_id("u-1").expect("uid");
        auth.login_source = crate::api::LoginSource::Qrcode;

        let saved = SavedSession::from_auth(&auth);
        let store = temp_store();
        store.save(&saved).expect("save");
        let loaded = store.load().expect("load").expect("存在");
        assert_eq!(loaded.user_id, "u-1");
        assert_eq!(loaded.login_source, "qrcode");
        assert_eq!(loaded.cookies, saved.cookies);
        assert_eq!(loaded.host_cookies, saved.host_cookies);

        // 还原为鉴权对象
        let restored = PcAuth::new(&loaded.to_input()).expect("restore");
        assert_eq!(restored.login_source, crate::api::LoginSource::Qrcode);
        assert_eq!(restored.user_id, "", "user_id 需另行设置");
        assert_eq!(restored.dsl, "dslval");
        assert_eq!(restored.a1(), "abc123");
        assert_eq!(restored.host_cookies, saved.host_cookies);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(store.path())
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "会话文件权限应为 0600");
        }
        store.clear().expect("clear");
        assert!(store.load().expect("load").is_none());
        // 再次 clear 也不报错
        store.clear().expect("clear twice");
    }

    #[test]
    fn missing_file_is_none() {
        let store = temp_store();
        assert!(store.load().expect("load").is_none());
    }

    #[test]
    fn app_dir_respects_env_override() {
        assert_eq!(
            app_dir_from(Some("/tmp/xhsctl-home-test"), Some("/home/u")),
            PathBuf::from("/tmp/xhsctl-home-test")
        );
        assert_eq!(
            app_dir_from(None, Some("/home/u")),
            PathBuf::from("/home/u/.xhsctl")
        );
        assert_eq!(
            app_dir_from(Some(""), Some("/home/u")),
            PathBuf::from("/home/u/.xhsctl")
        );
        assert_eq!(app_dir_from(None, None), PathBuf::from("./.xhsctl"));
    }

    #[test]
    fn creator_session_roundtrip() {
        let dir = std::env::temp_dir().join(format!("xhsctl-test-{}", uuid::Uuid::new_v4()));
        let store = CreatorSessionStore::new(dir.join("creator_session.json"));
        assert!(store.load().expect("空").is_none());
        let session = SavedCreatorSession {
            cookies: "a1=abc; loadts=1".to_owned(),
            dsl: "1792000000123".to_owned(),
            ds_program: "function _dsf(){}".to_owned(),
            user_name: "测试".to_owned(),
            ..SavedCreatorSession::default()
        };
        store.save(&session).expect("写入");
        let loaded = store.load().expect("读取").expect("存在");
        assert_eq!(loaded.cookies, session.cookies);
        assert_eq!(loaded.ds_program, session.ds_program);
        store.clear().expect("清理");
        assert!(store.load().expect("再读").is_none());
    }
}
