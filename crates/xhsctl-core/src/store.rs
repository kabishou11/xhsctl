//! 会话持久化：`~/.xhsctl/session.json`（权限 0600）。
//!
//! 保存的是 [`PcAuthInput`] 的全部字段 + `user_id`，文件格式是 JSON；
//! 目录可用 `XHSCTL_HOME` 覆盖（测试 / 多档案用）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};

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

/// 原子写私有文件：先写同目录临时文件（Unix 创建即 0600），再 rename 覆盖目标。
///
/// 避免 `fs::write` + 事后 chmod 的暴露窗口，也避免进程中断留下半截 JSON；
/// 新建的父目录在 Unix 上使用 0700，防止同机其他用户列举私有目录。
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        create_private_dir(parent).map_err(|err| format!("创建目录失败: {err}"))?;
    }
    write_private_bytes(path, text.as_bytes())
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// 读取私有 JSON 文件：缺失返回 `Ok(None)`，错误文案按 `{file_label}` 组装。
fn load_private<T: serde::de::DeserializeOwned>(
    path: &Path,
    file_label: &str,
) -> Result<Option<T>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|err| format!("{file_label}解析失败: {err}")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("读取{file_label}失败: {err}")),
    }
}

/// 原子写私有 JSON 文件（0600）：序列化与写入错误按 `item_label` / `file_label` 组装。
fn save_private<T: serde::Serialize + ?Sized>(
    path: &Path,
    value: &T,
    item_label: &str,
    file_label: &str,
) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|err| format!("{item_label}序列化失败: {err}"))?;
    write_private(path, &text).map_err(|err| format!("写入{file_label}失败: {err}"))?;
    Ok(())
}

/// 删除私有文件（不存在视为成功）。
fn clear_private(path: &Path, file_label: &str) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("删除{file_label}失败: {err}")),
    }
}

#[cfg(unix)]
fn write_private_bytes(path: &Path, data: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("file");
    let mut last_error = String::new();
    for _ in 0..8 {
        let tmp = parent.join(format!(
            ".{name}.tmp.{}.{}",
            std::process::id(),
            TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
        {
            Ok(mut file) => {
                let result = file
                    .write_all(data)
                    .map_err(|err| err.to_string())
                    .and_then(|()| {
                        drop(file);
                        std::fs::rename(&tmp, path).map_err(|err| err.to_string())
                    });
                if let Err(err) = result {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(err);
                }
                return Ok(());
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                last_error = err.to_string();
            }
            Err(err) => return Err(err.to_string()),
        }
    }
    Err(if last_error.is_empty() {
        "无法创建临时文件".to_owned()
    } else {
        last_error
    })
}

#[cfg(not(unix))]
fn write_private_bytes(path: &Path, data: &[u8]) -> Result<(), String> {
    std::fs::write(path, data).map_err(|err| err.to_string())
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
        load_private(&self.path, "会话文件")
    }

    /// 写入会话（创建目录；Unix 下文件权限 0600）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn save(&self, session: &SavedSession) -> Result<(), String> {
        save_private(&self.path, session, "会话", "会话文件")
    }

    /// 删除会话文件（不存在视为成功）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn clear(&self) -> Result<(), String> {
        clear_private(&self.path, "会话文件")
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
        load_private(&self.path, "Creator 会话文件")
    }

    /// 写入会话（创建目录；Unix 下文件权限 0600）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn save(&self, session: &SavedCreatorSession) -> Result<(), String> {
        save_private(&self.path, session, "Creator 会话", "Creator 会话文件")
    }

    /// 删除会话文件（不存在视为成功）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn clear(&self) -> Result<(), String> {
        clear_private(&self.path, "Creator 会话文件")
    }
}

/// 最近一次列表命令的结果条目（短序号导航用）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexEntry {
    /// 笔记 ID。
    pub note_id: String,
    /// xsec_token。
    #[serde(default)]
    pub xsec_token: String,
    /// xsec_source（如 `pc_search` / `pc_feed`）。
    #[serde(default)]
    pub xsec_source: String,
    /// 标题。
    #[serde(default)]
    pub title: String,
    /// 作者 ID。
    #[serde(default)]
    pub user_id: String,
    /// 作者昵称。
    #[serde(default)]
    pub user_name: String,
}

/// 最近列表索引文件读写（`<app_dir>/index.json`，0600；空列表视为清空）。
#[derive(Debug, Clone)]
pub struct IndexStore {
    path: PathBuf,
}

