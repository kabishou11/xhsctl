//! 会话状态：计数器、时间锚点、就绪标志与快照。
//!
//! `PcSessionState` 对应 `xhs_utils/xhs_pc/state.py` 的 `PcSessionState`
//! （§3.3），`CreatorSessionState` 对应 `xhs_utils/xhs_creator/state.py` 的
//! `CreatorSessionState`（§4.3）。设备档案（`PcDeviceProfile`）对它们的
//! 编排属于登录链里程碑，本模块只做纯状态机。

use indexmap::IndexMap;
use serde_json::Value;

use super::{DS_REFRESH_INTERVAL_MS, TIGA_REFRESH_INTERVAL_MS, normalize_ets_timestamp};

/// 会话状态错误。
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SessionError {
    /// 显式 MNS 档位不合法（PC 文案）。
    #[error("unsupported mns tier: {0}")]
    UnsupportedTier(String),
    /// 显式 MNS 档位不合法（Creator 文案）。
    #[error("unsupported Creator MNS tier: {0}")]
    UnsupportedCreatorTier(String),
    /// `envFpTail` 长度不是 14 字节。
    #[error("MNS envFpTail 必须为 14 bytes，当前 {len}")]
    BadEnvFpTail {
        /// 实际字节数（按十六进制长度折半）。
        len: usize,
    },
    /// `envFpTailHex` 含非十六进制字符。
    #[error("MNS stage requires valid envFpTailHex")]
    BadEnvFpTailHex,
    /// 会话恢复时数值字段解析失败。
    #[error("session 字段 {field} 不是整数: {value}")]
    BadNumber {
        /// 字段名。
        field: String,
        /// 原始值。
        value: String,
    },
    /// 未知的 PC b1 档案名。
    #[error("unknown PC b1 profile {0:?}; available: login")]
    UnknownPcB1Profile(String),
    /// 未知的 Creator b1 档案名。
    #[error("unknown Creator b1 profile {0:?}; available: login, note_manager")]
    UnknownCreatorB1Profile(String),
    /// 未知的 PC MNS 档案名。
    #[error("unknown PC MNS profile {name:?}; available: {available}")]
    UnknownPcMnsProfile {
        /// 档案名。
        name: String,
        /// 可用列表（排序后拼接）。
        available: String,
    },
    /// PC MNS 档案档位与解析结果不匹配。
    #[error("PC MNS profile {name:?} tier mismatch: {material} != {resolved}")]
    PcMnsProfileTierMismatch {
        /// 档案名。
        name: String,
        /// 档案的档位。
        material: String,
        /// 解析出的档位。
        resolved: String,
    },
    /// 未知的 Creator MNS 档案名。
    #[error("unknown Creator MNS profile {name:?}; available: {available}")]
    UnknownCreatorMnsProfile {
        /// 档案名。
        name: String,
        /// 可用列表。
        available: String,
    },
    /// Creator MNS 档案档位与解析结果不匹配。
    #[error("Creator MNS profile {name:?} uses {material}, request resolved to {resolved}")]
    CreatorMnsProfileTierMismatch {
        /// 档案名。
        name: String,
        /// 档案的档位。
        material: String,
        /// 解析出的档位。
        resolved: String,
    },
}

/// 当前毫秒时间戳。
#[must_use]
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

/// 从 Cookie / localStorage / sessionStorage 恢复会话的输入。
#[derive(Debug, Clone, Copy)]
pub struct SessionRecovery<'a> {
    /// Cookie 有序映射（共享解析语义）。
    pub cookie: &'a IndexMap<String, String>,
    /// localStorage（字符串映射）。
    pub local_storage: &'a IndexMap<String, String>,
    /// sessionStorage（字符串映射）。
    pub session_storage: &'a IndexMap<String, String>,
    /// 兜底时刻（毫秒）：Cookie 没有 `loadts` 时用它。
    pub started: i64,
    /// Creator 专用：Cookie 是否带 `websectiga`。
    pub has_websectiga: bool,
    /// Creator 专用：Cookie 是否带 `gid`。
    pub has_gid: bool,
    /// Creator 专用：是否已有 `dsl` 值。
    pub has_dsl: bool,
}

static EMPTY_MAP: std::sync::LazyLock<IndexMap<String, String>> =
    std::sync::LazyLock::new(IndexMap::new);

