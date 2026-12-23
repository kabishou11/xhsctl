//! MNS 档位材料与 tier 决策树。
//!
//! 材料常量逐字来自上游数据文件 `xhs_utils/xhs_pc/js/reference_profile.json`
//! 与 `xhs_utils/xhs_creator/js/reference_profile.json`
//! （`docs/spec/03-session-state.md` §3.1 / §4.1）。

use std::borrow::Cow;

use crate::sign::mns::Tier;

use super::SessionError;

/// `envFpTail` 的固定长度（字节）。
pub const ENV_FP_TAIL_LEN: usize = 14;

/// `envFpTailHex` 的固定长度（十六进制字符）。
const ENV_FP_TAIL_HEX_LEN: usize = ENV_FP_TAIL_LEN * 2;

/// 一个 hex 半字节的常量求值（非法字符在编译期 panic）。
const fn hex_nibble(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => panic!("invalid hex digit"),
    }
}

/// 28 个十六进制字符 → 14 字节（编译期求值，用于静态材料表）。
const fn hex14(hex: &str) -> [u8; ENV_FP_TAIL_LEN] {
    let bytes = hex.as_bytes();
    let mut out = [0u8; ENV_FP_TAIL_LEN];
    let mut index = 0;
    while index < ENV_FP_TAIL_LEN {
        out[index] = hex_nibble(bytes[index * 2]) << 4 | hex_nibble(bytes[index * 2 + 1]);
        index += 1;
    }
    out
}

/// 运行时版 hex 解析（覆盖路径用，长度不对返回 [`SessionError::BadEnvFpTail`]）。
fn decode_env_fp_tail(hex: &str) -> Result<[u8; ENV_FP_TAIL_LEN], SessionError> {
    let bytes = hex.as_bytes();
    if bytes.len() != ENV_FP_TAIL_HEX_LEN {
        return Err(SessionError::BadEnvFpTail {
            len: bytes.len() / 2,
        });
    }
    let mut out = [0u8; ENV_FP_TAIL_LEN];
    for (index, slot) in out.iter_mut().enumerate() {
        let high = (hex_nibble_runtime(bytes[index * 2]))?;
        let low = (hex_nibble_runtime(bytes[index * 2 + 1]))?;
        *slot = high << 4 | low;
    }
    Ok(out)
}

fn hex_nibble_runtime(byte: u8) -> Result<u8, SessionError> {
    match byte {
        b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F' => Ok(hex_nibble(byte)),
        _ => Err(SessionError::BadEnvFpTailHex),
    }
}

/// PC 的 MNS 档位材料：三档默认 + 登录链具名档案共用同一种结构。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MnsStageMaterial {
    /// 签名档位。
    pub tier: Tier,
    /// 进入 MNS 明文的 `envConst`。
    pub env_const: u32,
    /// 14 字节环境指纹尾部。
    pub env_fp_tail: [u8; ENV_FP_TAIL_LEN],
    /// 来源说明（上游默认空串，运行时覆盖会写入）。
    pub evidence: Cow<'static, str>,
}

impl MnsStageMaterial {
    /// 由十六进制串构造（`envFpTailHex`）。
    ///
    /// # Errors
    /// 长度或字符非法返回 [`SessionError::BadEnvFpTail`] /
    /// [`SessionError::BadEnvFpTailHex`]。
    pub fn from_hex(
        tier: Tier,
        env_const: u32,
        env_fp_tail_hex: &str,
        evidence: &str,
    ) -> Result<Self, SessionError> {
        Ok(Self {
            tier,
            env_const,
            env_fp_tail: decode_env_fp_tail(env_fp_tail_hex)?,
            evidence: Cow::Owned(evidence.to_owned()),
        })
    }

