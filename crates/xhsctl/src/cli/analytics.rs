//! 追踪、复盘报告、导出、运营总览、调研、选题库、对标分析与数据库维护。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use xhsctl_core::analytics::{assign_ranks, note_report, previous_comparison, render_report_html};
use xhsctl_core::api::{ApiError, MAX_ITEMS_LIMIT, SearchNoteParams, parse_note_url};
use xhsctl_core::calendar::{add_days, datetime_from_ms, days_from_date, today_from_ms};
use xhsctl_core::db::{Db, MetricPoint, TrackedNote};
use xhsctl_core::error::{CtlError, ErrorKind};
use xhsctl_core::model::{
    analyze_notes, dedupe_note_items, extract_note_summary, note_item_id, note_item_title,
    note_item_xsec_token,
};
use xhsctl_core::session::now_ms;
use xhsctl_core::store::{BudgetStore, RiskStore};
use xhsctl_core::xlsx::{Cell, Sheet, Workbook};

use super::args::{BenchmarkAction, DbAction, TopicAction};
use super::auth::{api_err, ensure_success, load_api, write_audit};
use super::browse::{
    TOKEN_HINT, db_err, ensure_collected, ensure_note_token, metrics_json, normalize_user_ref,
    open_db, resolve_note_ref, save_recent_index, write_text_file,
};

/// 批量追踪文件中的笔记：同一进程共享限流/预算；风险/限流错误立即停止，其余单条失败继续。
#[expect(
    clippy::too_many_lines,
    reason = "批量追踪含逐条解析、失败汇总与防风控传播逻辑"
)]
pub(crate) async fn track_batch(refs: &[String]) -> Result<(Value, Value), CtlError> {
    let mut api = load_api()?;
    let db = open_db()?;
    let mut items = Vec::new();
    let mut ok_count = 0usize;
    let mut failed_count = 0usize;
    for raw in refs {
        let (note_id, token, source) = match resolve_note_ref(raw, None, None).await {
            Ok(value) => value,
            Err(err) => {
                if matches!(err.kind(), ErrorKind::RiskVerify | ErrorKind::RateLimited) {
                    return Err(err);
                }
                failed_count += 1;
                items.push(json!({
                    "input": raw,
                    "status": "failed",
                    "error": err.message(),
                }));
                continue;
            }
        };
        let (xsec_token, xsec_source) =
            match ensure_note_token(&mut api, &note_id, token, source).await {
                Ok(value) => value,
                Err(err) => {
                    if matches!(err.kind(), ErrorKind::RiskVerify | ErrorKind::RateLimited) {
                        return Err(err);
                    }
                    failed_count += 1;
                    items.push(json!({
                        "note_id": note_id,
                        "status": "failed",
                        "error": err.message(),
                    }));
                    continue;
                }
            };
        let result = match api.get_note_info(&note_id, &xsec_token, &xsec_source).await {
            Ok(result) => result,
            Err(err) => {
                let risk = matches!(err, ApiError::RiskVerify { .. } | ApiError::RateLimited(_));
                let ctl = api_err(err);
                if ctl.kind() == ErrorKind::RiskVerify || risk {
                    return Err(ctl);
                }
                failed_count += 1;
                items.push(json!({
                    "note_id": note_id,
                    "status": "failed",
                    "error": ctl.message(),
                    "hint": TOKEN_HINT,
                }));
                continue;
            }
        };
        if !result.success {
            failed_count += 1;
            items.push(json!({
                "note_id": note_id,
                "status": "failed",
                "error": result.msg,
                "hint": TOKEN_HINT,
            }));
            continue;
        }
        let Some(summary) = extract_note_summary(result.data()) else {
            failed_count += 1;
            items.push(json!({
                "note_id": note_id,
                "status": "failed",
                "error": "响应中找不到笔记卡片（xsec_token 可能失效）",
                "hint": TOKEN_HINT,
            }));
            continue;
        };
        let ts = now_ms();
        db.upsert_note(&TrackedNote {
            note_id: summary.note_id.clone(),
            xsec_token,
            title: summary.title.clone(),
            user_id: summary.user_id.clone(),
            user_name: summary.user_name.clone(),
            updated_at: ts,
        })
        .map_err(db_err)?;
        db.record_metrics(
            &summary.note_id,
            &MetricPoint {
                ts,
                liked: summary.liked,
                collected: summary.collected,
                comment: summary.comment,
                share: summary.share,
            },
        )
        .map_err(db_err)?;
        ok_count += 1;
        items.push(json!({
            "note_id": summary.note_id,
            "title": summary.title,
            "status": "ok",
            "metrics": metrics_json(ts, &summary),
        }));
    }
    let count = items.len();
    Ok((
        json!({
            "tracked": ok_count > 0,
            "batch": true,
            "items": items,
            "ok_count": ok_count,
            "failed_count": failed_count,
        }),
        json!({"count": count, "ok": ok_count, "failed": failed_count}),
    ))
}

pub(crate) async fn cmd_track(
    url: Option<&str>,
    all: bool,
    limit: Option<usize>,
    stale_hours: Option<i64>,
    file: Option<&str>,
    xsec_token: Option<&str>,
    xsec_source: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    if (xsec_token.is_some() || xsec_source.is_some()) && (all || file.is_some() || url.is_none()) {
        return Err(CtlError::usage(
            "--xsec-token / --xsec-source 只能配合单个笔记链接使用",
        ));
    }
    if let Some(path) = file {
        if all || url.is_some() || stale_hours.is_some() {
            return Err(CtlError::usage(
                "--file 不能与笔记链接、--all 或 --stale-hours 同时使用",
            ));
        }
        let raw = std::fs::read_to_string(path)
            .map_err(|err| CtlError::failure(format!("读取批量文件失败 {path}: {err}")))?;
        let refs: Vec<String> = raw
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(ToOwned::to_owned)
            .collect();
        if refs.is_empty() {
            return Err(CtlError::usage(format!(
                "批量文件 {path} 中没有可用笔记链接"
            )));
        }
        return track_batch(&refs).await;
    }
    if all {
        if stale_hours.is_some_and(|hours| hours <= 0) {
            return Err(CtlError::usage("--stale-hours 必须大于 0"));
        }
        let max = limit.unwrap_or(100).clamp(1, MAX_ITEMS_LIMIT);
        return refresh_tracked_notes(max, stale_hours).await;
    }
    if stale_hours.is_some() {
        return Err(CtlError::usage("--stale-hours 只能与 --all 一起使用"));
    }
    let Some(url) = url else {
        return Err(CtlError::usage(
            "需要提供笔记链接，或用 --all 刷新全部已追踪笔记",
        ));
    };
    let (note_id, token, source) = resolve_note_ref(url, xsec_token, xsec_source).await?;
    let mut api = load_api()?;
    let (xsec_token, xsec_source) = ensure_note_token(&mut api, &note_id, token, source).await?;
    let result = api
        .get_note_info(&note_id, &xsec_token, &xsec_source)
        .await
        .map_err(api_err)?;
    if !result.success {
        return Err(CtlError::failure(result.msg.clone()).with_hint(TOKEN_HINT));
    }
    let Some(summary) = extract_note_summary(result.data()) else {
        return Err(
            CtlError::failure("响应中找不到笔记卡片（xsec_token 可能失效）").with_hint(TOKEN_HINT),
        );
    };
    let ts = now_ms();
    let db = open_db()?;
    db.upsert_note(&TrackedNote {
        note_id: summary.note_id.clone(),
        xsec_token,
        title: summary.title.clone(),
        user_id: summary.user_id.clone(),
        user_name: summary.user_name.clone(),
        updated_at: ts,
    })
    .map_err(db_err)?;
    db.record_metrics(
        &summary.note_id,
        &MetricPoint {
            ts,
            liked: summary.liked,
            collected: summary.collected,
            comment: summary.comment,
            share: summary.share,
        },
    )
    .map_err(db_err)?;
    Ok((
        json!({
            "tracked": true,
            "note_id": summary.note_id,
            "title": summary.title,
            "metrics": metrics_json(ts, &summary),
        }),
        json!({}),
    ))
}

