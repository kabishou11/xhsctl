//! CLI 输出层：JSON 信封与终端表格渲染。

use std::io::Write;

use serde::Serialize;
use serde_json::Value;

use crate::SCHEMA_VERSION;

/// 输出信封：借用 `data` / `error` / `meta` 直接序列化，避免 `json!` 对整棵 JSON 树深拷贝。
#[derive(Serialize)]
pub(crate) struct Envelope<'a> {
    pub(crate) ok: bool,
    pub(crate) schema_version: u32,
    pub(crate) data: &'a Value,
    pub(crate) error: Option<&'a Value>,
    pub(crate) meta: &'a Value,
}

pub(crate) fn print_envelope(ok: bool, data: &Value, error: Option<&Value>, meta: &Value) {
    let envelope = Envelope {
        ok,
        schema_version: SCHEMA_VERSION,
        data,
        error,
        meta,
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let _ = writeln!(
        out,
        "{}",
        serde_json::to_string_pretty(&envelope).unwrap_or_default()
    );
}

#[expect(clippy::too_many_lines, reason = "终端表格按数据形状分支渲染")]
pub(crate) fn print_table(data: &Value, meta: &Value) {
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    // 复盘报告（report）：notes 数组 + summary
    if let Some(notes) = data.get("notes").and_then(Value::as_array) {
        let summary = data.get("summary").cloned().unwrap_or(Value::Null);
        let _ = writeln!(
            out,
            "近 {} 天 · 笔记 {} / 追踪 {} · 最新互动 {} · 增量 {} · 陈旧 {}",
            data.get("days").and_then(Value::as_i64).unwrap_or(0),
            summary.get("notes").and_then(Value::as_i64).unwrap_or(0),
            summary
                .get("tracked_total")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            summary
                .get("engagement_total_latest")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            summary
                .get("engagement_delta")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            summary.get("stale").and_then(Value::as_i64).unwrap_or(0),
        );
        if let Some(html_out) = data.get("html_out").and_then(Value::as_str) {
            let _ = writeln!(out, "HTML 报告: {html_out}");
        }
        let _ = writeln!(
            out,
            "{:<4} {:<36} {:>10} {:>8} {:>10} 陈旧",
            "#", "标题", "最新互动", "增量", "增量/小时"
        );
        for note in notes {
            let title: String = note
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("-")
                .chars()
                .take(34)
                .collect();
            let latest = note
                .pointer("/latest/engagement_total")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let delta = note
                .pointer("/delta/engagement")
                .and_then(Value::as_i64)
                .map_or_else(|| "-".to_owned(), |value| format!("{value:+}"));
            let rate = note
                .pointer("/rates/engagement_per_hour")
                .and_then(Value::as_f64)
                .map_or_else(|| "-".to_owned(), |value| format!("{value:.2}"));
            let stale = if note.get("stale").and_then(Value::as_bool).unwrap_or(false) {
                "陈旧"
            } else {
                ""
            };
            let rank = note.get("rank").and_then(Value::as_i64).unwrap_or(0);
            let _ = writeln!(
                out,
                "{rank:<4} {title:<36} {latest:>10} {delta:>8} {rate:>10} {stale}"
            );
        }
        return;
    }
    // 运营总览（overview）：notes 对象 + ops
    if let (Some(notes), Some(ops)) = (
        data.get("notes").and_then(Value::as_object),
        data.get("ops").and_then(Value::as_object),
    ) {
        let _ = writeln!(
            out,
            "近 {} 天 · 追踪 {} 篇 · 最新互动 {} · 增量 {}",
            data.get("days").and_then(Value::as_i64).unwrap_or(0),
            notes
                .get("tracked_total")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            notes
                .get("engagement_total_latest")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            notes
                .get("engagement_delta")
                .and_then(Value::as_i64)
                .unwrap_or(0),
        );
        let risk_label = if ops.get("risk_active").and_then(Value::as_bool) == Some(true) {
            ops.get("risk_status")
                .and_then(Value::as_i64)
                .map_or_else(|| "暂停".to_owned(), |status| format!("暂停({status})"))
        } else if ops.get("risk_rate_halved").and_then(Value::as_bool) == Some(true) {
            "正常(限流减半)".to_owned()
        } else {
            "正常".to_owned()
        };
        let _ = writeln!(
            out,
            "运维: 风控={risk_label} 预算已用/剩余={}/{} 发布失败={} 对标账号={}",
            ops.get("budget_used_today")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            ops.get("budget_remaining_today")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            ops.get("publish_failed")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            ops.get("benchmarks").and_then(Value::as_i64).unwrap_or(0),
        );
        if let Some(upcoming) = ops.get("upcoming_topics").and_then(Value::as_array) {
            for topic in upcoming {
                let _ = writeln!(
                    out,
                    "  待发: {} {} [{}]",
                    topic
                        .get("plan_date")
                        .and_then(Value::as_str)
                        .unwrap_or("-"),
                    topic.get("keyword").and_then(Value::as_str).unwrap_or("-"),
                    topic.get("status").and_then(Value::as_str).unwrap_or("-"),
                );
            }
        }
        if let Some(account) = data.get("account").and_then(Value::as_object) {
            let _ = writeln!(
                out,
                "账号: {} ({})",
                account
                    .get("nickname")
                    .and_then(Value::as_str)
                    .unwrap_or("-"),
                account
                    .get("user_id")
                    .and_then(Value::as_str)
                    .unwrap_or("-")
            );
        }
        if let Some(top) = notes.get("top").and_then(Value::as_array) {
            for note in top {
                let _ = writeln!(
                    out,
                    "  Top: {}\t{}",
                    note.get("title").and_then(Value::as_str).unwrap_or("-"),
                    note.pointer("/latest/engagement_total")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                );
            }
        }
        if let Some(notifications) = data.get("notifications").filter(|value| !value.is_null()) {
            let _ = writeln!(
                out,
                "通知: {}",
                serde_json::to_string(notifications).unwrap_or_default()
            );
        }
        if let Some(reason) = data.get("notifications_skipped").and_then(Value::as_str) {
            let _ = writeln!(out, "通知（跳过）: {reason}");
        }
        return;
    }
    // 评论分析（comments）：note_id + analysis.top_comments
    if let (Some(note_id), Some(analysis)) = (
        data.get("note_id").and_then(Value::as_str),
        data.get("analysis"),
    ) && analysis.get("top_comments").is_some()
    {
        let rate = analysis["author_reply_rate"]
            .as_f64()
            .map_or_else(|| "-".to_owned(), |rate| format!("{:.1}%", rate * 100.0));
        let _ = writeln!(
            out,
            "评论分析 {note_id}: 一级 {} · 二级 {} · 参与用户 {} · 作者回复率 {rate}",
            analysis["top_comments"].as_u64().unwrap_or(0),
            analysis["sub_comments"].as_u64().unwrap_or(0),
            analysis["authors"].as_u64().unwrap_or(0)
        );
        if let Some(words) = analysis["top_words"].as_array()
            && !words.is_empty()
        {
            let list: Vec<String> = words
                .iter()
                .take(10)
                .filter_map(|word| {
                    Some(format!(
                        "{}（{}）",
                        word["word"].as_str()?,
                        word["count"].as_u64()?
                    ))
                })
                .collect();
            let _ = writeln!(out, "高频词: {}", list.join("、"));
        }
        if let Some(pending) = analysis["pending_replies"].as_array() {
            let _ = writeln!(out, "待回复: {}", pending.len());
            for item in pending.iter().take(10) {
                let _ = writeln!(
                    out,
                    "  [{}] {}: {}",
                    item["like_count"],
                    item["user_name"].as_str().unwrap_or("-"),
                    item["content"].as_str().unwrap_or_default()
                );
            }
        }
        return;
    }
    // 内容日历（topic calendar）：groups + overdue
    if let Some(groups) = data.get("groups").and_then(Value::as_array) {
        let _ = writeln!(
            out,
            "内容日历 {} ~ {}",
            data.get("today").and_then(Value::as_str).unwrap_or("-"),
            data.get("to").and_then(Value::as_str).unwrap_or("-")
        );
        if let Some(overdue) = data.get("overdue").and_then(Value::as_array)
            && !overdue.is_empty()
        {
            let _ = writeln!(out, "逾期未完成: {}", overdue.len());
            for item in overdue {
                let _ = writeln!(
                    out,
                    "  逾期 {} [{}] {}",
                    item.get("plan_date").and_then(Value::as_str).unwrap_or("-"),
                    item.get("status").and_then(Value::as_str).unwrap_or("-"),
                    item.get("keyword").and_then(Value::as_str).unwrap_or("-"),
                );
            }
        }
        for group in groups {
            let _ = writeln!(
                out,
                "{}",
                group.get("date").and_then(Value::as_str).unwrap_or("-")
            );
            for item in group
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let _ = writeln!(
                    out,
                    "  [{}] {}",
                    item.get("status").and_then(Value::as_str).unwrap_or("-"),
                    item.get("keyword").and_then(Value::as_str).unwrap_or("-"),
                );
            }
        }
        return;
    }
    if let Some(items) = data.get("items").and_then(Value::as_array) {
        let _ = writeln!(out, "共 {} 条", items.len());
        for item in items {
            let _ = writeln!(out, "{}", compact_item(item));
        }
        if let Some(count) = meta.get("count") {
            let _ = writeln!(out, "count: {count}");
        }
        return;
    }
    if let Some(map) = data.as_object() {
        for (key, value) in map {
            let text = if value.is_string() {
                value.as_str().unwrap_or_default().to_owned()
            } else {
                value.to_string()
            };
            let _ = writeln!(out, "{key}: {text}");
        }
        return;
    }
    let _ = writeln!(out, "{}", serde_json::to_string(data).unwrap_or_default());
}

