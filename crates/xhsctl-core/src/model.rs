//! 响应模型辅助：笔记摘要提取、互动计数解析与选题聚合。
//!
//! 上游只透传 `data`，字段形状以线上为准（规格 §7 未确认清单 #1）；这里对
//! 常见字段做容错读取（`note_card` / `interact_info` 等），缺失时返回空值。

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

/// 笔记摘要（从 `get_note_info` 的响应提取）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteSummary {
    /// 笔记 ID。
    pub note_id: String,
    /// 标题。
    pub title: String,
    /// 作者 ID。
    pub user_id: String,
    /// 作者昵称。
    pub user_name: String,
    /// 点赞数。
    pub liked: i64,
    /// 收藏数。
    pub collected: i64,
    /// 评论数。
    pub comment: i64,
    /// 分享数。
    pub share: i64,
}

/// 互动计数文本 → 整数：`"1.2万"` → 12000、`"1234"` → 1234、`"1.2亿"` → 120000000。
#[must_use]
pub fn parse_count(text: &str) -> i64 {
    let text = text.trim();
    if text.is_empty() {
        return 0;
    }
    let (number_part, multiplier) = if let Some(rest) = text.strip_suffix('万') {
        (rest, 10_000.0)
    } else if let Some(rest) = text.strip_suffix('亿') {
        (rest, 100_000_000.0)
    } else {
        (text, 1.0)
    };
    #[expect(
        clippy::cast_possible_truncation,
        reason = "计数文本量级受控，舍入到整数"
    )]
    number_part
        .parse::<f64>()
        .map_or(0, |value| (value * multiplier).round() as i64)
}

fn count_of(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(number)) => number.as_i64().unwrap_or(0),
        Some(Value::String(text)) => parse_count(text),
        _ => 0,
    }
}

