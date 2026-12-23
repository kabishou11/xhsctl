//! 发布前检查清单：在真正发布前对标题、正文、媒体、话题、隐私、定时与重复度逐项校验。
//!
//! 纯函数，不联网；未通过项会阻止 `creator publish --yes` 发送请求。

use serde_json::{Value, json};

/// 单张图片体积上限（20 MiB）。
pub const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
/// 视频体积上限（1 GiB）。
pub const MAX_VIDEO_BYTES: usize = 1024 * 1024 * 1024;
/// 标题最大字符数。
pub const MAX_TITLE_CHARS: usize = 20;
/// 正文最大字符数。
pub const MAX_DESC_CHARS: usize = 1000;
/// 单条图文笔记最多图片数。
pub const MAX_IMAGES: usize = 18;
/// 镜像宽高上限（像素）。
pub const MAX_DIMENSION: u32 = 10_000;
/// 最多话题数。
pub const MAX_TOPICS: usize = 10;
/// 定时发布时间最多提前 30 天。
pub const MAX_SCHEDULE_AHEAD_MS: i64 = 30 * 86_400_000;

/// 图片元数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    /// 字节数。
    pub bytes: usize,
    /// 宽（像素）。
    pub width: u32,
    /// 高（像素）。
    pub height: u32,
}

/// 视频元数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoInfo {
    /// 字节数。
    pub bytes: usize,
    /// 宽（像素）。
    pub width: u32,
    /// 高（像素）。
    pub height: u32,
    /// 时长（毫秒）。
    pub duration_ms: i64,
}

/// 发布前检查输入。
#[derive(Debug, Clone)]
pub struct PublishCheckInput<'a> {
    /// 标题。
    pub title: &'a str,
    /// 正文。
    pub desc: &'a str,
    /// 话题列表。
    pub topics: &'a [String],
    /// 图片列表（视频发布时为空）。
    pub images: &'a [ImageInfo],
    /// 视频（图文发布时为 `None`）。
    pub video: Option<VideoInfo>,
    /// 可见范围（0 公开 / 1 仅自己 / 2 互关）。
    pub privacy_type: i64,
    /// 定时发布时间（毫秒时间戳字符串）。
    pub post_time: Option<&'a str>,
    /// 当前时间（毫秒）。
    pub now_ms: i64,
    /// 本地发布历史中的重复项说明（无重复为 `None`）。
    pub duplicate: Option<&'a str>,
}

/// 单项检查结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckItem {
    /// 检查项名称。
    pub name: &'static str,
    /// 是否通过。
    pub ok: bool,
    /// 说明。
    pub detail: String,
}

/// 检查报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishCheckReport {
    /// 是否全部通过。
    pub ok: bool,
    /// 逐项结果。
    pub checks: Vec<CheckItem>,
}

