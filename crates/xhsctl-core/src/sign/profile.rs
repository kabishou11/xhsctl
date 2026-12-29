//! `profileData`：设备档案的上报负载。
//!
//! 生成链是“字段表 → JSON → 标准 Base64 → DES-ECB（固定密钥、零填充）→ 小写十六进制”。
//! 算法与模板分离：字段模板由调用方提供，本模块只做确定性的装配与编码。

use std::sync::LazyLock;

use base64::Engine as _;
use cipher::{BlockEncrypt, KeyInit};
use des::Des;
use serde_json::{Map, Value};

/// DES 密钥，8 字节 ASCII。
pub const DES_KEY: &[u8; 8] = b"zbp30y86";

/// `i12` 动态字段的默认下标集合。
pub const I12_DYNAMIC_INDEXES: &[u32] = &[18, 53, 69, 86, 103, 120];

/// 档案装配可能出现的错误。
#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    /// 整数选项不在允许范围内。
    #[error("integer option must be in [{min}, {max}]")]
    IntegerOption { min: i64, max: i64 },
    /// 模板缺少字段表。
    #[error("webProfile reference fields are missing")]
    MissingFields,
    /// 覆盖了模板之外的字段。
    #[error("unsupported webProfile field: {0}")]
    UnsupportedField(String),
    /// `exactFields` 模式的字段集合与模板不一致。
    #[error("exactFields schema mismatch; missing={missing}; extra={extra}")]
    SchemaMismatch { missing: String, extra: String },
    /// `i12` 模板不是合法的 Base64 JSON。
    #[error("i12 template decode failed")]
    I12Decode,
}

/// 字段模板：一次采集、长期使用的参考档案。
#[derive(Debug, Clone)]
pub struct ProfileTemplate {
    /// `x1` 到 `x84` 的字段表，键序与模板文件一致。
    pub fields: Map<String, Value>,
    /// `i12` 种子的默认值。
    pub i12_seed: u32,
    /// 遥测 `fi` 的默认值。
    pub telemetry_fi: u32,
    /// `i12` 动态字段的下标集合。
    pub i12_dynamic_indexes: Vec<u32>,
    /// 遥测模板；`__TIME_ORIGIN__` 占位符会被替换。
    pub telemetry_template: Option<String>,
    /// 遥测时间原点相对 `loadts` 的偏移（`timeOriginOffsetMs`，PC 模板为 -2618.8）。
    pub time_origin_offset_ms: f64,
}

impl ProfileTemplate {
    /// 从参考档案的 `webProfile` 节点解析。
    #[must_use]
    pub fn from_web_profile(web_profile: &Value) -> Option<Self> {
        let fields = web_profile.get("fields")?.as_object()?.clone();
        if fields.is_empty() {
            return None;
        }
        Some(Self {
            fields,
            i12_seed: web_profile
                .get("i12Seed")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32,
            telemetry_fi: web_profile
                .get("telemetryFi")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32,
            i12_dynamic_indexes: web_profile
                .get("i12DynamicIndexes")
                .and_then(Value::as_array)
                .map_or_else(
                    || I12_DYNAMIC_INDEXES.to_vec(),
                    |items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_u64().map(|value| value as u32))
                            .collect()
                    },
                ),
            telemetry_template: web_profile
                .get("telemetryTemplate")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            time_origin_offset_ms: web_profile
                .get("timeOriginOffsetMs")
                .and_then(Value::as_f64)
                .unwrap_or(0.0),
        })
    }

    /// 内嵌的 PC `webProfile` 模板（来自上游 `xhs_pc/js/reference_profile.json`
    /// 的 `webProfile` 节点，数据文件 `data/pc_web_profile.json`）。
    ///
    /// 返回 `&'static` 共享引用，避免每次登录重复解析内嵌 JSON。
    #[must_use]
    pub fn embedded_pc() -> &'static Self {
        static EMBEDDED: LazyLock<ProfileTemplate> = LazyLock::new(|| {
            let text = include_str!("data/pc_web_profile.json");
            let value: Value = serde_json::from_str(text)
                .unwrap_or_else(|err| panic!("内嵌 webProfile 模板损坏: {err}"));
            ProfileTemplate::from_web_profile(&value)
                .unwrap_or_else(|| panic!("内嵌 webProfile 模板缺少 fields"))
        });
        &EMBEDDED
    }

    /// 内嵌的 Creator `webProfile` 模板（来自上游 `xhs_creator/js/reference_profile.json`
    /// 的 `webProfile` 节点，数据文件 `data/creator_web_profile.json`）。
    ///
    /// 返回 `&'static` 共享引用，避免每次构建重复解析内嵌 JSON。
    #[must_use]
    pub fn embedded_creator() -> &'static Self {
        static EMBEDDED: LazyLock<ProfileTemplate> = LazyLock::new(|| {
            let text = include_str!("data/creator_web_profile.json");
            let value: Value = serde_json::from_str(text)
                .unwrap_or_else(|err| panic!("内嵌 Creator webProfile 模板损坏: {err}"));
            ProfileTemplate::from_web_profile(&value)
                .unwrap_or_else(|| panic!("内嵌 Creator webProfile 模板缺少 fields"))
        });
        &EMBEDDED
    }
}

