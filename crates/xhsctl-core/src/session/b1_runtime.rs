//! b1 运行时状态：模板常量、`reference()` 装配与 `to_b1_options()` 转换。
//!
//! 模板常量逐字来自上游数据文件 `xhs_utils/xhs_pc/js/reference_profile.json`
//! 与 `xhs_utils/xhs_creator/js/reference_profile.json` 的 `b1Reference` /
//! `b1Profiles`（`docs/spec/03-session-state.md` §3.2 / §4.2），
//! 由脚本核对后转录（规格 §7 U5：以数据文件为最终依据）。
//! 上游 `_jitter` 只在 `started_at is None` 时执行，而其全部调用方都传了
//! `started_at`（死路径），此处不复刻。

use crate::sign::b1::{B1Options, FeatureValue, TelemetryOptions, TelemetryProfile, js_number};

use super::state::{SessionError, now_ms};

/// 毫秒时间戳转 `f64`（< 2^53，转换无损）。
fn ms_f64(ms: i64) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "毫秒时间戳 < 2^53，转换无损")]
    {
        ms as f64
    }
}

/// b1 模板：所有字段可缺省，叠加语义对应 Python 的 `dict.update`。
#[derive(Debug, Clone, Copy, Default)]
pub struct B1Template {
    /// `frameCount`。
    pub frame_count: Option<u32>,
    /// `x39`（JSON 里是数字或数字串，构造时转整数）。
    pub x39: Option<i64>,
    /// `x50`。
    pub x50: Option<&'static str>,
    /// `x51`（仅 Creator）。
    pub x51: Option<&'static str>,
    /// `secCanvas`。
    pub sec_canvas: Option<&'static str>,
    /// `generatedAtOffsetMs`；`None` 表示键缺失。
    pub generated_at_offset_ms: Option<i64>,
    /// `timeOriginOffsetMs`；缺失时按 0 处理。
    pub time_origin_offset_ms: Option<f64>,
    /// `telemetryProfile`（仅 PC）。
    pub telemetry_profile: Option<&'static str>,
    /// `telemetryTemplate`，含 `__TIME_ORIGIN__` 占位（仅 PC 登录档）。
    pub telemetry_template: Option<&'static str>,
    /// `selectedGlobalNames`。
    pub selected_global_names: Option<&'static [&'static str]>,
    /// 鼠标事件计数。
    pub mouse: Option<&'static [(&'static str, f64)]>,
    /// 键盘事件计数。
    pub keyboard: Option<&'static [(&'static str, f64)]>,
    /// 页面状态计数。
    pub page: Option<&'static [(&'static str, f64)]>,
    /// 其它状态计数。
    pub state: Option<&'static [(&'static str, f64)]>,
    /// 特征字段。
    pub features: Option<&'static [(&'static str, FeatureValue)]>,
    /// `x37`（能力位串；进 overrides）。
    pub x37: Option<&'static str>,
    /// `x38`（能力位串；进 overrides）。
    pub x38: Option<&'static str>,
    /// `x82`（全局名快照；进 overrides）。
    pub x82: Option<&'static str>,
}

/// 叠加：`over` 里出现的键覆盖 `base`（对应 `dict.update`）。
fn overlay(base: &B1Template, over: &B1Template) -> B1Template {
    B1Template {
        frame_count: over.frame_count.or(base.frame_count),
        x39: over.x39.or(base.x39),
        x50: over.x50.or(base.x50),
        x51: over.x51.or(base.x51),
        sec_canvas: over.sec_canvas.or(base.sec_canvas),
        generated_at_offset_ms: over.generated_at_offset_ms.or(base.generated_at_offset_ms),
        time_origin_offset_ms: over.time_origin_offset_ms.or(base.time_origin_offset_ms),
        telemetry_profile: over.telemetry_profile.or(base.telemetry_profile),
        telemetry_template: over.telemetry_template.or(base.telemetry_template),
        selected_global_names: over.selected_global_names.or(base.selected_global_names),
        mouse: over.mouse.or(base.mouse),
        keyboard: over.keyboard.or(base.keyboard),
        page: over.page.or(base.page),
        state: over.state.or(base.state),
        features: over.features.or(base.features),
        x37: over.x37.or(base.x37),
        x38: over.x38.or(base.x38),
        x82: over.x82.or(base.x82),
    }
}

