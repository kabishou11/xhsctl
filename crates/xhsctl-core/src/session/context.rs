//! 签名上下文装配：`next_sign_context`（PC §3.7 / Creator §4.4）。
//!
//! 每次调用都重新生成（无缓存），副作用是会话的 `mns_seq` 加 1。
//! `X-t` 不由上下文提供：签名器在算完 MNS 后再次采样当前毫秒。

use crate::profile::{CreatorReleaseProfile, PcReleaseProfile};
use crate::sign::mns::Tier;

use super::material::ENV_FP_TAIL_LEN;
use super::material::{
    CreatorMnsMaterial, CreatorMnsStages, PcMnsStages, creator_login_profile,
    creator_resolve_mns_tier, creator_route_env_const, pc_login_profile, pc_resolve_mns_tier,
};
use super::state::{CreatorSessionState, PcSessionState, SessionError, now_ms};

/// 随机 32 位版本号（上游 `secrets.randbits(32)`；取 UUIDv4 的低 4 字节，均匀）。
fn random_version() -> u32 {
    let bytes = uuid::Uuid::new_v4();
    let mut low = [0u8; 4];
    low.copy_from_slice(&bytes.as_bytes()[0..4]);
    u32::from_le_bytes(low)
}

/// PC 一次签名的全部上下文（键序与上游 `next_sign_context` 一致）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcSignContext {
    /// 签名档位。
    pub tier: Tier,
    /// 进入 MNS 与 DS 程序的时间戳（毫秒）。
    pub now: i64,
    /// 签名版本（默认每次随机 uint32）。
    pub version: u32,
    /// 页面加载时刻。
    pub loadts: i64,
    /// MNS 请求序号（首个值 1）。
    pub seq: i64,
    /// 材料的 `envConst`。
    pub env_const: u32,
    /// 材料的 14 字节环境指纹尾部。
    pub env_fp_tail: [u8; ENV_FP_TAIL_LEN],
    /// Web 前端构建号（`X-S-Common.x4`）。
    pub web_build: String,
    /// 签名算法版本（`X-S-Common.x1`、`X-s` 的 `x0`）。
    pub sign_version: String,
    /// 应用标识（`X-S-Common.x3`、`X-s` 的 `x1`）。
    pub app_id: String,
    /// 平台名（`X-S-Common.x2`、`X-s` 的 `x2`）。
    pub platform: String,
    /// 请求头 `user-agent`（不进签名器）。
    pub user_agent: String,
    /// 请求头 `sec-ch-ua`（不进签名器）。
    pub sec_ch_ua: String,
    /// `local_storage['webSsk']` 非空时存在；存在时 `X-s` 追加 `x6`/`x7`。
    pub web_ssk: Option<String>,
}

/// PC 的签名上下文装配（§3.7）。
///
/// `api` 用于自动档位判定；`web_ssk` 传 `Some(非空)` 才会进上下文。
///
/// # Errors
/// 档位 / 档案名非法或档案档位不匹配返回 [`SessionError`]。
#[allow(clippy::too_many_arguments)]
pub fn pc_next_sign_context(
    api: &str,
    explicit_tier: Option<&str>,
    mns_profile: Option<&str>,
    timestamp_ms: Option<i64>,
    version: Option<u32>,
    session: &mut PcSessionState,
    stages: &PcMnsStages,
    release: &PcReleaseProfile,
    web_build: &str,
    web_ssk: Option<&str>,
) -> Result<PcSignContext, SessionError> {
    let resolved = pc_resolve_mns_tier(api, explicit_tier, session.fingerprint_ready)?;
    // 材料选择：具名档案优先（空串视为未传）
    let material = if let Some(profile) = mns_profile.filter(|name| !name.is_empty()) {
        let material =
            pc_login_profile(profile).ok_or_else(|| SessionError::UnknownPcMnsProfile {
                name: profile.to_owned(),
                available: available_pc_profiles(),
            })?;
        if material.tier != resolved {
            return Err(SessionError::PcMnsProfileTierMismatch {
                name: profile.to_owned(),
                material: material.tier.code().to_owned(),
                resolved: resolved.code().to_owned(),
            });
        }
        material.clone()
    } else {
        stages.for_tier(resolved).clone()
    };
    let now = timestamp_ms.filter(|ts| *ts != 0).unwrap_or_else(now_ms);
    Ok(PcSignContext {
        tier: resolved,
        now,
        version: version.unwrap_or_else(random_version),
        loadts: session.loadts,
        seq: session.next_seq(),
        env_const: material.env_const,
        env_fp_tail: material.env_fp_tail,
        web_build: web_build.to_owned(),
        sign_version: release.sign_version.clone(),
        app_id: release.app_id.clone(),
        platform: release.platform.clone(),
        user_agent: release.user_agent.clone(),
        sec_ch_ua: release.sec_ch_ua.clone(),
        web_ssk: web_ssk.filter(|ssk| !ssk.is_empty()).map(ToOwned::to_owned),
    })
}