    /// 由字节序列构造（`envFpTail`）。
    ///
    /// # Errors
    /// 长度不是 14 返回 [`SessionError::BadEnvFpTail`]。
    pub fn from_tail(
        tier: Tier,
        env_const: u32,
        env_fp_tail: &[u8],
        evidence: &str,
    ) -> Result<Self, SessionError> {
        if env_fp_tail.len() != ENV_FP_TAIL_LEN {
            return Err(SessionError::BadEnvFpTail {
                len: env_fp_tail.len(),
            });
        }
        let mut tail = [0u8; ENV_FP_TAIL_LEN];
        tail.copy_from_slice(env_fp_tail);
        Ok(Self {
            tier,
            env_const,
            env_fp_tail: tail,
            evidence: Cow::Owned(evidence.to_owned()),
        })
    }
}

/// PC 三档默认材料（`mnsStages`）。
pub static PC_STAGE_SECURITY: MnsStageMaterial = MnsStageMaterial {
    tier: Tier::T0201,
    env_const: 1315,
    env_fp_tail: hex14("f8536767c9b581635e0744fa8415"),
    evidence: Cow::Borrowed(""),
};

/// PC 三档默认材料：`coldContent`。
pub static PC_STAGE_COLD_CONTENT: MnsStageMaterial = MnsStageMaterial {
    tier: Tier::T0101,
    env_const: 1327,
    env_fp_tail: hex14("f9536767c9b581635e0744fa8415"),
    evidence: Cow::Borrowed(""),
};

/// PC 三档默认材料：`steadyContent`。
pub static PC_STAGE_STEADY_CONTENT: MnsStageMaterial = MnsStageMaterial {
    tier: Tier::T0301,
    env_const: 1352,
    env_fp_tail: hex14("f9416767c9b581635e0744fa8415"),
    evidence: Cow::Borrowed(""),
};

/// PC 登录链具名档案（`loginMnsProfiles`）。
pub static PC_LOGIN_PROFILES: [(&str, MnsStageMaterial); 6] = [
    (
        "security_initial",
        MnsStageMaterial {
            tier: Tier::T0201,
            env_const: 1322,
            env_fp_tail: hex14("f8536767c9b581635e0744fa8415"),
            evidence: Cow::Borrowed(""),
        },
    ),
    (
        "security_callback",
        MnsStageMaterial {
            tier: Tier::T0101,
            env_const: 1332,
            env_fp_tail: hex14("f9526767c9b581635e0744fa8415"),
            evidence: Cow::Borrowed(""),
        },
    ),
    (
        "activate",
        MnsStageMaterial {
            tier: Tier::T0101,
            env_const: 1335,
            env_fp_tail: hex14("f9526767c9b581635e0744fa8415"),
            evidence: Cow::Borrowed(""),
        },
    ),
    (
        "qrcode_create",
        MnsStageMaterial {
            tier: Tier::T0301,
            env_const: 1350,
            env_fp_tail: hex14("f9416767c9b581635e0744fa8415"),
            evidence: Cow::Borrowed(""),
        },
    ),
    (
        "qrcode_poll",
        MnsStageMaterial {
            tier: Tier::T0301,
            env_const: 1351,
            env_fp_tail: hex14("f9416767c9b581635e0744fa8415"),
            evidence: Cow::Borrowed(""),
        },
    ),
    (
        "webprofile",
        MnsStageMaterial {
            tier: Tier::T0301,
            env_const: 1358,
            env_fp_tail: hex14("f9416767c9b581635e0744fa8415"),
            evidence: Cow::Borrowed(""),
        },
    ),
];

/// 按名字取 PC 登录链档案。
#[must_use]
pub fn pc_login_profile(name: &str) -> Option<&'static MnsStageMaterial> {
    PC_LOGIN_PROFILES
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, material)| material)
}

/// PC 的三档材料容器（`set_mns_stage` 只覆盖这三档，不影响登录链档案）。
#[derive(Debug, Clone)]
pub struct PcMnsStages {
    /// `0201` 安全档。
    pub security: MnsStageMaterial,
    /// `0101` 冷内容档。
    pub cold_content: MnsStageMaterial,
    /// `0301` 稳态档。
    pub steady_content: MnsStageMaterial,
}

impl Default for PcMnsStages {
    fn default() -> Self {
        Self::reference()
    }
}