/// `track --all`：复用库内 `xsec_token` 逐条刷新（令牌桶 + 风控守卫；遇 461/471 立即停止）。
#[expect(
    clippy::too_many_lines,
    reason = "批量刷新含过期过滤、逐条请求、失败汇总与输出信封"
)]
pub(crate) async fn refresh_tracked_notes(
    max: usize,
    stale_hours: Option<i64>,
) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let notes = db.tracked_notes().map_err(db_err)?;
    let tracked_total = notes.len();
    let now = now_ms();
    let threshold = stale_hours.map(|hours| hours.saturating_mul(3_600_000));
    let mut skipped_fresh = 0usize;
    let mut candidates = Vec::new();
    for note in notes {
        if let Some(threshold) = threshold {
            let fresh = db
                .latest_metrics(&note.note_id)
                .map_err(db_err)?
                .is_some_and(|point| now.saturating_sub(point.ts) < threshold);
            if fresh {
                skipped_fresh += 1;
                continue;
            }
        }
        candidates.push(note);
    }
    if candidates.is_empty() {
        return Ok((
            json!({
                "refreshed": true,
                "tracked_total": tracked_total,
                "skipped_fresh": skipped_fresh,
                "items": [],
                "ok_count": 0,
                "failed_count": 0,
            }),
            json!({"count": 0, "failed": 0, "skipped_fresh": skipped_fresh}),
        ));
    }
    let mut api = load_api()?;
    let mut items = Vec::new();
    let mut ok_count = 0usize;
    let mut failed_count = 0usize;
    for note in candidates.into_iter().take(max) {
        let note_id = note.note_id.clone();
        let title = note.title.clone();
        let mut xsec_token = note.xsec_token.clone();
        let mut xsec_source = "pc_search".to_owned();
        if xsec_token.is_empty() {
            match ensure_note_token(&mut api, &note_id, String::new(), String::new()).await {
                Ok((resolved, source)) => {
                    xsec_token = resolved;
                    if !source.is_empty() {
                        xsec_source = source;
                    }
                }
                Err(ctl) => {
                    if matches!(ctl.kind(), ErrorKind::RiskVerify | ErrorKind::RateLimited) {
                        return Err(ctl);
                    }
                    failed_count += 1;
                    items.push(json!({
                        "note_id": note_id,
                        "title": title,
                        "status": "failed",
                        "error": ctl.message(),
                        "hint": "笔记页未解析到 xsec_token；请用带 xsec_token 的分享链接重新 track，或先运行 user me --notes 缓存 token 后再试",
                    }));
                    continue;
                }
            }
        }
        let result = api
            .get_note_info(&note_id, &xsec_token, &xsec_source)
            .await
            .map_err(api_err)?;
        if !result.success {
            failed_count += 1;
            items.push(json!({
                "note_id": note_id,
                "title": title,
                "status": "failed",
                "error": result.msg,
                "hint": TOKEN_HINT,
            }));
            continue;
        }
        let Some(summary) = extract_note_summary(result.data()) else {
            failed_count += 1;
            items.push(json!({
                "note_id": note_id,
                "title": title,
                "status": "failed",
                "error": "响应中找不到笔记卡片",
                "hint": TOKEN_HINT,
            }));
            continue;
        };
        let ts = now_ms();
        db.upsert_note(&TrackedNote {
            note_id: summary.note_id.clone(),
            xsec_token,
            title: summary.title.clone(),
            user_id: summary.user_id.clone(),
            user_name: summary.user_name.clone(),
            updated_at: ts,
        })
        .map_err(db_err)?;
        db.record_metrics(
            &summary.note_id,
            &MetricPoint {
                ts,
                liked: summary.liked,
                collected: summary.collected,
                comment: summary.comment,
                share: summary.share,
            },
        )
        .map_err(db_err)?;
        ok_count += 1;
        items.push(json!({
            "note_id": summary.note_id,
            "title": summary.title,
            "status": "ok",
            "metrics": metrics_json(ts, &summary),
        }));
    }
    let count = items.len();
    Ok((
        json!({
            "refreshed": true,
            "tracked_total": tracked_total,
            "skipped_fresh": skipped_fresh,
            "attempted": count,
            "ok_count": ok_count,
            "failed_count": failed_count,
            "items": items,
        }),
        json!({
            "count": count,
            "failed": failed_count,
            "skipped_fresh": skipped_fresh,
            "truncated": tracked_total > count + skipped_fresh,
        }),
    ))
}

pub(crate) fn cmd_report(
    days: i64,
    html_out: Option<&str>,
    xlsx_out: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let now = now_ms();
    let window_days = days.max(1);
    let window_ms = window_days.saturating_mul(86_400_000);
    let since = now - window_ms;
    let notes = db.tracked_notes().map_err(db_err)?;
    let tracked_total = notes.len();
    let mut rows = Vec::new();
    for note in &notes {
        let series = db.metrics_between(&note.note_id, since).map_err(db_err)?;
        let latest = db.latest_metrics(&note.note_id).map_err(db_err)?;
        let mut row = note_report(note, &series, latest.as_ref(), now);
        let previous_all = db
            .metrics_between(&note.note_id, since.saturating_sub(window_ms))
            .map_err(db_err)?;
        let previous_points: Vec<MetricPoint> = previous_all
            .into_iter()
            .filter(|point| point.ts < since)
            .collect();
        let current_delta = row["delta"]["engagement"].as_i64();
        if let Some(map) = row.as_object_mut() {
            map.insert(
                "previous".to_owned(),
                previous_comparison(&previous_points, current_delta),
            );
        }
        rows.push(row);
    }
    assign_ranks(&mut rows);
    let total_latest: i64 = rows
        .iter()
        .filter_map(|row| row["latest"]["engagement_total"].as_i64())
        .sum();
    let total_delta: i64 = rows
        .iter()
        .filter_map(|row| row["delta"]["engagement"].as_i64())
        .sum();
    let stale_count = rows
        .iter()
        .filter(|row| row["stale"].as_bool().unwrap_or(false))
        .count();
    let summary = json!({
        "notes": rows.len(),
        "tracked_total": tracked_total,
        "engagement_total_latest": total_latest,
        "engagement_delta": total_delta,
        "stale": stale_count,
    });
    let mut html_written: Option<String> = None;
    if let Some(path) = html_out {
        let html = render_report_html(window_days, now, &summary, &rows);
        write_text_file(path, html, "写 HTML 报告")?;
        html_written = Some(path.to_owned());
    }
    let mut xlsx_written: Option<String> = None;
    if let Some(path) = xlsx_out {
        let workbook = build_report_workbook(now, window_days, &summary, &rows);
        write_text_file(path, workbook.to_bytes(), "写 XLSX 报告")?;
        xlsx_written = Some(path.to_owned());
    }
    let count = rows.len();
    Ok((
        json!({
            "days": window_days,
            "generated_at": now,
            "summary": summary,
            "notes": rows,
            "html_out": html_written,
            "xlsx_out": xlsx_written,
        }),
        json!({"count": count}),
    ))
}

pub(crate) fn report_int_cell(row: &Value, pointer: &str) -> Cell {
    row.pointer(pointer)
        .and_then(Value::as_i64)
        .map_or_else(|| Cell::from(""), Cell::Int)
}