impl IndexStore {
    /// 默认位置：`<app_dir>/index.json`。
    #[must_use]
    pub fn default_location() -> Self {
        Self {
            path: app_dir().join("index.json"),
        }
    }

    /// 指定路径（测试用）。
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// 文件路径。
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取索引；文件不存在返回空列表。
    ///
    /// # Errors
    /// IO 或 JSON 解析失败。
    pub fn load(&self) -> Result<Vec<IndexEntry>, String> {
        load_private::<Vec<IndexEntry>>(&self.path, "列表索引文件").map(Option::unwrap_or_default)
    }

    /// 写入索引；空列表时删除索引文件（避免旧结果被误用）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn save(&self, entries: &[IndexEntry]) -> Result<(), String> {
        if entries.is_empty() {
            return self.clear();
        }
        save_private(&self.path, entries, "列表索引", "列表索引")
    }

    /// 删除索引文件（不存在视为成功）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn clear(&self) -> Result<(), String> {
        clear_private(&self.path, "列表索引文件")
    }
}

/// 单条搜索会话缓存。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchSessionEntry {
    /// 复用的 `search_id`。
    pub search_id: String,
    /// 创建时间（毫秒）。
    pub created_at: i64,
    /// 最近使用时间（毫秒）。
    pub last_used_at: i64,
}

/// 搜索会话缓存（`search_sessions.json` 0600）：同关键词/排序/类型 10 分钟内复用 `search_id`。
#[derive(Debug, Clone)]
pub struct SearchSessionStore {
    path: PathBuf,
}

impl SearchSessionStore {
    /// 会话缓存有效期（毫秒）。
    pub const TTL_MS: i64 = 600_000;
    /// 最大缓存条数。
    pub const MAX_ENTRIES: usize = 128;

    /// 默认位置：`<app_dir>/search_sessions.json`。
    #[must_use]
    pub fn default_location() -> Self {
        Self::new(app_dir().join("search_sessions.json"))
    }

    /// 指定路径（测试用）。
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// 文件路径。
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn load_raw(&self) -> BTreeMap<String, SearchSessionEntry> {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save_raw(&self, map: &BTreeMap<String, SearchSessionEntry>) -> Result<(), String> {
        save_private(&self.path, map, "搜索会话", "搜索会话")
    }

    /// 取得或新建 `search_id`，返回 `(search_id, 是否新会话)`。
    ///
    /// # Errors
    /// 读写缓存文件失败。
    pub fn acquire(
        &self,
        key: &str,
        new_search_id: &str,
        now_ms: i64,
    ) -> Result<(String, bool), String> {
        let mut map = self.load_raw();
        map.retain(|_, entry| now_ms.saturating_sub(entry.last_used_at) <= Self::TTL_MS);
        if let Some(entry) = map.get_mut(key) {
            entry.last_used_at = now_ms;
            let id = entry.search_id.clone();
            self.save_raw(&map)?;
            return Ok((id, false));
        }
        while map.len() >= Self::MAX_ENTRIES {
            let Some(oldest) = map
                .iter()
                .min_by_key(|(_, entry)| entry.last_used_at)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            map.remove(&oldest);
        }
        map.insert(
            key.to_owned(),
            SearchSessionEntry {
                search_id: new_search_id.to_owned(),
                created_at: now_ms,
                last_used_at: now_ms,
            },
        );
        self.save_raw(&map)?;
        Ok((new_search_id.to_owned(), true))
    }
}

/// 单次风控事件（用于观察账号信任度趋势）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RiskEvent {
    /// 触发时间（毫秒时间戳）。
    pub triggered_at: i64,
    /// 触发时的 HTTP 状态码（461 / 471）。
    pub status: u16,
    /// 人工验证完成时间（`None` 表示该次仍处于暂停）。
    #[serde(default)]
    pub recovered_at: Option<i64>,
}

/// 历史风控事件最多保留条数（只留最近一段，避免文件无限增长）。
const RISK_HISTORY_LIMIT: usize = 20;

