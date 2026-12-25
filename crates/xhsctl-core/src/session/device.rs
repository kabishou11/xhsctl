//! PC 设备档案：Cookie / storage / 会话 / b1 / 材料的编排层（§3.4–§3.12）。
//!
//! 纯状态对象，不做 I/O；登录链与业务层在它之上取签名材料、回写 Cookie。

use std::sync::Arc;

use indexmap::IndexMap;

use crate::http::cookies::{cookie_header, parse_cookie_kv_strict, pc_document_cookie};
use crate::params::ParamsError;
use crate::profile::PcReleaseProfile;
use crate::session::b1_runtime::PcB1RuntimeState;
use crate::session::context::{PcSignContext, pc_next_sign_context};
use crate::session::state::{PcSessionState, SessionError, SessionRecovery, now_ms};
use crate::sign::b1::generate_b1;

use super::material::PcMnsStages;
use super::parse_dsl_value;

/// PC 设备档案。
#[derive(Debug, Clone)]
pub struct PcDeviceProfile {
    /// Cookie 有序映射（PC 严格解析：无 `=` 的段丢弃；`acw_tc` 由上层抽离）。
    pub cookie_map: IndexMap<String, String>,
    /// localStorage。
    pub local_storage: IndexMap<String, String>,
    /// sessionStorage。
    pub session_storage: IndexMap<String, String>,
    /// 非空时 `current_b1` 恒返回它。
    pub fixed_b1: String,
    /// 当前 Web 构建号（与签名上下文共享）。
    pub web_build: Arc<str>,
    /// 随 `web_build` 联动的版本组（共享只读，请求上下文按 Arc 复用）。
    pub release: Arc<PcReleaseProfile>,
    /// 默认 b1 状态（业务请求逐次现算）。
    pub b1_state: PcB1RuntimeState,
    /// 会话状态机。
    pub session: PcSessionState,
    /// 三档材料（可覆盖）。
    pub mns_stages: PcMnsStages,
    /// DS 锚点值（`getdss()` 数字串）。
    pub dsl: String,
    /// 具名 b1 状态缓存（登录链按名取用）。
    named_b1_states: std::collections::HashMap<String, PcB1RuntimeState>,
    /// 具名 b1 值缓存（永不过期、永不重算）。
    named_b1_values: std::collections::HashMap<String, String>,
    /// `document_cookie()` 的缓存；所有 Cookie 写路径都会失效它。
    document_cookie_cache: std::cell::RefCell<Option<String>>,
}

/// 构造输入。
#[derive(Debug, Clone, Default)]
pub struct PcDeviceProfileInput {
    /// 初始 Cookie 头串。
    pub cookies: String,
    /// localStorage。
    pub local_storage: IndexMap<String, String>,
    /// sessionStorage。
    pub session_storage: IndexMap<String, String>,
    /// 固定 b1（重放用）。
    pub fixed_b1: String,
    /// 指定 webBuild（空则取 Cookie `webBuild`，再退模板值）。
    pub web_build: String,
    /// DS 锚点（可为 `"dsllt;dsl"` 旧格式）。
    pub dsl: String,
}

impl PcDeviceProfile {
    /// 按上游构造流程建档（§3.4 `__post_init__`）。
    ///
    /// # Errors
    /// Cookie `loadts` 等数值字段非法返回 [`SessionError::BadNumber`]。
    pub fn new(input: &PcDeviceProfileInput) -> Result<Self, SessionError> {
        // 1) PC 严格解析
        let cookie_map = parse_cookie_kv_strict(&input.cookies);
        // 2-4) 会话恢复
        let mut session = PcSessionState::recover(&SessionRecovery {
            cookie: &cookie_map,
            local_storage: &input.local_storage,
            session_storage: &input.session_storage,
            started: now_ms(),
            ..SessionRecovery::default()
        })?;
        // 5) 顺带生成 XHS_TAB_DEVICE_ID / XHS_RWP_FINGERPRINT
        session.ensure_tab_device_id();
        session.ensure_rwp_fingerprint(None);
        // 6) storage 同步
        let mut local_storage = input.local_storage.clone();
        let mut session_storage = input.session_storage.clone();
        Self::sync_storage(&session, &mut local_storage, &mut session_storage);
        // 7) 默认 b1 状态
        let started = session.loadts;
        let b1_state = PcB1RuntimeState::reference(Some(started), "")?;
        // 8-9) webBuild 解析与版本组联动
        let web_build = if input.web_build.is_empty() {
            cookie_map
                .get("webBuild")
                .filter(|value| !value.is_empty())
                .cloned()
                .unwrap_or_else(|| "6.57.6".to_owned())
        } else {
            input.web_build.clone()
        };
        let release = Arc::new(PcReleaseProfile::v6_57_6().sync_for_web_build(&web_build));
        let mut profile = Self {
            cookie_map,
            local_storage,
            session_storage,
            fixed_b1: input.fixed_b1.clone(),
            web_build: web_build.into(),
            release,
            b1_state,
            session,
            mns_stages: PcMnsStages::reference(),
            dsl: String::new(),
            named_b1_states: std::collections::HashMap::new(),
            named_b1_values: std::collections::HashMap::new(),
            document_cookie_cache: std::cell::RefCell::new(None),
        };
        // _set_dsl
        let (dsllt, dsl) = parse_dsl_value(&input.dsl);
        dsl.clone_into(&mut profile.dsl);
        if let Some(dsllt) = dsllt {
            profile.session.dsllt = dsllt;
        }
        Ok(profile)
    }

