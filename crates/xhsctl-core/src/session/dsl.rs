//! DS 锚点：设备标签常量与 `"dsllt;dsl"` 的解析 / 格式化。
//!
//! 对应 `docs/spec/03-session-state.md` §3.9 / §3.10 / §4.5。

/// PC 签名器在上下文没有 `deviceTag` 时用的默认设备标签（`DSN_STATIC`）。
pub const PC_DSN_STATIC: &str = "a3";
/// Creator 就绪态的设备标签（`DSN_READY`）。
pub const CREATOR_DSN_READY: &str = "a1";
/// Creator 引导态的设备标签（`DSN_BOOTSTRAP`）。
pub const CREATOR_DSN_BOOTSTRAP: &str = "nop";

/// `_set_dsl` 的解析：含 `;` 时在第一个 `;` 处切成两段，前段全数字则前段是
/// 新的 `dsllt`、后段是 `dsl`；否则整体是 `dsl`。
///
/// 返回 `(可能的 dsllt, dsl)`。
#[must_use]
pub fn parse_dsl_value(value: &str) -> (Option<i64>, &str) {
    match value.split_once(';') {
        Some((prefix, rest))
            if !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (prefix.parse::<i64>().ok(), rest)
        }
        _ => (None, value),
    }
}

/// `"dsllt;dsl"` 格式化。
#[must_use]
pub fn format_dsl_pair(dsllt: i64, dsl: &str) -> String {
    format!("{dsllt};{dsl}")
}

/// `normalize_ets_timestamp`：末位为 1 的毫秒值加 1，其余不变。
#[must_use]
pub fn normalize_ets_timestamp(ts: i64) -> i64 {
    if ts % 10 == 1 { ts + 1 } else { ts }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dsllt_prefixed_values() {
        assert_eq!(
            parse_dsl_value("1792000000123;a3x9"),
            (Some(1_792_000_000_123), "a3x9")
        );
        // 前段非全数字 → 整体当 dsl
        assert_eq!(parse_dsl_value("undefined;a3"), (None, "undefined;a3"));
        assert_eq!(parse_dsl_value("a3"), (None, "a3"));
        assert_eq!(parse_dsl_value(""), (None, ""));
        // 前段为空（以 ; 开头）不算数字
        assert_eq!(parse_dsl_value(";abc"), (None, ";abc"));
    }

    #[test]
    fn formats_pairs() {
        assert_eq!(format_dsl_pair(123, "dsl"), "123;dsl");
        // Creator 的 dsl 为空时后半是 undefined 字面量（调用方保证）
        assert_eq!(format_dsl_pair(123, "undefined"), "123;undefined");
    }

    #[test]
    fn ets_normalization() {
        assert_eq!(
            normalize_ets_timestamp(1_792_000_000_001),
            1_792_000_000_002
        );
        assert_eq!(
            normalize_ets_timestamp(1_792_000_000_000),
            1_792_000_000_000
        );
        assert_eq!(normalize_ets_timestamp(11), 12);
    }
}