/// 具名档案可用列表（排序，与上游错误文案一致）。
fn available_pc_profiles() -> String {
    let mut names: Vec<&str> = super::material::PC_LOGIN_PROFILES
        .iter()
        .map(|(name, _)| *name)
        .collect();
    names.sort_unstable();
    names.join(", ")
}

/// Creator 一次签名的全部上下文（键序与上游一致）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatorSignContext {
    /// 签名档位（Creator 只有 `0101` / `0201`）。
    pub tier: Tier,
    /// 进入 MNS 与 DS 程序的时间戳（毫秒）。
    pub now: i64,
    /// 签名版本（默认每次随机 uint32）。
    pub version: u32,
    /// 页面加载时刻。
    pub loadts: i64,
    /// MNS 请求序号。
    pub seq: i64,
    /// 材料的 `envConst`（稳态默认被路由为 1351）。
    pub env_const: u32,
    /// 材料的 14 字节环境指纹尾部。
    pub env_fp_tail: [u8; ENV_FP_TAIL_LEN],
    /// 设备标签来源（`nop` / `a1`）。
    pub device_tag: String,
    /// `local_storage['b1b1']`，缺省 `"1"`。
    pub b1b1: String,
    /// 签名次数（上游无递增方法，恒为初值）。
    pub sign_count: i64,
    /// Web 前端构建号。
    pub web_build: String,
    /// 签名算法版本。
    pub sign_version: String,
    /// 应用标识。
    pub app_id: String,
    /// 平台名。
    pub platform: String,
    /// 请求头 `user-agent`。
    pub user_agent: String,
    /// 请求头 `sec-ch-ua`。
    pub sec_ch_ua: String,
    /// 服务端下发的 DS 程序（`0101` + 非 `nop` 档必需）。
    pub ds_program: String,
}

/// Creator 的签名上下文装配（§4.4）。
///
/// `api` 被上游忽略；材料解析不推进 `seq`，但上下文装配推进。
///
/// # Errors
/// 档位 / 档案名非法或档案档位不匹配返回 [`SessionError`]。
#[allow(clippy::too_many_arguments)]
pub fn creator_next_sign_context(
    explicit_tier: Option<&str>,
    mns_profile: Option<&str>,
    timestamp_ms: Option<i64>,
    version: Option<u32>,
    session: &mut CreatorSessionState,
    stages: &CreatorMnsStages,
    release: &CreatorReleaseProfile,
    b1b1: Option<&str>,
    ds_program: Option<&str>,
) -> Result<CreatorSignContext, SessionError> {
    let material =
        creator_resolve_mns_material(stages, explicit_tier, mns_profile, session.security_ready)?;
    let now = timestamp_ms.filter(|ts| *ts != 0).unwrap_or_else(now_ms);
    Ok(CreatorSignContext {
        tier: material.tier,
        now,
        version: version.unwrap_or_else(random_version),
        loadts: session.loadts,
        seq: session.next_seq(),
        env_const: material.env_const,
        env_fp_tail: material.env_fp_tail,
        device_tag: material.device_tag.to_string(),
        b1b1: b1b1
            .filter(|value| !value.is_empty())
            .unwrap_or("1")
            .to_owned(),
        sign_count: session.sign_count,
        web_build: release.web_build.clone(),
        sign_version: release.sign_version.clone(),
        app_id: release.app_id.clone(),
        platform: release.platform.clone(),
        user_agent: release.user_agent.clone(),
        sec_ch_ua: release.sec_ch_ua.clone(),
        ds_program: ds_program.unwrap_or_default().to_owned(),
    })
}