    /// 冷启动建档（登录链 P1：空 Cookie、`seq=0`、未就绪）。
    #[must_use]
    pub fn cold_start(loadts: i64) -> Self {
        let mut session = PcSessionState::cold_start(loadts);
        session.ensure_tab_device_id();
        session.ensure_rwp_fingerprint(None);
        let b1_state = PcB1RuntimeState::reference(Some(loadts), "").expect("基表档案名合法");
        let mut local_storage = IndexMap::new();
        let mut session_storage = IndexMap::new();
        Self::sync_storage(&session, &mut local_storage, &mut session_storage);
        let release = PcReleaseProfile::v6_57_6();
        let web_build = Arc::from(release.web_build.as_str());
        Self {
            web_build,
            release: Arc::new(release),
            cookie_map: IndexMap::new(),
            local_storage,
            session_storage,
            fixed_b1: String::new(),
            b1_state,
            session,
            mns_stages: PcMnsStages::reference(),
            dsl: String::new(),
            named_b1_states: std::collections::HashMap::new(),
            named_b1_values: std::collections::HashMap::new(),
            document_cookie_cache: std::cell::RefCell::new(None),
        }
    }

    /// 把会话值以字符串写回 storage（§3.12 `_sync_storage_maps`）。
    fn sync_storage(
        session: &PcSessionState,
        local_storage: &mut IndexMap<String, String>,
        session_storage: &mut IndexMap<String, String>,
    ) {
        local_storage.insert("dsllt".to_owned(), session.dsllt.to_string());
        local_storage.insert(
            "last_tiga_update_time".to_owned(),
            session.last_tiga_update_time.to_string(),
        );
        local_storage.insert("p1".to_owned(), session.profile_count.to_string());
        local_storage.insert("sc".to_owned(), session.sign_count.to_string());
        if session
            .rwp_login_token
            .as_object()
            .is_some_and(|map| !map.is_empty())
        {
            local_storage.insert(
                "RWP_LOGIN_TOKEN".to_owned(),
                serde_json::to_string(&session.rwp_login_token).unwrap_or_default(),
            );
        }
        session_storage.insert(
            "XHS_TAB_DEVICE_ID".to_owned(),
            session.tab_device_id.clone(),
        );
        session_storage.insert(
            "XHS_RWP_FINGERPRINT".to_owned(),
            session.rwp_fingerprint.clone(),
        );
    }

    /// 线上 Cookie 头串。
    #[must_use]
    pub fn cookie_header(&self) -> String {
        cookie_header(&self.cookie_map)
    }

    /// 签名用 Cookie 视图（黑名单剔除）；按 Cookie 表缓存，写路径负责失效。
    #[must_use]
    pub fn document_cookie(&self) -> String {
        if let Some(cached) = self.document_cookie_cache.borrow().as_deref() {
            return cached.to_owned();
        }
        let value = pc_document_cookie(&self.cookie_map);
        self.document_cookie_cache.replace(Some(value.clone()));
        value
    }

    fn invalidate_document_cookie(&mut self) {
        self.document_cookie_cache.replace(None);
    }

