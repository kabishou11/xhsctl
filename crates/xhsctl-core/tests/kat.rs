//! 已知答案测试：与参考实现产出的向量逐字节比对。
//!
//! 依赖两个外部路径，所以默认忽略，需要显式开启：
//!
//! ```text
//! XHSCTL_KAT_VECTORS=<参考向量 json> \
//! XHSCTL_KAT_KEYSTREAMS=<上游 xhs_core/js 目录> \
//! cargo test -p xhsctl-core --test kat -- --ignored --nocapture
//! ```
//!
//! 上游目录里只读两份密钥流 JSON，不执行任何上游代码。

// 参考实现对 32 位字段的截断是有意复现的语义
#![allow(clippy::cast_possible_truncation)]

use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde_json::{Map, Value};
use xhsctl_core::sign::b1::{self, B1Options, FeatureValue, TelemetryOptions, TelemetryProfile};
use xhsctl_core::sign::encoding::{self, ALPHABET_MNS, ALPHABET_MNS_0101};
use xhsctl_core::sign::hash;
use xhsctl_core::sign::ids;
use xhsctl_core::sign::mns::{self, DsSig, Keystreams, MnsInput, Tier};
use xhsctl_core::sign::profile::{self, ProfileOptions, ProfileTemplate};
use xhsctl_core::sign::rap::{self, RapBody, RapInput};
use xhsctl_core::sign::ssk;
use xhsctl_core::sign::xs::{self, Body, SignFullInput, SignProfile, WebSsk};
use xhsctl_core::sign::xs_common::{self, XsCommonOptions};

/// 逐条比对并记录失败项。
struct Tally {
    section: &'static str,
    passed: usize,
    failures: Vec<String>,
}

impl Tally {
    fn new(section: &'static str) -> Self {
        Self {
            section,
            passed: 0,
            failures: Vec::new(),
        }
    }

    fn check(&mut self, label: &str, actual: &dyn ToString, expected: &Value) {
        let expected_text = match expected {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let actual_text = actual.to_string();
        if actual_text == expected_text {
            self.passed += 1;
        } else {
            self.failures.push(format!(
                "[{}] {} 期望 {} 实得 {}",
                self.section,
                label,
                shorten(&expected_text),
                shorten(&actual_text)
            ));
        }
    }

    fn check_bool(&mut self, label: &str, ok: bool, detail: &str) {
        if ok {
            self.passed += 1;
        } else {
            self.failures
                .push(format!("[{}] {label} {detail}", self.section));
        }
    }
}

fn shorten(text: &str) -> String {
    const LIMIT: usize = 72;
    let count = text.chars().count();
    if count <= LIMIT {
        text.to_owned()
    } else {
        let head: String = text.chars().take(LIMIT).collect();
        format!("{head}…(共 {count} 字符)")
    }
}

/// 找出两个字符串首个不同的位置，带前后文，便于定位分歧。
fn diverge(actual: &str, expected: &str) -> String {
    let offset = actual
        .chars()
        .zip(expected.chars())
        .position(|(left, right)| left != right)
        .unwrap_or(actual.chars().count().min(expected.chars().count()));
    let window = |text: &str| -> String {
        let start = offset.saturating_sub(30);
        text.chars().skip(start).take(64).collect::<String>()
    };
    format!(
        "第 {offset} 字符处不同\n        实得: …{}…\n        期望: …{}…",
        window(actual),
        window(expected)
    )
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).map(PathBuf::from)
}