impl Default for SessionRecovery<'_> {
    fn default() -> Self {
        Self {
            cookie: &EMPTY_MAP,
            local_storage: &EMPTY_MAP,
            session_storage: &EMPTY_MAP,
            started: 0,
            has_websectiga: false,
            has_gid: false,
            has_dsl: false,
        }
    }
}

impl SessionRecovery<'_> {
    /// Cookie 值（不存在或空串视为无值）。
    fn cookie_value(&self, name: &str) -> Option<&str> {
        self.cookie
            .get(name)
            .filter(|value| !value.is_empty())
            .map(String::as_str)
    }

    /// localStorage 值。
    fn local(&self, name: &str) -> Option<&str> {
        self.local_storage
            .get(name)
            .filter(|value| !value.is_empty())
            .map(String::as_str)
    }

    /// sessionStorage 值。
    fn session(&self, name: &str) -> Option<&str> {
        self.session_storage
            .get(name)
            .filter(|value| !value.is_empty())
            .map(String::as_str)
    }
}

/// 解析整数（对应 Python `int()`；非整数串报错）。
fn parse_int(field: &'static str, value: &str) -> Result<i64, SessionError> {
    value
        .trim()
        .parse::<i64>()
        .map_err(|_| SessionError::BadNumber {
            field: field.to_owned(),
            value: value.to_owned(),
        })
}

/// 解析 JSON 对象：映射或 JSON 文本，解析失败得空对象（`_json_object`）。
fn json_object(text: Option<&str>) -> Value {
    match text {
        Some(raw) => serde_json::from_str::<Value>(raw)
            .ok()
            .filter(serde_json::Value::is_object)
            .unwrap_or_else(|| serde_json::json!({})),
        None => serde_json::json!({}),
    }
}

/// PC 会话状态（§3.3）。
#[derive(Debug, Clone, PartialEq)]
pub struct PcSessionState {
    /// 页面加载时刻（毫秒）。
    pub loadts: i64,
    /// DS 锚点时间戳（`X-S-Common.x12` 的前半）。
    pub dsllt: i64,
    /// Cookie `ets`。
    pub ets: i64,
    /// MNS 请求序号（首个签名值是 1）。
    pub mns_seq: i64,
    /// 指纹是否就绪（决定自动档位）。
    pub fingerprint_ready: bool,
    /// 最近一次 websectiga 更新时刻。
    pub last_tiga_update_time: i64,
    /// webprofile 成功上报次数。
    pub profile_count: i64,
    /// 签名次数（上游无调用方，恒为初值；快照键 `sc`）。
    pub sign_count: i64,
    /// 标签页设备 ID（为空时生成 UUIDv4）。
    pub tab_device_id: String,
    /// RWP 指纹（为空时置为时间戳字符串）。
    pub rwp_fingerprint: String,
    /// RWP 登录令牌（JSON 对象）。
    pub rwp_login_token: Value,
    /// Cookie `unread` 解析出的对象。
    pub unread_state: Value,
}

impl PcSessionState {
    /// 登录链冷启动（P1：`seq=0`、未就绪、`dsllt=loadts`）。
    #[must_use]
    pub fn cold_start(loadts: i64) -> Self {
        Self {
            loadts,
            dsllt: loadts,
            ets: normalize_ets_timestamp(loadts),
            mns_seq: 0,
            fingerprint_ready: false,
            last_tiga_update_time: 0,
            profile_count: 0,
            sign_count: 0,
            tab_device_id: String::new(),
            rwp_fingerprint: String::new(),
            rwp_login_token: serde_json::json!({}),
            unread_state: serde_json::json!({}),
        }
    }

