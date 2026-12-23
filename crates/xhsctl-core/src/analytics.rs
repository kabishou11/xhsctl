//! 指标复盘：增长率、每日分桶、拐点、同账号排名与互动构成占比。
//!
//! 所有派生指标都只基于本地库里的 4 项计数（点赞 / 收藏 / 评论 / 分享），
//! 不引入曝光量、粉丝量等无法从库内验证的推断。

use std::collections::HashMap;
use std::fmt::Write as _;

use serde_json::{Value, json};

use crate::db::{MetricPoint, TrackedNote};

/// 一小时的毫秒数。
pub const HOUR_MS: i64 = 3_600_000;
/// 一天的毫秒数。
pub const DAY_MS: i64 = 86_400_000;
/// 超过这个时长没有新采样即视为陈旧数据。
pub const STALE_AFTER_MS: i64 = 24 * HOUR_MS;

/// 互动总量（点赞 + 收藏 + 评论 + 分享）。
#[must_use]
pub fn engagement_total(point: &MetricPoint) -> i64 {
    point
        .liked
        .saturating_add(point.collected)
        .saturating_add(point.comment)
        .saturating_add(point.share)
}

/// 互动构成占比（基于 4 项计数；没有曝光量时不臆造“互动率”）。
#[expect(
    clippy::cast_precision_loss,
    reason = "计数在 i64 范围，转 f64 计算占比精度足够"
)]
#[must_use]
pub fn engagement_mix(point: &MetricPoint) -> Value {
    let total = engagement_total(point);
    let ratio = |value: i64| -> f64 {
        if total > 0 {
            round4(value as f64 / total as f64)
        } else {
            0.0
        }
    };
    json!({
        "engagement_total": total,
        "like_ratio": ratio(point.liked),
        "collect_ratio": ratio(point.collected),
        "comment_ratio": ratio(point.comment),
        "share_ratio": ratio(point.share),
    })
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn point_json(point: &MetricPoint) -> Value {
    json!({
        "ts": point.ts,
        "liked": point.liked,
        "collected": point.collected,
        "comment": point.comment,
        "share": point.share,
        "engagement_total": engagement_total(point),
    })
}

/// 相邻样本间的差值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Diff {
    liked: i64,
    collected: i64,
    comment: i64,
    share: i64,
}

impl Diff {
    fn between(first: &MetricPoint, last: &MetricPoint) -> Self {
        Self {
            liked: last.liked - first.liked,
            collected: last.collected - first.collected,
            comment: last.comment - first.comment,
            share: last.share - first.share,
        }
    }

    const fn engagement(&self) -> i64 {
        self.liked
            .saturating_add(self.collected)
            .saturating_add(self.comment)
            .saturating_add(self.share)
    }

    fn to_json(self) -> Value {
        json!({
            "liked": self.liked,
            "collected": self.collected,
            "comment": self.comment,
            "share": self.share,
            "engagement": self.engagement(),
        })
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "时长与计数转 f64 计算速率，精度足够"
)]
fn rates_json(diff: &Diff, span_ms: i64) -> Value {
    let hours = span_ms.max(0) as f64 / HOUR_MS as f64;
    if hours <= 0.0 {
        return json!({
            "hours": 0.0,
            "liked_per_hour": null,
            "collected_per_hour": null,
            "comment_per_hour": null,
            "share_per_hour": null,
            "engagement_per_hour": null,
        });
    }
    let per_hour = |value: i64| round2(value as f64 / hours);
    json!({
        "hours": round2(hours),
        "liked_per_hour": per_hour(diff.liked),
        "collected_per_hour": per_hour(diff.collected),
        "comment_per_hour": per_hour(diff.comment),
        "share_per_hour": per_hour(diff.share),
        "engagement_per_hour": per_hour(diff.engagement()),
    })
}

/// 按 UTC 日分桶：每天取当天最后一个样本相对上一天最后样本（首日相对当天首个样本）的增量。
fn daily_buckets(series: &[MetricPoint]) -> Vec<Value> {
    if series.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < series.len() {
        let day = series[start].ts.div_euclid(DAY_MS);
        let mut end = start;
        while end + 1 < series.len() && series[end + 1].ts.div_euclid(DAY_MS) == day {
            end += 1;
        }
        let base = if start == 0 {
            &series[start]
        } else {
            &series[start - 1]
        };
        let last = &series[end];
        let diff = Diff::between(base, last);
        out.push(json!({
            "day": day,
            "day_start_ts": day.saturating_mul(DAY_MS),
            "samples": end - start + 1,
            "liked": diff.liked,
            "collected": diff.collected,
            "comment": diff.comment,
            "share": diff.share,
            "engagement": diff.engagement(),
        }));
        start = end + 1;
    }
    out
}