fn load_json(path: &Path, what: &str) -> Value {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|err| panic!("读取{what}失败 {}: {err}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|err| panic!("解析{what}失败: {err}"))
}

fn keystreams(dir: &Path) -> Keystreams {
    let read = |name: &str| -> String {
        load_json(&dir.join(name), name)["b64"]
            .as_str()
            .unwrap_or_else(|| panic!("{name} 缺少 b64 字段"))
            .to_owned()
    };
    Keystreams::from_base64(
        &read("mns_keystreams.json"),
        &read("mns_0101_keystream.json"),
    )
    .expect("密钥流 Base64 可解码")
}

fn bytes_of(value: &Value) -> Vec<u8> {
    value
        .as_array()
        .expect("字节数组")
        .iter()
        .map(|item| u8::try_from(item.as_u64().expect("数值")).expect("0–255"))
        .collect()
}

fn u32_of(value: &Value) -> u32 {
    u32::try_from(value.as_u64().expect("数值")).expect("u32")
}

fn u64_of(value: &Value) -> u64 {
    value.as_u64().expect("数值")
}

fn opt_str<'a>(object: &'a Value, key: &str) -> Option<&'a str> {
    object.get(key).and_then(Value::as_str)
}

fn opt_u32(object: &Value, key: &str) -> Option<u32> {
    object
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
}

fn pairs_of_number(object: &Value, key: &str) -> Vec<(String, f64)> {
    object
        .get(key)
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(name, value)| (name.clone(), value.as_f64().expect("数值")))
                .collect()
        })
        .unwrap_or_default()
}

fn feature_pairs(object: &Value) -> Vec<(String, FeatureValue)> {
    object
        .get("features")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(name, value)| {
                    let feature = if value.is_null() {
                        FeatureValue::Null
                    } else if let Some(pair) = value.as_object() {
                        FeatureValue::Pair(
                            pair.get("ar").and_then(Value::as_f64).expect("ar"),
                            pair.get("fr").and_then(Value::as_f64).expect("fr"),
                        )
                    } else {
                        FeatureValue::Num(value.as_f64().expect("数值"))
                    };
                    (name.clone(), feature)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn string_pairs(object: &Value, key: &str) -> Vec<(String, String)> {
    object
        .get(key)
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(name, value)| (name.clone(), value.as_str().expect("字符串").to_owned()))
                .collect()
        })
        .unwrap_or_default()
}

fn mns_input(p: &Value) -> MnsInput<'_> {
    let mut env_fp_tail = [0u8; 14];
    for (slot, value) in env_fp_tail.iter_mut().zip(bytes_of(&p["envFpTail"])) {
        *slot = value;
    }
    MnsInput {
        api: p["api"].as_str().expect("api"),
        data: p["data"].as_str().unwrap_or(""),
        a1: p["a1"].as_str().expect("a1"),
        app_id: p
            .get("appId")
            .and_then(Value::as_str)
            .unwrap_or("xhs-pc-web"),
        device_tag: p
            .get("deviceTag")
            .and_then(Value::as_str)
            .or_else(|| p.get("dsn").and_then(Value::as_str))
            .unwrap_or("a3"),
        version: u32_of(&p["version"]),
        ts: u64_of(&p["ts"]),
        loadts: u64_of(&p["loadts"]),
        seq: u32_of(&p["seq"]),
        env_const: u32_of(&p["envConst"]),
        env_fp_tail,
        full_len: opt_u32(p, "fullLen"),
        md5_full: p
            .get("md5FullBytes")
            .map(|value| <[u8; 16]>::try_from(bytes_of(value).as_slice()).expect("16 字节")),
        md5_url: p
            .get("md5UrlBytes")
            .map(|value| <[u8; 16]>::try_from(bytes_of(value).as_slice()).expect("16 字节")),
        ds_sig: match p.get("dsSigBytes") {
            Some(value) => DsSig::Provided(Box::leak(bytes_of(value).into_boxed_slice())),
            None => DsSig::Static,
        },
    }
}

/// 参考实现里 `String(value)` 的等价物：字符串原样，数字转十进制，布尔转小写。
fn js_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// 测试里把动态字符串变成 `'static`，省去到处标注生命周期。
fn leak_str(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// 与 [`opt_str`] 相同，但返回 `'static`。
fn opt_str_leak(object: &Value, key: &str) -> Option<&'static str> {
    opt_str(object, key).map(|text| leak_str(text.to_owned()))
}