    /// 写入/覆盖 Cookie 并移到末尾（等效先删后插），同时失效签名 Cookie 缓存。
    pub fn set_cookie(&mut self, name: &str, value: impl Into<String>) {
        self.cookie_map.shift_remove(name);
        self.cookie_map.insert(name.to_owned(), value.into());
        self.invalidate_document_cookie();
    }

    /// 删除 Cookie 并失效签名 Cookie 缓存。
    pub fn remove_cookie(&mut self, name: &str) {
        self.cookie_map.shift_remove(name);
        self.invalidate_document_cookie();
    }

    /// 把已有 Cookie 移到末尾（等价于 `shift_remove_entry` + `insert`）。
    pub fn move_cookie_to_end(&mut self, name: &str) {
        if let Some((key, value)) = self.cookie_map.shift_remove_entry(name) {
            self.cookie_map.insert(key, value);
            self.invalidate_document_cookie();
        }
    }

    /// 合并响应 Cookie（§3.6 `update_cookies`，只增改不删除）。
    pub fn update_cookies(&mut self, updates: &str) {
        let old_websectiga = self.cookie_map.get("websectiga").cloned();
        for (name, value) in parse_cookie_kv_strict(updates) {
            self.cookie_map.insert(name, value);
        }
        self.invalidate_document_cookie();
        let value_of = |map: &IndexMap<String, String>, name: &str| {
            map.get(name).filter(|value| !value.is_empty()).cloned()
        };
        // webBuild 非空 → 联动版本组
        if let Some(web_build) = value_of(&self.cookie_map, "webBuild") {
            self.release = Arc::new(PcReleaseProfile::v6_57_6().sync_for_web_build(&web_build));
            self.web_build = Arc::from(web_build);
        }
        if let Some(loadts) = value_of(&self.cookie_map, "loadts")
            && let Ok(loadts) = loadts.trim().parse::<i64>()
        {
            self.session.loadts = loadts;
        }
        if let Some(ets) = value_of(&self.cookie_map, "ets")
            && let Ok(ets) = ets.trim().parse::<i64>()
        {
            self.session.ets = ets;
        }
        if let Some(unread) = value_of(&self.cookie_map, "unread") {
            self.session.unread_state = serde_json::from_str::<serde_json::Value>(&unread)
                .ok()
                .filter(serde_json::Value::is_object)
                .unwrap_or_else(|| serde_json::json!({}));
        }
        // websectiga 变化 → tiga 时间戳
        if let Some(new_websectiga) = value_of(&self.cookie_map, "websectiga")
            && old_websectiga.as_deref() != Some(new_websectiga.as_str())
        {
            self.session.mark_tiga_updated(None);
        }
        if value_of(&self.cookie_map, "gid").is_some() {
            self.session.fingerprint_ready = true;
        }
        Self::sync_storage(
            &self.session,
            &mut self.local_storage,
            &mut self.session_storage,
        );
    }

    /// 写入 DS 锚点（`"dsllt;dsl"` 旧格式会顺带推进 `dsllt`）。
    pub fn set_dsl(&mut self, value: &str) {
        let (dsllt, dsl) = parse_dsl_value(value);
        dsl.clone_into(&mut self.dsl);
        if let Some(dsllt) = dsllt {
            self.session.dsllt = dsllt;
        }
    }

    /// `"dsllt;dsl"`（`dsl` 为空报错；`dsllt` 按阈值推进）。
    pub fn dsl_pair(
        &mut self,
        timestamp_ms: Option<i64>,
        refreshed: bool,
    ) -> Result<String, ParamsError> {
        if self.dsl.is_empty() {
            return Err(ParamsError::MissingDslPair);
        }
        let timestamp = timestamp_ms.filter(|ts| *ts != 0).unwrap_or_else(now_ms);
        let dsllt = self.session.ensure_dsllt(timestamp, refreshed);
        Ok(format!("{dsllt};{}", self.dsl))
    }

    /// 签名上下文（`webSsk` 从 localStorage 取）。
    ///
    /// # Errors
    /// 见 [`crate::session::pc_next_sign_context`]。
    pub fn next_sign_context(
        &mut self,
        api: &str,
        explicit_tier: Option<&str>,
        mns_profile: Option<&str>,
        timestamp_ms: Option<i64>,
        version: Option<u32>,
    ) -> Result<PcSignContext, SessionError> {
        let web_ssk = self
            .local_storage
            .get("webSsk")
            .filter(|value| !value.is_empty())
            .map(String::as_str);
        pc_next_sign_context(
            api,
            explicit_tier,
            mns_profile,
            timestamp_ms,
            version,
            &mut self.session,
            &self.mns_stages,
            &self.release,
            self.web_build.clone(),
            web_ssk,
        )
    }