/// 模板里的静态计数表转 owned。
fn counts(table: &[(&'static str, f64)]) -> Vec<(String, f64)> {
    table
        .iter()
        .map(|(key, value)| ((*key).to_owned(), *value))
        .collect()
}

/// 模板里的静态特征表转 owned。
fn features(table: &[(&'static str, FeatureValue)]) -> Vec<(String, FeatureValue)> {
    table
        .iter()
        .map(|(key, value)| ((*key).to_owned(), *value))
        .collect()
}

/// 遥测档名 → 枚举（未知名字按 idle 处理，与签名器的行为一致）。
fn telemetry_profile_kind(name: &str) -> TelemetryProfile {
    match name {
        "active" => TelemetryProfile::Active,
        "legacy-active" => TelemetryProfile::LegacyActive,
        _ => TelemetryProfile::Idle,
    }
}

/// PC 的 `b1Reference`（Chrome 155 PC 登录采集器，2026-10）。
pub static PC_B1_REFERENCE: B1Template = B1Template {
    frame_count: Some(2),
    x39: Some(22),
    x50: Some("131,88,103"),
    x51: None,
    sec_canvas: Some("__SEC_CAV__1-1-1-1-1|"),
    generated_at_offset_ms: None,
    time_origin_offset_ms: Some(-2618.8),
    telemetry_profile: Some("active"),
    telemetry_template: None,
    selected_global_names: Some(&[
        "_BHjFmfUMEtxhI",
        "_AUuXfEG27Xa3x",
        "__XHS_AGENT_V2",
        "__xhsPendingNotePoint25300ReportMap",
        "__xhsReportedNotePoint25300RecordMap",
        "anti_hp_sign_config",
        "__rap_app_id__",
        "__rap_report__",
        "__rap_last_sign_cost__",
        "__rap_last_transform_cost__",
        "__rap_hijack_installed__",
        "__ed1a7dddf7c818e4bd",
        "__hp_xhs_search_input_state__",
        "__h",
    ]),
    mouse: Some(&[("me", 1.0), ("mm", 15.0)]),
    keyboard: Some(&[]),
    page: Some(&[("ulr", 0.0), ("ps", 1.0), ("f", 1.0)]),
    state: Some(&[("h", 0.0), ("f", 1.0), ("kr", 0.0)]),
    features: Some(&[
        ("ae", FeatureValue::Num(2.554_093_273_985_041_7)),
        ("ak", FeatureValue::Num(4.927_237_887_556_826)),
        ("cdr", FeatureValue::Num(0.155_667_845_123_041_02)),
        (
            "bf",
            FeatureValue::Pair(1.463_768_115_942_029, 3.193_519_392_371_25),
        ),
        ("fi", FeatureValue::Num(732.200_000_047_683_7)),
    ]),
    x37: None,
    x38: None,
    x82: None,
};

/// PC 的 `b1Profiles['login']` 覆盖层。
pub static PC_B1_PROFILE_LOGIN: B1Template = B1Template {
    frame_count: Some(2),
    x39: Some(2),
    x50: Some(""),
    x51: None,
    sec_canvas: Some("__SEC_CAV__1-1-1-1-1|"),
    generated_at_offset_ms: Some(1839),
    time_origin_offset_ms: Some(-2618.8),
    telemetry_profile: Some("login"),
    telemetry_template: Some(
        "{mt:{to:__TIME_ORIGIN__},m:{me:1,mm:15},k:{},p:{ulr:0,ps:1,f:1},\
         st:{h:0,f:1,kr:0},ft:{ae:1.9877733714879842,ak:6.691071021630506,cdr:null,\
         bf:{ar:2.742857142857143,fr:1.8627068671086042},fi:200358.19999980927}}",
    ),
    selected_global_names: None,
    mouse: None,
    keyboard: None,
    page: None,
    state: None,
    // login 档未提供 features：模板路径整段替换 x84，不读特征表
    features: None,
    x37: Some("0|0|0|0|0|0|0|0|0|1|0|0|1|0|0|0|0|1|1|0|0|0|0|0"),
    x38: Some("0|0|1|0|1|0|0|0|0|0|1|0|1|0|1|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0"),
    x82: Some(
        "1|_BHjFmfUMEtxhI|_AUuXfEG27Xa3x|__XHS_AGENT_V2|__xhsPendingNotePoint25300ReportMap|\
         __xhsReportedNotePoint25300RecordMap|anti_hp_sign_config|__rap_app_id__|__rap_report__|\
         __rap_last_sign_cost__|__rap_last_transform_cost__|__rap_hijack_installed__|\
         __ed1a7dddf7c818e4bd|__hp_xhs_search_input_state__|__h",
    ),
};

/// PC 的 b1 运行时状态（§3.2）。
#[derive(Debug, Clone, PartialEq)]
pub struct PcB1RuntimeState {
    /// frame 数量（进 `x36`）。
    pub frame_count: u32,
    /// 采集器统计值（进 `x39`）。
    pub x39_value: i64,
    /// 初始化期缓存向量（进 `x50`）。
    pub x50_value: String,
    /// 安全校验 Canvas 结果。
    pub sec_canvas: String,
    /// 非 `None` 时 b1 的 `now` = `loadts + 该偏移`。
    pub generated_at_offset_ms: Option<i64>,
    /// 注入 `x82` 的全局名列表。
    pub selected_global_names: Vec<String>,
    /// 遥测时间原点。
    pub time_origin_ms: f64,
    /// 遥测档名。
    pub telemetry_profile: String,
    /// 非空时替换 `x84`（含 `__TIME_ORIGIN__` 占位）。
    pub telemetry_template: String,
    /// 遥测分段：鼠标。
    pub mouse: Vec<(String, f64)>,
    /// 遥测分段：键盘。
    pub keyboard: Vec<(String, f64)>,
    /// 遥测分段：页面。
    pub page: Vec<(String, f64)>,
    /// 遥测分段：状态。
    pub state: Vec<(String, f64)>,
    /// 遥测分段：特征。
    pub features: Vec<(String, FeatureValue)>,
    /// 直接覆盖 b1 字段。
    pub overrides: Vec<(String, String)>,
}

impl PcB1RuntimeState {
    /// 以模板装配（`reference`）。
    ///
    /// # Errors
    /// `profile_name` 非空且不在 `b1Profiles` 里返回
    /// [`SessionError::UnknownPcB1Profile`]。
    pub fn reference(started_at: Option<i64>, profile_name: &str) -> Result<Self, SessionError> {
        let template = if profile_name.is_empty() {
            PC_B1_REFERENCE
        } else if profile_name == "login" {
            overlay(&PC_B1_REFERENCE, &PC_B1_PROFILE_LOGIN)
        } else {
            return Err(SessionError::UnknownPcB1Profile(profile_name.to_owned()));
        };
        let origin_base = ms_f64(started_at.unwrap_or_else(now_ms));
        let mut overrides = Vec::new();
        for (name, value) in [
            ("x37", template.x37),
            ("x38", template.x38),
            ("x82", template.x82),
        ] {
            if let Some(value) = value {
                overrides.push((name.to_owned(), value.to_owned()));
            }
        }
        Ok(Self {
            frame_count: template.frame_count.unwrap_or_default(),
            x39_value: template.x39.unwrap_or_default(),
            x50_value: template.x50.unwrap_or_default().to_owned(),
            sec_canvas: template.sec_canvas.unwrap_or_default().to_owned(),
            generated_at_offset_ms: template.generated_at_offset_ms,
            selected_global_names: template
                .selected_global_names
                .unwrap_or_default()
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            time_origin_ms: origin_base + template.time_origin_offset_ms.unwrap_or_default(),
            telemetry_profile: template.telemetry_profile.unwrap_or("active").to_owned(),
            telemetry_template: template.telemetry_template.unwrap_or_default().to_owned(),
            mouse: counts(template.mouse.unwrap_or_default()),
            keyboard: counts(template.keyboard.unwrap_or_default()),
            page: counts(template.page.unwrap_or_default()),
            state: counts(template.state.unwrap_or_default()),
            features: features(template.features.unwrap_or_default()),
            overrides,
        })
    }

    /// 转成 b1 生成器的输入（`to_b1_options`）。
    #[must_use]
    pub fn to_b1_options(&self, timestamp_ms: i64) -> B1Options<'_> {
        let mut overrides = self.overrides.clone();
        overrides.push(("x36".to_owned(), self.frame_count.to_string()));
        if !self.telemetry_template.is_empty() {
            // Python str(float)：登录档偏移 -2618.8 使结果恒非整数，
            // 最短表示与 str() 一致
            overrides.push((
                "x84".to_owned(),
                self.telemetry_template
                    .replace("__TIME_ORIGIN__", &self.time_origin_ms.to_string()),
            ));
        }
        B1Options {
            now: ms_f64(timestamp_ms),
            frame_count: None,
            x39: Some(js_number(ms_f64(self.x39_value))),
            x50: Some(self.x50_value.as_str()),
            x51: None,
            sec_canvas: Some(self.sec_canvas.as_str()),
            window_keys: Some(&self.selected_global_names),
            telemetry: TelemetryOptions {
                profile: telemetry_profile_kind(&self.telemetry_profile),
                time_origin: Some(self.time_origin_ms),
                mouse: self.mouse.clone(),
                keyboard: self.keyboard.clone(),
                page: self.page.clone(),
                state: self.state.clone(),
                features: self.features.clone(),
                ..TelemetryOptions::default()
            },
            overrides,
            ..B1Options::default()
        }
    }

    /// 按关键字覆盖窗口状态（`update_window_state`）。
    pub fn update_window_state(
        &mut self,
        frame_count: Option<u32>,
        x39_value: Option<i64>,
        x50_value: Option<String>,
        sec_canvas: Option<String>,
        selected_global_names: Option<Vec<String>>,
    ) {
        if let Some(frame_count) = frame_count {
            self.frame_count = frame_count;
        }
        if let Some(x39_value) = x39_value {
            self.x39_value = x39_value;
        }
        if let Some(x50_value) = x50_value {
            self.x50_value = x50_value;
        }
        if let Some(sec_canvas) = sec_canvas {
            self.sec_canvas = sec_canvas;
        }
        if let Some(selected_global_names) = selected_global_names {
            self.selected_global_names = selected_global_names;
        }
    }
}

/// Creator 的 `b1Reference`（Chrome 152 创作者发布页，2026-09）。
pub static CREATOR_B1_REFERENCE: B1Template = B1Template {
    frame_count: Some(2),
    x39: Some(16),
    x50: Some(""),
    x51: Some(""),
    sec_canvas: Some("__SEC_CAV__1-1-1-1-1|__SEC_UD__|"),
    generated_at_offset_ms: Some(1895),
    time_origin_offset_ms: Some(-870.4),
    telemetry_profile: None,
    telemetry_template: None,
    selected_global_names: Some(&[
        "_AUuXfEG27Xa3x",
        "CUSTOMER_SSO_LOGIN_GLOBAL_EMITTER",
        "anti_hp_sign_config",
        "__rap_app_id__",
        "__rap_report__",
        "__rap_last_sign_cost__",
        "__rap_last_transform_cost__",
        "__rap_hijack_installed__",
        "_BHjFmfUMEtxhI",
        "__USE_CUSTOM_TIMING__",
        "__CUSTOM_FMP_ELEMENTS__",
        "__COLLECTED_FMP_ELEMENTS__",
        "__CUSTOM_TTI_ELEMENTS__",
        "__setVerifyMsgBase64__",
    ]),
    mouse: None,
    keyboard: None,
    page: Some(&[("ulr", 5.0), ("rs", 1.0), ("ps", 1.0)]),
    state: Some(&[("h", 0.0), ("f", 1.0), ("kr", 0.0)]),
    features: Some(&[
        ("ae", FeatureValue::Null),
        ("ak", FeatureValue::Null),
        ("cdr", FeatureValue::Null),
        ("bf", FeatureValue::Null),
        ("fi", FeatureValue::Null),
    ]),
    x37: Some("0|0|0|0|0|0|0|0|0|1|0|0|1|0|0|0|0|1|1|0|0|0|0|0"),
    x38: Some("0|0|1|0|1|0|0|0|0|0|1|0|1|0|1|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0"),
    x82: None,
};

/// Creator 的 `b1Profiles['note_manager']` 覆盖层。
pub static CREATOR_B1_NOTE_MANAGER: B1Template = B1Template {
    frame_count: Some(7),
    x39: Some(2),
    x50: Some("1,1"),
    x51: Some("3,4,2,3,4"),
    sec_canvas: Some("__SEC_CAV__1-1-1-1-1|"),
    generated_at_offset_ms: Some(-5816),
    time_origin_offset_ms: Some(-901.0),
    telemetry_profile: None,
    telemetry_template: None,
    selected_global_names: Some(&[
        "_AUuXfEG27Xa3x",
        "CUSTOMER_SSO_LOGIN_GLOBAL_EMITTER",
        "anti_hp_sign_config",
        "__rap_app_id__",
        "__rap_report__",
        "__rap_last_sign_cost__",
        "__rap_last_transform_cost__",
        "__rap_hijack_installed__",
        "_BHjFmfUMEtxhI",
        "__USE_CUSTOM_TIMING__",
        "__CUSTOM_FMP_ELEMENTS__",
        "__COLLECTED_FMP_ELEMENTS__",
        "__CUSTOM_TTI_ELEMENTS__",
        "__setVerifyMs",
    ]),
    mouse: Some(&[
        ("me", 12.0),
        ("mm", 13.0),
        ("md", 2.0),
        ("mu", 2.0),
        ("c", 3.0),
    ]),
    keyboard: Some(&[]),
    page: Some(&[
        ("ulr", 0.0),
        ("rs", 1.0),
        ("ps", 1.0),
        ("f", 3.0),
        ("b", 3.0),
        ("sc", 1.0),
    ]),
    state: None,
    features: Some(&[
        ("ae", FeatureValue::Num(2.368_522_527_728_206_5)),
        ("ak", FeatureValue::Num(8.852_066_735_430_391)),
        ("cdr", FeatureValue::Null),
        (
            "bf",
            FeatureValue::Pair(1.565_811_965_811_965_8, 2.396_839_300_881_843),
        ),
        ("fi", FeatureValue::Num(49_296.900_000_095_37)),
    ]),
    x37: Some("0|0|0|0|0|0|0|0|0|1|0|0|1|0|0|0|0|1|1|0|0|0|0|0"),
    x38: None,
    x82: None,
};

/// Creator 的 b1 运行时状态（§4.2）。
#[derive(Debug, Clone, PartialEq)]
pub struct CreatorB1RuntimeState {
    /// frame 数量（进 `x36`）。
    pub frame_count: u32,
    /// 采集器统计值（进 `x39`）。
    pub x39_value: i64,
    /// `x50`。
    pub x50_value: String,
    /// `x51`。
    pub x51_value: String,
    /// 非 `None` 时 b1 的 `now` = `loadts + 该偏移`。
    pub generated_at_offset_ms: Option<i64>,
    /// 安全校验 Canvas 结果。
    pub sec_canvas: String,
    /// 能力位串（进 `x37`）。
    pub x37_value: String,
    /// 能力位串（进 `x38`）。
    pub x38_value: String,
    /// 注入 `x82` 的全局名列表。
    pub selected_global_names: Vec<String>,
    /// 遥测时间原点。
    pub time_origin_ms: f64,
    /// 遥测分段：鼠标。
    pub mouse: Vec<(String, f64)>,
    /// 遥测分段：键盘。
    pub keyboard: Vec<(String, f64)>,
    /// 遥测分段：页面。
    pub page: Vec<(String, f64)>,
    /// 遥测分段：状态。
    pub state: Vec<(String, f64)>,
    /// 遥测分段：特征。
    pub features: Vec<(String, FeatureValue)>,
    /// 直接覆盖 b1 字段（优先于 x36/x37/x38/x82/x84）。
    pub overrides: Vec<(String, String)>,
}

impl CreatorB1RuntimeState {
    /// 以模板装配。`profile_name` 为 `""` / `"login"` / `"default"` 时用基表；
    /// 否则查 `b1Profiles`（当前只有 `note_manager`）。
    ///
    /// 上游 `_jitter` 是死路径（所有调用方都传 `started_at`），不复刻。
    ///
    /// # Errors
    /// 未知的 `profile_name` 返回 [`SessionError::UnknownCreatorB1Profile`]。
    pub fn reference(started_at: Option<i64>, profile_name: &str) -> Result<Self, SessionError> {
        let template = match profile_name {
            "" | "login" | "default" => CREATOR_B1_REFERENCE,
            "note_manager" => overlay(&CREATOR_B1_REFERENCE, &CREATOR_B1_NOTE_MANAGER),
            _ => {
                return Err(SessionError::UnknownCreatorB1Profile(
                    profile_name.to_owned(),
                ));
            }
        };
        let origin_base = ms_f64(started_at.unwrap_or_else(now_ms));
        Ok(Self {
            frame_count: template.frame_count.unwrap_or_default(),
            x39_value: template.x39.unwrap_or_default(),
            x50_value: template.x50.unwrap_or_default().to_owned(),
            x51_value: template.x51.unwrap_or_default().to_owned(),
            generated_at_offset_ms: template.generated_at_offset_ms,
            sec_canvas: template.sec_canvas.unwrap_or_default().to_owned(),
            x37_value: template.x37.unwrap_or_default().to_owned(),
            x38_value: template.x38.unwrap_or_default().to_owned(),
            selected_global_names: template
                .selected_global_names
                .unwrap_or_default()
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            time_origin_ms: origin_base + template.time_origin_offset_ms.unwrap_or_default(),
            mouse: counts(template.mouse.unwrap_or_default()),
            keyboard: counts(template.keyboard.unwrap_or_default()),
            page: counts(template.page.unwrap_or_default()),
            state: counts(template.state.unwrap_or_default()),
            features: features(template.features.unwrap_or_default()),
            overrides: Vec::new(),
        })
    }

    /// `x84` 遥测文本（Creator 自己的序列化，`_js_atom` / `_map_text` 语义）。
    #[must_use]
    pub fn telemetry(&self) -> String {
        // ft 五键固定顺序 ae,ak,cdr,bf,fi；以传入 features 覆盖默认 None
        let feature = |name: &str| -> FeatureValue {
            self.features
                .iter()
                .find(|(key, _)| key == name)
                .map_or(FeatureValue::Null, |(_, value)| *value)
        };
        let bf_text = match feature("bf") {
            FeatureValue::Pair(ar, fr) => {
                format!("{{ar:{},fr:{}}}", js_number(ar), js_number(fr))
            }
            _ => "null".to_owned(),
        };
        let atom = |value: FeatureValue| -> String {
            match value {
                // 顶层只接受数值或 null；bf 的 Pair 在外面单独处理
                FeatureValue::Num(num) => js_number(num),
                FeatureValue::Null | FeatureValue::Pair(_, _) => "null".to_owned(),
            }
        };
        let map = |entries: &[(String, f64)]| -> String {
            entries
                .iter()
                .map(|(key, value)| format!("{key}:{}", js_number(*value)))
                .collect::<Vec<_>>()
                .join(",")
        };
        format!(
            "{{mt:{{to:{}}},m:{{{}}},k:{{{}}},p:{{{}}},st:{{{}}},ft:{{ae:{},ak:{},cdr:{},bf:{},fi:{}}}}}",
            js_number(self.time_origin_ms),
            map(&self.mouse),
            map(&self.keyboard),
            map(&self.page),
            map(&self.state),
            atom(feature("ae")),
            atom(feature("ak")),
            atom(feature("cdr")),
            bf_text,
            atom(feature("fi")),
        )
    }

    /// 转成 b1 生成器的输入；overrides 携带 x36/x37/x38/x82/x84。
    #[must_use]
    pub fn to_b1_options(&self, timestamp_ms: i64) -> B1Options<'_> {
        // 浏览器采集器在加密前把全局名快照截断到 300 字符
        let x82: String = self
            .selected_global_names
            .join("|")
            .chars()
            .take(300)
            .collect();
        let mut overrides = vec![
            ("x36".to_owned(), self.frame_count.to_string()),
            ("x37".to_owned(), self.x37_value.clone()),
            ("x38".to_owned(), self.x38_value.clone()),
            ("x82".to_owned(), x82),
            ("x84".to_owned(), self.telemetry()),
        ];
        overrides.extend(self.overrides.iter().cloned());
        B1Options {
            now: ms_f64(timestamp_ms),
            frame_count: None,
            x39: Some(js_number(ms_f64(self.x39_value))),
            x50: Some(self.x50_value.as_str()),
            x51: Some(self.x51_value.as_str()),
            sec_canvas: Some(self.sec_canvas.as_str()),
            overrides,
            ..B1Options::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pc_reference_defaults() {
        let state = PcB1RuntimeState::reference(Some(1_792_000_000), "").expect("基表");
        assert_eq!(state.frame_count, 2);
        assert_eq!(state.x39_value, 22);
        assert_eq!(state.x50_value, "131,88,103");
        assert_eq!(state.sec_canvas, "__SEC_CAV__1-1-1-1-1|");
        assert_eq!(state.generated_at_offset_ms, None);
        assert_eq!(state.time_origin_ms, 1_792_000_000.0 - 2618.8);
        assert_eq!(state.telemetry_profile, "active");
        assert_eq!(state.telemetry_template, "");
        assert_eq!(state.selected_global_names.len(), 14);
        assert_eq!(
            state.mouse,
            vec![("me".to_owned(), 1.0), ("mm".to_owned(), 15.0)]
        );
        assert!(state.overrides.is_empty(), "基表没有 x37/x38/x82");
    }

    #[test]
    fn pc_login_profile_overlay() {
        let state = PcB1RuntimeState::reference(Some(1_000_000), "login").expect("login 档");
        // 覆盖层字段
        assert_eq!(state.x39_value, 2);
        assert_eq!(state.x50_value, "");
        assert_eq!(state.generated_at_offset_ms, Some(1839));
        assert_eq!(state.telemetry_profile, "login");
        // 未覆盖字段沿用基表
        assert_eq!(state.frame_count, 2);
        assert_eq!(state.selected_global_names.len(), 14);
        assert_eq!(state.mouse.len(), 2);
        // x37/x38/x82 进 overrides
        let names: Vec<&str> = state
            .overrides
            .iter()
            .map(|(key, _)| key.as_str())
            .collect();
        assert_eq!(names, ["x37", "x38", "x82"]);
        assert!(state.overrides[2].1.starts_with("1|_BHjFmfUMEtxhI"));

        // 未知名报错
        assert_eq!(
            PcB1RuntimeState::reference(None, "nope"),
            Err(SessionError::UnknownPcB1Profile("nope".to_owned()))
        );
    }

    #[test]
    fn pc_to_b1_options_shape() {
        let state = PcB1RuntimeState::reference(Some(1_000_000), "").expect("基表");
        let options = state.to_b1_options(1_234_567);
        assert_eq!(options.now, 1_234_567.0);
        assert_eq!(options.x39.as_deref(), Some("22"));
        assert_eq!(options.x50, Some("131,88,103"));
        assert_eq!(options.sec_canvas, Some("__SEC_CAV__1-1-1-1-1|"));
        assert_eq!(options.window_keys.map(<[String]>::len), Some(14));
        // x36 总是进 overrides；模板为空时没有 x84
        let x36 = options
            .overrides
            .iter()
            .find(|(key, _)| key == "x36")
            .map(|(_, value)| value.clone());
        assert_eq!(x36.as_deref(), Some("2"));
        assert!(!options.overrides.iter().any(|(key, _)| key == "x84"));
        assert_eq!(options.telemetry.profile, TelemetryProfile::Active);
        assert_eq!(options.telemetry.time_origin, Some(state.time_origin_ms));

        // login 档：x84 = 模板替换 __TIME_ORIGIN__
        let login = PcB1RuntimeState::reference(Some(1_000_000), "login").expect("login");
        let login_options = login.to_b1_options(1_234_567);
        let x84 = login_options
            .overrides
            .iter()
            .find(|(key, _)| key == "x84")
            .map(|(_, value)| value.clone())
            .expect("模板进 x84");
        assert!(!x84.contains("__TIME_ORIGIN__"));
        assert!(
            x84.contains(&format!("to:{}", login.time_origin_ms)),
            "占位被时间原点替换: {x84}"
        );
        // 未知名 login → idle
        assert_eq!(telemetry_profile_kind("login"), TelemetryProfile::Idle);
    }

    #[test]
    fn pc_update_window_state() {
        let mut state = PcB1RuntimeState::reference(Some(1_000_000), "").expect("基表");
        state.update_window_state(
            Some(5),
            Some(19),
            Some("9,9".to_owned()),
            Some("new".to_owned()),
            Some(vec!["a".to_owned(), "b".to_owned()]),
        );
        assert_eq!(state.frame_count, 5);
        assert_eq!(state.x39_value, 19);
        assert_eq!(state.x50_value, "9,9");
        assert_eq!(state.sec_canvas, "new");
        assert_eq!(
            state.selected_global_names,
            vec!["a".to_owned(), "b".to_owned()]
        );
    }

    #[test]
    fn creator_reference_defaults() {
        let state = CreatorB1RuntimeState::reference(Some(1_000_000), "login").expect("基表");
        assert_eq!(state.frame_count, 2);
        assert_eq!(state.x39_value, 16);
        assert_eq!(state.x51_value, "");
        assert_eq!(state.generated_at_offset_ms, Some(1895));
        assert_eq!(state.sec_canvas, "__SEC_CAV__1-1-1-1-1|__SEC_UD__|");
        assert_eq!(state.time_origin_ms, 1_000_000.0 - 870.4);
        assert_eq!(state.selected_global_names.len(), 14);
        assert_eq!(state.selected_global_names[13], "__setVerifyMsgBase64__");
        assert_eq!(state.mouse, Vec::<(String, f64)>::new());
        assert_eq!(state.page.first().map(|(k, _)| k.as_str()), Some("ulr"));
        // "" / "default" 同基表
        assert_eq!(
            CreatorB1RuntimeState::reference(Some(1_000_000), "").expect("空名"),
            state
        );
    }

    #[test]
    fn creator_note_manager_overlay() {
        let state =
            CreatorB1RuntimeState::reference(Some(1_000_000), "note_manager").expect("覆盖");
        assert_eq!(state.frame_count, 7);
        assert_eq!(state.x39_value, 2);
        assert_eq!(state.x50_value, "1,1");
        assert_eq!(state.x51_value, "3,4,2,3,4");
        assert_eq!(state.generated_at_offset_ms, Some(-5816));
        assert_eq!(state.time_origin_ms, 1_000_000.0 - 901.0);
        assert_eq!(state.sec_canvas, "__SEC_CAV__1-1-1-1-1|");
        assert_eq!(state.selected_global_names[13], "__setVerifyMs");
        assert_eq!(state.mouse.len(), 5);
        assert_eq!(state.page.len(), 6);
        // x38 未在覆盖层 → 沿用基表
        assert_eq!(
            state.x38_value,
            CREATOR_B1_REFERENCE.x38.unwrap_or_default()
        );

        assert_eq!(
            CreatorB1RuntimeState::reference(None, "nope"),
            Err(SessionError::UnknownCreatorB1Profile("nope".to_owned()))
        );
    }

    #[test]
    fn creator_telemetry_serialization() {
        // 基表：特征全 null；鼠标键盘为空段
        let state = CreatorB1RuntimeState::reference(Some(1_000_000), "login").expect("基表");
        assert_eq!(
            state.telemetry(),
            format!(
                "{{mt:{{to:{}}},m:{{}},k:{{}},p:{{ulr:5,rs:1,ps:1}},st:{{h:0,f:1,kr:0}},\
                 ft:{{ae:null,ak:null,cdr:null,bf:null,fi:null}}}}",
                js_number(state.time_origin_ms)
            )
        );
        // 整数时间原点输出成整数字符串（-901.0 偏移）
        let note_manager =
            CreatorB1RuntimeState::reference(Some(1_000_000), "note_manager").expect("覆盖");
        assert_eq!(note_manager.time_origin_ms, 999_099.0);
        let text = note_manager.telemetry();
        assert!(text.contains("to:999099}"), "整数字符串: {text}");
        assert!(
            text.contains("m:{me:12,mm:13,md:2,mu:2,c:3}"),
            "鼠标段: {text}"
        );
        assert!(
            text.contains("ft:{ae:2.3685225277282065,ak:8.852066735430391,cdr:null,bf:{ar:1.5658119658119658,fr:2.396839300881843},fi:49296.90000009537}"),
            "特征段: {text}"
        );
    }

    #[test]
    fn creator_to_b1_options_overrides() {
        let state = CreatorB1RuntimeState::reference(Some(1_000_000), "login").expect("基表");
        let options = state.to_b1_options(1_234_567);
        assert_eq!(options.now, 1_234_567.0);
        assert_eq!(options.x39.as_deref(), Some("16"));
        assert_eq!(options.x50, Some(""));
        assert_eq!(options.x51, Some(""));
        assert_eq!(options.sec_canvas, Some("__SEC_CAV__1-1-1-1-1|__SEC_UD__|"));
        let get = |name: &str| {
            options
                .overrides
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(get("x36").as_deref(), Some("2"));
        assert_eq!(
            get("x37").as_deref(),
            Some(CREATOR_B1_REFERENCE.x37.unwrap_or_default())
        );
        assert_eq!(
            get("x38").as_deref(),
            Some(CREATOR_B1_REFERENCE.x38.unwrap_or_default())
        );
        let x82 = get("x82").expect("x82");
        assert!(!x82.starts_with("1|"), "Creator 的 x82 不带 1| 前缀");
        assert!(x82.starts_with("_AUuXfEG27Xa3x|"));
        assert_eq!(get("x84"), Some(state.telemetry()));
        // 用户覆盖排在生成键之后（后者胜出）
        let mut with_override = state.clone();
        with_override
            .overrides
            .push(("x36".to_owned(), "99".to_owned()));
        let custom = with_override.to_b1_options(1);
        let x36 = custom
            .overrides
            .iter()
            .filter(|(key, _)| key == "x36")
            .map(|(_, value)| value.clone())
            .collect::<Vec<_>>();
        assert_eq!(x36, vec!["2".to_owned(), "99".to_owned()], "应用时后者胜");
    }
}

#[cfg(test)]
mod chain_tests {
    use super::*;
    use crate::sign::b1::generate_b1;

    /// 链路对拍：上游 Python `to_b1_options`（login 档）→ Node `b1.js` 的产物，
    /// 与 Rust 模板装配 → `to_b1_options` → `generate_b1` 逐字节一致。
    /// 向量生成：`spikes/sign/gen_vectors.cjs` 同款流程（见 b1_chain.json）。
    #[test]
    #[ignore = "需要 XHSCTL_B1_CHAIN_VECTORS 指向链路向量 JSON"]
    fn pc_login_chain_matches_upstream() {
        let path = std::env::var("XHSCTL_B1_CHAIN_VECTORS")
            .unwrap_or_else(|_| panic!("请设置 XHSCTL_B1_CHAIN_VECTORS 指向 b1_chain.json"));
        let vector: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("读 {path}: {err}")),
        )
        .expect("JSON");
        let input = &vector["input"];
        let expected = vector["output"]["b1"].as_str().expect("期望 b1");

        // 输入的三个自由度与 to_b1_options 一一对应
        let now = input["now"].as_i64().expect("now");
        let time_origin = input["telemetry"]["timeOrigin"]
            .as_f64()
            .expect("timeOrigin");
        let started = 1_760_000_000_000i64;
        let state = PcB1RuntimeState::reference(Some(started), "login").expect("login 档");
        assert_eq!(state.time_origin_ms, time_origin, "时间原点一致");
        let options = state.to_b1_options(now);
        let generated = generate_b1(&options);
        assert_eq!(
            generated, expected,
            "模板 → to_b1_options → generate_b1 全链与上游逐字节一致"
        );
    }
}