fn b1_options(input: &Value) -> B1Options<'static> {
    let now = input["now"].as_f64().unwrap_or_default();
    let telemetry_source = input.get("telemetry").cloned().unwrap_or(Value::Null);
    let telemetry: TelemetryOptions = TelemetryOptions {
        profile: match telemetry_source["profile"].as_str().unwrap_or("") {
            "active" => TelemetryProfile::Active,
            "legacy-active" => TelemetryProfile::LegacyActive,
            _ => TelemetryProfile::Idle,
        },
        time_origin: telemetry_source["timeOrigin"].as_f64(),
        session_age_ms: telemetry_source["sessionAgeMs"].as_f64().unwrap_or(2151.1),
        mouse: pairs_of_number(&telemetry_source, "mouse"),
        page: pairs_of_number(&telemetry_source, "page"),
        state: pairs_of_number(&telemetry_source, "state"),
        keyboard: pairs_of_number(&telemetry_source, "keyboard"),
        first_interaction: telemetry_source["firstInteraction"].as_f64(),
        features: feature_pairs(&telemetry_source),
    };
    let x50 = input
        .get("x50")
        .or_else(|| input.get("globalCount"))
        .and_then(js_string)
        .map_or_else(|| opt_str_leak(input, "x50"), |text| Some(leak_str(text)));
    B1Options {
        now,
        frame_count: opt_u32(input, "frameCount"),
        x39: input.get("x39").and_then(js_string),
        sdk_version: opt_str_leak(input, "sdkVersion"),
        canvas_fingerprint: opt_str_leak(input, "canvasFingerprint"),
        sec_canvas: opt_str_leak(input, "secCanvas"),
        webdriver: input["webdriver"].as_bool(),
        x48: opt_str_leak(input, "x48"),
        x49: opt_str_leak(input, "x49"),
        x50,
        x51: opt_str_leak(input, "x51"),
        x52: opt_str_leak(input, "x52"),
        window_keys: input["windowKeys"].as_array().map(|items| {
            items
                .iter()
                .map(|item| item.as_str().expect("字符串").to_owned())
                .collect::<Vec<_>>()
                .leak() as &'static [String]
        }),
        x82: opt_str_leak(input, "x82"),
        x84: input["x84"].as_str().map(ToOwned::to_owned),
        telemetry,
        overrides: string_pairs(input, "overrides"),
    }
}

#[test]
#[ignore = "需要参考向量与上游密钥流文件"]
fn known_answer_vectors() {
    let vectors_path = env_path("XHSCTL_KAT_VECTORS")
        .unwrap_or_else(|| panic!("请设置 XHSCTL_KAT_VECTORS 指向参考向量 JSON"));
    let keystream_dir = env_path("XHSCTL_KAT_KEYSTREAMS")
        .unwrap_or_else(|| panic!("请设置 XHSCTL_KAT_KEYSTREAMS 指向上游 xhs_core/js 目录"));
    let vectors = load_json(&vectors_path, "参考向量");
    let keystreams = keystreams(&keystream_dir);

    let tallies = [
        check_gens9(&vectors, &keystreams),
        check_xs_common(&vectors, &keystreams),
        check_b1(&vectors, &keystreams),
        check_b1_encode(&vectors, &keystreams),
        check_base64_custom(&vectors, &keystreams),
        check_base58_custom(&vectors, &keystreams),
        check_dsf(&vectors, &keystreams),
        check_mns_pack(&vectors, &keystreams),
        check_mns_sign(&vectors, &keystreams),
        check_web_ssk(&vectors, &keystreams),
        check_sign_full(&vectors, &keystreams),
        check_ids(&vectors, &keystreams),
        check_ssk(&vectors, &keystreams),
        check_profile(&vectors, &keystreams),
        check_rap(),
    ];

    // 汇总
    let mut total_failed = 0;
    println!();
    for tally in &tallies {
        println!(
            "{:<14} 通过 {:>3}  失败 {}",
            tally.section,
            tally.passed,
            tally.failures.len()
        );
        for failure in &tally.failures {
            println!("    {failure}");
        }
        total_failed += tally.failures.len();
    }
    println!(
        "\n合计：{} 项通过，{} 项失败",
        tallies.iter().map(|tally| tally.passed).sum::<usize>(),
        total_failed
    );
    assert_eq!(total_failed, 0, "存在与参考实现不一致的项");
}

