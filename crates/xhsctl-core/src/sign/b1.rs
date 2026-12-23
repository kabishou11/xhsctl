//! `b1`：浏览器环境快照。
//!
//! 19 个字段按固定顺序组成 JSON，用固定密钥 RC4 加密后做自定义 Base64。
//! 它描述的是页面与交互状态，不是稳定的设备标识。

use serde_json::{Map, Value};

use crate::sign::encoding::{ALPHABET_XS, custom_b64, rc4};

/// RC4 密钥。
pub const RC4_KEY: &[u8] = b"xhswebmplfbt";

/// 19 个字段的固定顺序，输出 JSON 时只保留其中出现的键。
pub const MINI_FIELD_KEYS: [&str; 19] = [
    "x33", "x34", "x35", "x36", "x37", "x38", "x39", "x42", "x43", "x44", "x45", "x46", "x48",
    "x49", "x50", "x51", "x52", "x82", "x84",
];

const DEFAULT_X37: &str = "0|0|0|0|0|0|0|0|0|1|0|0|1|0|0|0|0|1|1|0|0|0|0|0";
const DEFAULT_X38: &str =
    "0|0|1|0|1|0|0|0|0|0|1|0|1|0|1|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0";
const DEFAULT_X82: &str = "1|_BHjFmfUMEtxhI|_AUuXfEG27Xa3x|__xhsPendingNotePoint25300ReportMap|__xhsReportedNotePoint25300RecordMap|setImDebugMode|anti_hp_sign_config|__rap_app_id__|__rap_report__|__rap_last_sign_cost__|__rap_last_transform_cost__|__rap_hijack_installed__|__ed1a7dddf7c818e4bd|__hp_xhs_search_input_state__|__h";
const DEFAULT_X39: &str = "22";
const DEFAULT_X45: &str = "__SEC_CAV__1-1-1-1-1|";
const DEFAULT_X50: &str = "131,88,103";
const DEFAULT_SESSION_AGE_MS: f64 = 2151.1;

/// 遥测档案。活跃档案会补上一组模拟的交互数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelemetryProfile {
    /// 冷启动、低交互。
    Idle,
    /// 有过交互。
    Active,
    /// 与 [`TelemetryProfile::Active`] 等价的旧名字。
    LegacyActive,
}

impl TelemetryProfile {
    fn is_active(self) -> bool {
        matches!(self, Self::Active | Self::LegacyActive)
    }
}

/// 遥测特征字段的取值。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FeatureValue {
    /// 数值。
    Num(f64),
    /// JSON 的 `null`。
    Null,
    /// 一对数值，只用于 `bf`。
    Pair(f64, f64),
}

/// 遥测字符串的可配置部分。
#[derive(Debug, Clone)]
pub struct TelemetryOptions {
    /// 遥测档案。
    pub profile: TelemetryProfile,
    /// 页面的 `timeOrigin`；为 `None` 时取 `now - session_age_ms`。
    pub time_origin: Option<f64>,
    /// 从页面加载到现在的毫秒数，默认 2151.1。
    pub session_age_ms: f64,
    /// 鼠标事件的计数，按键顺序输出。
    pub mouse: Vec<(String, f64)>,
    /// 页面状态计数。
    pub page: Vec<(String, f64)>,
    /// 其它状态计数。
    pub state: Vec<(String, f64)>,
    /// 键盘事件计数。
    pub keyboard: Vec<(String, f64)>,
    /// 首次交互距页面加载的毫秒数，仅活跃档案使用。
    pub first_interaction: Option<f64>,
    /// 对默认特征字段的覆盖，按键顺序生效。
    pub features: Vec<(String, FeatureValue)>,
}

impl Default for TelemetryOptions {
    fn default() -> Self {
        Self {
            profile: TelemetryProfile::Idle,
            time_origin: None,
            session_age_ms: DEFAULT_SESSION_AGE_MS,
            mouse: Vec::new(),
            page: Vec::new(),
            state: Vec::new(),
            keyboard: Vec::new(),
            first_interaction: None,
            features: Vec::new(),
        }
    }
}