    /// 从 Cookie / storage 恢复（§3.4 第 4 步）。
    ///
    /// # Errors
    /// `loadts` / `ets` 等数值字段不是整数返回 [`SessionError::BadNumber`]。
    pub fn recover(recovery: &SessionRecovery<'_>) -> Result<Self, SessionError> {
        let started = match recovery.cookie_value("loadts") {
            Some(value) => parse_int("loadts", value)?,
            None => recovery.started,
        };
        let loadts = started;
        let dsllt = match recovery.local("dsllt") {
            Some(value) => parse_int("dsllt", value)?,
            None => started,
        };
        let ets = match recovery.cookie_value("ets") {
            Some(value) => parse_int("ets", value)?,
            None => normalize_ets_timestamp(started),
        };
        let last_tiga_update_time = match recovery.local("last_tiga_update_time") {
            Some(value) => parse_int("last_tiga_update_time", value)?,
            None => 0,
        };
        let profile_count = match recovery.local("p1") {
            Some(value) => parse_int("p1", value)?,
            None => 0,
        };
        let sign_count = match recovery.local("sc") {
            Some(value) => parse_int("sc", value)?,
            None => 0,
        };
        Ok(Self {
            loadts,
            dsllt,
            ets,
            mns_seq: 0,
            fingerprint_ready: recovery.cookie_value("gid").is_some(),
            last_tiga_update_time,
            profile_count,
            sign_count,
            tab_device_id: recovery
                .session("XHS_TAB_DEVICE_ID")
                .unwrap_or("")
                .to_owned(),
            rwp_fingerprint: recovery
                .session("XHS_RWP_FINGERPRINT")
                .unwrap_or("")
                .to_owned(),
            rwp_login_token: json_object(recovery.local("RWP_LOGIN_TOKEN")),
            unread_state: json_object(recovery.cookie_value("unread")),
        })
    }

    /// MNS 序号：先加 1 再返回（首个值是 1）。
    pub fn next_seq(&mut self) -> i64 {
        self.mns_seq += 1;
        self.mns_seq
    }

    /// `dsllt` 推进：`force` 或距上次 `>= 900000` 时置为 `ts`；返回当前值。
    pub fn ensure_dsllt(&mut self, ts: i64, force: bool) -> i64 {
        if force || ts - self.dsllt >= DS_REFRESH_INTERVAL_MS {
            self.dsllt = ts;
        }
        self.dsllt
    }

    /// websectiga 是否“该刷新”（上游无调用方，仅可查询状态）。
    #[must_use]
    pub fn needs_tiga_refresh(&self, ts: i64) -> bool {
        self.last_tiga_update_time == 0
            || ts - self.last_tiga_update_time >= TIGA_REFRESH_INTERVAL_MS
    }

    /// 记录 websectiga 更新时刻（缺省取当前毫秒）。
    pub fn mark_tiga_updated(&mut self, ts: Option<i64>) {
        self.last_tiga_update_time = ts.unwrap_or_else(now_ms);
    }

    /// webprofile 上报成功：计数加 1 并置就绪（P7）。
    pub fn mark_profile_reported(&mut self) {
        self.profile_count += 1;
        self.fingerprint_ready = true;
    }

    /// 显式置位 / 复位指纹就绪（P6 `_activate` 成功后无条件置位）。
    pub fn mark_fingerprint_ready(&mut self, ready: bool) {
        self.fingerprint_ready = ready;
    }

    /// 标签页设备 ID：为空时生成 UUIDv4，返回当前值。
    pub fn ensure_tab_device_id(&mut self) -> String {
        if self.tab_device_id.is_empty() {
            self.tab_device_id = uuid::Uuid::new_v4().to_string();
        }
        self.tab_device_id.clone()
    }

    /// RWP 指纹：为空时置为时间戳字符串，返回当前值。
    pub fn ensure_rwp_fingerprint(&mut self, ts: Option<i64>) -> String {
        if self.rwp_fingerprint.is_empty() {
            self.rwp_fingerprint = ts.unwrap_or_else(now_ms).to_string();
        }
        self.rwp_fingerprint.clone()
    }

    /// RWP 登录令牌整体替换。
    pub fn set_rwp_login_token(&mut self, token: Value) {
        self.rwp_login_token = token;
    }

    /// 当前有效的 RWP 令牌：为空、`uid` 不匹配或 `expiredAt <= ts` 时清空并
    /// 返回 `None`。
    pub fn current_rwp_login_token(&mut self, user_id: &str, ts: i64) -> Option<Value> {
        if !self.rwp_login_token.is_object()
            || self
                .rwp_login_token
                .as_object()
                .is_some_and(serde_json::Map::is_empty)
        {
            return None;
        }
        let uid = self.rwp_login_token.get("uid").and_then(Value::as_str);
        let expired_at = self
            .rwp_login_token
            .get("expiredAt")
            .and_then(Value::as_i64);
        let invalid = match (uid, expired_at) {
            (Some(uid), _) if uid != user_id => true,
            (_, Some(expired_at)) if expired_at <= ts => true,
            _ => false,
        };
        if invalid {
            self.rwp_login_token = serde_json::json!({});
            return None;
        }
        Some(self.rwp_login_token.clone())
    }