/// 档案装配的输入。
#[derive(Debug, Clone, Default)]
pub struct ProfileOptions<'a> {
    /// `x44` 的毫秒时间戳；为 `None` 时取当前时间（由调用方注入）。
    pub timestamp_ms: Option<i64>,
    /// `ets`；为 `None` 时取时间戳。
    pub ets: Option<i64>,
    /// `i12` 种子。
    pub i12_seed: Option<u32>,
    /// 遥测 `fi`。
    pub telemetry_fi: Option<u32>,
    /// `x57` 的 document.cookie；为 `None` 时用默认的 `ets=…` 形式。
    pub document_cookie: Option<&'a str>,
    /// 遥测模板里的时间原点。
    pub time_origin: Option<&'a str>,
    /// 对字段的最终覆盖。
    pub fields_overrides: Vec<(String, Value)>,
    /// 完整回放一次采集；给出时不再做任何本地替换。
    pub exact_fields: Option<Map<String, Value>>,
}

fn integer_option(
    value: Option<i64>,
    fallback: i64,
    min: i64,
    max: i64,
) -> Result<i64, ProfileError> {
    let resolved = value.unwrap_or(fallback);
    if !(min..=max).contains(&resolved) {
        return Err(ProfileError::IntegerOption { min, max });
    }
    Ok(resolved)
}

/// 判断 JSON 对象的键是否为 JS 的“整数式键”（`JSON.stringify` 会把它们排在最前）。
///
/// 只有 `"0"` 或不以 `0` 开头的纯数字串、且数值不超过 `u32::MAX - 1` 才算。
fn is_integer_key(key: &str) -> bool {
    if key.is_empty() || key.len() > 10 || !key.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    if key.len() > 1 && key.starts_with('0') {
        return false;
    }
    key.parse::<u64>()
        .is_ok_and(|value| value < u64::from(u32::MAX))
}

