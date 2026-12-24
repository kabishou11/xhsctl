//! 客户端档案：随平台版本联动的一切常量。
//!
//! 上游经验表明 `webBuild`、`signVersion`、UA、TLS 模拟档案互相绑定，
//! 平台更新时需要成组调整，因此全部外置为可序列化配置（`docs/spec/00-overview.md`、
//! `docs/spec/03-session-state.md`）。默认值取 2026-10 的线上形态（webBuild 6.57.6 /
//! signVersion 4.4.3 / Chrome 155）。

use serde::{Deserialize, Serialize};

/// PC 端一套互相绑定的版本常量。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcReleaseProfile {
    /// 应用标识，PC 固定为 `xhs-pc-web`。
    pub app_id: String,
    /// 平台名，进入 `x-s` 的 `x2` 与 `x-s-common` 的 `x2`。
    pub platform: String,
    /// 签名算法版本，进入 `x-s` 的 `x0` 与 `x-s-common` 的 `x1`。
    pub sign_version: String,
    /// `b1` 采集器的 `x42`。
    pub b1_sdk_version: String,
    /// webprofile 上报的 SDK 版本。
    pub web_profile_sdk_version: String,
    /// Web 前端构建号。
    pub web_build: String,
    /// User-Agent。
    pub user_agent: String,
    /// `sec-ch-ua` 请求头。
    pub sec_ch_ua: String,
    /// wreq 的 TLS/HTTP2 模拟档案名（实现层映射到 `Profile` 枚举）。
    pub tls_emulation: String,
}

