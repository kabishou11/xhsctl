//! Creator Center 数据的归一化：账号资料、数据总览、逐篇指标与单篇详情。
//!
//! 原始响应字段随平台迭代会变（例如 `set_seven` / `seven`、`coverClickRate` /
//! `cover_click_rate`），这里统一成稳定的公开形状，并保留 `raw` 供排查。

use serde_json::{Map, Value, json};

const STAT_METRICS: &[(&str, &str, &str, &str, bool)] = &[
    ("view_count", "view_list", "views", "观看数", false),
    (
        "impl_count",
        "impl_count_list",
        "impressions",
        "曝光数",
        false,
    ),
    (
        "cover_click_rate",
        "cover_click_rate_list",
        "cover_click_rate",
        "封面点击率",
        true,
    ),
    (
        "avg_view_time",
        "avg_view_time_list",
        "avg_view_time",
        "平均观看时长",
        true,
    ),
    (
        "video_full_view_rate",
        "video_full_view_rate_list",
        "video_full_view_rate",
        "视频完播率",
        true,
    ),
    (
        "home_view_count",
        "home_view_list",
        "home_views",
        "主页访客",
        false,
    ),
    ("like_count", "like_list", "likes", "点赞数", false),
    ("collect_count", "collect_list", "collects", "收藏数", false),
    ("comment_count", "comment_list", "comments", "评论数", false),
    ("share_count", "share_list", "shares", "分享数", false),
    ("danmaku_count", "danmaku_list", "danmaku", "弹幕数", false),
    (
        "rise_fans_count",
        "rise_fans_list",
        "new_followers",
        "涨粉数",
        false,
    ),
    (
        "net_rise_fans_count",
        "net_rise_fans_count_list",
        "net_followers",
        "净涨粉",
        false,
    ),
    (
        "loss_fans_count",
        "loss_fans_count_list",
        "lost_followers",
        "取消关注",
        false,
    ),
    (
        "publish_note_num",
        "publish_note_num_list",
        "published_notes",
        "发布笔记数",
        false,
    ),
];

fn field_or_null(value: &Value, keys: &[&str]) -> Value {
    keys.iter()
        .find_map(|key| value.get(*key))
        .cloned()
        .unwrap_or(Value::Null)
}

fn text_field(value: &Value, keys: &[&str]) -> String {
    for key in keys {
        match value.get(*key) {
            Some(Value::String(text)) if !text.is_empty() => return text.clone(),
            Some(Value::Number(number)) => return number.to_string(),
            _ => {}
        }
    }
    String::new()
}

/// 把毫秒时间戳格式化为北京时间（UTC+8）`YYYY-MM-DD HH:MM`。
fn format_cst_minute(ms: i64) -> String {
    let shifted = ms.saturating_add(8 * 3_600_000);
    crate::calendar::datetime_from_ms(shifted)
        .trim_end_matches(" UTC")
        .to_owned()
}

/// 归一化 Creator 账号资料（`/api/galaxy/creator/home/personal_info` 的 `data`）。
#[must_use]
pub fn normalize_creator_profile(data: &Value) -> Value {
    let grow = data.get("grow_info").unwrap_or(&Value::Null);
    let bio = data
        .get("personal_desc")
        .and_then(Value::as_str)
        .map_or(Value::Null, |text| Value::String(text.replace('\n', " | ")));
    json!({
        "name": field_or_null(data, &["name"]),
        "red_num": field_or_null(data, &["red_num"]),
        "followers": field_or_null(data, &["fans_count"]),
        "following": field_or_null(data, &["follow_count"]),
        "likes_collects": field_or_null(data, &["faved_count"]),
        "level": field_or_null(grow, &["level"]),
        "level_fans": field_or_null(grow, &["fans_count"]),
        "level_max_fans": field_or_null(grow, &["max_fans_count"]),
        "bio": bio,
        "raw": data,
    })
}

