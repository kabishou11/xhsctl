//! 媒体下载：把去水印后的图片/视频 URL 以浏览器式请求（UA + referer）保存到本地。
//!
//! 下载同样受合规约束：每个 CDN 请求消耗一个限流令牌并计入每日预算；
//! 单次下载有张数与总体积上限，避免误点爆款笔记触发大量请求。

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::http::ACCEPT_ENCODING;
use crate::http::client::{WireClient, WireRequest};
use crate::policy::{RateLimitConfig, RateLimiter};
use crate::profile::PcReleaseProfile;
use crate::store::BudgetStore;

/// 媒体请求超时。
const MEDIA_TIMEOUT: Duration = Duration::from_secs(30);

/// 单次下载的默认张数上限。
pub const DEFAULT_MAX_DOWNLOAD_FILES: usize = 60;
/// 单次下载的默认总体积上限（300 MiB）。
pub const DEFAULT_MAX_DOWNLOAD_BYTES: usize = 300 * 1024 * 1024;

/// 下载上限配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadLimits {
    /// 单次最多下载的媒体文件数。
    pub max_files: usize,
    /// 单次最多下载的总字节数。
    pub max_total_bytes: usize,
}

impl Default for DownloadLimits {
    fn default() -> Self {
        Self {
            max_files: DEFAULT_MAX_DOWNLOAD_FILES,
            max_total_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
        }
    }
}

/// 由 URL 推导安全的本地文件名（去 query、去 `!` 后缀、保留扩展名，缺省 `.jpg`）。
#[must_use]
pub fn filename_for(url: &str) -> String {
    let path_part = url.split(['?', '#']).next().unwrap_or(url);
    let last = path_part.rsplit('/').next().unwrap_or("media");
    let last = last.split('!').next().unwrap_or(last);
    let sanitized: String = last
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() || sanitized.chars().all(|ch| ch == '.') {
        return "media.jpg".to_owned();
    }
    if sanitized.contains('.') {
        sanitized
    } else if url.contains(".mp4") {
        format!("{sanitized}.mp4")
    } else {
        format!("{sanitized}.jpg")
    }
}