/// 相邻样本中互动增量最大的一段（拐点）；没有正增长时为 `null`。
#[expect(
    clippy::cast_precision_loss,
    reason = "时间差转 f64 计算小时数，精度足够"
)]
fn peak_interval(series: &[MetricPoint]) -> Value {
    let mut best: Option<(usize, i64)> = None;
    for index in 1..series.len() {
        let gain = engagement_total(&series[index]) - engagement_total(&series[index - 1]);
        if best.is_none_or(|(_, current)| gain > current) {
            best = Some((index, gain));
        }
    }
    match best {
        Some((index, gain)) if gain > 0 => {
            let from = &series[index - 1];
            let to = &series[index];
            let diff = Diff::between(from, to);
            json!({
                "from_ts": from.ts,
                "to_ts": to.ts,
                "hours": round2((to.ts - from.ts).max(0) as f64 / HOUR_MS as f64),
                "liked": diff.liked,
                "collected": diff.collected,
                "comment": diff.comment,
                "share": diff.share,
                "engagement": gain,
            })
        }
        _ => Value::Null,
    }
}

/// 生成一条笔记的复盘报告（对应 `report` 的一行，尚未带排名）。
#[expect(
    clippy::cast_precision_loss,
    reason = "时间差转 f64 计算小时数，精度足够"
)]
#[must_use]
pub fn note_report(
    note: &TrackedNote,
    series: &[MetricPoint],
    latest: Option<&MetricPoint>,
    now_ms: i64,
) -> Value {
    let (delta, span_ms, first_ts) = if series.len() >= 2 {
        let first = &series[0];
        let last = &series[series.len() - 1];
        (
            Some(Diff::between(first, last)),
            last.ts - first.ts,
            Some(first.ts),
        )
    } else {
        (None, 0, None)
    };
    let rates = delta.map_or(Value::Null, |diff| rates_json(&diff, span_ms));
    let latest_age_hours =
        latest.map(|point| round2((now_ms - point.ts).max(0) as f64 / HOUR_MS as f64));
    let stale = latest.is_none_or(|point| now_ms - point.ts > STALE_AFTER_MS);
    json!({
        "note_id": note.note_id,
        "title": note.title,
        "user_id": note.user_id,
        "user_name": note.user_name,
        "samples": series.len(),
        "first_ts": first_ts,
        "latest_ts": latest.map(|point| point.ts),
        "latest_age_hours": latest_age_hours,
        "stale": stale,
        "latest": latest.map(point_json),
        "mix": latest.map(engagement_mix),
        "delta": delta.map_or(
            json!({
                "liked": null, "collected": null, "comment": null, "share": null,
                "engagement": null
            }),
            Diff::to_json,
        ),
        "rates": rates,
        "daily": daily_buckets(series),
        "peak_interval": peak_interval(series),
    })
}

/// 上一窗口与当前窗口的互动增量对比。
///
/// `previous_points` 仅包含上一个等长窗口内的采样点；`current_delta` 是当前窗口增量。
/// 上期至少 2 个采样点时给出 `engagement`（上期增量）与 `delta_engagement`（本期-上期）。
#[must_use]
pub fn previous_comparison(previous_points: &[MetricPoint], current_delta: Option<i64>) -> Value {
    let previous = if previous_points.len() >= 2 {
        let first = &previous_points[0];
        let last = &previous_points[previous_points.len() - 1];
        Some(Diff::between(first, last).engagement())
    } else {
        None
    };
    let change = match (current_delta, previous) {
        (Some(current), Some(previous)) => Some(current - previous),
        _ => None,
    };
    json!({
        "engagement": previous,
        "delta_engagement": change,
    })
}