/// Creator 的材料解析（§4.4 `resolve_mns_material`）：选档 → 具名档案 →
/// 稳态 `envConst` 路由。
fn creator_resolve_mns_material(
    stages: &CreatorMnsStages,
    explicit_tier: Option<&str>,
    mns_profile: Option<&str>,
    security_ready: bool,
) -> Result<CreatorMnsMaterial, SessionError> {
    let resolved = creator_resolve_mns_tier(explicit_tier, security_ready)?;
    let mut material = stages.for_tier(resolved).clone();
    let profile = mns_profile.filter(|name| !name.is_empty());
    if let Some(profile) = profile
        && !stages.is_overridden()
    {
        let candidate = creator_login_profile(profile).ok_or_else(|| {
            SessionError::UnknownCreatorMnsProfile {
                name: profile.to_owned(),
                available: available_creator_profiles(),
            }
        })?;
        if candidate.tier != resolved {
            return Err(SessionError::CreatorMnsProfileTierMismatch {
                name: profile.to_owned(),
                material: candidate.tier.code().to_owned(),
                resolved: resolved.code().to_owned(),
            });
        }
        material = candidate.clone();
    }
    // 稳态 envConst 路由：stage 未被覆盖、且档案不是 login_early / login_callback
    if resolved == Tier::T0101
        && !stages.is_overridden()
        && !matches!(profile, Some("login_early" | "login_callback"))
    {
        let routed = creator_route_env_const(profile, material.env_const);
        if routed != material.env_const {
            material.evidence = format!(
                "{}; route profile={}",
                material.evidence,
                profile.unwrap_or("default")
            )
            .into();
            material.env_const = routed;
        }
    }
    Ok(material)
}