pub(crate) fn report_float_cell(row: &Value, pointer: &str) -> Cell {
    row.pointer(pointer)
        .and_then(Value::as_f64)
        .map_or_else(|| Cell::from(""), Cell::Float)
}

/// 构造复盘 XLSX：Summary（总览指标）+ Notes（每篇快照/增量/速率）+ Daily（每日分桶）。
#[expect(
    clippy::too_many_lines,
    reason = "复盘工作簿 Summary/Notes/Daily 三表构建集中在一处"
)]
pub(crate) fn build_report_workbook(
    generated_at: i64,
    days: i64,
    summary: &Value,
    rows: &[Value],
) -> Workbook {
    let mut summary_sheet = Sheet::new("Summary");
    summary_sheet.push_row(vec![Cell::from("metric"), Cell::from("value")]);
    for (key, value) in [
        ("generated_at", json!(generated_at)),
        ("days", json!(days)),
        ("notes", summary["notes"].clone()),
        ("tracked_total", summary["tracked_total"].clone()),
        (
            "engagement_total_latest",
            summary["engagement_total_latest"].clone(),
        ),
        ("engagement_delta", summary["engagement_delta"].clone()),
        ("stale", summary["stale"].clone()),
    ] {
        summary_sheet.push_row(vec![
            Cell::from(key),
            value.as_i64().map_or_else(|| Cell::from(""), Cell::Int),
        ]);
    }
    let mut notes_sheet = Sheet::new("Notes");
    notes_sheet.push_row(vec![
        "rank".into(),
        "note_id".into(),
        "title".into(),
        "user_id".into(),
        "user_name".into(),
        "latest_liked".into(),
        "latest_collected".into(),
        "latest_comment".into(),
        "latest_share".into(),
        "latest_engagement_total".into(),
        "delta_liked".into(),
        "delta_collected".into(),
        "delta_comment".into(),
        "delta_share".into(),
        "delta_engagement".into(),
        "previous_engagement".into(),
        "delta_change".into(),
        "engagement_per_hour".into(),
        "stale".into(),
        "samples".into(),
    ]);
    let mut daily_sheet = Sheet::new("Daily");
    daily_sheet.push_row(vec![
        "note_id".into(),
        "title".into(),
        "day_start_ts".into(),
        "samples".into(),
        "liked".into(),
        "collected".into(),
        "comment".into(),
        "share".into(),
        "engagement".into(),
    ]);
    for row in rows {
        let title = row["title"].as_str().unwrap_or_default();
        notes_sheet.push_row(vec![
            report_int_cell(row, "/rank"),
            Cell::from(row["note_id"].as_str().unwrap_or_default()),
            Cell::from(title),
            Cell::from(row["user_id"].as_str().unwrap_or_default()),
            Cell::from(row["user_name"].as_str().unwrap_or_default()),
            report_int_cell(row, "/latest/liked"),
            report_int_cell(row, "/latest/collected"),
            report_int_cell(row, "/latest/comment"),
            report_int_cell(row, "/latest/share"),
            report_int_cell(row, "/latest/engagement_total"),
            report_int_cell(row, "/delta/liked"),
            report_int_cell(row, "/delta/collected"),
            report_int_cell(row, "/delta/comment"),
            report_int_cell(row, "/delta/share"),
            report_int_cell(row, "/delta/engagement"),
            report_int_cell(row, "/previous/engagement"),
            report_int_cell(row, "/previous/delta_engagement"),
            report_float_cell(row, "/rates/engagement_per_hour"),
            Cell::from(if row["stale"].as_bool().unwrap_or(false) {
                "yes"
            } else {
                "no"
            }),
            report_int_cell(row, "/samples"),
        ]);
        if let Some(daily) = row["daily"].as_array() {
            for bucket in daily {
                daily_sheet.push_row(vec![
                    Cell::from(row["note_id"].as_str().unwrap_or_default()),
                    Cell::from(title),
                    report_int_cell(bucket, "/day_start_ts"),
                    report_int_cell(bucket, "/samples"),
                    report_int_cell(bucket, "/liked"),
                    report_int_cell(bucket, "/collected"),
                    report_int_cell(bucket, "/comment"),
                    report_int_cell(bucket, "/share"),
                    report_int_cell(bucket, "/engagement"),
                ]);
            }
        }
    }
    Workbook::new()
        .with_sheet(summary_sheet)
        .with_sheet(notes_sheet)
        .with_sheet(daily_sheet)
}

pub(crate) fn latest_json(point: &MetricPoint) -> Value {
    json!({
        "ts": point.ts,
        "liked": point.liked,
        "collected": point.collected,
        "comment": point.comment,
        "share": point.share,
    })
}

/// CSV 字段转义：加引号、双引号翻倍；对公式起始字符加 `'` 防 Excel 公式注入。
pub(crate) fn csv_field(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 4);
    out.push('"');
    if text
        .chars()
        .next()
        .is_some_and(|ch| matches!(ch, '=' | '+' | '-' | '@' | '\t' | '\r'))
    {
        out.push('\'');
    }
    for ch in text.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