/// 从 `get_note_info` 的 `data` 提取笔记摘要（兼容 `items[0].note_card` 与平铺形态）。
#[must_use]
pub fn extract_note_summary(data: &Value) -> Option<NoteSummary> {
    let item = data.get("items")?.as_array()?.first()?;
    let card = item.get("note_card").unwrap_or(item);
    let note_id = item
        .get("id")
        .and_then(Value::as_str)
        .or_else(|| card.get("note_id").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned();
    if note_id.is_empty() {
        return None;
    }
    let title = card
        .get("display_title")
        .or_else(|| card.get("title"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let user = card.get("user");
    let user_id = user
        .and_then(|value| value.get("user_id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let user_name = user
        .and_then(|value| value.get("nickname").or_else(|| value.get("name")))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let interact = card.get("interact_info");
    Some(NoteSummary {
        note_id,
        title,
        user_id,
        user_name,
        liked: count_of(interact.and_then(|value| value.get("liked_count"))),
        collected: count_of(interact.and_then(|value| value.get("collected_count"))),
        comment: count_of(interact.and_then(|value| value.get("comment_count"))),
        share: count_of(interact.and_then(|value| value.get("share_count"))),
    })
}

/// 递归收集响应中所有 `xhscdn.com` 的 http(s) 链接（去重、保序）。
#[must_use]
pub fn extract_xhscdn_urls(value: &Value) -> Vec<String> {
    fn walk<'a>(value: &'a Value, out: &mut Vec<String>, seen: &mut HashSet<&'a str>) {
        match value {
            Value::String(text) => {
                if text.starts_with("http")
                    && text.contains("xhscdn.com")
                    && seen.insert(text.as_str())
                {
                    out.push(text.clone());
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, out, seen);
                }
            }
            Value::Object(map) => {
                for item in map.values() {
                    walk(item, out, seen);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    walk(value, &mut out, &mut seen);
    out
}

fn is_cjk(ch: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&ch)
}

fn tokenize_title(title: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut latin = String::new();
    let mut cjk: Vec<char> = Vec::new();
    let flush_latin = |latin: &mut String, tokens: &mut Vec<String>| {
        if latin.chars().count() >= 2 {
            tokens.push(latin.to_lowercase());
        }
        latin.clear();
    };
    let flush_cjk = |cjk: &mut Vec<char>, tokens: &mut Vec<String>| {
        if cjk.len() >= 2 {
            for pair in cjk.windows(2) {
                tokens.push(pair.iter().collect::<String>());
            }
        }
        cjk.clear();
    };
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            flush_cjk(&mut cjk, &mut tokens);
            latin.push(ch);
        } else if is_cjk(ch) {
            flush_latin(&mut latin, &mut tokens);
            cjk.push(ch);
        } else {
            flush_latin(&mut latin, &mut tokens);
            flush_cjk(&mut cjk, &mut tokens);
        }
    }
    flush_latin(&mut latin, &mut tokens);
    flush_cjk(&mut cjk, &mut tokens);
    tokens
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "样本量为 usize 级、数值在 i64 范围，转为 f64 插值精度足够"
)]
fn percentile(sorted: &[i64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = p.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lower = index.floor() as usize;
    let upper = (index.ceil() as usize).min(sorted.len() - 1);
    let fraction = index - lower as f64;
    let lo = sorted[lower] as f64;
    let hi = sorted[upper] as f64;
    lo + (hi - lo) * fraction
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

/// 标题词频停用词（过于泛化的片段，不参与选题关键词统计）。
const STOP_WORDS: &[&str] = &[
    "什么",
    "怎么",
    "如何",
    "为什么",
    "一个",
    "这个",
    "那个",
    "我的",
    "你的",
    "可以",
    "没有",
    "不是",
    "就是",
    "还是",
    "以及",
    "或者",
    "但是",
    "因为",
    "所以",
    "我们",
    "你们",
    "他们",
    "自己",
    "真的",
    "非常",
    "超级",
    "一下",
    "这些",
    "那些",
    "今天",
    "时候",
    "知道",
    "觉得",
    "发现",
    "分享",
    "推荐",
];

fn count_stats(mut values: Vec<i64>) -> Value {
    values.sort_unstable();
    json!({
        "median": round1(percentile(&values, 0.5)),
        "p25": round1(percentile(&values, 0.25)),
        "p75": round1(percentile(&values, 0.75)),
        "max": values.last().copied().unwrap_or(0),
    })
}

/// 选题调研聚合：条数、4 项互动分布（中位数 / P25 / P75 / 最大）与标题高频词（去停用词）。
#[must_use]
pub fn analyze_notes(items: &[Value]) -> Value {
    let mut likes: Vec<i64> = Vec::new();
    let mut collects: Vec<i64> = Vec::new();
    let mut comments: Vec<i64> = Vec::new();
    let mut shares: Vec<i64> = Vec::new();
    let mut words: HashMap<String, usize> = HashMap::new();
    for item in items {
        let card = item.get("note_card").unwrap_or(item);
        let interact = card.get("interact_info");
        likes.push(count_of(
            interact.and_then(|value| value.get("liked_count")),
        ));
        collects.push(count_of(
            interact.and_then(|value| value.get("collected_count")),
        ));
        comments.push(count_of(
            interact.and_then(|value| value.get("comment_count")),
        ));
        shares.push(count_of(
            interact.and_then(|value| value.get("share_count")),
        ));
        let title = card
            .get("display_title")
            .or_else(|| card.get("title"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        for token in tokenize_title(title) {
            if STOP_WORDS.contains(&token.as_str()) {
                continue;
            }
            *words.entry(token).or_insert(0) += 1;
        }
    }
    let mut word_pairs: Vec<(String, usize)> = words.into_iter().collect();
    word_pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    word_pairs.truncate(20);
    let top_words: Vec<Value> = word_pairs
        .into_iter()
        .map(|(word, count)| json!({"word": word, "count": count}))
        .collect();
    json!({
        "count": items.len(),
        "liked": count_stats(likes),
        "collected": count_stats(collects),
        "comment": count_stats(comments),
        "share": count_stats(shares),
        "top_words": top_words,
    })
}

/// 评论只读聚合：一级 / 二级条数、作者回复率、高频词与「待回复清单」（只读，不发回复）。
///
/// `author_id` 为笔记作者 user_id；为空时无法判断作者回复与待回复，只输出词频与计数。
#[expect(
    clippy::cast_precision_loss,
    reason = "评论条数为 usize 级，转 f64 计算比例精度足够"
)]
#[expect(
    clippy::too_many_lines,
    reason = "评论文本聚合与待回复清单生成集中在一处"
)]
#[must_use]
pub fn analyze_comments(items: &[Value], author_id: &str) -> Value {
    let mut top_total = 0usize;
    let mut sub_total = 0usize;
    let mut author_replied_count = 0usize;
    let mut pending: Vec<Value> = Vec::new();
    let mut words: HashMap<String, usize> = HashMap::new();
    let mut authors: std::collections::HashSet<String> = std::collections::HashSet::new();
    for comment in items {
        top_total += 1;
        let content = comment
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default();
        for token in tokenize_title(content) {
            if STOP_WORDS.contains(&token.as_str()) {
                continue;
            }
            *words.entry(token).or_insert(0) += 1;
        }
        let user = comment.get("user_info").unwrap_or(comment);
        let commenter_id = user
            .get("user_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let commenter_name = user
            .get("nickname")
            .or_else(|| user.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if !commenter_id.is_empty() {
            authors.insert(commenter_id.clone());
        }
        let subs: &[Value] = comment
            .get("sub_comments")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice);
        sub_total += subs.len();
        let mut author_replied = false;
        for sub in subs {
            let sub_user = sub.get("user_info").unwrap_or(sub);
            let sub_id = sub_user
                .get("user_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !sub_id.is_empty() {
                authors.insert(sub_id.to_owned());
            }
            if !author_id.is_empty() && sub_id == author_id {
                author_replied = true;
            }
            let sub_content = sub
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default();
            for token in tokenize_title(sub_content) {
                if STOP_WORDS.contains(&token.as_str()) {
                    continue;
                }
                *words.entry(token).or_insert(0) += 1;
            }
        }
        if author_replied {
            author_replied_count += 1;
        }
        if !author_id.is_empty()
            && commenter_id != author_id
            && !author_replied
            && pending.len() < 20
        {
            pending.push(json!({
                "comment_id": comment.get("id").cloned().unwrap_or(Value::Null),
                "content": content,
                "user_id": commenter_id,
                "user_name": commenter_name,
                "like_count": comment.get("like_count").cloned().unwrap_or(json!(0)),
                "sub_comment_count": comment
                    .get("sub_comment_count")
                    .cloned()
                    .unwrap_or(json!(subs.len())),
            }));
        }
    }
    let mut word_pairs: Vec<(String, usize)> = words.into_iter().collect();
    word_pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    word_pairs.truncate(20);
    let top_words: Vec<Value> = word_pairs
        .into_iter()
        .map(|(word, count)| json!({"word": word, "count": count}))
        .collect();
    let reply_rate = if !author_id.is_empty() && top_total > 0 {
        Some(round4(author_replied_count as f64 / top_total as f64))
    } else {
        None
    };
    json!({
        "top_comments": top_total,
        "sub_comments": sub_total,
        "authors": authors.len(),
        "author_replied": author_replied_count,
        "author_reply_rate": reply_rate,
        "top_words": top_words,
        "pending_replies": pending,
    })
}

/// 搜索 / 列表条目中的笔记 ID（兼容 `id` 与 `note_card.note_id`）。
#[must_use]
pub fn note_item_id(item: &Value) -> String {
    let card = item.get("note_card").unwrap_or(item);
    item.get("id")
        .and_then(Value::as_str)
        .or_else(|| card.get("note_id").and_then(Value::as_str))
        .or_else(|| card.get("id").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned()
}

/// 搜索 / 列表条目中的标题。
#[must_use]
pub fn note_item_title(item: &Value) -> String {
    let card = item.get("note_card").unwrap_or(item);
    card.get("display_title")
        .or_else(|| card.get("title"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// 搜索 / 列表条目中的 `(user_id, nickname)`。
#[must_use]
pub fn note_item_user(item: &Value) -> (String, String) {
    let card = item.get("note_card").unwrap_or(item);
    let user = card.get("user").unwrap_or(&Value::Null);
    let user_id = user
        .get("user_id")
        .or_else(|| user.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let nickname = user
        .get("nickname")
        .or_else(|| user.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    (user_id, nickname)
}

/// 搜索 / 列表条目中的 `xsec_token`（顶层或 `note_card` 内）。
#[must_use]
pub fn note_item_xsec_token(item: &Value) -> String {
    item.get("xsec_token")
        .or_else(|| {
            item.get("note_card")
                .and_then(|card| card.get("xsec_token"))
        })
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn format_note_time(ms: i64) -> String {
    crate::calendar::datetime_from_ms(ms.saturating_add(8 * 3_600_000))
        .trim_end_matches(" UTC")
        .to_owned()
}

/// 把原始笔记条目归一化成扁平行（title/author/likes/collects/comments/url…）。
///
/// 与 [`crate::creator_analytics::normalize_creator_note_analytics`] 一样，给 CLI 与
/// Agent 一个稳定的字段集合；原始结构仍保留在 `items` 里供深度分析。
#[must_use]
pub fn normalize_note_row(item: &Value, rank: usize, xsec_source: &str) -> Value {
    let card = item.get("note_card").unwrap_or(item);
    let id = note_item_id(item);
    let title = note_item_title(item);
    let (user_id, user_name) = note_item_user(item);
    let token = note_item_xsec_token(item);
    let interact = card.get("interact_info");
    let note_type = card
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let publish_time = card
        .get("time")
        .or_else(|| card.get("publish_time"))
        .or_else(|| card.get("pub_time"))
        .and_then(Value::as_i64);
    let cover = card
        .pointer("/cover/url_default")
        .or_else(|| card.pointer("/cover/url"))
        .or_else(|| card.pointer("/image_list/0/url_default"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let url = if id.is_empty() {
        String::new()
    } else if token.is_empty() {
        format!("https://www.xiaohongshu.com/explore/{id}")
    } else {
        format!(
            "https://www.xiaohongshu.com/explore/{id}?xsec_token={token}&xsec_source={xsec_source}"
        )
    };
    let author_url = if user_id.is_empty() {
        String::new()
    } else {
        format!("https://www.xiaohongshu.com/user/profile/{user_id}")
    };
    json!({
        "rank": rank,
        "id": id,
        "title": title,
        "author": user_name,
        "user_id": user_id,
        "likes": count_of(interact.and_then(|value| value.get("liked_count"))),
        "collects": count_of(interact.and_then(|value| value.get("collected_count"))),
        "comments": count_of(interact.and_then(|value| value.get("comment_count"))),
        "shares": count_of(interact.and_then(|value| value.get("share_count"))),
        "type": note_type,
        "published_at": publish_time.map(format_note_time).unwrap_or_default(),
        "publish_time": publish_time.map_or(Value::Null, |value| json!(value)),
        "cover": cover,
        "url": url,
        "author_url": author_url,
        "xsec_token": token,
    })
}

/// 批量归一化笔记条目（`rank` 从 1 开始）。
#[must_use]
pub fn normalize_note_rows(items: &[Value], xsec_source: &str) -> Vec<Value> {
    items
        .iter()
        .enumerate()
        .map(|(index, item)| normalize_note_row(item, index + 1, xsec_source))
        .collect()
}

/// 把单条笔记详情归一化为扁平的 `summary`（title/desc/author/互动/tags/images/url…）。
#[must_use]
pub fn normalize_note_detail(data: &Value, xsec_source: &str) -> Value {
    let Some(item) = data
        .get("items")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
    else {
        return Value::Null;
    };
    let card = item.get("note_card").unwrap_or(item);
    let id = note_item_id(item);
    let token = note_item_xsec_token(item);
    let (user_id, user_name) = note_item_user(item);
    let interact = card.get("interact_info");
    let tags: Vec<String> = card
        .get("tag_list")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|tag| tag.get("name").and_then(Value::as_str))
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let images: Vec<String> = card
        .get("image_list")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|image| {
                    image
                        .get("url_default")
                        .or_else(|| image.get("url"))
                        .and_then(Value::as_str)
                })
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let note_type = card
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let publish_time = card
        .get("time")
        .or_else(|| card.get("publish_time"))
        .and_then(Value::as_i64);
    let has_video = note_type == "video" || card.get("video").is_some();
    let url = if id.is_empty() {
        String::new()
    } else if token.is_empty() {
        format!("https://www.xiaohongshu.com/explore/{id}")
    } else {
        format!(
            "https://www.xiaohongshu.com/explore/{id}?xsec_token={token}&xsec_source={xsec_source}"
        )
    };
    json!({
        "id": id,
        "title": note_item_title(item),
        "desc": card.get("desc").and_then(Value::as_str).unwrap_or_default(),
        "author": user_name,
        "user_id": user_id,
        "likes": count_of(interact.and_then(|value| value.get("liked_count"))),
        "collects": count_of(interact.and_then(|value| value.get("collected_count"))),
        "comments": count_of(interact.and_then(|value| value.get("comment_count"))),
        "shares": count_of(interact.and_then(|value| value.get("share_count"))),
        "type": note_type,
        "tags": tags,
        "images": images,
        "has_video": has_video,
        "published_at": publish_time.map(format_note_time).unwrap_or_default(),
        "url": url,
    })
}

fn normalize_comment_row(comment: &Value, rank: usize, reply_to: Option<&str>) -> Value {
    let user = comment.get("user_info").unwrap_or(comment);
    let author = user
        .get("nickname")
        .or_else(|| user.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let user_id = user
        .get("user_id")
        .or_else(|| user.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let id = comment
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let create_time = comment
        .get("create_time")
        .or_else(|| comment.get("time"))
        .and_then(Value::as_i64);
    json!({
        "rank": rank,
        "id": id,
        "author": author,
        "user_id": user_id,
        "text": comment.get("content").and_then(Value::as_str).unwrap_or_default(),
        "likes": count_of(comment.get("like_count")),
        "time": create_time.map(format_note_time).unwrap_or_default(),
        "is_reply": reply_to.is_some(),
        "reply_to": reply_to.unwrap_or_default(),
        "sub_comment_count": count_of(comment.get("sub_comment_count")),
    })
}

/// 把一级评论与内嵌二级回复（`sub_comments`）归一化为扁平行。
#[must_use]
pub fn normalize_comment_rows(items: &[Value]) -> Vec<Value> {
    let mut rows = Vec::new();
    for comment in items {
        let parent_id = comment
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        rows.push(normalize_comment_row(comment, rows.len() + 1, None));
        if let Some(replies) = comment.get("sub_comments").and_then(Value::as_array) {
            for reply in replies {
                rows.push(normalize_comment_row(
                    reply,
                    rows.len() + 1,
                    Some(parent_id.as_str()),
                ));
            }
        }
    }
    rows
}

/// 按 `note_id` 去重（保留第一次出现的条目；无 ID 的条目原样保留）。
#[must_use]
pub fn dedupe_note_items(items: &[Value]) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let id = note_item_id(item);
        if id.is_empty() || seen.insert(id) {
            out.push(item.clone());
        }
    }
    out
}

/// 把文本清洗为安全的路径片段（替换路径分隔符与控制字符、裁剪首尾点、限制字符数）。
#[must_use]
pub fn sanitize_segment(input: &str, fallback: &str, max_chars: usize) -> String {
    let cleaned: String = input
        .chars()
        .map(|ch| {
            if matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || ch.is_control()
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let out: String = trimmed.chars().take(max_chars).collect();
    if out.trim().is_empty() {
        fallback.to_owned()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_parsing() {
        assert_eq!(parse_count("1234"), 1234);
        assert_eq!(parse_count("1.2万"), 12_000);
        assert_eq!(parse_count("10万+"), 0, "带加号无法解析按 0 处理");
        assert_eq!(parse_count("2亿"), 200_000_000);
        assert_eq!(parse_count(""), 0);
        assert_eq!(parse_count("abc"), 0);
    }

    #[test]
    fn summary_extraction() {
        let data = json!({
            "items": [{
                "id": "note-1",
                "note_card": {
                    "display_title": "AI 编程入门",
                    "user": {"user_id": "u1", "nickname": "作者"},
                    "interact_info": {"liked_count": "1.2万", "collected_count": 33, "comment_count": "5", "share_count": "2"}
                }
            }]
        });
        let summary = extract_note_summary(&data).expect("摘要");
        assert_eq!(summary.note_id, "note-1");
        assert_eq!(summary.title, "AI 编程入门");
        assert_eq!(summary.user_id, "u1");
        assert_eq!(summary.user_name, "作者");
        assert_eq!(summary.liked, 12_000);
        assert_eq!(summary.collected, 33);
        assert_eq!(summary.comment, 5);
        assert_eq!(summary.share, 2);
        assert!(extract_note_summary(&json!({"items": []})).is_none());
        assert!(extract_note_summary(&json!({})).is_none());
    }

    #[test]
    fn url_collection() {
        let data = json!({
            "a": "https://sns-webpic-qc.xhscdn.com/a/b/notes_pre_post/id1!nd",
            "b": ["https://sns-video.xhscdn.com/v1.mp4", "https://example.com/x.jpg"],
            "c": {"d": "https://sns-webpic-qc.xhscdn.com/a/b/notes_pre_post/id1!nd"}
        });
        let urls = extract_xhscdn_urls(&data);
        assert_eq!(
            urls,
            vec![
                "https://sns-webpic-qc.xhscdn.com/a/b/notes_pre_post/id1!nd".to_owned(),
                "https://sns-video.xhscdn.com/v1.mp4".to_owned()
            ]
        );
    }

    #[test]
    fn title_tokenization() {
        let tokens = tokenize_title("AI 编程入门：AI 工具");
        assert!(tokens.contains(&"ai".to_owned()));
        assert!(tokens.contains(&"编程".to_owned()), "{tokens:?}");
        assert!(tokens.contains(&"入门".to_owned()));
        assert!(!tokens.contains(&"入".to_owned()), "单字不产 token");
    }

    #[test]
    fn analysis_stats() {
        let items: Vec<Value> = vec![
            json!({"note_card": {"display_title": "AI 编程入门", "interact_info": {"liked_count": "100"}}}),
            json!({"note_card": {"display_title": "AI 编程进阶", "interact_info": {"liked_count": "300"}}}),
            json!({"note_card": {"display_title": "美食推荐", "interact_info": {"liked_count": "1.2万"}}}),
        ];
        let report = analyze_notes(&items);
        assert_eq!(report["count"], 3);
        assert_eq!(report["liked"]["median"], 300.0);
        assert_eq!(report["liked"]["p25"], 200.0);
        assert_eq!(report["liked"]["p75"], 6150.0);
        assert_eq!(report["liked"]["max"], 12_000);
        let top = report["top_words"].as_array().expect("top_words");
        assert_eq!(top[0]["word"], "ai");
        assert_eq!(top[0]["count"], 2);
        assert!(
            !top.iter().any(|word| word["word"] == "推荐"),
            "停用词不应进入 top_words"
        );
        assert_eq!(report["collected"]["median"], 0.0);
        assert_eq!(report["comment"]["max"], 0);
    }

    #[test]
    fn note_item_helpers_and_dedupe() {
        let items = vec![
            json!({"id": "n1", "note_card": {"display_title": "标题一", "user": {"user_id": "u1", "nickname": "作者"}, "xsec_token": "t1"}}),
            json!({"id": "n1", "note_card": {"display_title": "重复"}}),
            json!({"note_card": {"note_id": "n2", "title": "标题二", "user": {"id": "u2", "name": "B"}}, "xsec_token": "t2"}),
            json!({"foo": "bar"}),
        ];
        assert_eq!(note_item_id(&items[0]), "n1");
        assert_eq!(note_item_id(&items[2]), "n2");
        assert_eq!(note_item_title(&items[0]), "标题一");
        assert_eq!(
            note_item_user(&items[0]),
            ("u1".to_owned(), "作者".to_owned())
        );
        assert_eq!(note_item_user(&items[2]), ("u2".to_owned(), "B".to_owned()));
        assert_eq!(note_item_xsec_token(&items[0]), "t1");
        assert_eq!(note_item_xsec_token(&items[2]), "t2");
        let deduped = dedupe_note_items(&items);
        assert_eq!(deduped.len(), 3, "n1 重复去掉一条，无 ID 保留");
        assert_eq!(note_item_title(&deduped[1]), "标题二");
    }

    #[test]
    fn comment_analysis_reply_rate_and_pending() {
        let items = vec![
            json!({
                "id": "c1",
                "content": "咖啡机怎么选 求推荐",
                "like_count": 5,
                "sub_comment_count": 1,
                "user_info": {"user_id": "u2", "nickname": "读者A"},
                "sub_comments": [
                    {"content": "看预算选", "user_info": {"user_id": "author", "nickname": "作者"}}
                ]
            }),
            json!({
                "id": "c2",
                "content": "豆子哪里买",
                "like_count": 2,
                "sub_comment_count": 0,
                "user_info": {"user_id": "u3", "nickname": "读者B"},
                "sub_comments": []
            }),
            json!({
                "id": "c3",
                "content": "作者自己补充",
                "user_info": {"user_id": "author", "nickname": "作者"},
                "sub_comments": []
            }),
        ];
        let analysis = analyze_comments(&items, "author");
        assert_eq!(analysis["top_comments"], 3);
        assert_eq!(analysis["sub_comments"], 1);
        assert_eq!(analysis["author_replied"], 1);
        assert_eq!(analysis["author_reply_rate"], 0.3333);
        assert_eq!(analysis["authors"], 3);
        let pending = analysis["pending_replies"].as_array().expect("pending");
        assert_eq!(
            pending.len(),
            1,
            "只有 c2 待回复（c1 已回复、c3 是作者自己）"
        );
        assert_eq!(pending[0]["comment_id"], "c2");
        assert_eq!(pending[0]["user_id"], "u3");
        // 未知作者时不产 pending 且 reply_rate 为 null
        let analysis = analyze_comments(&items, "");
        assert_eq!(analysis["author_reply_rate"], Value::Null);
        assert_eq!(analysis["pending_replies"].as_array().expect("p").len(), 0);
    }

    #[test]
    fn sanitize_path_segment() {
        assert_eq!(sanitize_segment("a/b\\c:d", "x", 20), "a_b_c_d");
        assert_eq!(sanitize_segment("  ..  ", "fallback", 20), "fallback");
        assert_eq!(sanitize_segment("", "fallback", 20), "fallback");
        assert_eq!(sanitize_segment("abcdefghij", "x", 4), "abcd");
        assert_eq!(sanitize_segment("标题?*<>", "x", 20), "标题____");
    }

    #[test]
    fn normalize_note_row_flattens_search_items() {
        let rows = normalize_note_rows(
            &[json!({
                "id": "note-1",
                "xsec_token": "tok-1",
                "note_card": {
                    "display_title": "咖啡探店指南",
                    "type": "normal",
                    "time": 1_767_225_600_000i64,
                    "user": {"user_id": "u1", "nickname": "测试用户"},
                    "interact_info": {
                        "liked_count": "1.2万",
                        "collected_count": "300",
                        "comment_count": "45",
                        "share_count": "10"
                    },
                    "cover": {"url_default": "https://sns-img.example/cover.jpg"}
                }
            })],
            "pc_search",
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["rank"], 1);
        assert_eq!(rows[0]["id"], "note-1");
        assert_eq!(rows[0]["title"], "咖啡探店指南");
        assert_eq!(rows[0]["author"], "测试用户");
        assert_eq!(rows[0]["likes"], 12_000);
        assert_eq!(rows[0]["collects"], 300);
        assert_eq!(rows[0]["published_at"], "2026-01-01 08:00");
        assert_eq!(
            rows[0]["url"],
            "https://www.xiaohongshu.com/explore/note-1?xsec_token=tok-1&xsec_source=pc_search"
        );
        assert_eq!(
            rows[0]["author_url"],
            "https://www.xiaohongshu.com/user/profile/u1"
        );
    }

    #[test]
    fn normalize_note_detail_and_comment_rows() {
        let detail = normalize_note_detail(
            &json!({
                "items": [{
                    "id": "note-1",
                    "xsec_token": "tok-1",
                    "note_card": {
                        "display_title": "咖啡探店指南",
                        "desc": "正文",
                        "type": "video",
                        "time": 1_767_225_600_000i64,
                        "user": {"user_id": "u1", "nickname": "测试用户"},
                        "interact_info": {"liked_count": "1.2万", "collected_count": "300", "comment_count": "45", "share_count": "10"},
                        "tag_list": [{"name": "咖啡"}],
                        "image_list": [{"url_default": "https://sns-img.example/a.jpg"}]
                    }
                }]
            }),
            "pc_search",
        );
        assert_eq!(detail["id"], "note-1");
        assert_eq!(detail["tags"], json!(["咖啡"]));
        assert_eq!(detail["images"], json!(["https://sns-img.example/a.jpg"]));
        assert_eq!(detail["has_video"], true);
        assert_eq!(detail["published_at"], "2026-01-01 08:00");
        assert!(
            detail["url"]
                .as_str()
                .unwrap_or("")
                .contains("xsec_source=pc_search")
        );

        let rows = normalize_comment_rows(&[json!({
            "id": "c1",
            "content": "咖啡豆推荐",
            "like_count": "5",
            "sub_comment_count": 1,
            "create_time": 1_767_225_600_000i64,
            "user_info": {"user_id": "u2", "nickname": "读者"},
            "sub_comments": [{
                "id": "c1-1",
                "content": "作者回复",
                "like_count": 0,
                "user_info": {"user_id": "u1", "nickname": "测试用户"}
            }]
        })]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["author"], "读者");
        assert_eq!(rows[0]["likes"], 5);
        assert_eq!(rows[0]["is_reply"], false);
        assert_eq!(rows[1]["is_reply"], true);
        assert_eq!(rows[1]["reply_to"], "c1");
        assert_eq!(rows[1]["text"], "作者回复");
    }
}