fn available_creator_profiles() -> String {
    let mut names: Vec<&str> = vec!["login", "login_early"];
    names.extend(
        super::material::CREATOR_LOGIN_PROFILES
            .iter()
            .map(|(name, _)| *name),
    );
    names.sort_unstable();
    names.dedup();
    names.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::state::SessionRecovery;
    use indexmap::indexmap;

    fn creator_session() -> CreatorSessionState {
        CreatorSessionState::recover(&SessionRecovery {
            cookie: &indexmap! {},
            local_storage: &indexmap! {},
            session_storage: &indexmap! {},
            started: 1_000_000,
            ..SessionRecovery::default()
        })
        .expect("恢复")
    }

    #[test]
    fn pc_context_assembles_and_increments_seq() {
        let mut session = PcSessionState::cold_start(1_000_000);
        let stages = PcMnsStages::reference();
        let release = PcReleaseProfile::v6_57_6();
        let context = pc_next_sign_context(
            "/api/sns/web/v1/feed",
            None,
            None,
            Some(1_234_567),
            Some(42),
            &mut session,
            &stages,
            &release,
            "6.57.6",
            None,
        )
        .expect("装配");
        assert_eq!(context.tier, Tier::T0101, "未就绪内容域");
        assert_eq!(context.now, 1_234_567);
        assert_eq!(context.version, 42);
        assert_eq!(context.loadts, 1_000_000);
        assert_eq!(context.seq, 1, "首个序号是 1");
        assert_eq!(context.env_const, 1327, "coldContent");
        assert_eq!(context.web_build, "6.57.6");
        assert_eq!(context.sign_version, "4.4.3");
        assert_eq!(context.app_id, "xhs-pc-web");
        assert_eq!(context.platform, "Windows");
        assert!(context.user_agent.contains("Chrome/155"));
        assert_eq!(context.web_ssk, None);

        // 再来一次：seq 递增；版本缺省随机；空串 webSsk 不进上下文
        let second = pc_next_sign_context(
            "/api/sns/web/v1/feed",
            None,
            None,
            Some(1),
            None,
            &mut session,
            &stages,
            &release,
            "6.57.6",
            Some(""),
        )
        .expect("装配");
        assert_eq!(second.seq, 2);
        assert_ne!(second.version, 42, "每次随机（概率性）");
        assert_eq!(second.web_ssk, None);

        // 指纹就绪 → 稳态档材料；webSsk 非空时进上下文
        session.mark_fingerprint_ready(true);
        let steady = pc_next_sign_context(
            "/api/sns/web/v1/feed",
            None,
            None,
            Some(1),
            None,
            &mut session,
            &stages,
            &release,
            "6.57.6",
            Some("ssk-value"),
        )
        .expect("装配");
        assert_eq!(steady.tier, Tier::T0301);
        assert_eq!(steady.env_const, 1352);
        assert_eq!(steady.web_ssk.as_deref(), Some("ssk-value"));
    }

    #[test]
    fn pc_context_login_profile_selection() {
        let mut session = PcSessionState::cold_start(1_000);
        let stages = PcMnsStages::reference();
        let release = PcReleaseProfile::v6_57_6();
        // 安全域 + security_initial 档案
        let context = pc_next_sign_context(
            "/api/sec/v1/activate",
            None,
            Some("security_initial"),
            Some(1),
            None,
            &mut session,
            &stages,
            &release,
            "6.57.6",
            None,
        )
        .expect("装配");
        assert_eq!(context.tier, Tier::T0201);
        assert_eq!(context.env_const, 1322);

        // 档案档位与解析结果不匹配
        let error = pc_next_sign_context(
            "/api/sns/web/v1/feed",
            Some("0101"),
            Some("security_initial"),
            Some(1),
            None,
            &mut session,
            &stages,
            &release,
            "6.57.6",
            None,
        )
        .expect_err("档位不匹配");
        assert_eq!(
            error,
            SessionError::PcMnsProfileTierMismatch {
                name: "security_initial".to_owned(),
                material: "0201".to_owned(),
                resolved: "0101".to_owned()
            }
        );

        // 未知名（错误文案带可用列表）
        let error = pc_next_sign_context(
            "/x",
            None,
            Some("nope"),
            Some(1),
            None,
            &mut session,
            &stages,
            &release,
            "6.57.6",
            None,
        )
        .expect_err("未知名");
        assert!(error.to_string().contains("nope"));
        assert!(error.to_string().contains("activate"), "可用列表: {error}");

        // 空串档案名视为未传（Python 真值语义）
        let context = pc_next_sign_context(
            "/api/sns/web/v1/feed",
            None,
            Some(""),
            Some(1),
            None,
            &mut session,
            &stages,
            &release,
            "6.57.6",
            None,
        )
        .expect("装配");
        assert_eq!(context.env_const, 1327);
    }

    #[test]
    fn creator_context_bootstrap_and_steady() {
        let mut session = creator_session();
        let stages = CreatorMnsStages::reference();
        let release = CreatorReleaseProfile::current();

        // 未就绪 → bootstrap 档（0201 / nop / 1306）
        let bootstrap = creator_next_sign_context(
            None,
            None,
            Some(1),
            Some(7),
            &mut session,
            &stages,
            &release,
            None,
            None,
        )
        .expect("装配");
        assert_eq!(bootstrap.tier, Tier::T0201);
        assert_eq!(bootstrap.device_tag, "nop");
        assert_eq!(bootstrap.env_const, 1306);
        assert_eq!(bootstrap.b1b1, "1", "b1b1 缺省");
        assert_eq!(bootstrap.ds_program, "");
        assert_eq!(bootstrap.seq, 1);
        assert_eq!(bootstrap.web_build, "1.26.0");
        assert_eq!(bootstrap.sign_version, "4.3.6");
        assert_eq!(bootstrap.app_id, "ugc");

        // 就绪 → 稳态默认 envConst 1351（不是 stage 表的 1341）
        session.activate_security(1_000_100);
        let steady = creator_next_sign_context(
            None,
            None,
            Some(1),
            None,
            &mut session,
            &stages,
            &release,
            Some("2"),
            Some("prog"),
        )
        .expect("装配");
        assert_eq!(steady.tier, Tier::T0101);
        assert_eq!(steady.device_tag, "a1");
        assert_eq!(steady.env_const, 1351, "稳态默认被路由");
        assert_eq!(steady.b1b1, "2");
        assert_eq!(steady.ds_program, "prog");
    }

    #[test]
    fn creator_context_profiles_and_routing() {
        let mut session = creator_session();
        session.activate_security(1_000_100);
        let stages = CreatorMnsStages::reference();
        let release = CreatorReleaseProfile::current();
        let mut env_const = |profile: &str| {
            creator_next_sign_context(
                None,
                Some(profile),
                Some(1),
                None,
                &mut session,
                &stages,
                &release,
                None,
                None,
            )
            .expect("装配")
            .env_const
        };

        // note_manager 保持候选值 1339；publish_permit 路由到 1349
        assert_eq!(env_const("note_manager"), 1339);
        assert_eq!(env_const("publish_permit"), 1349);

        // login_early 不进路由，保持档案值 1325
        let early_env = creator_next_sign_context(
            Some("0101"),
            Some("login_early"),
            Some(1),
            None,
            &mut session,
            &stages,
            &release,
            None,
            None,
        )
        .expect("装配")
        .env_const;
        assert_eq!(early_env, 1325);

        // 档位不匹配：显式 0201 + 0101 档案
        let error = creator_next_sign_context(
            Some("0201"),
            Some("note_manager"),
            Some(1),
            None,
            &mut session,
            &stages,
            &release,
            None,
            None,
        )
        .expect_err("档位不匹配");
        assert_eq!(
            error,
            SessionError::CreatorMnsProfileTierMismatch {
                name: "note_manager".to_owned(),
                material: "0101".to_owned(),
                resolved: "0201".to_owned()
            }
        );

        // 未知名（错误文案带可用列表）
        let error = creator_next_sign_context(
            None,
            Some("nope"),
            Some(1),
            None,
            &mut session,
            &stages,
            &release,
            None,
            None,
        )
        .expect_err("未知名");
        assert!(
            error.to_string().contains("note_manager"),
            "可用列表: {error}"
        );

        // 覆盖过 stage 后跳过路由：envConst 保持覆盖值
        let mut overridden = CreatorMnsStages::reference();
        let material = CreatorMnsMaterial {
            tier: Tier::T0101,
            device_tag: std::borrow::Cow::Borrowed("a1"),
            env_const: 1400,
            env_fp_tail: crate::session::material::CREATOR_STAGE_READY.env_fp_tail,
            evidence: std::borrow::Cow::Borrowed("runtime override"),
        };
        overridden.set_stage("0101", material).expect("覆盖");
        let context = creator_next_sign_context(
            None,
            None,
            Some(1),
            None,
            &mut session,
            &overridden,
            &release,
            None,
            None,
        )
        .expect("装配");
        assert_eq!(context.env_const, 1400, "覆盖后不再路由");
    }
}