/// 归一化 Creator 数据总览（`/api/galaxy/v2/creator/datacenter/account/base` 的 `data`）。
///
/// `period` 支持 `seven` / `thirty`（也接受 `7` / `30`）。周期桶优先取
/// `set_{period}`，兼容旧响应的 `{period}`。
///
/// # Errors
/// 周期非法、响应缺周期桶、或桶内没有任何可识别指标时返回错误文案。
pub fn normalize_creator_stats(data: &Value, period: &str) -> Result<Value, String> {
    let bucket = match period {
        "seven" | "7" => "seven",
        "thirty" | "30" => "thirty",
        other => {
            return Err(format!("未知统计周期: {other}（可用 seven / thirty）"));
        }
    };
    let set_key = format!("set_{bucket}");
    let stats = data
        .get(&set_key)
        .or_else(|| data.get(bucket))
        .ok_or_else(|| {
            let available = data
                .as_object()
                .map(|map| map.keys().cloned().collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            format!("Creator 统计响应缺少 {bucket} 周期（可用: {available}）")
        })?;
    let Some(stats_map) = stats.as_object() else {
        return Err(format!("Creator 统计响应 {bucket} 不是对象"));
    };
    let mut rows = Vec::with_capacity(STAT_METRICS.len());
    for (raw_key, list_key, public_key, label, prefer_double) in STAT_METRICS {
        let total = stats_map.get(*raw_key).cloned().unwrap_or(Value::Null);
        // `series` 只留数值会丢掉上游点里的 `date`（实测序列是最新在前），
        // 并行输出 `dates` 保持下标对齐，调用方不必再靠猜。
        let (series, dates) = stats_map
            .get(*list_key)
            .and_then(Value::as_array)
            .filter(|points| !points.is_empty())
            .map_or((Value::Null, Value::Null), |points| {
                let mut values = Vec::with_capacity(points.len());
                let mut stamps = Vec::with_capacity(points.len());
                for point in points {
                    values.push(if let Some(object) = point.as_object() {
                        let value = if *prefer_double {
                            object
                                .get("count_with_double")
                                .or_else(|| object.get("count"))
                        } else {
                            object
                                .get("count")
                                .or_else(|| object.get("count_with_double"))
                        };
                        value.cloned().unwrap_or(Value::Null)
                    } else {
                        point.clone()
                    });
                    stamps.push(point.get("date").cloned().unwrap_or(Value::Null));
                }
                (Value::Array(values), Value::Array(stamps))
            });
        rows.push(json!({
            "key": public_key,
            "label": label,
            "total": total,
            "series": series,
            "dates": dates,
        }));
    }
    let has_any = rows
        .iter()
        .any(|row| !row["total"].is_null() || !row["series"].is_null());
    if !has_any {
        return Err(format!("Creator 统计响应 {bucket} 中没有可识别指标"));
    }
    Ok(json!({
        "period": bucket,
        "metrics": rows,
        "metric_count": rows.len(),
        "raw": stats,
    }))
}

/// 归一化封面点击率到百分比口径（0–100，保留 1 位小数）。
///
/// 创作者中心 `/note/analyze/list` 的 `coverClickRate` 口径在 2026-12-29 前后
/// 从 0–1 小数比例变成了 0–100 百分比，同一篇笔记前后不一致（实测 `0.053` → `6.6`）。
/// 逐值按大小猜单位是危险的：百分比口径下真实 0.8% 会被当成比例放大 100 倍。
/// 因此按整批判断单位——只要批内出现 >1 的值，这一批就是百分比口径，整批不再换算。
fn normalize_cover_ctr_batch(values: Vec<Value>) -> Vec<Value> {
    let is_percent = values.iter().filter_map(Value::as_f64).any(|raw| raw > 1.0);
    values
        .into_iter()
        .map(|value| normalize_cover_ctr_with_unit(value, is_percent))
        .collect()
}

fn normalize_cover_ctr_with_unit(value: Value, is_percent: bool) -> Value {
    let Some(raw) = value.as_f64() else {
        return value;
    };
    if !raw.is_finite() {
        return Value::Null;
    }
    if !is_percent && raw > 0.0 && raw <= 1.0 {
        let pct = (raw * 1000.0).round() / 10.0;
        return json!(pct);
    }
    value
}

/// 归一化 Creator 逐篇笔记指标列表（`/note/analyze/list` 的 `data.note_infos`）。
#[must_use]
pub fn normalize_creator_note_analytics(infos: &[Value]) -> Vec<Value> {
    // 单位按整批判断，避免逐值猜测把低点击率的百分比值放大 100 倍。
    let cover_ctrs = normalize_cover_ctr_batch(
        infos
            .iter()
            .map(|item| field_or_null(item, &["coverClickRate", "cover_click_rate"]))
            .collect(),
    );
    infos
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let id = text_field(item, &["id", "note_id", "noteId"]);
            let post_time = item
                .get("post_time")
                .or_else(|| item.get("postTime"))
                .and_then(Value::as_i64);
            json!({
                "rank": index + 1,
                "id": id,
                "title": text_field(item, &["title", "display_title", "displayTitle"]),
                "date": post_time.map(format_cst_minute).unwrap_or_default(),
                "post_time": post_time.map_or(Value::Null, |value| json!(value)),
                "views": field_or_null(item, &["read_count", "view_count"]),
                "likes": field_or_null(item, &["like_count"]),
                "collects": field_or_null(item, &["fav_count", "collect_count"]),
                "comments": field_or_null(item, &["comment_count"]),
                "shares": field_or_null(item, &["share_count"]),
                "impressions": field_or_null(item, &["imp_count"]),
                "followers_gained": field_or_null(item, &["increase_fans_count"]),
                "avg_watch_sec": field_or_null(item, &["view_time_avg"]),
                "cover_ctr": cover_ctrs
                    .get(index)
                    .cloned()
                    .unwrap_or(Value::Null),
                "cover_url": field_or_null(item, &["cover_url"]),
                "url": if id.is_empty() {
                    Value::Null
                } else {
                    Value::String(format!(
                        "https://creator.xiaohongshu.com/statistics/note-detail?noteId={id}"
                    ))
                },
            })
        })
        .collect()
}