// gens9
fn check_gens9(vectors: &Value, _keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("gens9");
    for case in vectors["gens9"].as_array().into_iter().flatten() {
        let input = case["input"].as_str().unwrap_or_default();
        t.check(
            input,
            &hash::crc32_variant(input).to_string(),
            &case["output"],
        );
    }
    t
}

// xs_common
fn check_xs_common(vectors: &Value, _keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("xs_common");
    for case in vectors["xs_common"].as_array().into_iter().flatten() {
        let input = &case["input"];
        let options_value = &input["options"];
        let options = if let Some(web_build) = options_value.as_str() {
            XsCommonOptions {
                web_build,
                ..XsCommonOptions::default()
            }
        } else {
            XsCommonOptions {
                b1b1: opt_str(options_value, "b1b1")
                    .or_else(|| options_value.get("b1b1").and_then(js_string).map(leak_str)),
                sign_version: opt_str(options_value, "signVersion"),
                platform: opt_str(options_value, "platform"),
                app_id: opt_str(options_value, "appId"),
                web_build: options_value["webBuild"].as_str().unwrap_or("6.47.2"),
                sign_count: opt_u32(options_value, "signCount").unwrap_or(0),
            }
        };
        t.check(
            case["label"].as_str().unwrap_or(""),
            &xs_common::xs_common(
                input["a1"].as_str().expect("a1"),
                input["dslPair"].as_str().expect("dslPair"),
                input["b1"].as_str().unwrap_or(""),
                &options,
            ),
            &case["output"],
        );
    }
    t
}

// b1：既比对 b1 字符串，也比对组装出的字段表
fn check_b1(vectors: &Value, _keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("b1");
    for case in vectors["b1"].as_array().into_iter().flatten() {
        let label = case["label"].as_str().unwrap_or("");
        let options = b1_options(&case["input"]);
        let generated = b1::generate_b1(&options);
        t.check(label, &generated, &case["output"]["b1"]);
        let mini_json = mini_fields_json(&options);
        if mini_json == case["output"]["mini"] {
            t.passed += 1;
        } else {
            t.failures.push(format!(
                "[{}] {label} 字段表不一致：{}",
                t.section,
                diverge(&mini_json.to_string(), &case["output"]["mini"].to_string())
            ));
        }
    }
    t
}

// b1_encode
fn check_b1_encode(vectors: &Value, _keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("b1_encode");
    for case in vectors["b1_encode"].as_array().into_iter().flatten() {
        t.check(
            "",
            &b1::encode_b1(&string_pairs_object(&case["input"])),
            &case["output"],
        );
    }
    t
}

// 自定义 Base64 / Base58
fn check_base64_custom(vectors: &Value, _keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("base64_custom");
    for case in vectors["base64_custom"].as_array().into_iter().flatten() {
        t.check(
            "",
            &encoding::custom_b64(&bytes_of(&case["input"]), ALPHABET_MNS),
            &case["output"],
        );
    }
    t
}

fn check_base58_custom(vectors: &Value, _keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("base58_custom");
    for case in vectors["base58_custom"].as_array().into_iter().flatten() {
        t.check(
            "",
            &encoding::custom_b58(&bytes_of(&case["input"]), ALPHABET_MNS_0101),
            &case["output"],
        );
    }
    t
}

// dsf
fn check_dsf(vectors: &Value, _keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("dsf");
    for case in vectors["dsf"].as_array().into_iter().flatten() {
        let actual = hash::dsf(&bytes_of(&case["input"]));
        let expected = bytes_of(&case["output"]);
        t.check_bool(
            "",
            actual.as_slice() == expected.as_slice(),
            &format!("期望 {expected:?} 实得 {actual:?}"),
        );
    }
    t
}