impl PcReleaseProfile {
    /// webBuild 6.57.6 的线上形态：签名 4.4.3、Chrome 155。
    #[must_use]
    pub fn v6_57_6() -> Self {
        Self {
            app_id: "xhs-pc-web".to_owned(),
            platform: "Windows".to_owned(),
            sign_version: "4.4.3".to_owned(),
            b1_sdk_version: "3.5.6".to_owned(),
            web_profile_sdk_version: "4.4.3".to_owned(),
            web_build: "6.57.6".to_owned(),
            user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                         (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36"
                .to_owned(),
            sec_ch_ua: r#""Google Chrome";v="155", "Chromium";v="155", "Not(A:Brand";v="24""#
                .to_owned(),
            tls_emulation: "chrome146".to_owned(),
        }
    }

    /// 按实测的 webBuild 联动规则改写版本组。
    ///
    /// 6.47.2 / 6.57.6 用当前形态；6.32.2 回落到签名 4.3.7 与 Chrome 150。
    #[must_use]
    pub fn sync_for_web_build(mut self, web_build: &str) -> Self {
        match web_build {
            "6.47.2" | "6.57.6" => {
                self.sign_version = "4.4.3".into();
                self.web_profile_sdk_version = "4.4.3".into();
                self.user_agent = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                                   (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36"
                    .into();
                self.sec_ch_ua =
                    r#""Google Chrome";v="155", "Chromium";v="155", "Not(A:Brand";v="24""#.into();
            }
            "6.32.2" => {
                self.sign_version = "4.3.7".into();
                self.web_profile_sdk_version = "4.3.7".into();
                self.user_agent = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                                   (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36"
                    .into();
                self.sec_ch_ua =
                    r#""Not;A=Brand";v="8", "Chromium";v="150", "Google Chrome";v="150""#.into();
            }
            _ => {}
        }
        web_build.clone_into(&mut self.web_build);
        self
    }
}

impl Default for PcReleaseProfile {
    fn default() -> Self {
        Self::v6_57_6()
    }
}

/// 创作者平台的一套版本常量。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatorReleaseProfile {
    /// 应用标识，Creator 固定为 `ugc`。
    pub app_id: String,
    /// 平台名。
    pub platform: String,
    /// 签名算法版本（Creator 信封止于 x4，无 x5/x6/x7）。
    pub sign_version: String,
    /// Web 前端构建号。
    pub web_build: String,
    /// `b1` 采集器版本。
    pub b1_sdk_version: String,
    /// webprofile 上报的 SDK 版本（门禁 4.3.6）。
    pub web_profile_sdk_version: String,
    /// wreq 的 TLS/HTTP2 模拟档案名（上游 Creator 用 `chrome150`）。
    pub tls_emulation: String,
    /// User-Agent（与 PC 默认相同，Chrome/155）。
    pub user_agent: String,
    /// `sec-ch-ua` 请求头（与 PC 默认相同）。
    pub sec_ch_ua: String,
}

impl CreatorReleaseProfile {
    /// 当前线上形态。
    #[must_use]
    pub fn current() -> Self {
        Self {
            app_id: "ugc".to_owned(),
            platform: "Windows".to_owned(),
            sign_version: "4.3.6".to_owned(),
            web_build: "1.26.0".to_owned(),
            b1_sdk_version: "3.5.6".to_owned(),
            web_profile_sdk_version: "4.3.6".to_owned(),
            tls_emulation: "chrome150".to_owned(),
            user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                         (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36"
                .to_owned(),
            sec_ch_ua: r#""Google Chrome";v="155", "Chromium";v="155", "Not(A:Brand";v="24""#
                .to_owned(),
        }
    }
}

impl Default for CreatorReleaseProfile {
    fn default() -> Self {
        Self::current()
    }
}

/// 一份完整的客户端档案：PC + Creator 的版本组与站点基址。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientProfile {
    /// PC 端版本组。
    pub pc: PcReleaseProfile,
    /// 创作者平台版本组。
    pub creator: CreatorReleaseProfile,
    /// 各站点的基址表，键固定为 `web/api/search/login/security/captcha/sem`
    /// 与 Creator 的 `login/edith/upload/public_web`。
    pub endpoints: Endpoints,
}

/// 站点基址表（逐字对应上游 `PC_PLATFORM_CONFIG` / `CREATOR_PLATFORM_CONFIG`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoints {
    /// `https://www.xiaohongshu.com`
    pub web: String,
    /// `https://edith.xiaohongshu.com`
    pub api: String,
    /// `https://so.xiaohongshu.com`
    pub search: String,
    /// Creator CAS 登录域 `https://customer.xiaohongshu.com`。
    pub login: String,
    /// `https://as.xiaohongshu.com`
    pub security: String,
    /// 验证码域，与 api 相同。
    pub captcha: String,
    /// `https://pages.xiaohongshu.com`
    pub sem: String,
    /// Creator 业务域 `https://creator.xiaohongshu.com`。
    pub creator_api: String,
    /// 直播间 `https://live-room.xiaohongshu.com`。
    pub live: String,
    /// 蒲公英 `https://pgy.xiaohongshu.com`。
    pub pgy: String,
    /// 上传回退地址 `https://ros-upload.xiaohongshu.com`。
    pub upload: String,
    /// WebSocket 推送 `wss://apppush-rws.xiaohongshu.com/rwp`。
    pub push: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            web: "https://www.xiaohongshu.com".to_owned(),
            api: "https://edith.xiaohongshu.com".to_owned(),
            search: "https://so.xiaohongshu.com".to_owned(),
            login: "https://customer.xiaohongshu.com".to_owned(),
            security: "https://as.xiaohongshu.com".to_owned(),
            captcha: "https://edith.xiaohongshu.com".to_owned(),
            sem: "https://pages.xiaohongshu.com".to_owned(),
            creator_api: "https://creator.xiaohongshu.com".to_owned(),
            live: "https://live-room.xiaohongshu.com".to_owned(),
            pgy: "https://pgy.xiaohongshu.com".to_owned(),
            upload: "https://ros-upload.xiaohongshu.com".to_owned(),
            push: "wss://apppush-rws.xiaohongshu.com/rwp".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_build_sync_swaps_version_group() {
        let current = PcReleaseProfile::v6_57_6();
        assert_eq!(current.sign_version, "4.4.3");
        assert!(current.user_agent.contains("Chrome/155"));

        let old = current.clone().sync_for_web_build("6.32.2");
        assert_eq!(old.web_build, "6.32.2");
        assert_eq!(old.sign_version, "4.3.7");
        assert!(old.user_agent.contains("Chrome/150"));
        assert!(old.sec_ch_ua.contains(r#""150""#));

        // 未知构建号只更新 web_build，版本组不动
        let unknown = current.sync_for_web_build("9.99.9");
        assert_eq!(unknown.web_build, "9.99.9");
        assert_eq!(unknown.sign_version, "4.4.3");
    }

    #[test]
    fn profile_roundtrips_through_json() {
        let profile = ClientProfile::default();
        let json = serde_json::to_string_pretty(&profile).expect("序列化");
        let parsed: ClientProfile = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(parsed, profile);
        assert!(json.contains("\"web_build\": \"6.57.6\""));
    }

    #[test]
    fn endpoints_match_reference() {
        let endpoints = Endpoints::default();
        assert_eq!(endpoints.api, "https://edith.xiaohongshu.com");
        assert_eq!(endpoints.search, "https://so.xiaohongshu.com");
        assert_eq!(endpoints.login, "https://customer.xiaohongshu.com");
        assert_eq!(endpoints.security, "https://as.xiaohongshu.com");
        assert_eq!(endpoints.push, "wss://apppush-rws.xiaohongshu.com/rwp");
        assert_eq!(ClientProfile::default().creator.tls_emulation, "chrome150");
    }
}