#[expect(
    clippy::too_many_lines,
    reason = "导出四种格式（CSV 快照/序列、JSON、XLSX）共用一次库读取与输出信封"
)]
pub(crate) fn cmd_export(
    out: &str,
    series: bool,
    json_format: bool,
    xlsx: bool,
) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let notes = db.tracked_notes().map_err(db_err)?;
    if xlsx {
        let target = if out == "xhsctl-export.csv" {
            "xhsctl-export.xlsx"
        } else {
            out
        };
        let mut notes_sheet = Sheet::new("Notes");
        notes_sheet.push_row(vec![
            "note_id".into(),
            "title".into(),
            "user_id".into(),
            "user_name".into(),
            "updated_at".into(),
            "liked".into(),
            "collected".into(),
            "comment".into(),
            "share".into(),
            "latest_ts".into(),
        ]);
        let mut series_sheet = Sheet::new("Series");
        if series {
            series_sheet.push_row(vec![
                "note_id".into(),
                "title".into(),
                "user_id".into(),
                "user_name".into(),
                "ts".into(),
                "liked".into(),
                "collected".into(),
                "comment".into(),
                "share".into(),
            ]);
        }
        let mut sample_total = 0usize;
        for note in &notes {
            let latest = db.latest_metrics(&note.note_id).map_err(db_err)?;
            let (liked, collected, comment, share, ts) = latest.map_or((0, 0, 0, 0, 0), |point| {
                (
                    point.liked,
                    point.collected,
                    point.comment,
                    point.share,
                    point.ts,
                )
            });
            notes_sheet.push_row(vec![
                Cell::from(note.note_id.as_str()),
                Cell::from(note.title.as_str()),
                Cell::from(note.user_id.as_str()),
                Cell::from(note.user_name.as_str()),
                Cell::Int(note.updated_at),
                Cell::Int(liked),
                Cell::Int(collected),
                Cell::Int(comment),
                Cell::Int(share),
                Cell::Int(ts),
            ]);
            if series {
                let points = db.metrics_between(&note.note_id, 0).map_err(db_err)?;
                for point in points {
                    sample_total += 1;
                    series_sheet.push_row(vec![
                        Cell::from(note.note_id.as_str()),
                        Cell::from(note.title.as_str()),
                        Cell::from(note.user_id.as_str()),
                        Cell::from(note.user_name.as_str()),
                        Cell::Int(point.ts),
                        Cell::Int(point.liked),
                        Cell::Int(point.collected),
                        Cell::Int(point.comment),
                        Cell::Int(point.share),
                    ]);
                }
            }
        }
        let mut workbook = Workbook::new().with_sheet(notes_sheet);
        if series {
            workbook = workbook.with_sheet(series_sheet);
        }
        write_text_file(target, workbook.to_bytes(), "写导出文件")?;
        let rows = notes.len() + sample_total;
        return Ok((
            json!({
                "out": target,
                "rows": rows,
                "format": "xlsx",
                "series": series,
                "notes_rows": notes.len(),
                "series_rows": sample_total,
            }),
            json!({"count": rows}),
        ));
    }
    if json_format {
        let mut note_values = Vec::with_capacity(notes.len());
        let mut sample_total = 0usize;
        for note in &notes {
            let latest = db.latest_metrics(&note.note_id).map_err(db_err)?;
            let mut entry = json!({
                "note_id": note.note_id,
                "title": note.title,
                "user_id": note.user_id,
                "user_name": note.user_name,
                "updated_at": note.updated_at,
                "latest": latest.map(|point| latest_json(&point)),
            });
            if series {
                let points = db.metrics_between(&note.note_id, 0).map_err(db_err)?;
                sample_total += points.len();
                let values: Vec<Value> = points.iter().map(latest_json).collect();
                if let Some(map) = entry.as_object_mut() {
                    map.insert("metrics".to_owned(), json!(values));
                }
            }
            note_values.push(entry);
        }
        let payload = json!({"generated_at": now_ms(), "notes": note_values});
        let text = serde_json::to_string_pretty(&payload)
            .map_err(|err| CtlError::failure(format!("序列化 JSON 失败: {err}")))?;
        write_text_file(out, text, "写导出文件")?;
        let rows = if series { sample_total } else { notes.len() };
        return Ok((
            json!({"out": out, "rows": rows, "format": "json", "series": series}),
            json!({"count": rows}),
        ));
    }
    if series {
        let mut csv =
            String::from("note_id,title,user_id,user_name,ts,liked,collected,comment,share\n");
        let mut rows = 0usize;
        for note in &notes {
            let points = db.metrics_between(&note.note_id, 0).map_err(db_err)?;
            for point in points {
                let _ = writeln!(
                    csv,
                    "{},{},{},{},{},{},{},{},{}",
                    csv_field(&note.note_id),
                    csv_field(&note.title),
                    csv_field(&note.user_id),
                    csv_field(&note.user_name),
                    point.ts,
                    point.liked,
                    point.collected,
                    point.comment,
                    point.share
                );
                rows += 1;
            }
        }
        write_text_file(out, csv, "写导出文件")?;
        return Ok((
            json!({"out": out, "rows": rows, "format": "csv", "series": true}),
            json!({"count": rows}),
        ));
    }
    let mut csv = String::from(
        "note_id,title,user_id,user_name,updated_at,liked,collected,comment,share,latest_ts\n",
    );
    for note in &notes {
        let latest = db.latest_metrics(&note.note_id).map_err(db_err)?;
        let (liked, collected, comment, share, ts) = latest.map_or((0, 0, 0, 0, 0), |point| {
            (
                point.liked,
                point.collected,
                point.comment,
                point.share,
                point.ts,
            )
        });
        let _ = writeln!(
            csv,
            "{},{},{},{},{},{liked},{collected},{comment},{share},{ts}",
            csv_field(&note.note_id),
            csv_field(&note.title),
            csv_field(&note.user_id),
            csv_field(&note.user_name),
            note.updated_at
        );
    }
    write_text_file(out, csv, "写导出文件")?;
    let count = notes.len();
    Ok((json!({"out": out, "rows": count}), json!({"count": count})))
}

#[expect(
    clippy::too_many_lines,
    reason = "运营总览聚合本地指标、运维状态与在线账号/通知"
)]
pub(crate) fn render_overview_markdown(data: &Value) -> String {
    let mut out = String::new();
    let days = data["days"].as_i64().unwrap_or(7);
    let _ = writeln!(out, "# 账号运营概览（近 {days} 天）\n");
    let _ = writeln!(
        out,
        "- 生成时间: {}",
        datetime_from_ms(data["generated_at"].as_i64().unwrap_or(0))
    );
    let _ = writeln!(
        out,
        "- 模式: {}",
        if data["offline"].as_bool().unwrap_or(false) {
            "离线（仅本地）"
        } else {
            "在线"
        }
    );
    let notes = &data["notes"];
    let _ = writeln!(out, "\n## 追踪表现\n");
    let _ = writeln!(
        out,
        "- 追踪 {} 篇 · 最新互动总量 {} · 窗口增量 {}",
        notes["tracked_total"].as_u64().unwrap_or(0),
        notes["engagement_total_latest"].as_i64().unwrap_or(0),
        notes["engagement_delta"].as_i64().unwrap_or(0)
    );
    if let Some(top) = notes["top"].as_array()
        && !top.is_empty()
    {
        let _ = writeln!(out, "\n| 排名 | 标题 | 最新互动 | 窗口增量 |");
        let _ = writeln!(out, "|---|---|---|---|");
        for row in top {
            let delta = row["delta"]["engagement"]
                .as_i64()
                .map_or_else(|| "-".to_owned(), |value| format!("{value:+}"));
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} |",
                row["rank"].as_i64().unwrap_or(0),
                md_cell(row["title"].as_str().unwrap_or("-")),
                row["latest"]["engagement_total"].as_i64().unwrap_or(0),
                delta
            );
        }
    }
    let ops = &data["ops"];
    let _ = writeln!(out, "\n## 运维状态\n");
    let risk = if ops["risk_active"].as_bool().unwrap_or(false) {
        ops["risk_status"].as_i64().map_or_else(
            || "暂停".to_owned(),
            |status| format!("暂停（HTTP {status}）"),
        )
    } else {
        "正常".to_owned()
    };
    let _ = writeln!(
        out,
        "- 风控: {risk} · 限流减半: {}",
        if ops["risk_rate_halved"].as_bool().unwrap_or(false) {
            "是"
        } else {
            "否"
        }
    );
    let _ = writeln!(
        out,
        "- 今日预算: 已用 {} / 剩余 {}",
        ops["budget_used_today"].as_i64().unwrap_or(0),
        ops["budget_remaining_today"].as_i64().unwrap_or(0)
    );
    let last_publish = if ops["last_publish"].is_null() {
        "无".to_owned()
    } else {
        format!(
            "#{} {} [{}] note_id={}",
            ops["last_publish"]["id"].as_i64().unwrap_or(0),
            ops["last_publish"]["title"].as_str().unwrap_or("-"),
            ops["last_publish"]["status"].as_str().unwrap_or("-"),
            ops["last_publish"]["note_id"].as_str().unwrap_or("-")
        )
    };
    let _ = writeln!(
        out,
        "- 发布失败: {} · 最近发布: {last_publish}",
        ops["publish_failed"].as_i64().unwrap_or(0)
    );
    if let Some(topics) = ops["topics"].as_object() {
        let summary: Vec<String> = topics
            .iter()
            .map(|(status, count)| format!("{status} {}", count.as_u64().unwrap_or(0)))
            .collect();
        let _ = writeln!(out, "- 选题: {}", summary.join(" · "));
    }
    if let Some(upcoming) = ops["upcoming_topics"].as_array()
        && !upcoming.is_empty()
    {
        let list: Vec<String> = upcoming
            .iter()
            .map(|topic| {
                format!(
                    "{} {} [{}]",
                    topic["plan_date"].as_str().unwrap_or("-"),
                    topic["keyword"].as_str().unwrap_or("-"),
                    topic["status"].as_str().unwrap_or("-")
                )
            })
            .collect();
        let _ = writeln!(out, "- 待发选题: {}", list.join("、"));
    }
    let _ = writeln!(
        out,
        "- 对标账号: {}",
        ops["benchmarks"].as_u64().unwrap_or(0)
    );
    let _ = writeln!(out, "\n## 账号与通知\n");
    if let Some(account) = data["account"].as_object() {
        let _ = writeln!(
            out,
            "- 账号: {} ({})",
            account["nickname"].as_str().unwrap_or("-"),
            account["user_id"].as_str().unwrap_or("-")
        );
    } else if let Some(reason) = data["account_skipped"].as_str() {
        let _ = writeln!(out, "- 账号（跳过）: {reason}");
    }
    if data["notifications"].is_null() {
        if let Some(reason) = data["notifications_skipped"].as_str() {
            let _ = writeln!(out, "- 通知（跳过）: {reason}");
        } else {
            let _ = writeln!(out, "- 通知: -");
        }
    } else {
        let _ = writeln!(
            out,
            "- 通知: {}",
            serde_json::to_string(&data["notifications"]).unwrap_or_default()
        );
    }
    out
}