impl PcMnsStages {
    /// 默认三档（来自 `reference_profile.json`）。
    #[must_use]
    pub fn reference() -> Self {
        Self {
            security: PC_STAGE_SECURITY.clone(),
            cold_content: PC_STAGE_COLD_CONTENT.clone(),
            steady_content: PC_STAGE_STEADY_CONTENT.clone(),
        }
    }

    /// 按档位取材料（`_STAGE_NAME_BY_TIER`）。
    #[must_use]
    pub fn for_tier(&self, tier: Tier) -> &MnsStageMaterial {
        match tier {
            Tier::T0201 => &self.security,
            Tier::T0101 => &self.cold_content,
            Tier::T0301 => &self.steady_content,
        }
    }

    /// 覆盖某一档的材料（上游 `set_mns_stage`）。
    ///
    /// # Errors
    /// 档位不在 `{0101, 0201, 0301}` 返回 [`SessionError::UnsupportedTier`]。
    pub fn set_stage(
        &mut self,
        tier: Tier,
        material: MnsStageMaterial,
    ) -> Result<(), SessionError> {
        match tier {
            Tier::T0201 => self.security = material,
            Tier::T0101 => self.cold_content = material,
            Tier::T0301 => self.steady_content = material,
        }
        Ok(())
    }
}

/// PC 的 tier 决策树（`docs/spec/03-session-state.md` §3.8）。
///
/// `explicit_tier` 为 `Some(非空)` 时必须能解析成三档之一；否则按
/// `fingerprint_ready` → `0301`，安全域路径 → `0201`，其余 → `0101`。
///
/// # Errors
/// 显式档位非法返回 [`SessionError::UnsupportedTier`]。
pub fn pc_resolve_mns_tier(
    api: &str,
    explicit_tier: Option<&str>,
    fingerprint_ready: bool,
) -> Result<Tier, SessionError> {
    // Python 的真值判定：None 与空串都走自动
    if let Some(explicit) = explicit_tier.filter(|tier| !tier.is_empty()) {
        return Tier::parse(explicit)
            .ok_or_else(|| SessionError::UnsupportedTier(explicit.to_owned()));
    }
    if fingerprint_ready {
        return Ok(Tier::T0301);
    }
    if api.contains("/api/sec/v1/") || api.contains("/api/redcaptcha/") || api.contains("sem_sdk") {
        Ok(Tier::T0201)
    } else {
        Ok(Tier::T0101)
    }
}

/// Creator 的 MNS 材料多一个设备标签（`nop` / `a1`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatorMnsMaterial {
    /// 签名档位（Creator 只有 `0101` / `0201`）。
    pub tier: Tier,
    /// 设备标签来源（`DSN_BOOTSTRAP` / `DSN_READY`）。
    pub device_tag: Cow<'static, str>,
    /// 进入 MNS 明文的 `envConst`。
    pub env_const: u32,
    /// 14 字节环境指纹尾部。
    pub env_fp_tail: [u8; ENV_FP_TAIL_LEN],
    /// 来源说明。
    pub evidence: Cow<'static, str>,
}

/// Creator 两档默认材料（`mnsStages`）。
pub static CREATOR_STAGE_BOOTSTRAP: CreatorMnsMaterial = CreatorMnsMaterial {
    tier: Tier::T0201,
    device_tag: Cow::Borrowed("nop"),
    env_const: 1306,
    env_fp_tail: hex14("f8536767c9b581635e0744fa8415"),
    evidence: Cow::Borrowed(""),
};

/// Creator 两档默认材料：`ready`。
pub static CREATOR_STAGE_READY: CreatorMnsMaterial = CreatorMnsMaterial {
    tier: Tier::T0101,
    device_tag: Cow::Borrowed("a1"),
    env_const: 1341,
    env_fp_tail: hex14("f9536767c9b581635e0744fa8415"),
    evidence: Cow::Borrowed(""),
};