/// 同账号横向排名：按最新互动总量从高到低（同总量按窗口互动增量）写 `rank`。
pub fn assign_ranks(rows: &mut [Value]) {
    let mut groups: HashMap<String, Vec<(usize, i64, i64)>> = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        let user_id = row["user_id"].as_str().unwrap_or_default().to_owned();
        let latest_total = row["latest"]["engagement_total"].as_i64().unwrap_or(0);
        let delta_total = row["delta"]["engagement"].as_i64().unwrap_or(0);
        groups
            .entry(user_id)
            .or_default()
            .push((index, latest_total, delta_total));
    }
    for (_, mut entries) in groups {
        entries.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.0.cmp(&b.0))
        });
        for (rank, (index, _, _)) in entries.into_iter().enumerate() {
            if let Some(map) = rows[index].as_object_mut() {
                map.insert("rank".to_owned(), json!(rank + 1));
            }
        }
    }
}

/// HTML 转义（文本节点与属性值共用）。
#[must_use]
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

fn html_number(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_i64)
        .map_or_else(|| "-".to_owned(), |number| number.to_string())
}

/// 生成自包含的 HTML 复盘报告（内嵌 CSS 与横向条形图，不依赖外部资源）。
#[expect(
    clippy::cast_precision_loss,
    reason = "互动计数与最大值转 f64 计算条形宽度"
)]
#[must_use]
pub fn render_report_html(days: i64, generated_at: i64, summary: &Value, rows: &[Value]) -> String {
    let max_latest = rows
        .iter()
        .filter_map(|row| row["latest"]["engagement_total"].as_i64())
        .max()
        .unwrap_or(1)
        .max(1);
    let mut table_rows = String::new();
    for row in rows {
        let title = escape_html(row["title"].as_str().unwrap_or_default());
        let note_id = escape_html(row["note_id"].as_str().unwrap_or_default());
        let rank = html_number(row, "rank");
        let latest_total = row["latest"]["engagement_total"].as_i64().unwrap_or(0);
        let delta_total = row["delta"]["engagement"].as_i64();
        let delta_text = delta_total.map_or_else(|| "-".to_owned(), |value| format!("{value:+}"));
        let rate = row["rates"]["engagement_per_hour"]
            .as_f64()
            .map_or_else(|| "-".to_owned(), |value| format!("{value:.2}"));
        let previous_text = row["previous"]["delta_engagement"]
            .as_i64()
            .map_or_else(|| "-".to_owned(), |value| format!("{value:+}"));
        let stale = row["stale"].as_bool().unwrap_or(false);
        let age = row["latest_age_hours"]
            .as_f64()
            .map_or_else(|| "-".to_owned(), |value| format!("{value:.1}h"));
        let width = if max_latest > 0 {
            ((latest_total.max(0) as f64 / max_latest as f64) * 100.0).round()
        } else {
            0.0
        };
        let stale_badge = if stale {
            r#"<span class="badge warn">陈旧</span>"#
        } else {
            ""
        };
        let _ = writeln!(
            table_rows,
            "<tr><td>{rank}</td><td><div class=\"title\">{title}{stale_badge}</div><div class=\"id\">{note_id}</div></td>\
             <td><div class=\"bar-wrap\"><div class=\"bar\" style=\"width:{width}%\"></div></div>{latest_total}</td>\
             <td>{delta_text}</td><td>{previous_text}</td><td>{rate}</td><td>{age}</td></tr>"
        );
    }
    format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>xhsctl 复盘报告 · 近 {days} 天</title>
<style>
:root {{ color-scheme: light dark; --fg:#1f2328; --bg:#ffffff; --muted:#6e7781; --card:#f6f8fa; --accent:#ff2442; --border:#d0d7de; }}
@media (prefers-color-scheme: dark) {{ :root {{ --fg:#e6edf3; --bg:#0d1117; --card:#161b22; --muted:#8b949e; --border:#30363d; }} }}
body {{ font-family: -apple-system, BlinkMacSystemFont, "PingFang SC", "Microsoft YaHei", sans-serif; margin: 0; padding: 32px; color: var(--fg); background: var(--bg); }}
h1 {{ font-size: 22px; margin: 0 0 4px; }}
.meta {{ color: var(--muted); font-size: 13px; margin-bottom: 24px; }}
.cards {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); gap: 12px; margin-bottom: 24px; }}
.card {{ background: var(--card); border: 1px solid var(--border); border-radius: 10px; padding: 14px 16px; }}
.card .label {{ color: var(--muted); font-size: 12px; }}
.card .value {{ font-size: 24px; font-weight: 600; margin-top: 4px; }}
table {{ width: 100%; border-collapse: collapse; font-size: 14px; }}
th, td {{ text-align: left; padding: 10px 8px; border-bottom: 1px solid var(--border); vertical-align: middle; }}
th {{ color: var(--muted); font-weight: 500; font-size: 12px; }}
.title {{ font-weight: 500; }}
.id {{ color: var(--muted); font-size: 12px; margin-top: 2px; }}
.bar-wrap {{ display: inline-block; width: 120px; height: 8px; background: var(--card); border-radius: 4px; margin-right: 8px; vertical-align: middle; overflow: hidden; }}
.bar {{ height: 100%; background: var(--accent); }}
.badge {{ font-size: 11px; padding: 1px 6px; border-radius: 8px; margin-left: 6px; }}
.badge.warn {{ background: #f59e0b33; color: #b45309; }}
</style>
</head>
<body>
<h1>xhsctl 复盘报告 · 近 {days} 天</h1>
<div class="meta">生成时间：{generated_text}（{generated_at}）· 数据来自本地 SQLite 指标库</div>
<div class="cards">
  <div class="card"><div class="label">追踪笔记</div><div class="value">{notes}</div></div>
  <div class="card"><div class="label">最新互动总量</div><div class="value">{latest}</div></div>
  <div class="card"><div class="label">窗口内互动增量</div><div class="value">{delta}</div></div>
  <div class="card"><div class="label">陈旧数据</div><div class="value">{stale}</div></div>
</div>
<table>
<thead><tr><th>排名</th><th>笔记</th><th>最新互动</th><th>窗口增量</th><th>较上期</th><th>增量/小时</th><th>样本年龄</th></tr></thead>
<tbody>
{table_rows}</tbody>
</table>
</body>
</html>
"#,
        generated_text = crate::calendar::datetime_from_ms(generated_at),
        notes = html_number(summary, "notes"),
        latest = html_number(summary, "engagement_total_latest"),
        delta = html_number(summary, "engagement_delta"),
        stale = html_number(summary, "stale"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(ts: i64, liked: i64, collected: i64, comment: i64, share: i64) -> MetricPoint {
        MetricPoint {
            ts,
            liked,
            collected,
            comment,
            share,
        }
    }

    fn note(id: &str, user_id: &str) -> TrackedNote {
        TrackedNote {
            note_id: id.to_owned(),
            xsec_token: "tok".to_owned(),
            title: "标题".to_owned(),
            user_id: user_id.to_owned(),
            user_name: "作者".to_owned(),
            updated_at: 0,
        }
    }

    #[test]
    fn engagement_mix_and_total() {
        let p = point(0, 6, 3, 1, 0);
        assert_eq!(engagement_total(&p), 10);
        let mix = engagement_mix(&p);
        assert_eq!(mix["engagement_total"], 10);
        assert_eq!(mix["like_ratio"], 0.6);
        assert_eq!(mix["collect_ratio"], 0.3);
        assert_eq!(mix["comment_ratio"], 0.1);
        assert_eq!(mix["share_ratio"], 0.0);
        let zero = engagement_mix(&point(0, 0, 0, 0, 0));
        assert_eq!(zero["like_ratio"], 0.0);
    }

    #[test]
    fn note_report_computes_rates_daily_peak_and_stale() {
        let day = DAY_MS;
        let series = vec![
            point(day, 10, 2, 1, 0),
            point(day + 3_600_000, 20, 4, 2, 1),
            point(2 * day + 3_600_000, 30, 10, 2, 1),
            point(2 * day + 7_200_000, 60, 20, 4, 4),
        ];
        let latest = series.last().copied();
        let now = 2 * day + 7_200_000 + HOUR_MS;
        let report = note_report(&note("n1", "u1"), &series, latest.as_ref(), now);
        assert_eq!(report["samples"], 4);
        assert_eq!(report["delta"]["liked"], 50);
        assert_eq!(report["delta"]["engagement"], 50 + 18 + 3 + 4);
        assert_eq!(report["latest"]["engagement_total"], 88);
        // 跨度 = 1 天 + 2 小时 = 26 小时
        assert_eq!(report["rates"]["hours"], 26.0);
        assert_eq!(report["rates"]["engagement_per_hour"], round2(75.0 / 26.0));
        // 分桶：2 天
        let daily = report["daily"].as_array().expect("daily");
        assert_eq!(daily.len(), 2);
        assert_eq!(daily[0]["samples"], 2);
        assert_eq!(daily[0]["liked"], 10);
        assert_eq!(daily[1]["samples"], 2);
        assert_eq!(daily[1]["liked"], 40);
        // 拐点：最后一个区间（+30 赞 +10 藏 …）
        assert_eq!(report["peak_interval"]["liked"], 30);
        assert_eq!(report["peak_interval"]["engagement"], 45);
        assert_eq!(report["stale"], false);
        assert_eq!(report["latest_age_hours"], 1.0);

        // 单样本、陈旧
        let single = vec![point(day, 5, 1, 0, 0)];
        let report = note_report(&note("n2", "u1"), &single, single.last(), day + 2 * DAY_MS);
        assert_eq!(report["delta"]["liked"], Value::Null);
        assert_eq!(report["rates"], Value::Null);
        assert_eq!(report["peak_interval"], Value::Null);
        assert_eq!(report["stale"], true);
        assert_eq!(report["daily"].as_array().expect("daily").len(), 1);
    }

    #[test]
    fn report_html_escapes_and_renders_rows() {
        let now = 10 * DAY_MS;
        let series = vec![
            point(now - 2 * HOUR_MS, 10, 0, 0, 0),
            point(now - HOUR_MS, 30, 0, 0, 0),
        ];
        let mut rows = vec![note_report(&note("n1", "u1"), &series, series.last(), now)];
        let first = &mut rows[0];
        first["title"] = json!("<b>标题</b> & \"x\"");
        assign_ranks(&mut rows);
        let summary = json!({
            "notes": 1,
            "engagement_total_latest": 30,
            "engagement_delta": 20,
            "stale": 0
        });
        let html = render_report_html(7, now, &summary, &rows);
        assert!(html.contains("xhsctl 复盘报告 · 近 7 天"));
        assert!(html.contains("&lt;b&gt;标题&lt;/b&gt; &amp; &quot;x&quot;"));
        assert!(!html.contains("<b>标题</b>"));
        assert!(html.contains("<td>1</td>"), "包含排名");
        assert!(html.contains("+20"), "包含增量");
        assert!(html.contains("width:100%"), "条形图宽度按最大值归一");
    }

    #[test]
    fn ranks_are_per_user_by_delta_or_latest() {
        let now = 10 * DAY_MS;
        let mk = |id: &str, user: &str, first: i64, last: i64| {
            let series = if last == first {
                vec![point(now - HOUR_MS, first, 0, 0, 0)]
            } else {
                vec![
                    point(now - 2 * HOUR_MS, first, 0, 0, 0),
                    point(now - HOUR_MS, last, 0, 0, 0),
                ]
            };
            note_report(&note(id, user), &series, series.last(), now)
        };
        let mut rows = vec![
            mk("a", "u1", 10, 30),
            mk("b", "u1", 10, 50),
            mk("c", "u1", 100, 100),
            mk("d", "u2", 5, 500),
        ];
        assign_ranks(&mut rows);
        assert_eq!(rows[0]["rank"], 3, "最新总量 30");
        assert_eq!(rows[1]["rank"], 2, "最新总量 50");
        assert_eq!(rows[2]["rank"], 1, "最新总量 100");
        assert_eq!(rows[3]["rank"], 1, "不同账号分别排名");
    }

    #[test]
    fn previous_comparison_compares_adjacent_windows() {
        let p1 = point(1_000, 10, 2, 0, 0);
        let p2 = point(2_000, 18, 5, 1, 0);
        let none = previous_comparison(&[], Some(7));
        assert!(none["engagement"].is_null());
        assert!(none["delta_engagement"].is_null());
        let single = previous_comparison(&[p1], Some(7));
        assert!(single["engagement"].is_null());
        let compared = previous_comparison(&[p1, p2], Some(5));
        // 上期增量 = (18-10)+(5-2)+(1-0)=12；本期 5；变化 -7
        assert_eq!(compared["engagement"], 12);
        assert_eq!(compared["delta_engagement"], -7);
        let no_current = previous_comparison(&[p1, p2], None);
        assert_eq!(no_current["engagement"], 12);
        assert!(no_current["delta_engagement"].is_null());
    }
}