#[expect(
    clippy::too_many_lines,
    reason = "运营总览聚合本地指标、运维状态与在线账号/通知"
)]
pub(crate) async fn cmd_overview(
    days: i64,
    offline: bool,
    md_out: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let now = now_ms();
    let window_days = days.max(1);
    let since = now - window_days * 86_400_000;
    let notes = db.tracked_notes().map_err(db_err)?;
    let tracked_total = notes.len();
    let mut rows = Vec::new();
    for note in &notes {
        let series = db.metrics_between(&note.note_id, since).map_err(db_err)?;
        let latest = db.latest_metrics(&note.note_id).map_err(db_err)?;
        rows.push(note_report(note, &series, latest.as_ref(), now));
    }
    assign_ranks(&mut rows);
    let total_latest: i64 = rows
        .iter()
        .filter_map(|row| row["latest"]["engagement_total"].as_i64())
        .sum();
    let total_delta: i64 = rows
        .iter()
        .filter_map(|row| row["delta"]["engagement"].as_i64())
        .sum();
    // Top 5：只排序索引再克隆 5 行；稳定排序保持同分原序。
    let mut top_indices: Vec<usize> = (0..rows.len()).collect();
    top_indices.sort_by(|&a, &b| {
        rows[b]["latest"]["engagement_total"]
            .as_i64()
            .unwrap_or(0)
            .cmp(&rows[a]["latest"]["engagement_total"].as_i64().unwrap_or(0))
    });
    top_indices.truncate(5);
    let top: Vec<Value> = top_indices
        .into_iter()
        .map(|index| rows[index].clone())
        .collect();
    let budget_store = BudgetStore::default_location();
    let today = xhsctl_core::policy::unix_day_from_ms(now);
    let budget_used = budget_store
        .load()
        .ok()
        .flatten()
        .filter(|state| state.day == today)
        .map_or(0, |state| state.used);
    let risk = RiskStore::default_location()
        .load()
        .ok()
        .flatten()
        .unwrap_or_default();
    let publish_records = db.list_publish(50).map_err(db_err)?;
    let failed_publishes = publish_records
        .iter()
        .filter(|record| record.status == "failed")
        .count();
    let last_publish = publish_records.first().map(|record| {
        json!({
            "id": record.id,
            "title": record.title,
            "status": record.status,
            "note_id": record.note_id,
        })
    });
    let topics = db.list_topics(None, None, 500).map_err(db_err)?;
    let mut topic_counts = serde_json::Map::new();
    for status in ["idea", "planned", "drafted", "published", "dropped"] {
        let count = topics.iter().filter(|topic| topic.status == status).count();
        topic_counts.insert(status.to_owned(), json!(count));
    }
    let benchmarks = db.list_benchmarks(None, 500).map_err(db_err)?.len();
    let mut upcoming_topics: Vec<Value> = topics
        .iter()
        .filter(|topic| {
            !topic.plan_date.is_empty()
                && matches!(topic.status.as_str(), "planned" | "drafted" | "idea")
        })
        .map(|topic| {
            json!({
                "id": topic.id,
                "keyword": topic.keyword,
                "status": topic.status,
                "plan_date": topic.plan_date,
            })
        })
        .collect();
    upcoming_topics.sort_by(|a, b| {
        a["plan_date"]
            .as_str()
            .unwrap_or("")
            .cmp(b["plan_date"].as_str().unwrap_or(""))
            .then_with(|| a["id"].as_i64().cmp(&b["id"].as_i64()))
    });
    upcoming_topics.truncate(5);
    let mut account = Value::Null;
    let mut account_skipped: Option<String> = None;
    let mut notifications = Value::Null;
    let mut notifications_skipped: Option<String> = None;
    if !offline {
        match load_api() {
            Ok(mut api) => {
                let mut stop = false;
                match api.get_unread_message().await {
                    Ok(result) if result.success => notifications = result.data().clone(),
                    Ok(result) => {
                        notifications_skipped = Some(format!("通知接口返回失败: {}", result.msg));
                    }
                    Err(err) => {
                        let risk =
                            matches!(err, ApiError::RiskVerify { .. } | ApiError::RateLimited(_));
                        let ctl = api_err(err);
                        stop = ctl.kind() == ErrorKind::RiskVerify || risk;
                        notifications_skipped = Some(ctl.message().to_owned());
                    }
                }
                if !stop {
                    match api.get_user_me().await {
                        Ok(result) if result.success => account = result.data().clone(),
                        Ok(result) => {
                            account_skipped = Some(format!("user/me 返回失败: {}", result.msg));
                        }
                        Err(err) => {
                            let ctl = api_err(err);
                            account_skipped = Some(ctl.message().to_owned());
                        }
                    }
                }
            }
            Err(err) => notifications_skipped = Some(err.message().to_owned()),
        }
    }
    let count = rows.len();
    let mut data = json!({
        "generated_at": now,
        "days": window_days,
        "offline": offline,
        "notes": {
            "tracked_total": tracked_total,
            "engagement_total_latest": total_latest,
            "engagement_delta": total_delta,
            "top": top,
        },
        "ops": {
            "risk_active": risk.active(),
            "risk_status": risk.status,
            "risk_rate_halved": risk.rate_halved,
            "budget_used_today": budget_used,
            "budget_remaining_today": xhsctl_core::policy::DEFAULT_DAILY_BUDGET.saturating_sub(budget_used),
            "publish_failed": failed_publishes,
            "last_publish": last_publish,
            "topics": topic_counts,
            "upcoming_topics": upcoming_topics,
            "benchmarks": benchmarks,
        },
        "account": account,
        "account_skipped": account_skipped,
        "notifications": notifications,
        "notifications_skipped": notifications_skipped,
    });
    if let Some(path) = md_out {
        let markdown = render_overview_markdown(&data);
        write_text_file(path, markdown, "写运营概览")?;
        if let Some(map) = data.as_object_mut() {
            map.insert("md_out".to_owned(), json!(path));
        }
    }
    Ok((data, json!({"count": count})))
}

pub(crate) fn cmd_db(action: &DbAction) -> Result<(Value, Value), CtlError> {
    match action {
        DbAction::Backup { out } => {
            let db = open_db()?;
            let out_path = PathBuf::from(out);
            db.backup_to(&out_path).map_err(db_err)?;
            let size = std::fs::metadata(&out_path).map_or(0, |meta| meta.len());
            Ok((
                json!({
                    "backed_up": true,
                    "out": out_path.display().to_string(),
                    "bytes": size,
                }),
                json!({}),
            ))
        }
        DbAction::Restore { file, yes } => {
            if !yes {
                return Err(CtlError::write_blocked(
                    "恢复数据库会覆盖当前指标库：加上 --yes 才会执行（会先自动备份当前库）",
                ));
            }
            let target = xhsctl_core::store::app_dir().join("xhsctl.db");
            let auto_backup = Db::restore_from(Path::new(file), &target).map_err(db_err)?;
            let auto = auto_backup.as_ref().map(|path| path.display().to_string());
            write_audit(
                "db_restore",
                file,
                &json!({"auto_backup": auto}).to_string(),
                "success",
                "database restored",
            )?;
            Ok((
                json!({"restored": true, "file": file, "auto_backup": auto}),
                json!({}),
            ))
        }
    }
}