// MNS 打包与三档签名
fn check_mns_pack(vectors: &Value, _keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("mns_pack");
    for case in vectors["mns_pack"].as_array().into_iter().flatten() {
        let input = mns_input(&case["input"]);
        let actual = mns::pack_plaintext(&input).expect("打包成功");
        let expected = bytes_of(&case["output"]);
        t.check_bool(
            case["label"].as_str().unwrap_or(""),
            actual == expected && actual.len() == u32_of(&case["length"]) as usize,
            &format!("明文不一致（实得 {} 字节）", actual.len()),
        );
    }
    t
}

fn check_mns_sign(vectors: &Value, keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("mns_sign");
    for case in vectors["mns_sign"].as_array().into_iter().flatten() {
        let tier = Tier::parse(case["tier"].as_str().expect("tier")).expect("档位");
        t.check(
            case["label"].as_str().unwrap_or(""),
            &mns::sign_tier(&mns_input(&case["input"]), tier, keystreams).expect("签名"),
            &case["output"],
        );
    }
    t
}

// webSsk
fn check_web_ssk(vectors: &Value, _keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("web_ssk");
    for case in vectors["web_ssk"].as_array().into_iter().flatten() {
        let input = &case["input"];
        let app_id = input["appId"].as_str().expect("appId");
        let web_ssk = WebSsk::from_storage_json(input["webSsk"].as_str().expect("webSsk"), app_id)
            .expect("webSsk 有效");
        let md5_full =
            <[u8; 16]>::try_from(bytes_of(&input["md5FullBytes"]).as_slice()).expect("16 字节");
        let enc = xs::build_enc_ssk_sign(
            &md5_full,
            &web_ssk,
            u32_of(&input["sskRandom"]),
            // 参考实现对时间戳取低 32 位（>>> 0）
            u64_of(&input["sskTimestamp"]) as u32,
        );
        t.check_bool(
            case["label"].as_str().unwrap_or(""),
            enc.enc_ssk_sign == case["output"]["encSskSign"][app_id],
            "encSskSign 不一致",
        );
        t.check_bool(
            case["label"].as_str().unwrap_or(""),
            enc.enc_ssk == case["output"]["encSsk"][app_id],
            "encSsk 不一致",
        );
    }
    t
}

// 完整签名
fn check_sign_full(vectors: &Value, keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("sign_full");
    for case in vectors["sign_full"].as_array().into_iter().flatten() {
        let label = case["label"].as_str().unwrap_or("");
        let input = &case["input"];
        let now = input["now"].as_u64().unwrap_or(0);
        let cookie = input["cookie"].as_str().expect("cookie");
        let a1 = cookie
            .split("; ")
            .find_map(|part| part.strip_prefix("a1="))
            .expect("cookie 含 a1");
        let body = match &input["data"] {
            Value::Null => Body::None,
            Value::String(text) if text.is_empty() => Body::None,
            Value::String(text) => Body::Raw(text),
            Value::Object(_) | Value::Array(_) => {
                Body::Object(Box::leak(input["data"].to_string().into_boxed_str()))
            }
            // 其它标量按参考实现走 String(data) 分支
            _ => Body::Raw(Box::leak(input["data"].to_string().into_boxed_str())),
        };
        let mut env_fp_tail = [0u8; 14];
        for (slot, value) in env_fp_tail.iter_mut().zip(bytes_of(&input["envFpTail"])) {
            *slot = value;
        }
        let app_id = input["appId"].as_str().unwrap_or("xhs-pc-web");
        let web_ssk = input["webSsk"]
            .as_str()
            .and_then(|text| WebSsk::from_storage_json(text, app_id));
        let sign_input = SignFullInput {
            api: input["api"].as_str().expect("api"),
            body,
            a1,
            loadts: u64_of(&input["loadts"]),
            now,
            xt: opt_str(input, "xt"),
            version: u32_of(&input["version"]),
            seq: u32_of(&input["seq"]),
            env_const: u32_of(&input["envConst"]),
            env_fp_tail,
            tier: Tier::parse(input["tier"].as_str().expect("tier")).expect("档位"),
            device_tag: input["deviceTag"].as_str().unwrap_or("a3"),
            ds_sig: DsSig::Static,
            b1: input["b1"].as_str(),
            dsl_pair: input["dslPair"].as_str().unwrap_or(""),
            keystreams,
            sign_count: opt_u32(input, "signCount").unwrap_or(0),
            b1b1: None,
            web_ssk: web_ssk.as_ref(),
            ssk_random: opt_u32(input, "sskRandom").unwrap_or(0),
            profile: SignProfile {
                sign_version: input["signVersion"].as_str().unwrap_or("4.4.3"),
                app_id,
                platform: input["platform"].as_str().unwrap_or("Windows"),
                web_build: input["webBuild"].as_str().unwrap_or("6.47.2"),
            },
        };
        let output = xs::sign_full(&sign_input).expect("签名成功");
        let expected = &case["output"];
        if input.get("now").is_none() {
            // 没注入时间的用例只校验结构
            t.check_bool(
                label,
                output.x3.starts_with(Tier::T0301.prefix()),
                "前缀不对",
            );
            continue;
        }
        t.check(label, &output.x3, &expected["x3"]);
        t.check(label, &output.xs, &expected["xs"]);
        t.check(label, &output.xt, &expected["xt"]);
        match (&output.xs_common, expected.get("xs_common")) {
            (Some(actual), Some(expected_value)) => t.check(label, actual, expected_value),
            (None, None) => t.passed += 1,
            (actual, expected_value) => t.check_bool(
                label,
                false,
                &format!("xs_common 有无不一致：实得 {actual:?} 期望 {expected_value:?}"),
            ),
        }
        t.check_bool(
            label,
            output.x3.len() == u32_of(&expected["len"]) as usize
                && output
                    .x3
                    .starts_with(expected["prefix"].as_str().unwrap_or("\0")),
            "长度或前缀门禁不一致",
        );
    }
    t
}