/// 风控事件状态（`~/.xhsctl/risk.json`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RiskState {
    /// 触发时间（毫秒时间戳）。
    #[serde(default)]
    pub triggered_at: Option<i64>,
    /// 触发时的 HTTP 状态码（461 / 471）。
    #[serde(default)]
    pub status: Option<u16>,
    /// 响应头 `verifyuuid`。
    #[serde(default)]
    pub verify_uuid: Option<String>,
    /// 响应头 `verifytype`。
    #[serde(default)]
    pub verify_type: Option<String>,
    /// 人工验证完成时间（`None` 表示仍处于暂停）。
    #[serde(default)]
    pub recovered_at: Option<i64>,
    /// 恢复后限流是否减半。
    #[serde(default)]
    pub rate_halved: bool,
    /// 历史风控事件（最近 `RISK_HISTORY_LIMIT` 条，最旧在前）。
    #[serde(default)]
    pub history: Vec<RiskEvent>,
}

impl RiskState {
    /// 是否处于风控暂停中（已触发且未人工恢复）。
    #[must_use]
    pub fn active(&self) -> bool {
        self.triggered_at.is_some() && self.recovered_at.is_none()
    }

    /// 记录一次风控事件（重新进入暂停状态）。
    pub fn record(
        &mut self,
        status: u16,
        verify_uuid: Option<String>,
        verify_type: Option<String>,
        timestamp_ms: i64,
    ) {
        self.triggered_at = Some(timestamp_ms);
        self.status = Some(status);
        self.verify_uuid = verify_uuid;
        self.verify_type = verify_type;
        self.recovered_at = None;
        // 同一事件不重复入历史（重试或重复写状态时 triggered_at 相同）。
        if self.history.last().map(|event| event.triggered_at) != Some(timestamp_ms) {
            self.history.push(RiskEvent {
                triggered_at: timestamp_ms,
                status,
                recovered_at: None,
            });
            if self.history.len() > RISK_HISTORY_LIMIT {
                let excess = self.history.len() - RISK_HISTORY_LIMIT;
                self.history.drain(..excess);
            }
        }
    }

    /// 旧状态文件没有 `history` 字段：用当前事件补一条，避免升级后计数为 0。
    fn backfill_history(&mut self) {
        if self.history.is_empty()
            && let Some(triggered_at) = self.triggered_at
            && let Some(status) = self.status
        {
            self.history.push(RiskEvent {
                triggered_at,
                status,
                recovered_at: self.recovered_at,
            });
        }
    }

    /// 人工验证完成：解除暂停并标记限流减半。
    pub fn recover(&mut self, timestamp_ms: i64) {
        self.recovered_at = Some(timestamp_ms);
        self.rate_halved = true;
        if let Some(triggered) = self.triggered_at
            && let Some(event) = self
                .history
                .iter_mut()
                .find(|event| event.triggered_at == triggered)
        {
            event.recovered_at = Some(timestamp_ms);
        }
    }
}

/// 风控状态文件读写（`<app_dir>/risk.json`）。
#[derive(Debug, Clone)]
pub struct RiskStore {
    path: PathBuf,
}

impl RiskStore {
    /// 默认位置：`<app_dir>/risk.json`。
    #[must_use]
    pub fn default_location() -> Self {
        Self {
            path: app_dir().join("risk.json"),
        }
    }

    /// 指定路径（测试用）。
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// 文件路径。
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取状态；文件不存在返回 `Ok(None)`。
    ///
    /// # Errors
    /// IO 或 JSON 解析失败。
    pub fn load(&self) -> Result<Option<RiskState>, String> {
        let state: Option<RiskState> = load_private(&self.path, "风控状态文件")?;
        Ok(state.map(|mut state| {
            state.backfill_history();
            state
        }))
    }

    /// 写入状态（创建目录；Unix 下文件权限 0600）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn save(&self, state: &RiskState) -> Result<(), String> {
        save_private(&self.path, state, "风控状态", "风控状态文件")
    }

    /// 删除状态文件（不存在视为成功）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn clear(&self) -> Result<(), String> {
        clear_private(&self.path, "风控状态文件")
    }
}

/// 每日请求预算的使用状态（`~/.xhsctl/budget.json`）。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BudgetState {
    /// UTC 日序号（`unix_ms / 86_400_000`）。
    #[serde(default)]
    pub day: i64,
    /// 当日已用请求数。
    #[serde(default)]
    pub used: u32,
}

/// 预算状态文件读写（`<app_dir>/budget.json`）。
///
/// 让日预算 800 次在多个 CLI / MCP 进程之间共享：每次取令牌后写回，
/// 启动时用 [`BudgetStore::restore_into`] 把已用次数灌进限流器。
#[derive(Debug, Clone)]
pub struct BudgetStore {
    path: PathBuf,
}