pub(crate) fn research_summary(analysis: &Value) -> String {
    let samples = analysis["count"].as_u64().unwrap_or(0);
    let liked_med = &analysis["liked"]["median"];
    let liked_p75 = &analysis["liked"]["p75"];
    let liked_max = &analysis["liked"]["max"];
    let collected_med = &analysis["collected"]["median"];
    let comment_med = &analysis["comment"]["median"];
    let words: Vec<String> = analysis["top_words"]
        .as_array()
        .map(|list| {
            list.iter()
                .take(5)
                .filter_map(|word| word["word"].as_str())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    format!(
        "样本 {samples}；点赞 中位 {liked_med} / P75 {liked_p75} / 最大 {liked_max}；收藏中位 {collected_med}；评论中位 {comment_med}；高频词：{}",
        words.join("、")
    )
}

pub(crate) fn md_cell(text: &str) -> String {
    text.replace('|', "\\|")
        .replace(['\n', '\r'], " ")
        .trim()
        .to_owned()
}

pub(crate) struct ResearchRow {
    liked: i64,
    collected: i64,
    comment: i64,
    title: String,
    link: String,
}

pub(crate) fn render_notes_brief_markdown(
    heading: &str,
    limit: usize,
    truncated: bool,
    analysis: &Value,
    items: &[Value],
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# {heading}\n");
    let _ = writeln!(out, "- 生成时间: {}", now_ms());
    let _ = writeln!(
        out,
        "- 样本数: {}（limit {limit}{}）",
        analysis["count"].as_u64().unwrap_or(0),
        if truncated { "，已截断" } else { "" }
    );
    let _ = writeln!(out, "- 结论: {}\n", research_summary(analysis));
    let _ = writeln!(out, "## 互动分布\n");
    let _ = writeln!(out, "| 指标 | 中位 | P25 | P75 | 最大 |");
    let _ = writeln!(out, "|---|---|---|---|---|");
    for (label, key) in [
        ("点赞", "liked"),
        ("收藏", "collected"),
        ("评论", "comment"),
        ("分享", "share"),
    ] {
        let stats = &analysis[key];
        let _ = writeln!(
            out,
            "| {label} | {} | {} | {} | {} |",
            stats["median"], stats["p25"], stats["p75"], stats["max"]
        );
    }
    out.push('\n');
    let _ = writeln!(out, "## 标题高频词\n");
    if let Some(words) = analysis["top_words"].as_array() {
        if words.is_empty() {
            let _ = writeln!(out, "（无）");
        } else {
            let list: Vec<String> = words
                .iter()
                .filter_map(|word| {
                    Some(format!(
                        "{}（{}）",
                        word["word"].as_str()?,
                        word["count"].as_u64()?
                    ))
                })
                .collect();
            let _ = writeln!(out, "{}", list.join("、"));
        }
    }
    out.push('\n');
    let _ = writeln!(out, "## 代表笔记（按点赞降序）\n");
    let _ = writeln!(out, "| 点赞 | 收藏 | 评论 | 标题 | 链接 |");
    let _ = writeln!(out, "|---|---|---|---|---|");
    let mut rows: Vec<ResearchRow> = items
        .iter()
        .map(|item| {
            let summary = extract_note_summary(&json!({"items": [item]}));
            let note_id = note_item_id(item);
            let token = note_item_xsec_token(item);
            let link = if note_id.is_empty() {
                String::new()
            } else if token.is_empty() {
                format!("https://www.xiaohongshu.com/explore/{note_id}")
            } else {
                format!("https://www.xiaohongshu.com/explore/{note_id}?xsec_token={token}&xsec_source=pc_search")
            };
            let (liked, collected, comment, title) = summary.map_or_else(
                || {
                    (
                        0,
                        0,
                        0,
                        note_item_title(item),
                    )
                },
                |s| (s.liked, s.collected, s.comment, s.title),
            );
            ResearchRow {
                liked,
                collected,
                comment,
                title,
                link,
            }
        })
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.liked));
    for row in rows.iter().take(10) {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} |",
            row.liked,
            row.collected,
            row.comment,
            md_cell(&row.title),
            md_cell(&row.link)
        );
    }
    out
}

pub(crate) async fn cmd_research(
    keyword: &str,
    limit: usize,
    save: bool,
    md_out: Option<&str>,
    sort: i64,
    note_time: i64,
    note_type: i64,
) -> Result<(Value, Value), CtlError> {
    let sort = sort.clamp(0, 4);
    let note_time = note_time.clamp(0, 3);
    let note_type = note_type.clamp(0, 2);
    let params = SearchNoteParams {
        sort_type_choice: sort,
        note_time,
        note_type,
        ..SearchNoteParams::new(keyword)
    };
    let limit = limit.clamp(1, MAX_ITEMS_LIMIT);
    let mut api = load_api()?;
    let collected = api
        .search_some_note(&params, limit)
        .await
        .map_err(api_err)?;
    ensure_collected(&collected)?;
    let items = dedupe_note_items(&collected.items);
    save_recent_index(&items, "pc_search");
    let analysis = analyze_notes(&items);
    let mut saved_topic_id: Option<i64> = None;
    if save {
        let db = open_db()?;
        let top_note = items.first();
        let note_id = top_note.map(note_item_id).unwrap_or_default();
        let note_title = top_note.map(note_item_title).unwrap_or_default();
        let summary = research_summary(&analysis);
        let id = db
            .insert_topic(
                keyword,
                &summary,
                &note_id,
                &note_title,
                "idea",
                "",
                now_ms(),
            )
            .map_err(db_err)?;
        saved_topic_id = Some(id);
    }
    let mut md_written: Option<String> = None;
    if let Some(path) = md_out {
        let heading = format!("选题调研：{keyword}");
        let markdown =
            render_notes_brief_markdown(&heading, limit, collected.truncated, &analysis, &items);
        write_text_file(path, markdown, "写 Markdown 简报")?;
        md_written = Some(path.to_owned());
    }
    let count = items.len();
    Ok((
        json!({
            "keyword": keyword,
            "filters": {"sort": sort, "note_time": note_time, "note_type": note_type},
            "analysis": analysis,
            "items": items,
            "saved_topic_id": saved_topic_id,
            "md_out": md_written,
        }),
        json!({"count": count, "limit": limit, "truncated": collected.truncated}),
    ))
}

pub(crate) const TOPIC_STATUSES: &[&str] = &["idea", "planned", "drafted", "published", "dropped"];

pub(crate) fn validate_plan_date(plan_date: &str) -> Result<(), CtlError> {
    if plan_date.trim().is_empty() || days_from_date(plan_date).is_some() {
        return Ok(());
    }
    Err(CtlError::usage(format!(
        "计划日期格式应为 YYYY-MM-DD（日历上存在的日期）: {plan_date}"
    )))
}

pub(crate) fn validate_topic_status(status: &str) -> Result<(), CtlError> {
    if TOPIC_STATUSES.contains(&status) {
        Ok(())
    } else {
        Err(CtlError::usage(format!(
            "未知选题状态 {status}（可用：{}）",
            TOPIC_STATUSES.join(" / ")
        )))
    }
}

