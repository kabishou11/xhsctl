//! 日期工具：UTC 日期与 Unix 天数互转（内容日历按 `YYYY-MM-DD` 排序/过滤用）。
//!
//! 采用 Howard Hinnant 的 civil-from-days / days-from-civil 算法，纯整数运算，
//! 不引入时区与额外依赖；非法日期返回 `None`。

/// 一天的毫秒数。
const DAY_MS: i64 = 86_400_000;

/// Unix 天数（1970-01-01 起）→ `YYYY-MM-DD`。
#[must_use]
pub fn date_from_days(days: i64) -> String {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{day:02}")
}

/// `YYYY-MM-DD` → Unix 天数；格式或日历日期非法返回 `None`。
#[must_use]
pub fn days_from_date(date: &str) -> Option<i64> {
    if date.len() != 10 || date.as_bytes()[4] != b'-' || date.as_bytes()[7] != b'-' {
        return None;
    }
    let year: i64 = date[0..4].parse().ok()?;
    let month: i64 = date[5..7].parse().ok()?;
    let day: i64 = date[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    // 回环校验（拒绝 2026-02-30 这类日历上不存在的日期）
    (date_from_days(days) == date).then_some(days)
}

/// 毫秒时间戳 → UTC 日期 `YYYY-MM-DD`。
#[must_use]
pub fn today_from_ms(ms: i64) -> String {
    date_from_days(ms.div_euclid(DAY_MS))
}

/// 毫秒时间戳 → 人类可读 UTC 时间 `YYYY-MM-DD HH:MM UTC`。
#[must_use]
pub fn datetime_from_ms(ms: i64) -> String {
    let days = ms.div_euclid(DAY_MS);
    let seconds = ms.rem_euclid(DAY_MS) / 1000;
    format!(
        "{} {:02}:{:02} UTC",
        date_from_days(days),
        seconds / 3600,
        (seconds % 3600) / 60
    )
}

/// 在 `YYYY-MM-DD` 上加减天数；输入非法返回 `None`。
#[must_use]
pub fn add_days(date: &str, delta: i64) -> Option<String> {
    days_from_date(date).map(|days| date_from_days(days.saturating_add(delta)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_and_leap_year_boundaries() {
        assert_eq!(date_from_days(0), "1970-01-01");
        assert_eq!(days_from_date("1970-01-01"), Some(0));
        assert_eq!(date_from_days(20_454), "2026-01-01");
        assert_eq!(date_from_days(20_811), "2026-12-24");
        assert_eq!(date_from_days(19_782), "2024-02-29");
        assert_eq!(days_from_date("2024-02-29"), Some(19_782));
        assert_eq!(days_from_date("2025-02-29"), None);
        assert_eq!(days_from_date("2026-13-01"), None);
        assert_eq!(days_from_date("2026-2-3"), None);
        assert_eq!(days_from_date("not-a-date"), None);
        assert_eq!(date_from_days(-1), "1969-12-31");
    }

    #[test]
    fn datetime_formats_utc() {
        assert_eq!(datetime_from_ms(0), "1970-01-01 00:00 UTC");
        assert_eq!(
            datetime_from_ms(20_811 * DAY_MS + 12 * 3_600_000 + 34 * 60_000),
            "2026-12-24 12:34 UTC"
        );
        assert_eq!(datetime_from_ms(-1), "1969-12-31 23:59 UTC");
    }

    #[test]
    fn today_and_add_days() {
        assert_eq!(today_from_ms(20_811 * DAY_MS + 12_345), "2026-12-24");
        assert_eq!(add_days("2026-12-24", 7).as_deref(), Some("2026-12-31"));
        assert_eq!(add_days("2026-12-31", 1).as_deref(), Some("2027-01-01"));
        assert_eq!(add_days("2024-02-28", 1).as_deref(), Some("2024-02-29"));
        assert_eq!(add_days("bad", 1), None);
    }
}