/// 按 JS 的规则把数值转成字符串：整数值不带小数点，其余取最短往返表示。
#[must_use]
pub fn js_number(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if value == 0.0 {
        return "0".to_owned();
    }
    value.to_string()
}

/// 把有序的键值列表写成 `k:v,k:v` 的形式。
fn map_text<V, F>(entries: &[(String, V)], render: F) -> String
where
    F: Fn(&V) -> String,
{
    entries
        .iter()
        .map(|(key, value)| format!("{key}:{}", render(value)))
        .collect::<Vec<_>>()
        .join(",")
}

/// 用覆盖项更新基础列表：已有键原地替换，新键追加到末尾。
fn merge<V>(base: Vec<(String, V)>, overrides: &[(String, V)]) -> Vec<(String, V)>
where
    V: Clone + PartialEq,
{
    let mut merged = base;
    for (key, value) in overrides {
        match merged.iter_mut().find(|(existing, _)| existing == key) {
            Some((_, slot)) => *slot = value.clone(),
            None => merged.push((key.clone(), value.clone())),
        }
    }
    merged
}

/// 把 `(&str, f64)` 的固定表转成有序键值对。
fn owned(base: &[(&str, f64)]) -> Vec<(String, f64)> {
    base.iter()
        .map(|(key, value)| ((*key).to_owned(), *value))
        .collect()
}

/// 计数型字段：选定基础表后套用覆盖项。
fn counts(base: &[(&str, f64)], overrides: &[(String, f64)]) -> Vec<(String, f64)> {
    merge(owned(base), overrides)
}