fn check_ids(vectors: &Value, _keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("ids");
    let section = &vectors["ids"];
    for case in section["a1"].as_array().into_iter().flatten() {
        let input = &case["input"];
        let mut random = [0u8; 30];
        for (slot, value) in random.iter_mut().zip(bytes_of(&input["random"])) {
            *slot = value;
        }
        t.check(
            "",
            &ids::generate_a1(u64_of(&input["now_ms"]), &random),
            &case["output"],
        );
    }
    for case in section["web_id"].as_array().into_iter().flatten() {
        t.check(
            "",
            &ids::generate_web_id(case["input"].as_str().unwrap_or("")),
            &case["output"],
        );
    }
    for case in section["b3"].as_array().into_iter().flatten() {
        let mut random = [0u8; 16];
        for (slot, value) in random.iter_mut().zip(bytes_of(&case["input"]["random"])) {
            *slot = value;
        }
        t.check("", &ids::generate_x_b3_traceid(&random), &case["output"]);
    }
    for case in section["xray"].as_array().into_iter().flatten() {
        let random64 = case["input"]["random64"]
            .as_str()
            .and_then(|text| text.parse::<u64>().ok());
        match random64 {
            Some(random64) => t.check(
                "",
                &ids::generate_xray_traceid(
                    u64_of(&case["input"]["now_ms"]),
                    u32_of(&case["input"]["seq"]),
                    random64,
                ),
                &case["output"],
            ),
            None => t
                .failures
                .push("[ids] xray 的 random64 不是十六进制".to_owned()),
        }
    }
    for case in section["search_id"].as_array().into_iter().flatten() {
        t.check(
            "",
            &ids::generate_search_id(
                u64_of(&case["input"]["now_ms"]),
                u64_of(&case["input"]["random_part"]),
            ),
            &case["output"],
        );
    }
    for case in section["request_id"].as_array().into_iter().flatten() {
        t.check(
            "",
            &ids::generate_search_request_id(
                u64_of(&case["input"]["random_part"]),
                u64_of(&case["input"]["now_ms"]),
            ),
            &case["output"],
        );
    }
    for case in section["xy_direction"].as_array().into_iter().flatten() {
        t.check(
            "",
            &ids::xy_direction(case["input"].as_str().unwrap_or("")).to_string(),
            &case["output"],
        );
    }
    t
}