fn normalize_trend_bucket(bucket: Option<&Value>) -> Value {
    const SERIES: &[(&str, &str)] = &[
        ("imp_list", "impressions"),
        ("view_list", "views"),
        ("view_time_list", "avg_view_time"),
        ("like_list", "likes"),
        ("comment_list", "comments"),
        ("collect_list", "collects"),
        ("share_list", "shares"),
        ("rise_fans_list", "new_followers"),
    ];
    let Some(map) = bucket.and_then(Value::as_object) else {
        return json!({});
    };
    let mut out = Map::new();
    for (raw_key, public_key) in SERIES {
        let Some(points) = map.get(*raw_key).and_then(Value::as_array) else {
            continue;
        };
        let series: Vec<Value> = points
            .iter()
            .filter_map(|point| {
                let object = point.as_object()?;
                let value = object
                    .get("count_with_double")
                    .or_else(|| object.get("count"))?
                    .clone();
                Some(json!({
                    "date": object.get("date").cloned().unwrap_or(Value::Null),
                    "value": value,
                }))
            })
            .collect();
        if !series.is_empty() {
            out.insert((*public_key).to_owned(), Value::Array(series));
        }
    }
    Value::Object(out)
}

/// 归一化单篇 Creator 笔记详情（`note/base` + 观众趋势/来源/画像四段响应）。
#[must_use]
pub fn normalize_creator_note_detail(
    note_id: &str,
    base: &Value,
    trend: &Value,
    source: &Value,
    source_detail: &Value,
) -> Value {
    let note_info = base.get("note_info").cloned().unwrap_or(Value::Null);
    let response_id = text_field(&note_info, &["id"]);
    let id = if response_id.is_empty() {
        note_id.to_owned()
    } else {
        response_id
    };
    let post_time = note_info
        .get("post_time")
        .or_else(|| note_info.get("postTime"))
        .and_then(Value::as_i64);
    let desc = field_or_null(&note_info, &["desc"]);
    let mut title = text_field(&note_info, &["title", "display_title"]);
    if title.is_empty()
        && let Some(text) = note_info.get("desc").and_then(Value::as_str)
    {
        title.clear();
        title.push_str(text.lines().next().unwrap_or_default().trim());
    }

    // 顶层标量指标（完播率、互动率、总播放等）原样收进 stats，未知字段也不丢
    let mut stats = Map::new();
    if let Some(map) = base.as_object() {
        for (key, value) in map {
            if matches!(key.as_str(), "hour" | "day" | "note_info") {
                continue;
            }
            if value.is_number() || value.is_string() || value.is_boolean() {
                // 平台用 -1 表示该项暂无数据，归一化为 null
                let normalized = if value.as_i64() == Some(-1) {
                    Value::Null
                } else {
                    value.clone()
                };
                stats.insert(key.clone(), normalized);
            }
        }
    }

    let sources: Vec<Value> = source
        .get("source")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    let info = item.get("info").unwrap_or(&Value::Null);
                    json!({
                        "title": field_or_null(item, &["title"]),
                        "share": field_or_null(item, &["value_with_double", "value"]),
                        "impressions": field_or_null(info, &["imp_count"]),
                        "views": field_or_null(info, &["view_count"]),
                        "interactions": field_or_null(info, &["interaction_count"]),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let group = |key: &str| {
        source_detail
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };

    json!({
        "note_id": id,
        "note": {
            "title": title,
            "desc": desc,
            "type": field_or_null(&note_info, &["type"]),
            "cover_url": field_or_null(&note_info, &["cover_url"]),
            "post_time": post_time.map_or(Value::Null, |value| json!(value)),
            "date": post_time.map(format_cst_minute).unwrap_or_default(),
        },
        "stats": Value::Object(stats),
        "audience": {
            "sources": sources,
            "gender": group("gender"),
            "age": group("age"),
            "city": group("city"),
            "interest": group("interest"),
        },
        "trends": {
            "hour": normalize_trend_bucket(base.get("hour")),
            "day": normalize_trend_bucket(base.get("day")),
        },
        "audience_trend": trend,
        "raw": {
            "note_base": base,
            "audience_trend": trend,
            "audience_source": source,
            "audience_source_detail": source_detail,
        },
    })
}

/// 从笔记 ID 或 Creator 笔记详情 URL 提取 ID。
#[must_use]
pub fn parse_creator_note_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let parsed = url::Url::parse(trimmed).ok()?;
        let host = parsed.host_str()?.to_ascii_lowercase();
        if !matches!(
            host.as_str(),
            "creator.xiaohongshu.com" | "www.xiaohongshu.com" | "xiaohongshu.com"
        ) {
            return None;
        }
        let ids: Vec<String> = parsed
            .query_pairs()
            .filter(|(key, _)| key == "noteId" || key == "note_id")
            .map(|(_, value)| value.into_owned())
            .collect();
        if ids.len() > 1 {
            return None;
        }
        if let Some(id) = ids.first() {
            return sanitize_note_id(id);
        }
        let last = parsed
            .path_segments()?
            .rfind(|segment| !segment.is_empty())?;
        return sanitize_note_id(last);
    }
    sanitize_note_id(trimmed)
}