impl BudgetStore {
    /// 默认位置：`<app_dir>/budget.json`。
    #[must_use]
    pub fn default_location() -> Self {
        Self {
            path: app_dir().join("budget.json"),
        }
    }

    /// 指定路径（测试用）。
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// 文件路径。
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取状态；文件不存在返回 `Ok(None)`。
    ///
    /// # Errors
    /// IO 或 JSON 解析失败。
    pub fn load(&self) -> Result<Option<BudgetState>, String> {
        load_private(&self.path, "预算状态文件")
    }

    /// 写入状态（创建目录；Unix 下文件权限 0600）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn save(&self, state: &BudgetState) -> Result<(), String> {
        save_private(&self.path, state, "预算状态", "预算状态文件")
    }

    /// 删除状态文件（不存在视为成功）。
    ///
    /// # Errors
    /// IO 失败。
    pub fn clear(&self) -> Result<(), String> {
        clear_private(&self.path, "预算状态文件")
    }

    /// 把已持久化的 `(day, used)` 灌进限流器（文件缺失或损坏时静默跳过）。
    pub fn restore_into(&self, limiter: &mut crate::policy::RateLimiter) {
        if let Ok(Some(state)) = self.load() {
            limiter.restore_usage(state.day, state.used);
        }
    }

    /// 把限流器的当前 `(day, used)` 写回文件（best-effort）。
    pub fn persist(&self, limiter: &crate::policy::RateLimiter) {
        let (day, used) = limiter.usage();
        let _ = self.save(&BudgetState { day, used });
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(store.path())
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "Creator 会话文件权限应为 0600");
        }
        let loaded = store.load().expect("读取").expect("存在");
        assert_eq!(loaded.cookies, session.cookies);
        assert_eq!(loaded.ds_program, session.ds_program);
        store.clear().expect("清理");
        assert!(store.load().expect("再读").is_none());
    }

    #[test]
    fn index_store_roundtrip_and_clear_on_empty() {
        let dir = std::env::temp_dir().join(format!("xhsctl-index-test-{}", uuid::Uuid::new_v4()));
        let store = IndexStore::new(dir.join("index.json"));
        assert_eq!(store.load().expect("空"), Vec::<IndexEntry>::new());
        let entries = vec![
            IndexEntry {
                note_id: "n1".to_owned(),
                xsec_token: "tok1".to_owned(),
                xsec_source: "pc_search".to_owned(),
                title: "标题1".to_owned(),
                user_id: "u1".to_owned(),
                user_name: "作者".to_owned(),
            },
            IndexEntry {
                note_id: "n2".to_owned(),
                ..IndexEntry::default()
            },
        ];
        store.save(&entries).expect("save");
        let loaded = store.load().expect("load");
        assert_eq!(loaded, entries);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(store.path())
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "索引文件权限应为 0600");
        }
        // 空列表清空文件
        store.save(&[]).expect("save empty");
        assert!(!store.path().exists());
        assert_eq!(store.load().expect("empty"), Vec::<IndexEntry>::new());
    }

    #[test]
    fn risk_state_roundtrip_and_transitions() {
        let dir = std::env::temp_dir().join(format!("xhsctl-test-{}", uuid::Uuid::new_v4()));
        let store = RiskStore::new(dir.join("risk.json"));
        assert!(store.load().expect("空").is_none());
        let mut state = RiskState::default();
        assert!(!state.active());
        state.record(
            461,
            Some("uuid-1".to_owned()),
            Some("slide".to_owned()),
            1000,
        );
        assert!(state.active());
        store.save(&state).expect("save");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(store.path())
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "风控状态文件权限应为 0600");
        }
        let loaded = store.load().expect("load").expect("some");
        assert!(loaded.active());
        assert_eq!(loaded.status, Some(461));
        assert_eq!(loaded.verify_uuid.as_deref(), Some("uuid-1"));
        assert_eq!(loaded.history.len(), 1, "每次触发都进历史");
        assert_eq!(loaded.history[0].triggered_at, 1000);
        assert_eq!(loaded.history[0].recovered_at, None);
        let mut loaded = loaded;
        loaded.recover(2000);
        assert!(!loaded.active());
        assert!(loaded.rate_halved);
        assert_eq!(
            loaded.history[0].recovered_at,
            Some(2000),
            "恢复时间回填到历史"
        );

        // 多次触发各自留痕；同一 triggered_at 不重复入历史。
        loaded.record(471, None, None, 3000);
        loaded.record(471, None, None, 3000);
        assert_eq!(loaded.history.len(), 2);
        assert_eq!(loaded.history[1].status, 471);
        // 历史有上限，只留最近一段。
        for index in 0..40 {
            loaded.record(461, None, None, 4000 + index);
        }
        assert_eq!(loaded.history.len(), RISK_HISTORY_LIMIT);
        assert_eq!(loaded.history.last().expect("末条").triggered_at, 4000 + 39);
        // 回到已恢复状态，不影响后续断言。
        loaded.recover(9000);
        assert!(!loaded.active());
        store.save(&loaded).expect("save recovered");
        let again = store.load().expect("load").expect("some");
        assert!(!again.active());
        assert!(again.rate_halved);
        store.clear().expect("clear");
        assert!(store.load().expect("empty").is_none());
    }

    #[test]
    fn risk_state_backfills_history_from_legacy_file() {
        let dir = std::env::temp_dir().join(format!("xhsctl-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("risk.json");
        // 升级前写下的状态文件：没有 history 字段。
        std::fs::write(
            &path,
            r#"{"triggered_at":1000,"status":461,"verify_uuid":"u","verify_type":"124","recovered_at":2000,"rate_halved":true}"#,
        )
        .expect("write");
        let state = RiskStore::new(path).load().expect("load").expect("some");
        assert_eq!(state.history.len(), 1, "旧文件应回填当前事件");
        assert_eq!(state.history[0].triggered_at, 1000);
        assert_eq!(state.history[0].recovered_at, Some(2000));
        // 没有触发记录的文件不应凭空造历史。
        let empty = RiskState::default();
        assert!(empty.history.is_empty());
    }

    #[test]
    fn budget_state_roundtrip_and_restore() {
        let dir = std::env::temp_dir().join(format!("xhsctl-test-{}", uuid::Uuid::new_v4()));
        let store = BudgetStore::new(dir.join("budget.json"));
        assert!(store.load().expect("空").is_none());

        let mut limiter =
            crate::policy::RateLimiter::new(crate::policy::RateLimitConfig::default());
        store
            .save(&BudgetState {
                day: 20_000,
                used: 17,
            })
            .expect("save");
        store.restore_into(&mut limiter);
        assert_eq!(limiter.usage(), (20_000, 17));
        assert_eq!(limiter.remaining_today(), 783);

        limiter.restore_usage(20_001, 42);
        store.persist(&limiter);
        let loaded = store.load().expect("load").expect("some");
        assert_eq!(
            loaded,
            BudgetState {
                day: 20_001,
                used: 42
            }
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(store.path())
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "预算文件权限应为 0600");
        }
        store.clear().expect("clear");
        assert!(store.load().expect("empty").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn private_write_replaces_existing_file_with_0600() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("xhsctl-atomic-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("secret.json");
        std::fs::write(&path, "old").expect("old");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        write_private(&path, "new").expect("write");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "new");
        assert_eq!(
            std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777,
            0o600
        );
        let names: Vec<String> = std::fs::read_dir(&dir)
            .expect("dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["secret.json".to_owned()], "不应残留临时文件");
    }

    #[test]
    fn search_session_store_reuses_and_prunes() {
        let dir = std::env::temp_dir().join(format!("xhsctl-search-{}", uuid::Uuid::new_v4()));
        let store = SearchSessionStore::new(dir.join("search_sessions.json"));
        let (id, is_new) = store
            .acquire("coffee\u{1f}general\u{1f}0", "sid-1", 1_000)
            .expect("new");
        assert_eq!(id, "sid-1");
        assert!(is_new);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(store.path())
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "搜索会话文件权限应为 0600");
        }
        let (id, is_new) = store
            .acquire("coffee\u{1f}general\u{1f}0", "sid-2", 2_000)
            .expect("reuse");
        assert_eq!(id, "sid-1");
        assert!(!is_new);
        // 过期后重新生成
        let (id, is_new) = store
            .acquire(
                "coffee\u{1f}general\u{1f}0",
                "sid-2",
                2_000 + SearchSessionStore::TTL_MS + 1,
            )
            .expect("expired");
        assert_eq!(id, "sid-2");
        assert!(is_new);
        let _ = std::fs::remove_dir_all(dir);
    }
}