fn check_ssk(vectors: &Value, _keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("ssk");
    for case in vectors["ssk"].as_array().into_iter().flatten() {
        let private = <[u8; 32]>::try_from(bytes_of(&case["input"]["private_raw"]).as_slice())
            .expect("32 字节私钥");
        t.check(
            "client_public_key_base64",
            &ssk::public_key_base64(&private),
            &case["output"]["client_public_key_base64"],
        );
        let encrypted = bytes_of(&case["input"]["encrypted"]);
        match ssk::decrypt_ssk(&private, &encrypted, &ssk::SERVER_PUBLIC_KEY) {
            Ok(plain) => {
                let encoded = base64::engine::general_purpose::STANDARD.encode(plain);
                t.check("ssk_base64", &encoded, &case["output"]["ssk_base64"]);
            }
            Err(err) => t.failures.push(format!("[ssk] 解密失败：{err}")),
        }
    }
    t
}

fn check_profile(vectors: &Value, _keystreams: &Keystreams) -> Tally {
    let mut t = Tally::new("profile");
    let Some(template) = ProfileTemplate::from_web_profile(&vectors["profile"]["reference"]) else {
        t.failures.push("[profile] 参考档案缺少 fields".to_owned());
        return t;
    };
    for case in vectors["profile"]["cases"].as_array().into_iter().flatten() {
        let label = case["label"].as_str().unwrap_or("");
        let input = &case["input"];
        let options = ProfileOptions {
            timestamp_ms: input["timestampMs"].as_i64(),
            ets: input["ets"].as_i64(),
            i12_seed: input["i12Seed"].as_u64().map(|value| value as u32),
            telemetry_fi: input["telemetryFi"].as_u64().map(|value| value as u32),
            document_cookie: opt_str(input, "documentCookie"),
            time_origin: opt_str(input, "timeOrigin"),
            fields_overrides: input["fields"]
                .as_object()
                .map(|map| {
                    map.iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect()
                })
                .unwrap_or_default(),
            exact_fields: (input["exactFields"].as_bool() == Some(true))
                .then(|| input["fields"].as_object().cloned().unwrap_or_default()),
        };
        match profile::build_profile_fields(&template, &options) {
            Ok(fields) => {
                let expected_fields = case["output"]["fields"].to_string();
                let actual_fields = Value::Object(fields.clone()).to_string();
                if actual_fields == expected_fields {
                    t.passed += 1;
                } else {
                    t.failures.push(format!(
                        "[profile] {label} 字段表不一致：{}",
                        diverge(&actual_fields, &expected_fields)
                    ));
                }
                t.check(
                    label,
                    &profile::encode_profile_data(&fields),
                    &case["output"]["profileData"],
                );
            }
            Err(err) => t
                .failures
                .push(format!("[profile] {label} 装配失败：{err}")),
        }
    }
    t
}

fn leak_key(text: &str) -> &'static [u8; 16] {
    let leaked: &'static [u8] = Box::leak(text.as_bytes().to_vec().into_boxed_slice());
    leaked.try_into().expect("16 字节")
}

fn hex_bytes(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).expect("hex"), 16).expect("hex"))
        .collect()
}