/// 按 JS 的枚举规则重排对象的键：整数式键按数值升序在前，其余键保持插入序。
///
/// JS 的 `JSON.stringify` 会把形如 `"18"` 的整数式键排到字符串键之前并按数值排序；
/// 为了字节一致必须复现这个行为。
fn normalize_object(map: &Map<String, Value>) -> Map<String, Value> {
    let mut integer_keys: Vec<(u64, String)> = Vec::new();
    for key in map.keys() {
        if is_integer_key(key) {
            integer_keys.push((key.parse::<u64>().unwrap_or(0), key.clone()));
        }
    }
    integer_keys.sort_by_key(|(numeric, _)| *numeric);

    let mut normalized = Map::new();
    for (_, key) in &integer_keys {
        if let Some(value) = map.get(key) {
            normalized.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in map {
        if !is_integer_key(key) {
            normalized.insert(key.clone(), value.clone());
        }
    }
    normalized
}

/// 组装 `i12` 数据：解码模板、替换动态字段、再编码。
fn build_i12_data(
    template_value: &str,
    seed: u32,
    indexes: &[u32],
) -> Result<String, ProfileError> {
    let decoded: Value = {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(template_value)
            .map_err(|_| ProfileError::I12Decode)?;
        serde_json::from_slice(&bytes).map_err(|_| ProfileError::I12Decode)?
    };
    let mut decoded = decoded;
    if let Some(table) = decoded.get_mut("d").and_then(Value::as_object_mut) {
        for &index in indexes {
            table.insert(index.to_string(), seed.into());
        }
    }
    // 顶层与 d 里的整数式键都会被 JS 重排
    let normalized = normalize_object_recursively(&decoded);
    let serialized = normalized.to_string();
    Ok(base64::engine::general_purpose::STANDARD.encode(serialized.as_bytes()))
}

/// 递归地按 JS 枚举规则重排所有对象的键。
fn normalize_object_recursively(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut normalized = normalize_object(map);
            for (_, slot) in &mut normalized {
                *slot = normalize_object_recursively(slot);
            }
            Value::Object(normalized)
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(normalize_object_recursively).collect())
        }
        other => other.clone(),
    }
}

/// 组装遥测值。
fn build_telemetry_value(
    fi: u32,
    time_origin: Option<&str>,
    telemetry_template: Option<&str>,
) -> String {
    if let Some(template) = telemetry_template {
        return template.replace("__TIME_ORIGIN__", time_origin.unwrap_or(""));
    }
    format!(
        "{{mt:{{}},m:{{me:1}},k:{{}},p:{{ulr:0,ps:1,f:1,rs:1,sc:1,vc:1}},\
         st:{{h:0,f:1,kr:0}},ft:{{ae:null,ak:null,cdr:null,bf:null,fi:{fi}}}}}"
    )
}

/// 组装完整的字段表。
///
/// 时间相关的替换只发生在非 `exactFields` 模式。
pub fn build_profile_fields(
    template: &ProfileTemplate,
    options: &ProfileOptions<'_>,
) -> Result<Map<String, Value>, ProfileError> {
    if let Some(captured) = &options.exact_fields {
        let expected: Vec<&String> = template.fields.keys().collect();
        let missing: Vec<String> = expected
            .iter()
            .filter(|key| !captured.contains_key(key.as_str()))
            .map(|key| (*key).clone())
            .collect();
        let extra: Vec<String> = captured
            .keys()
            .filter(|key| !template.fields.contains_key(key.as_str()))
            .cloned()
            .collect();
        if !missing.is_empty() || !extra.is_empty() {
            return Err(ProfileError::SchemaMismatch {
                missing: missing.join(","),
                extra: extra.join(","),
            });
        }
        return Ok(captured.clone());
    }

    let mut fields = template.fields.clone();
    let cookie = options.document_cookie.unwrap_or("");
    // 旧构建号的浏览器档案使用 Chrome 150 的 UA
    if let Some(position) = cookie.find("webBuild=6.32.2") {
        let after = &cookie[position + "webBuild=6.32.2".len()..];
        if after.is_empty() || after.starts_with(';') {
            fields.insert(
                "x1".to_owned(),
                Value::String(
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                     (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36"
                        .to_owned(),
                ),
            );
        }
    }

    let timestamp_ms = integer_option(options.timestamp_ms, 0, 1, i64::MAX)?;
    let ets = integer_option(options.ets, timestamp_ms, 1, i64::MAX)?;
    let i12_seed = u32::try_from(integer_option(
        options.i12_seed.map(i64::from),
        i64::from(template.i12_seed),
        0,
        255,
    )?)
    .map_err(|_| ProfileError::IntegerOption { min: 0, max: 255 })?;
    let telemetry_fi = integer_option(
        options.telemetry_fi.map(i64::from),
        i64::from(template.telemetry_fi),
        0,
        1_000_000,
    )?;

    fields.insert("x44".to_owned(), Value::String(timestamp_ms.to_string()));
    let x57 = match options.document_cookie {
        Some(cookie) => cookie.to_owned(),
        None => format!("ets={ets}; domain=.xiaohongshu.com; path=/; max-age=2592000"),
    };
    fields.insert("x57".to_owned(), Value::String(x57));
    let x83_template = fields
        .get("x83")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    fields.insert(
        "x83".to_owned(),
        Value::String(build_i12_data(
            &x83_template,
            i12_seed,
            &template.i12_dynamic_indexes,
        )?),
    );
    fields.insert(
        "x84".to_owned(),
        Value::String(build_telemetry_value(
            telemetry_fi as u32,
            options.time_origin,
            template.telemetry_template.as_deref(),
        )),
    );

    for (key, value) in &options.fields_overrides {
        if !fields.contains_key(key) {
            return Err(ProfileError::UnsupportedField(key.clone()));
        }
        fields.insert(key.clone(), value.clone());
    }
    Ok(fields)
}

/// Creator `profileData` 的装配选项（`CreatorDeviceProfile.profile_data_options`）。
#[derive(Debug, Clone)]
pub struct CreatorProfileOptions<'a> {
    /// `x44` 的毫秒时间戳（必须为正整数）。
    pub timestamp_ms: i64,
    /// `x57` 的 document.cookie 视图。
    pub document_cookie: &'a str,
    /// 遥测时间原点（`b1_state.time_origin_ms` 的 JS 数字文本）；
    /// `None` 时退回 JS 默认 `timestampMs - 613.5`。
    pub time_origin: Option<&'a str>,
    /// `x66.location` 覆盖（为空不改）。
    pub location: Option<&'a str>,
    /// `x66.referer` 覆盖（为空不改）。
    pub referer: Option<&'a str>,
    /// 对模板字段的最终覆盖。
    pub fields_overrides: Vec<(String, Value)>,
}