pub(crate) fn compact_item(item: &Value) -> String {
    let text = |key: &str| -> String {
        item.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    // 审计日志
    if item.get("action").is_some() && item.get("state").is_some() {
        return format!(
            "#{}\t{}\t{}\t{}\t{}",
            item["id"],
            text("action"),
            text("state"),
            text("target"),
            text("detail")
        );
    }
    // 选题库
    if item.get("keyword").is_some() && item.get("status").is_some() {
        return format!(
            "#{}\t{}\t{}\t{}\t{}",
            item["id"],
            text("keyword"),
            text("status"),
            text("plan_date"),
            text("conclusion")
        );
    }
    // 对标账号
    if item.get("user_id").is_some() && item.get("tags").is_some() {
        return format!(
            "{}\t{}\t{}\t{}",
            text("user_id"),
            text("user_name"),
            text("tags"),
            text("note")
        );
    }
    // 素材库
    if item.get("path").is_some() && item.get("kind").is_some() {
        return format!(
            "#{}\t{}\t{}x{}\t{}\t{}",
            item["id"],
            text("kind"),
            item["width"],
            item["height"],
            item["bytes"],
            text("path")
        );
    }
    // 发布历史
    if item.get("media_kind").is_some() && item.get("status").is_some() {
        return format!(
            "#{}\t{}\t{}\t{}\t{}",
            item["id"],
            text("status"),
            text("media_kind"),
            text("title"),
            text("note_id")
        );
    }
    // Creator 逐篇指标（creator notes --with-metrics）
    if item.get("impressions").is_some() && item.get("cover_ctr").is_some() {
        let num = |key: &str| -> String {
            item.get(key)
                .and_then(Value::as_i64)
                .map_or_else(|| "-".to_owned(), |value| value.to_string())
        };
        let ctr = item
            .get("cover_ctr")
            .and_then(Value::as_f64)
            .map_or_else(|| "-".to_owned(), |value| format!("{value:.1}%"));
        return format!(
            "#{}\t{}\t曝光:{}\t观看:{}\tCTR:{}\t赞:{}\t藏:{}\t评:{}\t涨粉:{}\t{}",
            item["rank"],
            text("date"),
            num("impressions"),
            num("views"),
            ctr,
            num("likes"),
            num("collects"),
            num("comments"),
            num("followers_gained"),
            text("title")
        );
    }
    let pick = |keys: &[&str]| -> Option<String> {
        for key in keys {
            if let Some(value) = item.get(*key).and_then(Value::as_str) {
                return Some(value.to_owned());
            }
        }
        None
    };
    let id = pick(&["id", "note_id", "user_id"]).unwrap_or_default();
    let title = pick(&["title", "nickname", "display_title"])
        .or_else(|| {
            item.get("note_card")
                .and_then(|card| card.get("display_title"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .unwrap_or_default();
    format!("{id}\t{title}")
}