/// rap 向量来自独立的文件（xhshow，MIT）。
fn check_rap() -> Tally {
    let mut t = Tally::new("rap");
    let path = env_path("XHSCTL_RAP_VECTORS")
        .unwrap_or_else(|| panic!("请设置 XHSCTL_RAP_VECTORS 指向 rap 参考向量 JSON"));
    let vectors = load_json(&path, "rap 参考向量");

    for case in vectors["xxh32"].as_array().into_iter().flatten() {
        let data = hex_bytes(case["input"].as_str().expect("hex"));
        let seed = case["seed"].as_u64().unwrap_or(0) as u32;
        t.check("", &hash::xxh32(&data, seed).to_string(), &case["output"]);
    }
    for case in vectors["block16"].as_array().into_iter().flatten() {
        let data = hex_bytes(case["input"].as_str().expect("hex"));
        let actual = rap::encrypt_block16(&data);
        let expected = hex_bytes(case["output"].as_str().expect("hex"));
        let ok = actual.as_slice() == expected.as_slice();
        t.check_bool("", ok, &format!("期望 {expected:?} 实得 {actual:?}"));
    }
    for case in vectors["session_key"].as_array().into_iter().flatten() {
        let key: [u8; 16] = case["input"]
            .as_str()
            .expect("ASCII")
            .as_bytes()
            .try_into()
            .expect("16 字节");
        let actual = rap::encrypt_session_key(&key);
        let expected = hex_bytes(case["output"].as_str().expect("hex"));
        t.check_bool(
            "",
            actual == expected,
            &format!("期望 {expected:?} 实得 {actual:?}"),
        );
    }

    // 用例的注入量在 full.input 里；body_raw / gzip / full 逐层比对
    for index in 0..vectors["full"].as_array().map_or(0, Vec::len) {
        let case = &vectors["full"][index];
        let label = case["label"].as_str().unwrap_or("");
        let input = &case["input"];
        let api = input["api"].as_str().expect("api");
        let body = match &input["data"] {
            Value::String(text) => RapBody::Raw(Box::leak(text.clone().into_boxed_str())),
            Value::Object(_) => RapBody::Json(Box::leak(Box::new(input["data"].clone()))),
            _ => panic!("data 形态"),
        };
        let rap_input = RapInput {
            api,
            body,
            timestamp_ms: input["timestamp_ms"].as_u64().expect("ts"),
            nonce: input["nonce"].as_u64().expect("nonce") as u32,
            mask: input["mask"].as_u64().expect("mask") as u8,
            inner_key: leak_key(input["inner_key"].as_str().expect("inner_key")),
            aes_key: leak_key(input["aes_key"].as_str().expect("aes_key")),
            salt: input["salt"].as_str().expect("salt"),
            gzip_mtime: input["gzip_mtime"].as_u64().expect("mtime") as u32,
            enc_time: input["enc_time"].as_u64().expect("enc_time") as u32,
            sdk_version: rap::XRAP_SDK_VERSION,
            interaction_trace: None,
            environment_snapshot: None,
        };

        let raw = rap::build_body_structure(&rap_input);
        let expected_raw = hex_bytes(vectors["body_raw"][index]["output"].as_str().expect("hex"));
        t.check_bool(
            &format!("{label} body_raw"),
            raw == expected_raw,
            &format!("长度 实得{} 期望{}", raw.len(), expected_raw.len()),
        );

        let compressed = rap::compress_body(&raw, rap_input.gzip_mtime, 6);
        let expected_gz = hex_bytes(vectors["gzip"][index]["output"].as_str().expect("hex"));
        if compressed == expected_gz {
            t.passed += 1;
        } else {
            let offset = compressed
                .iter()
                .zip(&expected_gz)
                .position(|(a, b)| a != b)
                .unwrap_or(compressed.len().min(expected_gz.len()));
            t.failures.push(format!(
                "[rap] {label} gzip 在第 {offset} 字节处不同（实得 {} 字节，期望 {} 字节）实得头 {:02x?} 期望头 {:02x?}",
                compressed.len(),
                expected_gz.len(),
                &compressed[..offset.min(16)],
                &expected_gz[..offset.min(16)]
            ));
        }

        t.check(
            &format!("{label} full"),
            &rap::x_rap_param(&rap_input),
            &case["output"],
        );
    }
    t
}

/// 把一个“值全是字符串”的 JSON 对象按原顺序转成键值对。
fn string_pairs_object(object: &Value) -> Vec<(String, String)> {
    object
        .as_object()
        .expect("对象")
        .iter()
        .map(|(key, value)| (key.clone(), value.as_str().expect("字符串").to_owned()))
        .collect()
}

/// 组装出的字段表，按 JSON 对象形式返回，便于与参考输出比对。
fn mini_fields_json(options: &B1Options<'_>) -> Value {
    let mut object = Map::new();
    for (key, value) in b1::build_mini_fields(options) {
        object.insert(key, Value::String(value));
    }
    Value::Object(object)
}
