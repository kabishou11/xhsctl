//! 错误分类与退出码。
//!
//! 退出码约定（计划 §5.4）：
//!
//! | 码 | 含义 |
//! |---|---|
//! | 0 | 成功 |
//! | 1 | 通用错误 |
//! | 2 | 用法错误 |
//! | 3 | 未登录 |
//! | 4 | 限流 / 预算耗尽 |
//! | 5 | 不存在 |
//! | 6 | 风控验证（461 / 471，交人工） |
//! | 7 | 协议漂移（头契约不符等） |
//! | 8 | 写操作被拦截（未确认） |
//!
//! 每个类别附带一句「下一步命令」提示，CLI 打印错误时原样展示。

use thiserror::Error;

/// 进程退出码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ExitCode {
    /// 成功。
    Success = 0,
    /// 通用错误。
    Failure = 1,
    /// 用法错误（参数 / 子命令不对）。
    Usage = 2,
    /// 未登录或会话失效。
    NotLoggedIn = 3,
    /// 限流或每日预算耗尽。
    RateLimited = 4,
    /// 目标不存在。
    NotFound = 5,
    /// 触发风控验证（461 / 471），需人工扫码。
    RiskVerify = 6,
    /// 协议漂移（请求头契约不符等）。
    ProtocolDrift = 7,
    /// 写操作被拦截（未显式确认）。
    WriteBlocked = 8,
}

impl ExitCode {
    /// 数码值（`std::process::exit` 用）。
    #[must_use]
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// 从数码值还原；未知返回 `None`。
    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Success),
            1 => Some(Self::Failure),
            2 => Some(Self::Usage),
            3 => Some(Self::NotLoggedIn),
            4 => Some(Self::RateLimited),
            5 => Some(Self::NotFound),
            6 => Some(Self::RiskVerify),
            7 => Some(Self::ProtocolDrift),
            8 => Some(Self::WriteBlocked),
            _ => None,
        }
    }

    /// 简短名称（日志 / 文档用）。
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Usage => "usage",
            Self::NotLoggedIn => "not-logged-in",
            Self::RateLimited => "rate-limited",
            Self::NotFound => "not-found",
            Self::RiskVerify => "risk-verify",
            Self::ProtocolDrift => "protocol-drift",
            Self::WriteBlocked => "write-blocked",
        }
    }
}

/// 错误类别：决定退出码和下一步提示。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// 通用错误。
    Failure,
    /// 用法错误。
    Usage,
    /// 未登录或会话失效。
    NotLoggedIn,
    /// 限流或每日预算耗尽。
    RateLimited,
    /// 目标不存在。
    NotFound,
    /// 风控验证。
    RiskVerify,
    /// 协议漂移。
    ProtocolDrift,
    /// 写操作被拦截。
    WriteBlocked,
}

impl ErrorKind {
    /// 对应的退出码。
    #[must_use]
    pub const fn exit_code(self) -> ExitCode {
        match self {
            Self::Failure => ExitCode::Failure,
            Self::Usage => ExitCode::Usage,
            Self::NotLoggedIn => ExitCode::NotLoggedIn,
            Self::RateLimited => ExitCode::RateLimited,
            Self::NotFound => ExitCode::NotFound,
            Self::RiskVerify => ExitCode::RiskVerify,
            Self::ProtocolDrift => ExitCode::ProtocolDrift,
            Self::WriteBlocked => ExitCode::WriteBlocked,
        }
    }

    /// 默认的下一步提示（可直接展示给用户 / Agent）。
    #[must_use]
    pub const fn hint(self) -> &'static str {
        match self {
            Self::Failure => "查看上方错误信息；需要更多细节可加 --verbose",
            Self::Usage => "运行 xhsctl --help 查看用法",
            Self::NotLoggedIn => "运行 xhsctl login 完成登录",
            Self::RateLimited => {
                "已达限流或每日预算，稍后重试（可运行 xhsctl config show 查看限流参数）"
            }
            Self::NotFound => "确认目标 ID 或链接是否正确",
            Self::RiskVerify => "已暂停：运行 xhsctl risk verify 交人工扫码验证；恢复后限流减半",
            Self::ProtocolDrift => "平台协议可能已更新，运行 xhsctl doctor 检查或升级 xhsctl",
            Self::WriteBlocked => {
                "写操作默认关闭：仅在 CLI 通过 --yes 单次确认执行并写审计；MCP 不暴露写工具"
            }
        }
    }
}

/// 带类别、消息与下一步提示的错误。
#[derive(Debug, Error)]
#[error("{message}")]
pub struct CtlError {
    kind: ErrorKind,
    message: String,
    hint: Option<String>,
}