/// Creator 具名档案（`mnsProfiles`，全部 `0101` / `a1`）。
pub static CREATOR_LOGIN_PROFILES: [(&str, CreatorMnsMaterial); 10] = [
    ("login_early", creator_profile(1325)),
    ("login_callback", creator_profile(1327)),
    ("login_ready", creator_profile(1350)),
    ("publish_user_info", creator_profile(1337)),
    ("note_manager", creator_profile(1339)),
    ("note_manager_steady", creator_profile(1339)),
    ("publish_mountable", creator_profile(1341)),
    ("publish_permit", creator_profile(1349)),
    ("publish_permit_image", creator_profile(1349)),
    ("publish_permit_video", creator_profile(1349)),
];

const fn creator_profile(env_const: u32) -> CreatorMnsMaterial {
    CreatorMnsMaterial {
        tier: Tier::T0101,
        device_tag: Cow::Borrowed("a1"),
        env_const,
        env_fp_tail: hex14("f9536767c9b581635e0744fa8415"),
        evidence: Cow::Borrowed(""),
    }
}

/// 按名字取 Creator 具名档案。
#[must_use]
pub fn creator_login_profile(name: &str) -> Option<&'static CreatorMnsMaterial> {
    CREATOR_LOGIN_PROFILES
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, material)| material)
}

/// Creator 的两档材料容器。
#[derive(Debug, Clone)]
pub struct CreatorMnsStages {
    /// `0201` 引导档。
    pub bootstrap: CreatorMnsMaterial,
    /// `0101` 就绪档。
    pub ready: CreatorMnsMaterial,
    /// 用户是否覆盖过某一档（覆盖后跳过稳态 `envConst` 重写）。
    stage_overridden: bool,
}

impl Default for CreatorMnsStages {
    fn default() -> Self {
        Self::reference()
    }
}

impl CreatorMnsStages {
    /// 默认两档。
    #[must_use]
    pub fn reference() -> Self {
        Self {
            bootstrap: CREATOR_STAGE_BOOTSTRAP.clone(),
            ready: CREATOR_STAGE_READY.clone(),
            stage_overridden: false,
        }
    }

    /// 按档位取材料。
    #[must_use]
    pub fn for_tier(&self, tier: Tier) -> &CreatorMnsMaterial {
        match tier {
            Tier::T0201 => &self.bootstrap,
            _ => &self.ready,
        }
    }

    /// 覆盖某一档（上游 `set_mns_stage`：`'0201'` 对应 `bootstrap`，其余一律
    /// 对应 `ready`，不校验取值；保留原 `tier`，`device_tag` 缺省沿用原值）。
    pub fn set_stage(
        &mut self,
        name_or_tier: &str,
        material: CreatorMnsMaterial,
    ) -> Result<(), SessionError> {
        if name_or_tier == "0201" {
            let mut next = material;
            next.tier = self.bootstrap.tier;
            if next.device_tag.is_empty() {
                next.device_tag.clone_from(&self.bootstrap.device_tag);
            }
            self.bootstrap = next;
        } else {
            let mut next = material;
            next.tier = self.ready.tier;
            if next.device_tag.is_empty() {
                next.device_tag.clone_from(&self.ready.device_tag);
            }
            self.ready = next;
        }
        self.stage_overridden = true;
        Ok(())
    }

    /// 用户是否覆盖过档位（覆盖后稳态 `envConst` 不再重写）。
    #[must_use]
    pub fn is_overridden(&self) -> bool {
        self.stage_overridden
    }
}

/// Creator 的 tier 决策树（§4.4）。
///
/// 注意与 PC 的差异：用 `is not None` 判定——`Some("")` 是**错误**而不是回落；
/// 没有基于路径的规则，没有 `0301`。
///
/// # Errors
/// 显式档位缺失/非法返回 [`SessionError::UnsupportedCreatorTier`]。
pub fn creator_resolve_mns_tier(
    explicit_tier: Option<&str>,
    security_ready: bool,
) -> Result<Tier, SessionError> {
    if let Some(explicit) = explicit_tier {
        return match Tier::parse(explicit) {
            Some(tier @ (Tier::T0101 | Tier::T0201)) => Ok(tier),
            _ => Err(SessionError::UnsupportedCreatorTier(explicit.to_owned())),
        };
    }
    Ok(if security_ready {
        Tier::T0101
    } else {
        Tier::T0201
    })
}