/// 校验媒体下载 URL：只允许 `http` / `https` 且必须带有效主机名。
fn validate_media_url(url: &str) -> Result<(), String> {
    let parsed = url::Url::parse(url).map_err(|err| format!("非法媒体 URL: {err}"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(format!("不支持的媒体 URL 协议或缺少主机名: {url}"));
    }
    Ok(())
}

/// 为避免同名覆盖生成顺序文件名（`base.ext` → `base-1.ext` → `base-2.ext`）。
fn unique_output_path(out_dir: &Path, initial_name: &str) -> PathBuf {
    let mut path = out_dir.join(initial_name);
    if !path.exists() {
        return path;
    }
    let (stem, ext) = match initial_name.rsplit_once('.') {
        Some((stem, ext)) => (stem, format!(".{ext}")),
        None => (initial_name, String::new()),
    };
    let mut counter = 1usize;
    while path.exists() {
        path = out_dir.join(format!("{stem}-{counter}{ext}"));
        counter += 1;
    }
    path
}

/// 用一个共享的客户端抓单个媒体 URL 的字节（下载一批时复用客户端，省去重复构造）。
///
/// # Errors
/// URL 非法、传输失败、超过上限或 HTTP 非 2xx。
pub async fn fetch_media_with(http: &WireClient, url: &str) -> Result<Vec<u8>, String> {
    fetch_media_bounded(http, url, DEFAULT_MAX_DOWNLOAD_BYTES).await
}

async fn fetch_media_bounded(
    http: &WireClient,
    url: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    validate_media_url(url)?;
    let release = PcReleaseProfile::v6_57_6();
    let request = WireRequest {
        method: "GET".to_owned(),
        url: url.to_owned(),
        headers: vec![
            ("user-agent".to_owned(), release.user_agent),
            (
                "referer".to_owned(),
                "https://www.xiaohongshu.com/".to_owned(),
            ),
            ("accept".to_owned(), "*/*".to_owned()),
            ("accept-encoding".to_owned(), ACCEPT_ENCODING.to_owned()),
        ],
        body: None,
        timeout: Some(MEDIA_TIMEOUT),
    };
    let response = http
        .execute_bounded(&request, max_bytes)
        .await
        .map_err(|err| format!("传输失败: {err}"))?;
    if !(200..300).contains(&response.status) {
        return Err(format!("HTTP {}", response.status));
    }
    Ok(response.body)
}

/// 下载单个媒体 URL 的字节（便捷入口，内部新建客户端）。
///
/// # Errors
/// 传输失败或 HTTP 非 2xx。
pub async fn fetch_media(url: &str) -> Result<Vec<u8>, String> {
    let http = WireClient::open("chrome146")?;
    fetch_media_with(&http, url).await
}

/// 下载一组媒体 URL 到目录（自动建目录），返回落盘路径列表。
///
/// 使用默认限流（首次调用时从 `~/.xhsctl/budget.json` 恢复已用次数）、
/// 默认张数/体积上限，并把 CDN 请求计入日预算。
///
/// # Errors
/// 建目录、网络、超限或写文件失败。
pub async fn download_media_to_dir(
    urls: &[String],
    out_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let mut limiter = RateLimiter::new(RateLimitConfig::default());
    let store = BudgetStore::default_location();
    store.restore_into(&mut limiter);
    download_media_to_dir_with(
        urls,
        out_dir,
        &DownloadLimits::default(),
        &mut limiter,
        Some(&store),
    )
    .await
}

/// 下载一组媒体 URL，显式指定限流器、预算存储与上限（CLI 复用 API 客户端的限流状态）。
///
/// # Errors
/// 建目录、超限、限流/预算耗尽、网络或写文件失败。
pub async fn download_media_to_dir_with(
    urls: &[String],
    out_dir: &Path,
    limits: &DownloadLimits,
    limiter: &mut RateLimiter,
    budget: Option<&BudgetStore>,
) -> Result<Vec<PathBuf>, String> {
    if urls.len() > limits.max_files {
        return Err(format!(
            "超出单次下载张数上限（{} 个，最多 {} 个）",
            urls.len(),
            limits.max_files
        ));
    }
    std::fs::create_dir_all(out_dir).map_err(|err| format!("创建下载目录失败: {err}"))?;
    let http = WireClient::open("chrome146")?;
    let mut saved = Vec::new();
    let mut total_bytes = 0usize;
    for url in urls {
        limiter
            .acquire()
            .await
            .map_err(|err| format!("下载前限流检查失败: {err}"))?;
        if let Some(store) = budget {
            store.persist(limiter);
        }
        let remaining = limits.max_total_bytes.saturating_sub(total_bytes);
        let bytes = fetch_media_bounded(&http, url, remaining).await?;
        total_bytes = total_bytes.saturating_add(bytes.len());
        if total_bytes > limits.max_total_bytes {
            return Err(format!(
                "超出单次下载体积上限（已下载 {total_bytes} 字节，上限 {} 字节）",
                limits.max_total_bytes
            ));
        }
        let path = unique_output_path(out_dir, &filename_for(url));
        std::fs::write(&path, &bytes)
            .map_err(|err| format!("写入 {} 失败: {err}", path.display()))?;
        saved.push(path);
    }
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_rules() {
        assert_eq!(
            filename_for("https://ci.xiaohongshu.com/notes_pre_post/abc123?imageView2/format/jpeg"),
            "abc123.jpg"
        );
        assert_eq!(
            filename_for("https://ci.xiaohongshu.com/2024/abc/def.jpg?imageView2/format/jpeg"),
            "def.jpg"
        );
        assert_eq!(
            filename_for("https://sns-video.xhscdn.com/stream/110/258/01e/abc.mp4!nd"),
            "abc.mp4"
        );
        assert_eq!(filename_for("https://ci.xiaohongshu.com/..."), "media.jpg");
        assert_eq!(filename_for(""), "media.jpg");
    }

    #[test]
    fn media_url_validation_rejects_non_http_schemes() {
        assert!(validate_media_url("https://ci.xiaohongshu.com/a.jpg").is_ok());
        assert!(validate_media_url("http://127.0.0.1:8080/a.jpg").is_ok());
        assert!(validate_media_url("file:///etc/passwd").is_err());
        assert!(validate_media_url("ftp://example.com/a.jpg").is_err());
        assert!(validate_media_url("not-a-url").is_err());
    }

    #[test]
    fn unique_output_path_increments_cleanly_without_chaining() {
        let dir = std::env::temp_dir().join(format!("xhsctl-dl-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("建测试目录");
        let p0 = unique_output_path(&dir, "photo.jpg");
        assert_eq!(p0.file_name().and_then(|n| n.to_str()), Some("photo.jpg"));
        std::fs::write(&p0, b"0").expect("写 0");
        let p1 = unique_output_path(&dir, "photo.jpg");
        assert_eq!(p1.file_name().and_then(|n| n.to_str()), Some("photo-1.jpg"));
        std::fs::write(&p1, b"1").expect("写 1");
        let p2 = unique_output_path(&dir, "photo.jpg");
        assert_eq!(p2.file_name().and_then(|n| n.to_str()), Some("photo-2.jpg"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