/// 遥测特征字段：活跃档案带一组实测值，其余全为 `null`。
fn feature_table(
    active: bool,
    first_interaction: Option<f64>,
    overrides: &[(String, FeatureValue)],
) -> Vec<(String, FeatureValue)> {
    let base: Vec<(String, FeatureValue)> = if active {
        [
            ("ae", FeatureValue::Num(3.365_601_562_950_722_3)),
            ("ak", FeatureValue::Num(6.231_183_732_330_187)),
            ("cdr", FeatureValue::Num(0.409_681_444_200_753_6)),
            (
                "bf",
                FeatureValue::Pair(0.621_087_314_662_273_5, 7.158_084_478_545_331),
            ),
            (
                "fi",
                FeatureValue::Num(first_interaction.unwrap_or(DEFAULT_SESSION_AGE_MS)),
            ),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
    } else {
        [
            ("ae", FeatureValue::Null),
            ("ak", FeatureValue::Null),
            ("cdr", FeatureValue::Null),
            ("bf", FeatureValue::Null),
            ("fi", FeatureValue::Null),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
    };
    merge(base, overrides)
}

/// 把一个特征字段渲染成文本：数值、`{ar:…,fr:…}` 或 `null`。
fn render_feature(features: &[(String, FeatureValue)], name: &str) -> String {
    match features.iter().find(|(key, _)| key == name) {
        Some((_, FeatureValue::Num(value))) => js_number(*value),
        Some((_, FeatureValue::Pair(ar, fr))) => {
            format!("{{ar:{},fr:{}}}", js_number(*ar), js_number(*fr))
        }
        Some((_, FeatureValue::Null)) | None => "null".to_owned(),
    }
}

/// 生成 `x84` 的遥测字符串。
///
/// 结构固定为 `{mt:{to:…},m:{…},k:{…},p:{…},st:{…},ft:{…}}`，依次是
/// 时间原点、鼠标、键盘、页面、状态、特征。
#[must_use]
pub fn format_telemetry(options: &TelemetryOptions, now: f64) -> String {
    let time_origin = options.time_origin.unwrap_or(now - options.session_age_ms);
    let active = options.profile.is_active();

    // 非活跃档案的鼠标计数没有基础表，只保留覆盖项
    let mouse = if active {
        counts(
            &[
                ("me", 50.0),
                ("mm", 50.0),
                ("md", 1.0),
                ("mu", 1.0),
                ("c", 1.0),
            ],
            &options.mouse,
        )
    } else {
        options.mouse.clone()
    };
    let page_base: &[(&str, f64)] = if active {
        &[
            ("ulr", 1.0),
            ("ps", 1.0),
            ("f", 3.0),
            ("b", 3.0),
            ("vc", 0.0),
            ("rs", 1.0),
            ("sc", 0.0),
        ]
    } else {
        &[("ulr", 2.0), ("ps", 1.0)]
    };
    let page = counts(page_base, &options.page);
    let state = counts(&[("h", 0.0), ("f", 1.0), ("kr", 0.0)], &options.state);
    let features = feature_table(active, options.first_interaction, &options.features);

    let number = |value: &f64| js_number(*value);
    // 外层对象在 ft 之后才闭合
    format!(
        "{{mt:{{to:{}}},m:{{{}}},k:{{{}}},p:{{{}}},st:{{{}}},ft:{{ae:{},ak:{},cdr:{},bf:{},fi:{}}}}}",
        js_number(time_origin),
        map_text(&mouse, number),
        map_text(&options.keyboard, number),
        map_text(&page, number),
        map_text(&state, number),
        render_feature(&features, "ae"),
        render_feature(&features, "ak"),
        render_feature(&features, "cdr"),
        render_feature(&features, "bf"),
        render_feature(&features, "fi"),
    )
}

/// 生成 `b1` 的全部输入。
#[derive(Debug, Clone)]
pub struct B1Options<'a> {
    /// 当前时间戳（毫秒），进入 `x44` 与遥测。
    pub now: f64,
    /// 页面里的 frame 数量。
    pub frame_count: Option<u32>,
    /// 采集器统计值，作为字符串进入 `x39`。
    pub x39: Option<String>,
    /// 采集器版本，默认 `3.5.6`。
    pub sdk_version: Option<&'a str>,
    /// Canvas 指纹文本。
    pub canvas_fingerprint: Option<&'a str>,
    /// 安全校验的 Canvas 结果。
    pub sec_canvas: Option<&'a str>,
    /// 是否处于自动化驱动环境。
    pub webdriver: Option<bool>,
    /// `x48`。
    pub x48: Option<&'a str>,
    /// `x49`。
    pub x49: Option<&'a str>,
    /// 初始化期缓存的浏览器能力向量。
    pub x50: Option<&'a str>,
    /// `x51`。
    pub x51: Option<&'a str>,
    /// `x52`。
    pub x52: Option<&'a str>,
    /// 页面全局名列表；与 [`B1Options::x82`] 二选一。
    pub window_keys: Option<&'a [String]>,
    /// `x82` 的完整文本。
    pub x82: Option<&'a str>,
    /// 直接给出 `x84`，跳过遥测生成。
    pub x84: Option<String>,
    /// 遥测参数。
    pub telemetry: TelemetryOptions,
    /// 对任何字段的最终覆盖。
    pub overrides: Vec<(String, String)>,
}

impl Default for B1Options<'_> {
    fn default() -> Self {
        Self {
            now: 0.0,
            frame_count: None,
            x39: None,
            sdk_version: None,
            canvas_fingerprint: None,
            sec_canvas: None,
            webdriver: None,
            x48: None,
            x49: None,
            x50: None,
            x51: None,
            x52: None,
            window_keys: None,
            x82: None,
            x84: None,
            telemetry: TelemetryOptions::default(),
            overrides: Vec::new(),
        }
    }
}