/// 组装 Creator 的字段表（`xhs_creator/js/profile.js` 的 `buildProfileFields`）。
///
/// 与 PC 模板的差异：只改 `x44` / `x57` / `x84` 与 `x66` 的 `location`/`referer`；
/// 遥测串的时间原点默认 `timestampMs - 613.5`；不重算 `x83`。
///
/// # Errors
/// 时间戳非正或覆盖了模板之外的字段返回 [`ProfileError`]。
pub fn build_creator_profile_fields(
    template: &ProfileTemplate,
    options: &CreatorProfileOptions<'_>,
) -> Result<Map<String, Value>, ProfileError> {
    if options.timestamp_ms <= 0 {
        return Err(ProfileError::IntegerOption {
            min: 1,
            max: i64::MAX,
        });
    }
    let mut fields = template.fields.clone();
    fields.insert(
        "x44".to_owned(),
        Value::String(options.timestamp_ms.to_string()),
    );
    fields.insert(
        "x57".to_owned(),
        Value::String(options.document_cookie.to_owned()),
    );
    #[expect(clippy::cast_precision_loss, reason = "毫秒时间戳 < 2^53，转换无损")]
    let time_origin = options.time_origin.map_or_else(
        || crate::sign::b1::js_number(options.timestamp_ms as f64 - 613.5),
        ToOwned::to_owned,
    );
    let telemetry = format!(
        "{{mt:{{to:{time_origin}}},m:{{}},k:{{}},p:{{ulr:1,ps:1}},st:{{h:0,f:1,kr:0}},\
         ft:{{ae:null,ak:null,cdr:null,bf:null,fi:null}}}}"
    );
    fields.insert("x84".to_owned(), Value::String(telemetry));
    if options.location.is_some() || options.referer.is_some() {
        let mut x66 = fields
            .get("x66")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if let Some(location) = options.location {
            x66.insert("location".to_owned(), Value::String(location.to_owned()));
        }
        if let Some(referer) = options.referer {
            x66.insert("referer".to_owned(), Value::String(referer.to_owned()));
        }
        fields.insert("x66".to_owned(), Value::Object(x66));
    }
    for (key, value) in &options.fields_overrides {
        if !fields.contains_key(key) {
            return Err(ProfileError::UnsupportedField(key.clone()));
        }
        fields.insert(key.clone(), value.clone());
    }
    Ok(fields)
}