    /// 当前 b1（§3.11 `current_b1`）。
    ///
    /// 具名分支按名缓存（永不过期）；默认分支每次现算。
    #[must_use]
    pub fn current_b1(&mut self, timestamp_ms: Option<i64>, profile_name: Option<&str>) -> String {
        if !self.fixed_b1.is_empty() {
            return self.fixed_b1.clone();
        }
        let Some(profile_name) = profile_name else {
            let timestamp = timestamp_ms.filter(|ts| *ts != 0).unwrap_or_else(now_ms);
            return generate_b1(&self.b1_state.to_b1_options(timestamp));
        };
        if let Some(cached) = self.named_b1_values.get(profile_name) {
            return cached.clone();
        }
        let state = self
            .named_b1_states
            .entry(profile_name.to_owned())
            .or_insert_with(|| {
                PcB1RuntimeState::reference(Some(self.session.loadts), profile_name)
                    .expect("已知名档案")
            });
        let timestamp = match state.generated_at_offset_ms {
            Some(offset) => self.session.loadts + offset,
            None => timestamp_ms.filter(|ts| *ts != 0).unwrap_or_else(now_ms),
        };
        let value = generate_b1(&state.to_b1_options(timestamp));
        self.named_b1_values
            .insert(profile_name.to_owned(), value.clone());
        value
    }

    /// 显式置位指纹就绪（顺带回写 storage）。
    pub fn mark_fingerprint_ready(&mut self, ready: bool) {
        self.session.fingerprint_ready = ready;
        Self::sync_storage(
            &self.session,
            &mut self.local_storage,
            &mut self.session_storage,
        );
    }