/// 组装 19 个字段。`x82` 最多保留 300 个字符。
#[must_use]
pub fn build_mini_fields(options: &B1Options<'_>) -> Vec<(String, String)> {
    let window_keys_raw = match options.window_keys {
        Some(keys) => format!("1|{}", keys.join("|")),
        None => options.x82.unwrap_or(DEFAULT_X82).to_owned(),
    };
    // 参考实现按 UTF-16 码元截断；ASCII 文本下等价于按字节截断
    let window_keys: String = window_keys_raw
        .encode_utf16()
        .take(300)
        .map(|unit| char::from_u32(u32::from(unit)).unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect();

    let fields: Vec<(String, String)> = [
        ("x33", "0".to_owned()),
        ("x34", "0".to_owned()),
        ("x35", "0".to_owned()),
        ("x36", options.frame_count.unwrap_or(2).to_string()),
        ("x37", DEFAULT_X37.to_owned()),
        ("x38", DEFAULT_X38.to_owned()),
        (
            "x39",
            options
                .x39
                .clone()
                .unwrap_or_else(|| DEFAULT_X39.to_owned()),
        ),
        ("x42", options.sdk_version.unwrap_or("3.5.6").to_owned()),
        (
            "x43",
            options
                .canvas_fingerprint
                .unwrap_or("Canvas not supported")
                .to_owned(),
        ),
        ("x44", js_number(options.now)),
        ("x45", options.sec_canvas.unwrap_or(DEFAULT_X45).to_owned()),
        ("x46", options.webdriver.unwrap_or(false).to_string()),
        ("x48", options.x48.unwrap_or("").to_owned()),
        ("x49", options.x49.unwrap_or("{list:[],type:}").to_owned()),
        ("x50", options.x50.unwrap_or(DEFAULT_X50).to_owned()),
        ("x51", options.x51.unwrap_or("").to_owned()),
        ("x52", options.x52.unwrap_or("").to_owned()),
        ("x82", window_keys),
        (
            "x84",
            options
                .x84
                .clone()
                .unwrap_or_else(|| format_telemetry(&options.telemetry, options.now)),
        ),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect();
    merge(fields, &options.overrides)
}

/// 把字段表加密编码成 `b1`。
///
/// 只保留 19 个固定字段，按固定顺序排列。
#[must_use]
pub fn encode_b1(mini_fields: &[(String, String)]) -> String {
    let mut object = Map::new();
    for key in MINI_FIELD_KEYS {
        if let Some((_, value)) = mini_fields.iter().find(|(existing, _)| existing == key) {
            object.insert(key.to_owned(), Value::String(value.clone()));
        }
    }
    encode_b1_json(&Value::Object(object).to_string())
}

/// 对一段 JSON 文本加密编码。
fn encode_b1_json(json: &str) -> String {
    let units: Vec<u16> = json.encode_utf16().collect();
    // 对全零明文跑一遍 RC4，得到的正是密钥流
    let stream = rc4(RC4_KEY, &vec![0u8; units.len()]);
    let mut encrypted = String::with_capacity(units.len());
    for (unit, key) in units.into_iter().zip(stream) {
        let mixed = unit ^ u16::from(key);
        // 结果被当成一个码元转成字符再做 UTF-8 编码；孤立的代理项会变成替换字符
        encrypted.push(char::from_u32(u32::from(mixed)).unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    custom_b64(encrypted.as_bytes(), ALPHABET_XS)
}

/// 生成 `b1`。
#[must_use]
pub fn generate_b1(options: &B1Options<'_>) -> String {
    encode_b1(&build_mini_fields(options))
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;

    use super::*;

    #[test]
    fn js_number_matches_js_formatting() {
        assert_eq!(js_number(50.0), "50");
        assert_eq!(js_number(2151.1), "2151.1");
        assert_eq!(js_number(1_760_000_001_234.0), "1760000001234");
        assert_eq!(js_number(0.409_681_444_200_753_6), "0.4096814442007536");
        assert_eq!(js_number(-0.0), "0");
        assert_eq!(js_number(f64::NAN), "NaN");
    }

    #[test]
    fn mini_fields_follow_fixed_order_and_cap_x82() {
        let long_x82 = "1|".to_owned() + &"a|".repeat(400);
        let options = B1Options {
            now: 1_760_000_001_234.0,
            x82: Some(&long_x82),
            ..B1Options::default()
        };
        let fields = build_mini_fields(&options);
        let keys: Vec<&str> = fields.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, MINI_FIELD_KEYS);
        assert_eq!(fields[17].1.chars().count(), 300);
        assert_eq!(fields[9].1, "1760000001234");
    }

    #[test]
    fn idle_telemetry_has_null_features() {
        let text = format_telemetry(&TelemetryOptions::default(), 1_760_000_001_234.0);
        // timeOrigin = now - 2151.1
        assert_eq!(
            text,
            "{mt:{to:1759999999082.9},m:{},k:{},p:{ulr:2,ps:1},st:{h:0,f:1,kr:0},\
             ft:{ae:null,ak:null,cdr:null,bf:null,fi:null}}"
        );
    }

    #[test]
    fn active_telemetry_fills_defaults_and_overrides() {
        let telemetry = TelemetryOptions {
            profile: TelemetryProfile::Active,
            time_origin: Some(1000.5),
            session_age_ms: 2151.1,
            mouse: vec![("me".to_owned(), 80.0), ("zz".to_owned(), 1.25)],
            page: vec![("sc".to_owned(), 12.0)],
            state: vec![("kr".to_owned(), 3.0)],
            keyboard: vec![("kd".to_owned(), 4.0)],
            first_interaction: Some(42.0),
            features: vec![
                ("ae".to_owned(), FeatureValue::Num(1.5)),
                ("bf".to_owned(), FeatureValue::Null),
            ],
        };
        let text = format_telemetry(&telemetry, 0.0);
        assert_eq!(
            text,
            "{mt:{to:1000.5},m:{me:80,mm:50,md:1,mu:1,c:1,zz:1.25},k:{kd:4},\
             p:{ulr:1,ps:1,f:3,b:3,vc:0,rs:1,sc:12},st:{h:0,f:1,kr:3},\
             ft:{ae:1.5,ak:6.231183732330187,cdr:0.4096814442007536,bf:null,fi:42}}"
        );
    }

    #[test]
    fn encode_keeps_only_known_keys_in_order() {
        let mini = vec![
            ("x84".to_owned(), "A".to_owned()),
            ("x33".to_owned(), "0".to_owned()),
            ("zz".to_owned(), "dropped".to_owned()),
            ("x50".to_owned(), "131,88,103".to_owned()),
            ("x36".to_owned(), "2".to_owned()),
        ];
        let b1 = encode_b1(&mini);
        assert!(b1.len().is_multiple_of(4));
        // 解码后应当还原出同样的 JSON
        assert_eq!(
            decode_b1_json(&b1),
            r#"{"x33":"0","x36":"2","x50":"131,88,103","x84":"A"}"#
        );
    }

    /// 与编码互逆的解码，仅测试用。
    fn decode_b1_json(b1: &str) -> String {
        const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let translated: String = b1
            .chars()
            .map(|ch| {
                if ch == '=' {
                    '='
                } else {
                    let index = ALPHABET_XS
                        .iter()
                        .position(|&byte| byte as char == ch)
                        .expect("字母表内");
                    STD[index] as char
                }
            })
            .collect();
        let encrypted = base64::engine::general_purpose::STANDARD
            .decode(translated)
            .expect("标准 Base64");
        // 逐个码元异或：先算出与明文等长的密钥流
        let text = String::from_utf8(encrypted).expect("UTF-8");
        let stream = rc4(RC4_KEY, &vec![0u8; text.encode_utf16().count()]);
        let plain: Vec<u16> = text
            .encode_utf16()
            .zip(stream)
            .map(|(unit, key)| unit ^ u16::from(key))
            .collect();
        String::from_utf16(&plain).expect("UTF-16")
    }
}