fn sanitize_note_id(raw: &str) -> Option<String> {
    let id = raw.trim();
    if id.is_empty() || id.len() > 64 {
        return None;
    }
    id.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        .then(|| id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_prefers_set_bucket_and_keeps_zero_vs_missing() {
        let data = json!({
            "set_seven": {
                "view_count": 0,
                "view_list": [
                    {"date": 1_798_300_800_000i64, "count": 1},
                    {"date": 1_797_782_400_000i64, "count": 2}
                ],
                "cover_click_rate": 17.0,
                "cover_click_rate_list": [{"count": 16, "count_with_double": 17.2}],
                "like_count": 5,
            },
            "seven": {"view_count": 99}
        });
        let out = normalize_creator_stats(&data, "seven").expect("stats");
        assert_eq!(out["period"], "seven");
        assert_eq!(out["metric_count"], 15);
        let rows = out["metrics"].as_array().expect("metrics");
        assert_eq!(rows[0]["key"], "views");
        assert_eq!(rows[0]["total"], 0, "真实 0 与缺失区分");
        assert_eq!(rows[0]["series"], json!([1, 2]));
        assert_eq!(
            rows[0]["dates"],
            json!([1_798_300_800_000i64, 1_797_782_400_000i64]),
            "日期与 series 下标对齐（上游顺序：最新在前）"
        );
        let ctr = rows
            .iter()
            .find(|row| row["key"] == "cover_click_rate")
            .expect("ctr");
        assert_eq!(ctr["series"], json!([17.2]), "百分比优先 count_with_double");
        let impressions = rows
            .iter()
            .find(|row| row["key"] == "impressions")
            .expect("imp");
        assert!(impressions["total"].is_null(), "缺失字段为 null");
        assert!(impressions["series"].is_null());

        // 兼容旧的无前缀周期桶；非法周期/坏结构报错
        let legacy = json!({"seven": {"view_count": 70}});
        assert_eq!(
            normalize_creator_stats(&legacy, "7").expect("legacy")["metrics"][0]["total"],
            70
        );
        assert!(normalize_creator_stats(&json!({"seven": "bad"}), "seven").is_err());
        assert!(normalize_creator_stats(&json!({}), "thirty").is_err());
        assert!(normalize_creator_stats(&json!({"seven": {}}), "seven").is_err());
        assert!(normalize_creator_stats(&data, "month").is_err());
    }

    #[test]
    fn profile_uses_null_for_missing_and_flattens_bio() {
        let profile = normalize_creator_profile(&json!({
            "name": "作者",
            "red_num": "123",
            "fans_count": 100,
            "personal_desc": "第一行\n第二行",
            "grow_info": {"level": 3, "fans_count": 100, "max_fans_count": 500}
        }));
        assert_eq!(profile["name"], "作者");
        assert_eq!(profile["followers"], 100);
        assert!(profile["following"].is_null());
        assert_eq!(profile["level"], 3);
        assert_eq!(profile["level_max_fans"], 500);
        assert_eq!(profile["bio"], "第一行 | 第二行");
    }

    #[test]
    fn note_analytics_maps_metrics_and_beijing_date() {
        let rows = normalize_creator_note_analytics(&[json!({
            "id": "6954f5e3000000001f0079f9",
            "title": "测试笔记",
            "post_time": 1_767_225_600_000i64,
            "read_count": 1200,
            "like_count": 30,
            "fav_count": 20,
            "comment_count": 5,
            "share_count": 4,
            "imp_count": 9000,
            "increase_fans_count": 7,
            "view_time_avg": 12.5,
            "coverClickRate": 18.2,
            "cover_url": "https://sns-img.example/cover.jpg"
        })]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["rank"], 1);
        assert_eq!(rows[0]["date"], "2026-01-01 08:00");
        assert_eq!(rows[0]["views"], 1200);
        assert_eq!(rows[0]["cover_ctr"], 18.2);
        assert!(
            rows[0]["url"]
                .as_str()
                .unwrap_or("")
                .ends_with("noteId=6954f5e3000000001f0079f9")
        );

        // 上游实测 `/note/analyze/list` 返回 0–1 小数比例，统一转百分比口径
        let ratios = normalize_creator_note_analytics(&[
            json!({"id": "n1", "coverClickRate": 0.249}),
            json!({"id": "n2", "coverClickRate": 0.0}),
            json!({"id": "n3", "coverClickRate": 1.0}),
            json!({"id": "n4"}),
        ]);
        assert_eq!(ratios[0]["cover_ctr"], 24.9);
        assert_eq!(ratios[1]["cover_ctr"], 0.0);
        assert_eq!(ratios[2]["cover_ctr"], 100.0);
        assert!(ratios[3]["cover_ctr"].is_null());

        // 百分比口径的一批：批内出现 >1 的值后，整批不再换算——
        // 真实 0.8% 不能被当成比例放大成 80%。
        let percents = normalize_creator_note_analytics(&[
            json!({"id": "p1", "coverClickRate": 6.6}),
            json!({"id": "p2", "coverClickRate": 0.8}),
            json!({"id": "p3", "coverClickRate": 24.9}),
        ]);
        assert_eq!(percents[0]["cover_ctr"], 6.6);
        assert_eq!(percents[1]["cover_ctr"], 0.8, "百分比口径的低值不得放大");
        assert_eq!(percents[2]["cover_ctr"], 24.9);
    }

    #[test]
    fn note_detail_normalizes_stats_audience_and_trends() {
        let id = "6954f5e3000000001f0079f9";
        let base = json!({
            "full_view_rate": 8.2,
            "full_view_rate_with_fans": 9.5,
            "exit_view2s_rate": 27.1,
            "play60s_count": 41163,
            "interaction_rate": 3.1,
            "impl_count": -1,
            "note_info": {
                "id": id,
                "desc": "示例笔记\n正文第一行",
                "type": "video",
                "cover_url": "https://sns-img.example/cover.jpg",
                "post_time": 1_767_225_600_000i64
            },
            "hour": {
                "view_list": [{"date": 1_700_000_000_000i64, "count": 54}],
                "like_list": [{"date": 1_700_000_000_000i64, "count": 2}]
            },
            "day": {"view_list": [{"date": 1_700_000_000_000i64, "count": 307}]}
        });
        let trend = json!({"no_data": true, "no_data_tip_msg": "数据统计中"});
        let source = json!({"source": [{
            "title": "首页推荐", "value_with_double": 89.9,
            "info": {"imp_count": 1469, "view_count": 276, "interaction_count": 15}
        }]});
        let detail = json!({
            "gender": [{"title": "男性", "value": 82}],
            "age": [{"title": "25-34", "value": 55}],
            "city": [{"title": "上海", "value": 8}],
            "interest": [{"title": "二次元", "value": 13}]
        });
        let out = normalize_creator_note_detail(id, &base, &trend, &source, &detail);
        assert_eq!(out["note_id"], id);
        assert_eq!(out["note"]["title"], "示例笔记");
        assert_eq!(out["note"]["date"], "2026-01-01 08:00");
        assert_eq!(out["stats"]["full_view_rate"], 8.2);
        assert_eq!(out["stats"]["play60s_count"], 41163);
        assert!(out["stats"]["impl_count"].is_null(), "-1 归一化为 null");
        assert_eq!(out["note"]["desc"], "示例笔记\n正文第一行");
        assert_eq!(out["audience"]["sources"][0]["title"], "首页推荐");
        assert_eq!(out["audience"]["sources"][0]["share"], 89.9);
        assert_eq!(out["audience"]["sources"][0]["impressions"], 1469);
        assert_eq!(out["audience"]["gender"][0]["title"], "男性");
        assert_eq!(out["trends"]["hour"]["views"][0]["value"], 54);
        assert_eq!(out["trends"]["day"]["views"][0]["value"], 307);
        assert_eq!(out["audience_trend"]["no_data"], true);
        assert_eq!(out["raw"]["audience_source"], source);
    }

    #[test]
    fn parse_note_id_accepts_ids_and_detail_urls() {
        let id = "6954f5e3000000001f0079f9";
        assert_eq!(parse_creator_note_id(id).as_deref(), Some(id));
        assert_eq!(
            parse_creator_note_id(&format!(
                "https://creator.xiaohongshu.com/statistics/note-detail?source=dashboard&noteId={id}"
            ))
            .as_deref(),
            Some(id)
        );
        assert_eq!(
            parse_creator_note_id(&format!(
                "https://www.xiaohongshu.com/explore/{id}?xsec_token=tok"
            ))
            .as_deref(),
            Some(id)
        );
        assert!(parse_creator_note_id("bad id").is_none());
        assert!(
            parse_creator_note_id(&format!(
                "https://creator.xiaohongshu.com/statistics/note-detail?noteId={id}&noteId={id}"
            ))
            .is_none()
        );
        assert!(
            parse_creator_note_id(&format!(
                "https://example.com/statistics/note-detail?noteId={id}"
            ))
            .is_none()
        );
    }
}
