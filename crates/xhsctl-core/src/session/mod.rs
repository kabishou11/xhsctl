//! 会话状态机：seq / loadts / ets / dsllt / tiga / DS 刷新规则与 tier 决策树。
//!
//! 逐条对应上游 `xhs_utils/xhs_pc/state.py` 与 `xhs_utils/xhs_creator/state.py`
//! （`docs/spec/03-session-state.md`）：
//!
//! - [`material`]：MNS 档位材料（三档默认 + 登录链具名档案）与 tier 决策树；
//! - [`state`]：`PcSessionState` / `CreatorSessionState` 的计数器、时间锚点、
//!   就绪标志与快照；
//! - [`dsl`]：DS 锚点的常量与 `"dsllt;dsl"` 解析格式化。

pub mod b1_runtime;
pub mod context;
pub mod device;
pub mod dsl;
pub mod material;
pub mod state;

pub use b1_runtime::{
    B1Template, CREATOR_B1_NOTE_MANAGER, CREATOR_B1_REFERENCE, CreatorB1RuntimeState,
    PC_B1_PROFILE_LOGIN, PC_B1_REFERENCE, PcB1RuntimeState,
};
pub use context::{
    CreatorSignContext, PcSignContext, creator_next_sign_context, pc_next_sign_context,
};
pub use device::{PcDeviceProfile, PcDeviceProfileInput};
pub use dsl::{
    CREATOR_DSN_BOOTSTRAP, CREATOR_DSN_READY, PC_DSN_STATIC, format_dsl_pair,
    normalize_ets_timestamp, parse_dsl_value,
};
pub use material::{
    CreatorMnsMaterial, CreatorMnsStages, MnsStageMaterial, PcMnsStages, creator_login_profile,
    creator_resolve_mns_tier, creator_route_env_const, pc_login_profile, pc_resolve_mns_tier,
};
pub use state::{CreatorSessionState, PcSessionState, SessionError, SessionRecovery, now_ms};

/// `dsllt` 的推进阈值（上游 `DS_REFRESH_INTERVAL_MS`，15 分钟）。
pub const DS_REFRESH_INTERVAL_MS: i64 = 900_000;
/// websectiga 是否“该刷新”的判定阈值（上游 `TIGA_REFRESH_INTERVAL_MS`，5 分钟）。
pub const TIGA_REFRESH_INTERVAL_MS: i64 = 300_000;