/// Creator 稳态 `envConst` 路由（§4.4 第 3 步）。
///
/// `resolved == 0101`、stage 未被覆盖、且档案不是 `login_early` / `login_callback`
/// 时按档案名重写 `envConst`；**稳态默认请求用 1351，不是 stage 表里的 1341**。
#[must_use]
pub fn creator_route_env_const(profile_key: Option<&str>, candidate: u32) -> u32 {
    match profile_key {
        Some("publish_user_info") => 1337,
        Some("publish_mountable") => 1341,
        Some("publish_permit" | "publish_permit_image" | "publish_permit_video") => 1349,
        // note_manager* 保持候选值（1339）
        Some("note_manager" | "note_manager_steady") => candidate,
        Some("login_ready") => 1350,
        // 其他（含 None，即稳态默认）→ 1351
        _ => 1351,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pc_reference_tables_match_spec() {
        assert_eq!(PC_STAGE_SECURITY.env_const, 1315);
        assert_eq!(PC_STAGE_COLD_CONTENT.env_const, 1327);
        assert_eq!(PC_STAGE_STEADY_CONTENT.env_const, 1352);
        assert_eq!(
            PC_STAGE_SECURITY.env_fp_tail,
            [
                0xf8, 0x53, 0x67, 0x67, 0xc9, 0xb5, 0x81, 0x63, 0x5e, 0x07, 0x44, 0xfa, 0x84, 0x15
            ]
        );
        for (name, material) in &PC_LOGIN_PROFILES {
            assert_eq!(material.env_fp_tail.len(), 14, "{name}");
        }
        assert_eq!(
            pc_login_profile("activate").map(|m| m.env_const),
            Some(1335)
        );
        assert_eq!(
            pc_login_profile("webprofile").map(|m| m.tier),
            Some(Tier::T0301)
        );
        assert!(pc_login_profile("nope").is_none());
    }

    #[test]
    fn creator_reference_tables_match_spec() {
        assert_eq!(CREATOR_STAGE_BOOTSTRAP.env_const, 1306);
        assert_eq!(CREATOR_STAGE_BOOTSTRAP.device_tag.as_ref(), "nop");
        assert_eq!(CREATOR_STAGE_READY.env_const, 1341);
        assert_eq!(CREATOR_STAGE_READY.device_tag.as_ref(), "a1");
        assert_eq!(
            creator_login_profile("login_early").map(|m| m.env_const),
            Some(1325)
        );
        assert_eq!(
            creator_login_profile("publish_permit_video").map(|m| m.env_const),
            Some(1349)
        );
    }

    #[test]
    fn env_fp_tail_validation() {
        let error = MnsStageMaterial::from_hex(Tier::T0101, 1, "abcd", "").expect_err("太短");
        assert_eq!(error, SessionError::BadEnvFpTail { len: 2 }, "按字节数报错");
        let error = MnsStageMaterial::from_tail(Tier::T0101, 1, &[0u8; 15], "").expect_err("太长");
        assert_eq!(error, SessionError::BadEnvFpTail { len: 15 });
        assert!(
            MnsStageMaterial::from_hex(Tier::T0101, 1, "zz536767c9b581635e0744fa8415", "").is_err()
        );

        let ok =
            MnsStageMaterial::from_hex(Tier::T0101, 1327, "f9536767c9b581635e0744fa8415", "ov")
                .expect("合法");
        assert_eq!(ok.env_fp_tail, PC_STAGE_COLD_CONTENT.env_fp_tail);
        assert_eq!(ok.evidence.as_ref(), "ov");
    }

    #[test]
    fn pc_tier_decision_tree() {
        let ready = true;
        let not_ready = false;
        // 显式档位优先
        assert_eq!(
            pc_resolve_mns_tier("/anything", Some("0301"), not_ready),
            Ok(Tier::T0301)
        );
        // 空串等价于没传（Python 真值语义）
        assert_eq!(
            pc_resolve_mns_tier("/api/sns/web/v1/feed", Some(""), not_ready),
            Ok(Tier::T0101)
        );
        // 非法档位
        assert_eq!(
            pc_resolve_mns_tier("/x", Some("0404"), not_ready),
            Err(SessionError::UnsupportedTier("0404".to_owned()))
        );
        // 指纹就绪 → 稳态
        assert_eq!(
            pc_resolve_mns_tier("/api/sns/web/v1/feed", None, ready),
            Ok(Tier::T0301)
        );
        // 未就绪：安全域 → 0201
        for api in [
            "/api/sec/v1/activate",
            "/api/redcaptcha/v1/captcha",
            "https://pages.xiaohongshu.com/sem_sdk.js",
        ] {
            assert_eq!(
                pc_resolve_mns_tier(api, None, not_ready),
                Ok(Tier::T0201),
                "{api}"
            );
        }
        // 未就绪：内容域 → 0101（api 可带查询串，朴素子串匹配）
        assert_eq!(
            pc_resolve_mns_tier("/api/sns/web/v1/search/notes?page=1", None, not_ready),
            Ok(Tier::T0101)
        );
    }

    #[test]
    fn creator_tier_decision_tree() {
        assert_eq!(
            creator_resolve_mns_tier(Some("0201"), false),
            Ok(Tier::T0201)
        );
        assert_eq!(creator_resolve_mns_tier(None, true), Ok(Tier::T0101));
        assert_eq!(creator_resolve_mns_tier(None, false), Ok(Tier::T0201));
        // is not None 判定：空串是错误
        assert_eq!(
            creator_resolve_mns_tier(Some(""), false),
            Err(SessionError::UnsupportedCreatorTier(String::new()))
        );
        // 0301 不存在
        assert!(creator_resolve_mns_tier(Some("0301"), true).is_err());
    }

    #[test]
    fn creator_env_const_routing() {
        assert_eq!(
            creator_route_env_const(Some("publish_user_info"), 1341),
            1337
        );
        assert_eq!(
            creator_route_env_const(Some("publish_mountable"), 1341),
            1341
        );
        assert_eq!(
            creator_route_env_const(Some("publish_permit_image"), 1341),
            1349
        );
        assert_eq!(creator_route_env_const(Some("note_manager"), 1339), 1339);
        assert_eq!(creator_route_env_const(Some("login_ready"), 1341), 1350);
        // 稳态默认是 1351，不是 stage 表的 1341
        assert_eq!(creator_route_env_const(None, 1341), 1351);
        assert_eq!(creator_route_env_const(Some("unknown"), 1341), 1351);
        // login_early / login_callback 不进路由（调用方不触发重写）
        assert_eq!(creator_route_env_const(Some("login_early"), 1325), 1351);
    }

    #[test]
    fn stage_override_replaces_only_that_tier() {
        let mut stages = PcMnsStages::reference();
        let override_material = MnsStageMaterial::from_hex(
            Tier::T0301,
            9999,
            "f9416767c9b581635e0744fa8415",
            "runtime override",
        )
        .expect("合法");
        stages
            .set_stage(Tier::T0301, override_material)
            .expect("支持");
        assert_eq!(stages.for_tier(Tier::T0301).env_const, 9999);
        assert_eq!(stages.for_tier(Tier::T0101).env_const, 1327, "其他档不动");

        let mut creator = CreatorMnsStages::reference();
        let material = CreatorMnsMaterial {
            tier: Tier::T0101,
            device_tag: std::borrow::Cow::Borrowed(""),
            env_const: 1400,
            env_fp_tail: hex14("f9536767c9b581635e0744fa8415"),
            evidence: std::borrow::Cow::Borrowed("runtime override"),
        };
        creator.set_stage("0101", material).expect("支持");
        // device_tag 缺省沿用原值
        assert_eq!(creator.ready.device_tag.as_ref(), "a1");
        assert_eq!(creator.ready.env_const, 1400);
        assert!(creator.is_overridden());
    }
}