impl CtlError {
    /// 新建错误（使用类别默认提示）。
    #[must_use]
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            hint: None,
        }
    }

    /// 通用错误（退出码 1）。
    #[must_use]
    pub fn failure(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Failure, message)
    }

    /// 用法错误（退出码 2）。
    #[must_use]
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Usage, message)
    }

    /// 未登录或会话失效（退出码 3）。
    #[must_use]
    pub fn not_logged_in(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotLoggedIn, message)
    }

    /// 限流或预算耗尽（退出码 4）。
    #[must_use]
    pub fn rate_limited(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::RateLimited, message)
    }

    /// 目标不存在（退出码 5）。
    #[must_use]
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotFound, message)
    }

    /// 风控验证（退出码 6）。
    #[must_use]
    pub fn risk_verify(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::RiskVerify, message)
    }

    /// 协议漂移（退出码 7）。
    #[must_use]
    pub fn protocol_drift(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::ProtocolDrift, message)
    }

    /// 写操作被拦截（退出码 8）。
    #[must_use]
    pub fn write_blocked(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::WriteBlocked, message)
    }

    /// 覆盖下一步提示（例如给出具体命令与参数）。
    #[must_use]
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// 错误类别。
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// 错误消息。
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// 下一步提示（自定义优先，否则类别默认）。
    #[must_use]
    pub fn hint_text(&self) -> &str {
        self.hint.as_deref().unwrap_or_else(|| self.kind.hint())
    }

    /// 退出码。
    #[must_use]
    pub const fn exit_code(&self) -> ExitCode {
        self.kind.exit_code()
    }
}

impl From<crate::http::WireHeaderError> for CtlError {
    fn from(error: crate::http::WireHeaderError) -> Self {
        Self::new(ErrorKind::ProtocolDrift, error.to_string())
            .with_hint("平台协议可能已更新：运行 xhsctl doctor 检查，或升级 xhsctl 到最新版本")
    }
}

impl From<crate::policy::RateLimitError> for CtlError {
    fn from(error: crate::policy::RateLimitError) -> Self {
        Self::new(ErrorKind::RateLimited, error.to_string())
    }
}

/// 从 HTTP 状态码映射错误类别（461 / 471 为风控验证，429 为限流，404 为不存在，5xx 为通用）。
#[must_use]
pub fn kind_for_status(status: u16) -> ErrorKind {
    match status {
        461 | 471 => ErrorKind::RiskVerify,
        429 => ErrorKind::RateLimited,
        404 => ErrorKind::NotFound,
        _ => ErrorKind::Failure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_match_plan() {
        let table = [
            (ExitCode::Success, 0u8),
            (ExitCode::Failure, 1),
            (ExitCode::Usage, 2),
            (ExitCode::NotLoggedIn, 3),
            (ExitCode::RateLimited, 4),
            (ExitCode::NotFound, 5),
            (ExitCode::RiskVerify, 6),
            (ExitCode::ProtocolDrift, 7),
            (ExitCode::WriteBlocked, 8),
        ];
        for (code, expected) in table {
            assert_eq!(code.code(), expected);
            assert_eq!(ExitCode::from_code(expected), Some(code));
        }
        assert_eq!(ExitCode::from_code(9), None);
        assert_eq!(ExitCode::from_code(200), None);
    }

    #[test]
    fn kinds_map_to_exit_codes_and_hints() {
        let kinds = [
            (ErrorKind::Failure, 1u8),
            (ErrorKind::Usage, 2),
            (ErrorKind::NotLoggedIn, 3),
            (ErrorKind::RateLimited, 4),
            (ErrorKind::NotFound, 5),
            (ErrorKind::RiskVerify, 6),
            (ErrorKind::ProtocolDrift, 7),
            (ErrorKind::WriteBlocked, 8),
        ];
        for (kind, expected) in kinds {
            assert_eq!(kind.exit_code().code(), expected);
            assert!(!kind.hint().is_empty(), "{kind:?} 应有下一步提示");
        }
        // 关键提示包含可操作命令
        assert!(ErrorKind::NotLoggedIn.hint().contains("xhsctl login"));
        assert!(ErrorKind::RiskVerify.hint().contains("xhsctl risk verify"));
        assert!(ErrorKind::WriteBlocked.hint().contains("--yes"));
    }

    #[test]
    fn ctl_error_default_and_custom_hint() {
        let error = CtlError::new(ErrorKind::NotLoggedIn, "cookie 缺少 web_session");
        assert_eq!(error.kind(), ErrorKind::NotLoggedIn);
        assert_eq!(error.message(), "cookie 缺少 web_session");
        assert_eq!(error.exit_code(), ExitCode::NotLoggedIn);
        assert_eq!(error.hint_text(), ErrorKind::NotLoggedIn.hint());

        let custom = CtlError::new(ErrorKind::RateLimited, "budget").with_hint("明天 0 点重置");
        assert_eq!(custom.hint_text(), "明天 0 点重置");
        assert_eq!(custom.to_string(), "budget");
    }

    #[test]
    fn status_mapping() {
        assert_eq!(kind_for_status(461), ErrorKind::RiskVerify);
        assert_eq!(kind_for_status(471), ErrorKind::RiskVerify);
        assert_eq!(kind_for_status(429), ErrorKind::RateLimited);
        assert_eq!(kind_for_status(404), ErrorKind::NotFound);
        assert_eq!(kind_for_status(500), ErrorKind::Failure);
        assert_eq!(
            kind_for_status(200),
            ErrorKind::Failure,
            "非错误状态按通用处理"
        );
    }

    #[test]
    fn header_drift_is_protocol_drift() {
        let error = crate::http::WireHeaderError::Drift {
            missing: vec!["x-s".to_owned()],
            unexpected: vec![],
        };
        let ctl: CtlError = error.into();
        assert_eq!(ctl.kind(), ErrorKind::ProtocolDrift);
        assert_eq!(ctl.exit_code(), ExitCode::ProtocolDrift);
    }
}
