//! 媒体下载：把去水印后的图片/视频 URL 以浏览器式请求（UA + referer）保存到本地。

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::http::ACCEPT_ENCODING;
use crate::http::client::{WireClient, WireRequest};
use crate::profile::PcReleaseProfile;

/// 媒体请求超时。
const MEDIA_TIMEOUT: Duration = Duration::from_secs(30);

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

/// 用一个共享的客户端抓单个媒体 URL 的字节（下载一批时复用客户端，省去重复构造）。
///
/// # Errors
/// 传输失败或 HTTP 非 2xx。
pub async fn fetch_media_with(http: &WireClient, url: &str) -> Result<Vec<u8>, String> {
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
        .execute(&request)
        .await
        .map_err(|err| err.to_string())?;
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
    let http = WireClient::new("chrome146").map_err(|err| err.to_string())?;
    fetch_media_with(&http, url).await
}

/// 下载一组媒体 URL 到目录（自动建目录），返回落盘路径列表。
///
/// # Errors
/// 建目录、网络或写文件失败。
pub async fn download_media_to_dir(
    urls: &[String],
    out_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(out_dir).map_err(|err| format!("创建下载目录失败: {err}"))?;
    let http = WireClient::new("chrome146").map_err(|err| err.to_string())?;
    let mut saved = Vec::new();
    for url in urls {
        let bytes = fetch_media_with(&http, url).await?;
        let mut name = filename_for(url);
        let mut path = out_dir.join(&name);
        let mut counter = 1;
        while path.exists() {
            let (stem, ext) = match name.rsplit_once('.') {
                Some((stem, ext)) => (stem.to_owned(), format!(".{ext}")),
                None => (name.clone(), String::new()),
            };
            name = format!("{stem}-{counter}{ext}");
            path = out_dir.join(&name);
            counter += 1;
        }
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
}