    /// 状态快照（键序与上游 `snapshot()` 一致；`XHS_*` 键取值时顺带 ensure）。
    #[must_use]
    pub fn snapshot(&mut self) -> Value {
        let tab_device_id = self.ensure_tab_device_id();
        let rwp_fingerprint = self.ensure_rwp_fingerprint(None);
        serde_json::json!({
            "loadts": self.loadts,
            "dsllt": self.dsllt,
            "ets": self.ets,
            "mnsSeq": self.mns_seq,
            "fingerprintReady": self.fingerprint_ready,
            "lastTigaUpdateTime": self.last_tiga_update_time,
            "p1": self.profile_count,
            "sc": self.sign_count,
            "XHS_TAB_DEVICE_ID": tab_device_id,
            "XHS_RWP_FINGERPRINT": rwp_fingerprint,
            "RWP_LOGIN_TOKEN": self.rwp_login_token,
            "unread": self.unread_state,
        })
    }
}

/// Creator 会话状态（§4.3）。
#[derive(Debug, Clone, PartialEq)]
pub struct CreatorSessionState {
    /// 页面加载时刻（毫秒）。
    pub loadts: i64,
    /// DS 锚点时间戳。
    pub dsllt: i64,
    /// Cookie `ets`。
    pub ets: i64,
    /// MNS 请求序号。
    pub mns_seq: i64,
    /// DS 程序是否已安装（决定自动档位）。
    pub security_ready: bool,
    /// webprofile 成功次数（快照 `p1`）。
    pub profile_count: i64,
    /// 签名次数（快照 `sc`；无递增方法，恒为初值）。
    pub sign_count: i64,
}

impl CreatorSessionState {
    /// 从 Cookie / storage 恢复（§4.4 第 3 步）。
    ///
    /// # Errors
    /// 数值字段解析失败返回 [`SessionError::BadNumber`]。
    pub fn recover(recovery: &SessionRecovery<'_>) -> Result<Self, SessionError> {
        let started = match recovery.cookie_value("loadts") {
            Some(value) => parse_int("loadts", value)?,
            None => recovery.started,
        };
        let dsllt = match recovery.local("dsllt") {
            Some(value) => parse_int("dsllt", value)?,
            None => started,
        };
        let ets = match recovery.cookie_value("ets") {
            Some(value) => parse_int("ets", value)?,
            None => started,
        };
        let mns_seq = match recovery.local("mns_seq") {
            Some(value) => parse_int("mns_seq", value)?,
            None => 0,
        };
        let profile_count = match recovery.local("p1") {
            Some(value) => parse_int("p1", value)?,
            None => 0,
        };
        // sc 优先 sessionStorage，再 localStorage
        let sign_count = match recovery.session("sc").or_else(|| recovery.local("sc")) {
            Some(value) => parse_int("sc", value)?,
            None => 0,
        };
        Ok(Self {
            loadts: started,
            dsllt,
            ets,
            mns_seq,
            security_ready: recovery.has_websectiga || recovery.has_gid || recovery.has_dsl,
            profile_count,
            sign_count,
        })
    }

    /// MNS 序号：先加 1 再返回。
    pub fn next_seq(&mut self) -> i64 {
        self.mns_seq += 1;
        self.mns_seq
    }

    /// `dsllt` 推进（与 PC 同规则）。
    pub fn ensure_dsllt(&mut self, ts: i64, force: bool) -> i64 {
        if force || ts - self.dsllt >= DS_REFRESH_INTERVAL_MS {
            self.dsllt = ts;
        }
        self.dsllt
    }

    /// 安全上下文激活（C3：写入 `dsl`、`ds_program` 后调用）。
    pub fn activate_security(&mut self, ts: i64) {
        self.dsllt = ts;
        self.security_ready = true;
    }

    /// webprofile 上报成功：计数加 1。
    pub fn mark_profile_reported(&mut self) {
        self.profile_count += 1;
    }