/// 组装并编码 Creator `profileData`（JSON → Base64 → DES-ECB 零填充 → 小写十六进制）。
///
/// # Errors
/// 字段装配失败返回 [`ProfileError`]。
pub fn build_creator_profile_data(
    template: &ProfileTemplate,
    options: &CreatorProfileOptions<'_>,
) -> Result<String, ProfileError> {
    Ok(encode_profile_data(&build_creator_profile_fields(
        template, options,
    )?))
}

/// 把字段表编码成 `profileData`：JSON → Base64 → DES-ECB（零填充）→ 小写十六进制。
#[must_use]
pub fn encode_profile_data(fields: &Map<String, Value>) -> String {
    // 直接序列化引用，省去 `Value::Object(fields.clone())` 的整树深拷贝
    let serialized = serde_json::to_string(fields).unwrap_or_default();
    let base64_text = base64::engine::general_purpose::STANDARD.encode(serialized.as_bytes());
    encrypt_des_ecb_zero_padded(base64_text.as_bytes())
}

/// DES-ECB 加密：补零到 8 字节的倍数（已对齐时不补），输出小写十六进制。
fn encrypt_des_ecb_zero_padded(data: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";

    let cipher = Des::new_from_slice(DES_KEY).expect("8 字节密钥");
    let padded_len = data.len().div_ceil(8) * 8;
    let mut hex = Vec::with_capacity(padded_len * 2);
    let mut emit_block = |mut buffer: [u8; 8]| {
        cipher.encrypt_block((&mut buffer).into());
        for byte in buffer {
            hex.push(HEX[usize::from(byte >> 4)]);
            hex.push(HEX[usize::from(byte & 0x0f)]);
        }
    };
    let (chunks, rem) = data.as_chunks::<8>();
    for &block in chunks {
        emit_block(block);
    }
    if !rem.is_empty() {
        let mut buffer = [0u8; 8];
        buffer[..rem.len()].copy_from_slice(rem);
        emit_block(buffer);
    }
    String::from_utf8(hex).expect("十六进制查找表只包含 ASCII")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn template() -> ProfileTemplate {
        let mut fields = Map::new();
        fields.insert("x1".to_owned(), json!("UA"));
        fields.insert("x44".to_owned(), json!("0"));
        fields.insert("x57".to_owned(), json!(""));
        fields.insert(
            "x83".to_owned(),
            json!(
                base64::engine::general_purpose::STANDARD
                    .encode(br#"{"a":1,"d":{"18":0,"53":1,"x":2}}"#)
            ),
        );
        fields.insert("x84".to_owned(), json!(""));
        ProfileTemplate {
            fields,
            i12_seed: 7,
            telemetry_fi: 100,
            i12_dynamic_indexes: I12_DYNAMIC_INDEXES.to_vec(),
            telemetry_template: None,
            time_origin_offset_ms: 0.0,
        }
    }

    #[test]
    fn integer_keys_are_recognized_like_js() {
        assert!(is_integer_key("0"));
        assert!(is_integer_key("18"));
        assert!(!is_integer_key("01"));
        assert!(!is_integer_key("x1"));
        assert!(!is_integer_key(""));
    }

    #[test]
    fn i12_seed_replaces_dynamic_fields_and_normalizes_keys() {
        let template_value = template()
            .fields
            .get("x83")
            .and_then(Value::as_str)
            .unwrap()
            .to_owned();
        let encoded = build_i12_data(&template_value, 9, &[18, 53]).expect("i12 装配");
        let decoded: Value = serde_json::from_slice(
            &base64::engine::general_purpose::STANDARD
                .decode(&encoded)
                .expect("Base64"),
        )
        .expect("JSON");
        assert_eq!(decoded["d"]["18"], 9);
        assert_eq!(decoded["d"]["53"], 9);
        assert_eq!(decoded["d"]["x"], 2);
        // 键序列化后为 {"a":1,"d":{...}}，d 里的整数键按数值升序
        assert!(decoded.to_string().starts_with(r#"{"a":1,"d":"#));
    }

    #[test]
    fn encode_is_deterministic_hex() {
        let fields = build_profile_fields(
            &template(),
            &ProfileOptions {
                timestamp_ms: Some(1_760_000_001_234),
                ..ProfileOptions::default()
            },
        )
        .expect("字段表");
        let encoded = encode_profile_data(&fields);
        assert!(
            encoded.len().is_multiple_of(16),
            "每个 8 字节块对应 16 个十六进制字符"
        );
        assert!(
            encoded
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
        assert_eq!(encode_profile_data(&fields), encoded);
    }

    #[test]
    fn old_web_build_swaps_user_agent() {
        let options = ProfileOptions {
            timestamp_ms: Some(5),
            document_cookie: Some("a1=x; webBuild=6.32.2;"),
            ..ProfileOptions::default()
        };
        let fields = build_profile_fields(&template(), &options).expect("字段表");
        assert!(
            fields["x1"]
                .as_str()
                .expect("字符串")
                .contains("Chrome/150.0.0.0")
        );
        assert_eq!(fields["x57"], "a1=x; webBuild=6.32.2;");
    }

    #[test]
    fn exact_fields_validates_schema() {
        let mut captured = template().fields.clone();
        captured.remove("x1");
        captured.insert("zz".to_owned(), json!("extra"));
        let error = build_profile_fields(
            &template(),
            &ProfileOptions {
                exact_fields: Some(captured),
                ..ProfileOptions::default()
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("missing=x1"));
        assert!(error.to_string().contains("extra=zz"));
    }
}

#[cfg(test)]
mod creator_tests {
    use super::*;

    #[test]
    fn embedded_creator_template_has_82_fields() {
        let template = ProfileTemplate::embedded_creator();
        assert_eq!(template.fields.len(), 82);
        assert!(template.fields.contains_key("x84"));
        assert_eq!(
            template.fields["x66"]["location"],
            "https://creator.xiaohongshu.com/publish/publish?source=official"
        );
    }

    #[test]
    fn creator_profile_fields_follow_js_template() {
        let template = ProfileTemplate::embedded_creator();
        let fields = build_creator_profile_fields(
            template,
            &CreatorProfileOptions {
                timestamp_ms: 1_760_000_001_234,
                document_cookie: "a1=x; loadts=1",
                time_origin: Some("1760000000620.5"),
                location: Some("https://creator.xiaohongshu.com/login"),
                referer: Some("https://creator.xiaohongshu.com/login"),
                fields_overrides: Vec::new(),
            },
        )
        .expect("字段表");
        assert_eq!(fields["x44"], "1760000001234");
        assert_eq!(fields["x57"], "a1=x; loadts=1");
        assert_eq!(
            fields["x84"],
            "{mt:{to:1760000000620.5},m:{},k:{},p:{ulr:1,ps:1},st:{h:0,f:1,kr:0},ft:{ae:null,ak:null,cdr:null,bf:null,fi:null}}"
        );
        assert_eq!(
            fields["x66"]["location"],
            "https://creator.xiaohongshu.com/login"
        );
        assert_eq!(
            fields["x66"]["referer"],
            "https://creator.xiaohongshu.com/login"
        );
        let encoded = encode_profile_data(&fields);
        assert!((5000..=20000).contains(&encoded.len()));
        assert!(
            encoded
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
    }

    #[test]
    fn creator_profile_rejects_unknown_override() {
        let template = ProfileTemplate::embedded_creator();
        let error = build_creator_profile_fields(
            template,
            &CreatorProfileOptions {
                timestamp_ms: 1,
                document_cookie: "",
                time_origin: None,
                location: None,
                referer: None,
                fields_overrides: vec![("zz".to_owned(), serde_json::json!("x"))],
            },
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unsupported webProfile field: zz")
        );
    }
}