/// 本地选题列表（CLI `topic list` 与 MCP `xhs_list_topics` 共用）。
pub(crate) fn topic_list_data(
    status: Option<&str>,
    keyword: Option<&str>,
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    if let Some(status) = status {
        validate_topic_status(status)?;
    }
    let db = open_db()?;
    let limit = limit.unwrap_or(50).clamp(1, MAX_ITEMS_LIMIT);
    let topics = db.list_topics(status, keyword, limit).map_err(db_err)?;
    let items: Vec<Value> = topics
        .iter()
        .map(|topic| {
            json!({
                "id": topic.id,
                "keyword": topic.keyword,
                "conclusion": topic.conclusion,
                "note_id": topic.note_id,
                "note_title": topic.note_title,
                "status": topic.status,
                "plan_date": topic.plan_date,
                "created_at": topic.created_at,
                "updated_at": topic.updated_at,
            })
        })
        .collect();
    let count = items.len();
    Ok((
        json!({"items": items}),
        json!({"count": count, "limit": limit}),
    ))
}

/// 本地对标账号列表（CLI `benchmark list` 与 MCP `xhs_list_benchmarks` 共用）。
pub(crate) fn benchmark_list_data(
    tag: Option<&str>,
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let limit = limit.unwrap_or(50).clamp(1, MAX_ITEMS_LIMIT);
    let rows = db.list_benchmarks(tag, limit).map_err(db_err)?;
    let items: Vec<Value> = rows
        .iter()
        .map(|benchmark| {
            json!({
                "user_id": benchmark.user_id,
                "user_name": benchmark.user_name,
                "note": benchmark.note,
                "tags": benchmark.tags,
                "created_at": benchmark.created_at,
                "updated_at": benchmark.updated_at,
            })
        })
        .collect();
    let count = items.len();
    Ok((
        json!({"items": items}),
        json!({"count": count, "limit": limit}),
    ))
}

/// 本地素材库列表（CLI `asset list` 与 MCP `xhs_list_assets` 共用）。
pub(crate) fn asset_list_data(
    kind: Option<&str>,
    tag: Option<&str>,
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    if let Some(kind) = kind
        && kind != "image"
        && kind != "video"
    {
        return Err(CtlError::usage("kind 只能是 image 或 video"));
    }
    let db = open_db()?;
    let limit = limit.unwrap_or(50).clamp(1, MAX_ITEMS_LIMIT);
    let assets = db.list_assets(kind, tag, limit).map_err(db_err)?;
    let items: Vec<Value> = assets
        .iter()
        .map(|asset| {
            json!({
                "id": asset.id,
                "path": asset.path,
                "kind": asset.kind,
                "width": asset.width,
                "height": asset.height,
                "bytes": asset.bytes,
                "tags": asset.tags,
                "cover_path": asset.cover_path,
                "created_at": asset.created_at,
                "last_used_at": asset.last_used_at,
            })
        })
        .collect();
    let count = items.len();
    Ok((
        json!({"items": items}),
        json!({"count": count, "limit": limit}),
    ))
}

/// 本地发布历史列表（CLI `creator history` 与 MCP `xhs_list_publish_history` 共用）。
pub(crate) fn publish_history_data(limit: Option<usize>) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let limit = limit.unwrap_or(20).clamp(1, MAX_ITEMS_LIMIT);
    let records = db.list_publish(limit).map_err(db_err)?;
    let items: Vec<Value> = records
        .iter()
        .map(|record| {
            json!({
                "id": record.id,
                "created_at": record.created_at,
                "updated_at": record.updated_at,
                "title": record.title,
                "desc": record.desc,
                "topics": record.topics,
                "media_kind": record.media_kind,
                "media_count": record.media_count,
                "media_paths": record.media_paths,
                "status": record.status,
                "note_id": record.note_id,
                "error": record.error,
                "uploads": record.uploads,
                "options": record.options,
            })
        })
        .collect();
    let count = items.len();
    Ok((
        json!({"items": items}),
        json!({"count": count, "limit": limit}),
    ))
}

/// 内容日历：按计划发布日分组（未来 N 天 + 逾期未完成），可选写出 Markdown。
#[expect(
    clippy::too_many_lines,
    reason = "内容日历分组、逾期判断与 Markdown 渲染集中在一处"
)]
pub(crate) fn topic_calendar(
    days: i64,
    as_of: Option<&str>,
    md: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let days = days.clamp(1, 365);
    let today = if let Some(date) = as_of {
        if days_from_date(date).is_none() {
            return Err(CtlError::usage(format!(
                "--as-of 不是合法日期（YYYY-MM-DD）: {date}"
            )));
        }
        date.to_owned()
    } else {
        today_from_ms(now_ms())
    };
    let today_days = days_from_date(&today).ok_or_else(|| CtlError::failure("无法解析当前日期"))?;
    let to = add_days(&today, days).unwrap_or_else(|| today.clone());
    let topics = db
        .list_topics(None, None, MAX_ITEMS_LIMIT)
        .map_err(db_err)?;
    let mut groups: std::collections::BTreeMap<String, Vec<Value>> =
        std::collections::BTreeMap::new();
    let mut overdue: Vec<Value> = Vec::new();
    let mut scheduled_count = 0usize;
    for topic in &topics {
        if topic.status == "dropped" {
            continue;
        }
        let Some(plan_days) = days_from_date(&topic.plan_date) else {
            continue;
        };
        let item = json!({
            "id": topic.id,
            "keyword": topic.keyword,
            "conclusion": topic.conclusion,
            "note_id": topic.note_id,
            "note_title": topic.note_title,
            "status": topic.status,
            "plan_date": topic.plan_date,
        });
        if plan_days < today_days {
            if matches!(topic.status.as_str(), "planned" | "drafted" | "idea") {
                overdue.push(item);
            }
            continue;
        }
        if plan_days <= today_days.saturating_add(days) {
            scheduled_count += 1;
            groups
                .entry(topic.plan_date.clone())
                .or_default()
                .push(item);
        }
    }
    overdue.sort_by_key(|item| {
        (
            item["plan_date"].as_str().unwrap_or_default().to_owned(),
            item["id"].as_i64().unwrap_or(0),
        )
    });
    let groups: Vec<Value> = groups
        .into_iter()
        .map(|(date, items)| json!({"date": date, "items": items}))
        .collect();
    let mut md_written: Option<String> = None;
    if let Some(path) = md {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "# 内容日历（{today} 起 {days} 天）\n\n- 今天: {today}\n- 范围: {today} ~ {to}\n- 待发: {scheduled_count} · 逾期未完成: {}\n",
            overdue.len()
        );
        let _ = writeln!(out, "## 逾期未完成\n");
        if overdue.is_empty() {
            let _ = writeln!(out, "（无）\n");
        } else {
            let _ = writeln!(out, "| 计划日期 | 状态 | 选题 | 结论 |");
            let _ = writeln!(out, "|---|---|---|---|");
            for item in &overdue {
                let _ = writeln!(
                    out,
                    "| {} | {} | {} | {} |",
                    item["plan_date"].as_str().unwrap_or("-"),
                    item["status"].as_str().unwrap_or("-"),
                    md_cell(item["keyword"].as_str().unwrap_or("-")),
                    md_cell(item["conclusion"].as_str().unwrap_or_default())
                );
            }
            out.push('\n');
        }
        let _ = writeln!(out, "## 按日期\n");
        if groups.is_empty() {
            let _ = writeln!(out, "（无）");
        } else {
            for group in &groups {
                let date = group["date"].as_str().unwrap_or("-");
                let _ = writeln!(out, "### {date}\n");
                let _ = writeln!(out, "| 状态 | 选题 | 结论 | 关联笔记 |");
                let _ = writeln!(out, "|---|---|---|---|");
                for item in group["items"].as_array().into_iter().flatten() {
                    let note = item["note_title"]
                        .as_str()
                        .filter(|text| !text.is_empty())
                        .or_else(|| item["note_id"].as_str())
                        .unwrap_or("");
                    let _ = writeln!(
                        out,
                        "| {} | {} | {} | {} |",
                        item["status"].as_str().unwrap_or("-"),
                        md_cell(item["keyword"].as_str().unwrap_or("-")),
                        md_cell(item["conclusion"].as_str().unwrap_or_default()),
                        md_cell(note)
                    );
                }
                out.push('\n');
            }
        }
        write_text_file(path, out, "写内容日历")?;
        md_written = Some(path.to_owned());
    }
    let count = scheduled_count + overdue.len();
    Ok((
        json!({
            "today": today,
            "days": days,
            "to": to,
            "groups": groups,
            "overdue": overdue,
            "md_out": md_written,
        }),
        json!({
            "count": count,
            "scheduled": scheduled_count,
            "overdue": count - scheduled_count,
            "days": days,
        }),
    ))
}