    /// 状态快照（键序与上游一致）。
    #[must_use]
    pub fn snapshot(&self) -> Value {
        serde_json::json!({
            "loadts": self.loadts,
            "dsllt": self.dsllt,
            "ets": self.ets,
            "mnsSeq": self.mns_seq,
            "securityReady": self.security_ready,
            "p1": self.profile_count,
            "sc": self.sign_count,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use indexmap::indexmap;

    #[test]
    fn seq_increments_from_one() {
        let mut state = PcSessionState::cold_start(1_000);
        assert_eq!(state.next_seq(), 1);
        assert_eq!(state.next_seq(), 2);
        assert_eq!(state.mns_seq, 2);
    }

    #[test]
    fn dsllt_threshold_boundary() {
        let mut state = PcSessionState::cold_start(1_000);
        // 差 899999：不推进
        assert_eq!(
            state.ensure_dsllt(1_000 + DS_REFRESH_INTERVAL_MS - 1, false),
            1_000
        );
        // 差 900000：推进
        assert_eq!(
            state.ensure_dsllt(1_000 + DS_REFRESH_INTERVAL_MS, false),
            1_000 + DS_REFRESH_INTERVAL_MS
        );
        // force 无条件推进
        state.dsllt = 5_000;
        assert_eq!(state.ensure_dsllt(5_001, true), 5_001);
    }

    #[test]
    fn tiga_refresh_rules() {
        let mut state = PcSessionState::cold_start(1_000);
        // 从未更新过 → 该刷新
        assert!(state.needs_tiga_refresh(999_999));
        state.mark_tiga_updated(Some(2_000));
        assert!(!state.needs_tiga_refresh(2_000 + TIGA_REFRESH_INTERVAL_MS - 1));
        assert!(state.needs_tiga_refresh(2_000 + TIGA_REFRESH_INTERVAL_MS));
    }

    #[test]
    fn profile_reported_sets_ready() {
        let mut state = PcSessionState::cold_start(1_000);
        assert!(!state.fingerprint_ready);
        state.mark_profile_reported();
        assert!(state.fingerprint_ready);
        assert_eq!(state.profile_count, 1);
        state.mark_fingerprint_ready(false);
        assert!(!state.fingerprint_ready, "复位只有显式调用");
    }

    #[test]
    fn rwp_token_lifecycle() {
        let mut state = PcSessionState::cold_start(1_000);
        assert!(
            state.current_rwp_login_token("u1", 1_000).is_none(),
            "空令牌"
        );
        state.set_rwp_login_token(serde_json::json!({"uid": "u1", "expiredAt": 5_000}));
        assert!(
            state.current_rwp_login_token("u2", 1_000).is_none(),
            "uid 不匹配会清空"
        );
        assert!(
            state
                .rwp_login_token
                .as_object()
                .is_some_and(serde_json::Map::is_empty)
        );
        state.set_rwp_login_token(serde_json::json!({"uid": "u1", "expiredAt": 5_000}));
        assert!(
            state.current_rwp_login_token("u1", 5_000).is_none(),
            "expiredAt <= ts 过期"
        );
        state.set_rwp_login_token(serde_json::json!({"uid": "u1", "expiredAt": 5_000}));
        let token = state.current_rwp_login_token("u1", 4_999).expect("有效");
        assert_eq!(token["uid"], "u1");
    }

    #[test]
    fn pc_recovery_priorities() {
        let cookie = indexmap! {
            "loadts".to_owned() => "111".to_owned(),
            "ets".to_owned() => "222".to_owned(),
            "gid".to_owned() => "g".to_owned(),
            "unread".to_owned() => "{\"like\":2}".to_owned(),
        };
        let local = indexmap! {
            "dsllt".to_owned() => "333".to_owned(),
            "p1".to_owned() => "4".to_owned(),
            "RWP_LOGIN_TOKEN".to_owned() => "{\"uid\":\"u\"}".to_owned(),
        };
        let session = indexmap! {
            "XHS_TAB_DEVICE_ID".to_owned() => "tab-1".to_owned(),
        };
        let recovery = SessionRecovery {
            cookie: &cookie,
            local_storage: &local,
            session_storage: &session,
            started: 9_999,
            has_websectiga: false,
            has_gid: false,
            has_dsl: false,
        };
        let state = PcSessionState::recover(&recovery).expect("恢复");
        assert_eq!(state.loadts, 111, "Cookie loadts 优先");
        assert_eq!(state.dsllt, 333, "localStorage dsllt");
        assert_eq!(state.ets, 222);
        assert!(state.fingerprint_ready, "gid 存在");
        assert_eq!(state.profile_count, 4);
        assert_eq!(state.tab_device_id, "tab-1");
        assert_eq!(state.unread_state["like"], 2);
        assert_eq!(state.rwp_login_token["uid"], "u");

        // 缺省回退：loadts→started、dsllt→started、ets→normalize(started)
        let empty = indexmap! {};
        let fallback = PcSessionState::recover(&SessionRecovery {
            cookie: &empty,
            local_storage: &empty,
            session_storage: &empty,
            started: 1_231,
            ..SessionRecovery::default()
        })
        .expect("恢复");
        assert_eq!(fallback.loadts, 1_231);
        assert_eq!(fallback.dsllt, 1_231);
        assert_eq!(fallback.ets, 1_232, "末位为 1 的毫秒值加 1");
        assert!(!fallback.fingerprint_ready);

        // 非整数 loadts 报错
        let bad = indexmap! { "loadts".to_owned() => "abc".to_owned() };
        assert_eq!(
            PcSessionState::recover(&SessionRecovery {
                cookie: &bad,
                started: 1,
                ..SessionRecovery::default()
            }),
            Err(SessionError::BadNumber {
                field: "loadts".to_owned(),
                value: "abc".to_owned()
            })
        );
    }

    #[test]
    fn creator_recovery_security_ready_sources() {
        let empty = indexmap! {};
        let cookie = indexmap! {};
        for (has_websectiga, has_gid, has_dsl, expected) in [
            (true, false, false, true),
            (false, true, false, true),
            (false, false, true, true),
            (false, false, false, false),
        ] {
            let state = CreatorSessionState::recover(&SessionRecovery {
                cookie: &cookie,
                local_storage: &empty,
                session_storage: &empty,
                started: 7,
                has_websectiga,
                has_gid,
                has_dsl,
            })
            .expect("恢复");
            assert_eq!(state.security_ready, expected);
        }
        // mns_seq 从 localStorage 恢复
        let local = indexmap! { "mns_seq".to_owned() => "41".to_owned() };
        let state = CreatorSessionState::recover(&SessionRecovery {
            cookie: &cookie,
            local_storage: &local,
            session_storage: &empty,
            started: 7,
            ..SessionRecovery::default()
        })
        .expect("恢复");
        assert_eq!(state.mns_seq, 41);
    }

    #[test]
    fn creator_activate_security() {
        let mut state = CreatorSessionState::recover(&SessionRecovery {
            cookie: &indexmap! {},
            local_storage: &indexmap! {},
            session_storage: &indexmap! {},
            started: 100,
            ..SessionRecovery::default()
        })
        .expect("恢复");
        assert!(!state.security_ready);
        state.activate_security(55_000);
        assert!(state.security_ready);
        assert_eq!(state.dsllt, 55_000);
    }

    #[test]
    fn snapshot_key_order_matches_upstream() {
        let mut state = PcSessionState::cold_start(1_000);
        let snapshot = state.snapshot();
        let keys: Vec<&str> = snapshot
            .as_object()
            .expect("对象")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "loadts",
                "dsllt",
                "ets",
                "mnsSeq",
                "fingerprintReady",
                "lastTigaUpdateTime",
                "p1",
                "sc",
                "XHS_TAB_DEVICE_ID",
                "XHS_RWP_FINGERPRINT",
                "RWP_LOGIN_TOKEN",
                "unread",
            ]
        );
        // XHS_* 键取值时顺带生成
        assert_ne!(state.tab_device_id, "");
        assert_ne!(state.rwp_fingerprint, "");

        let creator = CreatorSessionState::recover(&SessionRecovery {
            cookie: &indexmap! {},
            local_storage: &indexmap! {},
            session_storage: &indexmap! {},
            started: 1,
            ..SessionRecovery::default()
        })
        .expect("恢复");
        let creator_snapshot = creator.snapshot();
        let creator_keys: Vec<&str> = creator_snapshot
            .as_object()
            .expect("对象")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            creator_keys,
            [
                "loadts",
                "dsllt",
                "ets",
                "mnsSeq",
                "securityReady",
                "p1",
                "sc"
            ]
        );
    }
}