impl PublishCheckReport {
    /// 预览 / 输出用的 JSON 形态：`{"ok": bool, "checks": [{"name","ok","detail"}]}`。
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "ok": self.ok,
            "checks": self.checks.iter().map(|item| json!({
                "name": item.name,
                "ok": item.ok,
                "detail": item.detail,
            })).collect::<Vec<_>>(),
        })
    }

    /// 未通过项的一行摘要（用于错误文案）。
    #[must_use]
    pub fn failure_summary(&self) -> String {
        self.checks
            .iter()
            .filter(|item| !item.ok)
            .map(|item| format!("{}: {}", item.name, item.detail))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

fn check(name: &'static str, ok: bool, detail: String) -> CheckItem {
    CheckItem { name, ok, detail }
}

/// 执行发布前检查。
#[must_use]
#[expect(clippy::too_many_lines, reason = "发布前检查项集中列出便于核对")]
pub fn check_publish(input: &PublishCheckInput<'_>) -> PublishCheckReport {
    let mut checks = Vec::new();

    // 标题
    let title_chars = input.title.trim().chars().count();
    checks.push(check(
        "title",
        (1..=MAX_TITLE_CHARS).contains(&title_chars),
        format!("{title_chars} 字（要求 1–{MAX_TITLE_CHARS}）"),
    ));

    // 正文
    let desc_chars = input.desc.chars().count();
    checks.push(check(
        "desc",
        desc_chars <= MAX_DESC_CHARS,
        if desc_chars == 0 {
            format!("正文为空（可选，上限 {MAX_DESC_CHARS} 字）")
        } else {
            format!("{desc_chars} 字（上限 {MAX_DESC_CHARS}）")
        },
    ));

    // 媒体
    if let Some(video) = input.video {
        let ok = input.images.is_empty()
            && video.bytes > 0
            && video.bytes <= MAX_VIDEO_BYTES
            && video.width > 0
            && video.height > 0
            && video.width <= MAX_DIMENSION
            && video.height <= MAX_DIMENSION
            && video.duration_ms > 0;
        checks.push(check(
            "media",
            ok,
            format!(
                "视频 {} MiB，{}x{}，{} ms（与 --images 互斥，上限 {} MiB）",
                video.bytes / (1024 * 1024),
                video.width,
                video.height,
                video.duration_ms,
                MAX_VIDEO_BYTES / (1024 * 1024)
            ),
        ));
    } else {
        let count_ok = (1..=MAX_IMAGES).contains(&input.images.len());
        let bad_image = input.images.iter().enumerate().find(|(_, image)| {
            image.bytes == 0
                || image.bytes > MAX_IMAGE_BYTES
                || image.width == 0
                || image.height == 0
                || image.width > MAX_DIMENSION
                || image.height > MAX_DIMENSION
        });
        let ok = count_ok && bad_image.is_none();
        let detail = if let Some((index, image)) = bad_image {
            format!(
                "第 {} 张不合规（{} 字节，{}x{}；上限 {} MiB / {} px）",
                index + 1,
                image.bytes,
                image.width,
                image.height,
                MAX_IMAGE_BYTES / (1024 * 1024),
                MAX_DIMENSION
            )
        } else {
            format!("{} 张（要求 1–{MAX_IMAGES}）", input.images.len())
        };
        checks.push(check("media", ok, detail));
    }

    // 话题
    let empty_topic = input.topics.iter().any(|topic| topic.trim().is_empty());
    let unique: std::collections::HashSet<&str> = input.topics.iter().map(String::as_str).collect();
    let topics_ok =
        input.topics.len() <= MAX_TOPICS && !empty_topic && unique.len() == input.topics.len();
    let topics_detail = if input.topics.is_empty() {
        format!("未带话题（可选，上限 {MAX_TOPICS} 个）")
    } else if empty_topic {
        "存在空话题".to_owned()
    } else if unique.len() != input.topics.len() {
        "存在重复话题".to_owned()
    } else {
        format!(
            "{} 个（上限 {MAX_TOPICS}）：{}",
            input.topics.len(),
            input.topics.join("、")
        )
    };
    checks.push(check("topics", topics_ok, topics_detail));

    // 可见范围
    let privacy_label = match input.privacy_type {
        0 => "公开",
        1 => "仅自己可见",
        2 => "互关可见",
        _ => "未知",
    };
    checks.push(check(
        "privacy",
        (0..=2).contains(&input.privacy_type),
        format!("{}（{privacy_label}）", input.privacy_type),
    ));

    // 定时发布
    let post_time_check = match input.post_time {
        None => check("post_time", true, "立即发布".to_owned()),
        Some(text) => match text.parse::<i64>() {
            Err(_) => check("post_time", false, format!("{text} 不是毫秒时间戳")),
            Ok(ts) if ts <= input.now_ms => check(
                "post_time",
                false,
                format!("{ts} 不晚于当前时间（需为未来时间）"),
            ),
            Ok(ts) if ts.saturating_sub(input.now_ms) > MAX_SCHEDULE_AHEAD_MS => {
                check("post_time", false, format!("{ts} 超过 30 天上限"))
            }
            Ok(ts) => check("post_time", true, format!("定时 {ts}")),
        },
    };
    checks.push(post_time_check);

    // 本地重复
    match input.duplicate {
        Some(info) => checks.push(check(
            "duplicate",
            false,
            format!("与本地发布历史重复：{info}"),
        )),
        None => checks.push(check("duplicate", true, "本地无同标题发布记录".to_owned())),
    }

    let ok = checks.iter().all(|item| item.ok);
    PublishCheckReport { ok, checks }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> ImageInfo {
        ImageInfo {
            bytes: 1024,
            width: 1080,
            height: 1440,
        }
    }

    fn base(topics: &[String]) -> PublishCheckInput<'_> {
        PublishCheckInput {
            title: "测试标题",
            desc: "正文",
            topics,
            images: &[],
            video: None,
            privacy_type: 0,
            post_time: None,
            now_ms: 1_000_000,
            duplicate: None,
        }
    }

    #[test]
    fn valid_image_publish_passes() {
        let topics = vec!["话题一".to_owned()];
        let images = vec![image()];
        let mut input = base(&topics);
        input.images = &images;
        let report = check_publish(&input);
        assert!(report.ok, "{}", report.failure_summary());
        assert!(report.checks.iter().all(|item| item.ok));
        assert_eq!(report.to_json()["ok"], true);
    }

    #[test]
    fn title_desc_media_limits_fail() {
        let topics = vec!["话题".to_owned()];
        let images = vec![image()];
        let mut input = base(&topics);
        input.title = "";
        let long_desc = "字".repeat(MAX_DESC_CHARS + 1);
        input.desc = &long_desc;
        input.images = &images;
        input.privacy_type = 9;
        let report = check_publish(&input);
        assert!(!report.ok);
        let failed: Vec<&str> = report
            .checks
            .iter()
            .filter(|item| !item.ok)
            .map(|item| item.name)
            .collect();
        assert!(failed.contains(&"title"));
        assert!(failed.contains(&"desc"));
        assert!(failed.contains(&"privacy"));
        assert!(report.failure_summary().contains("title"));
    }

    #[test]
    fn video_and_images_are_mutually_exclusive_and_schedule_validated() {
        let topics: Vec<String> = Vec::new();
        let images = vec![image()];
        let mut input = base(&topics);
        input.images = &images;
        input.video = Some(VideoInfo {
            bytes: 2048,
            width: 720,
            height: 1280,
            duration_ms: 3000,
        });
        let report = check_publish(&input);
        assert!(!report.ok, "同时给视频和图片应失败");

        let mut input = base(&topics);
        input.video = Some(VideoInfo {
            bytes: 2048,
            width: 720,
            height: 1280,
            duration_ms: 3000,
        });
        let report = check_publish(&input);
        assert!(report.ok, "只给视频应通过：{}", report.failure_summary());

        let mut input = base(&topics);
        input.images = &images;
        input.post_time = Some("abc");
        assert!(!check_publish(&input).ok, "非法时间戳");
        input.post_time = Some("500");
        assert!(!check_publish(&input).ok, "过去时间");
        input.post_time = Some("2000000");
        assert!(check_publish(&input).ok, "未来 11 分钟");
        let far_future = (1_000_000 + MAX_SCHEDULE_AHEAD_MS + 1).to_string();
        input.post_time = Some(&far_future);
        assert!(!check_publish(&input).ok, "超过 30 天");
    }

    #[test]
    fn duplicate_topics_and_history_fail() {
        let topics = vec!["话题".to_owned(), "话题".to_owned()];
        let images = vec![image()];
        let mut input = base(&topics);
        input.images = &images;
        input.duplicate = Some("历史记录 #1（success）");
        let report = check_publish(&input);
        let failed: Vec<&str> = report
            .checks
            .iter()
            .filter(|item| !item.ok)
            .map(|item| item.name)
            .collect();
        assert!(failed.contains(&"topics"));
        assert!(failed.contains(&"duplicate"));
    }
}