    /// 状态快照（§3.12 `state_snapshot`）。
    #[must_use]
    pub fn state_snapshot(&mut self) -> serde_json::Value {
        let mut snapshot = self.session.snapshot();
        if let Some(map) = snapshot.as_object_mut() {
            map.insert("webBuild".to_owned(), self.web_build.to_string().into());
            map.insert("xsecappid".to_owned(), self.release.app_id.clone().into());
        }
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_from_cookies_and_storage() {
        let mut local = IndexMap::new();
        local.insert("dsllt".to_owned(), "111".to_owned());
        local.insert("p1".to_owned(), "3".to_owned());
        let mut session_storage = IndexMap::new();
        session_storage.insert("XHS_TAB_DEVICE_ID".to_owned(), "tab".to_owned());
        let profile = PcDeviceProfile::new(&PcDeviceProfileInput {
            cookies: "loadts=222; ets=333; gid=g; webBuild=6.32.2; websectiga=abc".to_owned(),
            local_storage: local,
            session_storage,
            ..PcDeviceProfileInput::default()
        })
        .expect("建档");
        assert_eq!(profile.session.loadts, 222);
        assert_eq!(profile.session.dsllt, 111, "localStorage dsllt");
        assert_eq!(profile.session.ets, 333);
        assert!(profile.session.fingerprint_ready, "gid");
        assert_eq!(profile.web_build.as_ref(), "6.32.2");
        assert_eq!(profile.release.sign_version, "4.3.7", "版本组联动");
        assert_eq!(
            profile
                .session_storage
                .get("XHS_TAB_DEVICE_ID")
                .map(String::as_str),
            Some("tab")
        );
        // 无 = 的段被 PC 严格解析丢弃
        assert!(!profile.cookie_map.contains_key("broken"));
    }

    #[test]
    fn bad_loadts_is_rejected() {
        assert!(
            PcDeviceProfile::new(&PcDeviceProfileInput {
                cookies: "loadts=abc".to_owned(),
                ..PcDeviceProfileInput::default()
            })
            .is_err()
        );
    }

    #[test]
    fn update_cookies_merges_and_reacts() {
        let mut profile = PcDeviceProfile::cold_start(1_000);
        // 只增改：位置保持
        profile
            .cookie_map
            .insert("a1".to_owned(), "first".to_owned());
        profile.update_cookies("a1=second; web_session=s; gid=g1");
        assert_eq!(
            profile.cookie_map.get("a1").map(String::as_str),
            Some("second")
        );
        let keys: Vec<&str> = profile.cookie_map.keys().map(String::as_str).collect();
        assert_eq!(keys, ["a1", "web_session", "gid"], "a1 占先位");
        assert!(profile.session.fingerprint_ready, "gid 置就绪");
        // webBuild 联动
        profile.update_cookies("webBuild=6.32.2");
        assert_eq!(profile.release.sign_version, "4.3.7");
        // loadts / ets
        profile.update_cookies("loadts=5; ets=6");
        assert_eq!(profile.session.loadts, 5);
        assert_eq!(profile.session.ets, 6);
        // websectiga 变化推进 tiga
        let before = profile.session.last_tiga_update_time;
        profile.update_cookies("websectiga=new-value");
        assert!(profile.session.last_tiga_update_time >= before);
        assert!(profile.session.last_tiga_update_time > 0);
    }

    #[test]
    fn set_dsl_parses_legacy_format() {
        let mut profile = PcDeviceProfile::cold_start(1_000);
        profile.set_dsl("1792000000123;a3x9");
        assert_eq!(profile.dsl, "a3x9");
        assert_eq!(profile.session.dsllt, 1_792_000_000_123);
        profile.set_dsl("plainvalue");
        assert_eq!(profile.dsl, "plainvalue");
        // dsl_pair：阈值推进
        let pair = profile
            .dsl_pair(Some(1_792_000_000_123 + 899_999), false)
            .expect("配对");
        assert_eq!(pair, "1792000000123;plainvalue");
        let advanced = profile
            .dsl_pair(Some(1_792_000_000_123 + 900_000), false)
            .expect("配对");
        assert_eq!(advanced, "1792000900123;plainvalue");
    }

    #[test]
    fn current_b1_named_cache_and_fixed() {
        let mut profile = PcDeviceProfile::cold_start(1_000_000);
        let first = profile.current_b1(Some(1), Some("login"));
        let second = profile.current_b1(Some(999), Some("login"));
        assert_eq!(first, second, "具名缓存永不过期");
        assert_ne!(first, "");
        assert_eq!(first.len() % 4, 0, "b1 长度是 4 的倍数");
        assert!(first.len() >= 500, "b1 长度门禁");

        // 固定 b1 恒返回
        profile.fixed_b1 = "FIXED".to_owned();
        assert_eq!(profile.current_b1(None, Some("login")), "FIXED");

        // 默认分支：每次现算（now 不同，输出不同——概率性但 loadts 偏移固定）
        profile.fixed_b1.clear();
        let default_b1 = profile.current_b1(Some(2_000), None);
        assert_ne!(default_b1, first);
    }

    #[test]
    fn state_snapshot_has_profile_keys() {
        let mut profile = PcDeviceProfile::cold_start(1_000);
        let snapshot = profile.state_snapshot();
        assert_eq!(snapshot["webBuild"], "6.57.6");
        assert_eq!(snapshot["xsecappid"], "xhs-pc-web");
        assert_eq!(snapshot["mnsSeq"], 0);
    }

    #[test]
    fn document_cookie_is_cached_and_invalidated_on_every_write_path() {
        let mut profile = PcDeviceProfile::new(&PcDeviceProfileInput {
            cookies: "a1=abc; web_session=s; webId=w".to_owned(),
            ..PcDeviceProfileInput::default()
        })
        .expect("建档");
        assert_eq!(profile.document_cookie(), "a1=abc; webId=w");
        // 命中缓存
        assert_eq!(profile.document_cookie(), "a1=abc; webId=w");

        profile.set_cookie("webId", "w2");
        assert_eq!(profile.document_cookie(), "a1=abc; webId=w2");

        profile.remove_cookie("webId");
        assert_eq!(profile.document_cookie(), "a1=abc");

        profile.set_cookie("webId", "w3");
        profile.move_cookie_to_end("a1");
        assert_eq!(profile.document_cookie(), "webId=w3; a1=abc");

        profile.update_cookies("web_session=s2; new=1");
        let updated = profile.document_cookie();
        assert_eq!(updated, "webId=w3; a1=abc; new=1", "{updated}");
        assert!(!updated.contains("web_session"), "{updated}");
    }
}