pub(crate) fn cmd_topic(action: &TopicAction) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let ts = now_ms();
    match action {
        TopicAction::Add {
            keyword,
            conclusion,
            note_id,
            note_title,
            status,
            plan_date,
        } => {
            validate_topic_status(status)?;
            if let Some(date) = plan_date {
                validate_plan_date(date)?;
            }
            let id = db
                .insert_topic(
                    keyword,
                    conclusion,
                    note_id.as_deref().unwrap_or_default(),
                    note_title.as_deref().unwrap_or_default(),
                    status,
                    plan_date.as_deref().unwrap_or_default(),
                    ts,
                )
                .map_err(db_err)?;
            Ok((
                json!({"added": true, "id": id, "keyword": keyword, "status": status}),
                json!({}),
            ))
        }
        TopicAction::List {
            status,
            keyword,
            limit,
        } => topic_list_data(status.as_deref(), keyword.as_deref(), *limit),
        TopicAction::Update {
            id,
            status,
            conclusion,
            plan_date,
            note_id,
            note_title,
        } => {
            if let Some(status) = status {
                validate_topic_status(status)?;
            }
            if let Some(date) = plan_date {
                validate_plan_date(date)?;
            }
            if status.is_none()
                && conclusion.is_none()
                && plan_date.is_none()
                && note_id.is_none()
                && note_title.is_none()
            {
                return Err(CtlError::usage("至少提供一个要更新的字段"));
            }
            let updated = db
                .update_topic(
                    *id,
                    status.as_deref(),
                    conclusion.as_deref(),
                    plan_date.as_deref(),
                    note_id.as_deref(),
                    note_title.as_deref(),
                    ts,
                )
                .map_err(db_err)?;
            if !updated {
                return Err(CtlError::not_found(format!("未找到选题 #{id}")));
            }
            Ok((json!({"updated": true, "id": id}), json!({})))
        }
        TopicAction::Remove { id } => {
            let deleted = db.delete_topic(*id).map_err(db_err)?;
            if !deleted {
                return Err(CtlError::not_found(format!("未找到选题 #{id}")));
            }
            Ok((json!({"removed": true, "id": id}), json!({})))
        }
        TopicAction::Calendar { days, as_of, md } => {
            topic_calendar(*days, as_of.as_deref(), md.as_deref())
        }
    }
}

pub(crate) struct BenchmarkTopNote {
    liked: i64,
    collected: i64,
    comment: i64,
    title: String,
    note_id: String,
}

/// 抓取用户近期笔记并做互动分析（CLI `benchmark analyze` 与 MCP `xhs_analyze_user` 共用）。
pub(crate) async fn analyze_user_notes(
    user: &str,
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    let user = normalize_user_ref(user);
    let (user_id, _) = parse_note_url(&user);
    let user_id = if user_id.is_empty() {
        if user.starts_with("http") || user.contains('/') {
            return Err(CtlError::usage(
                "无法从链接解析 user_id（可传主页链接、分享文案或 user_id）",
            ));
        }
        user.trim().to_owned()
    } else {
        user_id
    };
    if user_id.is_empty() {
        return Err(CtlError::usage(
            "缺少 user_id（可传主页链接、分享文案或 user_id）",
        ));
    }
    let profile_url = if user.starts_with("http") {
        user
    } else {
        format!("https://www.xiaohongshu.com/user/profile/{user_id}")
    };
    let max_items = limit.unwrap_or(30).clamp(1, MAX_ITEMS_LIMIT);
    let mut api = load_api()?;
    let info = api.get_user_info(&user_id).await.map_err(api_err)?;
    ensure_success(&info)?;
    api.aggregate_limits.max_items = max_items;
    let collected = api
        .get_user_all_notes(&profile_url)
        .await
        .map_err(api_err)?;
    ensure_collected(&collected)?;
    let items = collected.items;
    let analysis = analyze_notes(&items);
    let mut top_notes: Vec<BenchmarkTopNote> = items
        .iter()
        .filter_map(|item| {
            let summary = extract_note_summary(&json!({"items": [item]}))?;
            Some(BenchmarkTopNote {
                liked: summary.liked,
                collected: summary.collected,
                comment: summary.comment,
                title: summary.title,
                note_id: summary.note_id,
            })
        })
        .collect();
    top_notes.sort_by_key(|note| std::cmp::Reverse(note.liked));
    let top_notes: Vec<Value> = top_notes
        .into_iter()
        .take(10)
        .map(|note| {
            json!({
                "note_id": note.note_id,
                "title": note.title,
                "liked": note.liked,
                "collected": note.collected,
                "comment": note.comment,
            })
        })
        .collect();
    let count = items.len();
    Ok((
        json!({
            "user_id": user_id,
            "profile": info.data(),
            "analysis": analysis,
            "top_notes": top_notes,
            "items": items,
        }),
        json!({"count": count, "limit": max_items, "truncated": collected.truncated}),
    ))
}

pub(crate) async fn cmd_benchmark(action: &BenchmarkAction) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let ts = now_ms();
    match action {
        BenchmarkAction::Add {
            user,
            name,
            note,
            tags,
        } => {
            let user_ref = normalize_user_ref(user);
            let user_id = if user_ref.starts_with("http") {
                let (parsed, _) = parse_note_url(&user_ref);
                parsed
            } else {
                user_ref
            };
            if user_id.is_empty() {
                return Err(CtlError::usage("无法解析用户 ID（请传主页链接或 user_id）"));
            }
            db.upsert_benchmark(&user_id, name, note, tags, ts)
                .map_err(db_err)?;
            Ok((json!({"saved": true, "user_id": user_id}), json!({})))
        }
        BenchmarkAction::List { tag, limit } => benchmark_list_data(tag.as_deref(), *limit),
        BenchmarkAction::Remove { user_id } => {
            let deleted = db.delete_benchmark(user_id).map_err(db_err)?;
            if !deleted {
                return Err(CtlError::not_found(format!("未找到对标账号 {user_id}")));
            }
            Ok((json!({"removed": true, "user_id": user_id}), json!({})))
        }
        BenchmarkAction::Analyze { user, limit, md } => {
            let (mut data, meta) = analyze_user_notes(user, *limit).await?;
            if let Some(path) = md {
                let user_label = data["user_id"].as_str().unwrap_or_default().to_owned();
                let heading = format!("对标分析：{user_label}");
                let limit_value =
                    usize::try_from(meta["limit"].as_u64().unwrap_or(30)).unwrap_or(30);
                let truncated = meta["truncated"].as_bool().unwrap_or(false);
                let analysis = data["analysis"].clone();
                let items: Vec<Value> = data["items"].as_array().cloned().unwrap_or_default();
                let markdown = render_notes_brief_markdown(
                    &heading,
                    limit_value,
                    truncated,
                    &analysis,
                    &items,
                );
                write_text_file(path, markdown, "写 Markdown 简报")?;
                if let Some(map) = data.as_object_mut() {
                    map.insert("md_out".to_owned(), json!(path));
                }
            }
            Ok((data, meta))
        }
    }
}
