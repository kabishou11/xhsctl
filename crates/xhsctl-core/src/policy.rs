//! 限流、退避与失败分类。
//!
//! - [`RateLimiter`]：令牌桶（默认平均 1 请求/秒、突发 3、带抖动）+ 每日预算
//!   800 次（UTC 日界重置），可配置；风控恢复后调用 [`RateLimiter::halve`]
//!   把速率减半（计划 §5.4）。
//! - [`RetryPolicy`] / [`next_action`]：429 与 5xx 指数退避最多 3 次；
//!   461 / 471 立即停止交人工（不重试）。

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// 默认平均每秒请求数。
pub const DEFAULT_RPS: f64 = 1.0;
/// 默认突发容量。
pub const DEFAULT_BURST: u32 = 3;
/// 默认每日请求预算。
pub const DEFAULT_DAILY_BUDGET: u32 = 800;
/// 默认抖动比例（等待时间最多上浮 25%）。
pub const DEFAULT_JITTER_FRACTION: f64 = 0.25;
/// 默认最大重试次数。
pub const DEFAULT_MAX_RETRIES: u32 = 3;
/// 默认退避基数（毫秒）。
pub const DEFAULT_BASE_DELAY_MS: u64 = 500;
/// 默认退避上限（毫秒）。
pub const DEFAULT_MAX_DELAY_MS: u64 = 8_000;

/// 限流配置（可序列化，CLI `xhsctl config show` 展示用）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RateLimitConfig {
    /// 平均每秒请求数。
    pub requests_per_second: f64,
    /// 突发容量（桶大小，必须 ≥ 1）。
    pub burst: u32,
    /// 每日请求预算（UTC 日界重置）。
    pub daily_budget: u32,
    /// 抖动比例，∈ [0, 1)：等待时间上浮最多这个比例。
    pub jitter_fraction: f64,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            requests_per_second: DEFAULT_RPS,
            burst: DEFAULT_BURST,
            daily_budget: DEFAULT_DAILY_BUDGET,
            jitter_fraction: DEFAULT_JITTER_FRACTION,
        }
    }
}

impl RateLimitConfig {
    /// 参数合法性校验。
    ///
    /// # Errors
    /// 参数越界返回 [`RateLimitError::InvalidConfig`]。
    pub fn validate(&self) -> Result<(), RateLimitError> {
        if !(self.requests_per_second.is_finite() && self.requests_per_second > 0.0) {
            return Err(RateLimitError::InvalidConfig(
                "requests_per_second 必须为正数".to_owned(),
            ));
        }
        if self.burst == 0 {
            return Err(RateLimitError::InvalidConfig("burst 必须 ≥ 1".to_owned()));
        }
        if self.daily_budget == 0 {
            return Err(RateLimitError::InvalidConfig(
                "daily_budget 必须 ≥ 1".to_owned(),
            ));
        }
        if !(self.jitter_fraction.is_finite() && (0.0..1.0).contains(&self.jitter_fraction)) {
            return Err(RateLimitError::InvalidConfig(
                "jitter_fraction 必须在 [0, 1) 内".to_owned(),
            ));
        }
        Ok(())
    }
}

/// 限流错误。
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RateLimitError {
    /// 配置参数不合法。
    #[error("无效的限流配置: {0}")]
    InvalidConfig(String),
    /// 当日预算已用完。
    #[error("每日请求预算已用完（{used}/{limit}），UTC 零点重置")]
    DailyBudgetExhausted {
        /// 今日已用。
        used: u32,
        /// 每日上限。
        limit: u32,
    },
}

/// UTC 日序号（`unix_ms / 86_400_000`），跨日即预算重置。
#[must_use]
pub fn unix_day_from_ms(unix_ms: i64) -> i64 {
    unix_ms.div_euclid(86_400_000)
}

/// 随机单位数（`[0, 1)`）。
fn random_unit() -> f64 {
    let mut bytes = [0u8; 4];
    getrandom::fill(&mut bytes).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
    f64::from(u32::from_le_bytes(bytes)) / 4_294_967_296.0
}

/// 令牌桶内部可变状态（`RateLimiter` 的克隆共享同一份状态）。
#[derive(Debug)]
struct RateLimiterState {
    tokens: f64,
    last_refill: Instant,
    rate_scale: f64,
    day: i64,
    used_today: u32,
}

/// 令牌桶限流器。
///
/// **克隆共享同一底层状态**（`Arc<Mutex<…>>`）：同一进程内的多个客户端 / 多次工具调用
/// 克隆出来的限流器共用同一个桶与预算计数；`RateLimiter::new` 才会创建独立状态。
/// 这样 MCP 常驻服务不会在每次工具调用时重置突发容量。
#[derive(Debug, Clone)]
pub struct RateLimiter {
    config: RateLimitConfig,
    state: Arc<Mutex<RateLimiterState>>,
}

impl RateLimiter {
    /// 以配置新建（初始满桶，独立状态）。
    #[must_use]
    pub fn new(config: RateLimitConfig) -> Self {
        let burst = f64::from(config.burst.max(1));
        let now = Instant::now();
        Self {
            config,
            state: Arc::new(Mutex::new(RateLimiterState {
                tokens: burst,
                last_refill: now,
                rate_scale: 1.0,
                day: unix_day_from_ms(crate::session::now_ms()),
                used_today: 0,
            })),
        }
    }

    /// 当前配置。
    #[must_use]
    pub const fn config(&self) -> &RateLimitConfig {
        &self.config
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, RateLimiterState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 尝试获取一个令牌（纯状态机，时钟由调用方给出）。
    ///
    /// - `Ok(None)`：立即放行（已扣令牌与预算）；
    /// - `Ok(Some(wait))`：需要等待 `wait` 之后重试（不扣令牌）；
    /// - `Err(DailyBudgetExhausted)`：今日预算已用完。
    ///
    /// # Errors
    /// 预算耗尽时返回 [`RateLimitError::DailyBudgetExhausted`]。
    pub fn try_acquire(
        &mut self,
        now: Instant,
        unix_day: i64,
    ) -> Result<Option<Duration>, RateLimitError> {
        let mut state = self.lock_state();
        // 1) 跨日重置预算
        if unix_day != state.day {
            state.day = unix_day;
            state.used_today = 0;
        }
        if state.used_today >= self.config.daily_budget {
            return Err(RateLimitError::DailyBudgetExhausted {
                used: state.used_today,
                limit: self.config.daily_budget,
            });
        }
        // 2) 按经过时间补令牌（上限为桶容量）
        let rate = self.config.requests_per_second * state.rate_scale;
        let elapsed = now
            .saturating_duration_since(state.last_refill)
            .as_secs_f64();
        let capacity = f64::from(self.config.burst.max(1));
        state.tokens = (state.tokens + elapsed * rate).min(capacity);
        state.last_refill = now;
        // 3) 有令牌就扣，没有就告诉调用方要等多久
        if state.tokens >= 1.0 {
            state.tokens -= 1.0;
            state.used_today += 1;
            Ok(None)
        } else {
            let wait_secs = (1.0 - state.tokens) / rate;
            Ok(Some(Duration::from_secs_f64(wait_secs)))
        }
    }

    /// 异步获取一个令牌：必要时带抖动睡眠。
    ///
    /// # Errors
    /// 预算耗尽返回 [`RateLimitError::DailyBudgetExhausted`]。
    pub async fn acquire(&mut self) -> Result<(), RateLimitError> {
        loop {
            let now = Instant::now();
            let day = unix_day_from_ms(crate::session::now_ms());
            match self.try_acquire(now, day)? {
                None => return Ok(()),
                Some(wait) => {
                    let wait = wait.mul_f64(1.0 + self.config.jitter_fraction * random_unit());
                    tokio::time::sleep(wait).await;
                }
            }
        }
    }

    /// 风控恢复后限流减半：有效速率乘 0.5（可多次调用继续减半；共享状态同步生效）。
    pub fn halve(&mut self) {
        self.lock_state().rate_scale *= 0.5;
    }

    /// 当前速率缩放系数（初始 1.0）。
    #[must_use]
    pub fn rate_scale(&self) -> f64 {
        self.lock_state().rate_scale
    }

    /// 当前有效平均速率（配置速率 × 缩放）。
    #[must_use]
    pub fn effective_requests_per_second(&self) -> f64 {
        self.config.requests_per_second * self.rate_scale()
    }

    /// 今日已用次数。
    #[must_use]
    pub fn used_today(&self) -> u32 {
        self.lock_state().used_today
    }

    /// 今日剩余次数。
    #[must_use]
    pub fn remaining_today(&self) -> u32 {
        let used = self.lock_state().used_today;
        self.config.daily_budget.saturating_sub(used)
    }

    /// 恢复已用预算（会话持久化恢复用）。
    pub fn restore_usage(&mut self, day: i64, used: u32) {
        let mut state = self.lock_state();
        state.day = day;
        state.used_today = used;
    }

    /// 导出预算使用状态 `(day, used)`（持久化用）。
    #[must_use]
    pub fn usage(&self) -> (i64, u32) {
        let state = self.lock_state();
        (state.day, state.used_today)
    }
}

/// 响应状态分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusClass {
    /// 2xx 成功。
    Ok,
    /// 429 限流（重试）。
    RateLimited,
    /// 461 / 471 风控验证（立即停止交人工）。
    RiskVerify,
    /// 404 不存在（不重试）。
    NotFound,
    /// 5xx 可重试。
    Retryable,
    /// 其余 4xx：不重试。
    Fatal,
}

/// 按 HTTP 状态码分类（决定重试与错误类别）。
#[must_use]
pub fn classify_status(status: u16) -> StatusClass {
    match status {
        200..=299 => StatusClass::Ok,
        429 => StatusClass::RateLimited,
        461 | 471 => StatusClass::RiskVerify,
        404 => StatusClass::NotFound,
        500..=599 => StatusClass::Retryable,
        _ => StatusClass::Fatal,
    }
}

/// 重试策略（指数退避）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryPolicy {
    /// 最大重试次数（不含首次请求）。
    pub max_retries: u32,
    /// 退避基数（毫秒），第 1 次重试的延迟。
    pub base_delay_ms: u64,
    /// 单次退避上限（毫秒）。
    pub max_delay_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: DEFAULT_MAX_RETRIES,
            base_delay_ms: DEFAULT_BASE_DELAY_MS,
            max_delay_ms: DEFAULT_MAX_DELAY_MS,
        }
    }
}

impl RetryPolicy {
    /// 第 `attempt` 次重试（1-based）的指数退避基础延迟（不含抖动）。
    #[must_use]
    pub fn backoff_ms(&self, attempt: u32) -> u64 {
        let shift = attempt.saturating_sub(1).min(16);
        self.base_delay_ms
            .saturating_mul(1u64 << shift)
            .min(self.max_delay_ms)
    }

    /// 是否还能重试：仅 429 与 5xx 可重试；461/471 永不重试。
    #[must_use]
    pub fn should_retry(&self, status: u16, retries_done: u32) -> bool {
        retries_done < self.max_retries
            && matches!(
                classify_status(status),
                StatusClass::RateLimited | StatusClass::Retryable
            )
    }

    /// 带抖动的退避：`unit ∈ [0, 1]` → `base * (0.5 + 0.5 * unit)`。
    #[must_use]
    pub fn backoff_with_jitter_ms(&self, attempt: u32, unit: f64) -> u64 {
        let base = self.backoff_ms(attempt);
        let unit = unit.clamp(0.0, 1.0);
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "退避延迟远小于 2^53，舍入到毫秒"
        )]
        let delay = (base as f64 * (0.5 + 0.5 * unit)).round() as u64;
        delay
    }
}

/// 请求失败后的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureAction {
    /// 重试：第 `attempt` 次（1-based），延迟 `delay_ms` 毫秒。
    Retry {
        /// 第几次重试（从 1 开始）。
        attempt: u32,
        /// 等待毫秒数（已含抖动）。
        delay_ms: u64,
    },
    /// 立即停止并交人工（461 / 471 风控验证）。
    HaltRiskVerify,
    /// 不重试，直接失败。
    Fail,
}

/// 根据状态码与已重试次数决定下一步动作（纯函数，便于测试）。
///
/// - 429 与 5xx：最多重试 `max_retries` 次，指数退避 + 抖动；
/// - 461 / 471：`HaltRiskVerify`（不重试，交人工扫码）；
/// - 其余：`Fail`。
#[must_use]
pub fn next_action(
    policy: &RetryPolicy,
    status: u16,
    retries_done: u32,
    jitter_unit: f64,
) -> FailureAction {
    match classify_status(status) {
        StatusClass::RiskVerify => FailureAction::HaltRiskVerify,
        StatusClass::RateLimited | StatusClass::Retryable => {
            if retries_done < policy.max_retries {
                let attempt = retries_done + 1;
                FailureAction::Retry {
                    attempt,
                    delay_ms: policy.backoff_with_jitter_ms(attempt, jitter_unit),
                }
            } else {
                FailureAction::Fail
            }
        }
        StatusClass::Ok | StatusClass::NotFound | StatusClass::Fatal => FailureAction::Fail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 20_000;

    #[test]
    fn defaults_match_plan() {
        let config = RateLimitConfig::default();
        assert_eq!(config.requests_per_second, 1.0);
        assert_eq!(config.burst, 3);
        assert_eq!(config.daily_budget, 800);
        assert!(config.validate().is_ok());
        let policy = RetryPolicy::default();
        assert_eq!(policy.max_retries, 3);
        assert_eq!(policy.base_delay_ms, 500);
        assert_eq!(policy.max_delay_ms, 8_000);
    }

    #[test]
    fn config_validation_rejects_bad_values() {
        let bad_rps = RateLimitConfig {
            requests_per_second: 0.0,
            ..RateLimitConfig::default()
        };
        assert!(matches!(
            bad_rps.validate(),
            Err(RateLimitError::InvalidConfig(_))
        ));
        let bad_burst = RateLimitConfig {
            burst: 0,
            ..RateLimitConfig::default()
        };
        assert!(bad_burst.validate().is_err());
        let bad_budget = RateLimitConfig {
            daily_budget: 0,
            ..RateLimitConfig::default()
        };
        assert!(bad_budget.validate().is_err());
        let bad_jitter = RateLimitConfig {
            jitter_fraction: 1.0,
            ..RateLimitConfig::default()
        };
        assert!(bad_jitter.validate().is_err());
    }

    #[test]
    fn token_bucket_burst_then_wait() {
        let mut limiter = RateLimiter::new(RateLimitConfig::default());
        let base = Instant::now();
        // 突发 3：前三次立即放行
        assert_eq!(limiter.try_acquire(base, DAY), Ok(None));
        assert_eq!(limiter.try_acquire(base, DAY), Ok(None));
        assert_eq!(limiter.try_acquire(base, DAY), Ok(None));
        assert_eq!(limiter.used_today(), 3);
        // 第四次要先等 1 秒（1 rps）
        let wait = limiter
            .try_acquire(base, DAY)
            .expect("未耗尽预算")
            .expect("要等待");
        assert!(
            (wait.as_secs_f64() - 1.0).abs() < 1e-9,
            "等待 1 秒，实际 {wait:?}"
        );
        assert_eq!(limiter.used_today(), 3, "未获得令牌不扣预算");
        // 等 1 秒后再试成功
        let later = base + Duration::from_secs(1);
        assert_eq!(limiter.try_acquire(later, DAY), Ok(None));
        assert_eq!(limiter.used_today(), 4);
    }

    #[test]
    fn token_bucket_caps_at_burst() {
        let mut limiter = RateLimiter::new(RateLimitConfig::default());
        let base = Instant::now();
        // 静置很久也不超过突发容量
        let later = base + Duration::from_secs(3600);
        assert_eq!(limiter.try_acquire(later, DAY), Ok(None));
        assert_eq!(limiter.try_acquire(later, DAY), Ok(None));
        assert_eq!(limiter.try_acquire(later, DAY), Ok(None));
        assert!(
            limiter.try_acquire(later, DAY).expect("预算").is_some(),
            "第 4 次必须等"
        );
    }

    #[test]
    fn daily_budget_exhausts_and_resets_next_day() {
        let config = RateLimitConfig {
            daily_budget: 2,
            ..RateLimitConfig::default()
        };
        let mut limiter = RateLimiter::new(config);
        let base = Instant::now();
        assert_eq!(limiter.try_acquire(base, DAY), Ok(None));
        assert_eq!(limiter.try_acquire(base, DAY), Ok(None));
        assert_eq!(limiter.remaining_today(), 0);
        assert_eq!(
            limiter.try_acquire(base, DAY),
            Err(RateLimitError::DailyBudgetExhausted { used: 2, limit: 2 })
        );
        // 次日重置
        let next_day = DAY + 1;
        assert_eq!(limiter.try_acquire(base, next_day), Ok(None));
        assert_eq!(limiter.used_today(), 1);
    }

    #[test]
    fn halve_doubles_wait_after_risk_recovery() {
        let mut limiter = RateLimiter::new(RateLimitConfig::default());
        let base = Instant::now();
        for _ in 0..3 {
            assert_eq!(limiter.try_acquire(base, DAY), Ok(None));
        }
        limiter.halve();
        assert!((limiter.rate_scale() - 0.5).abs() < 1e-12);
        assert!((limiter.effective_requests_per_second() - 0.5).abs() < 1e-12);
        // 0.5 rps → 等待 2 秒
        let wait = limiter
            .try_acquire(base, DAY)
            .expect("预算")
            .expect("要等待");
        assert!(
            (wait.as_secs_f64() - 2.0).abs() < 1e-9,
            "等待 2 秒，实际 {wait:?}"
        );
    }

    #[test]
    fn usage_roundtrip_for_persistence() {
        let mut limiter = RateLimiter::new(RateLimitConfig::default());
        let base = Instant::now();
        limiter.try_acquire(base, DAY).expect("预算");
        let (day, used) = limiter.usage();
        assert_eq!((day, used), (DAY, 1));
        let mut restored = RateLimiter::new(RateLimitConfig::default());
        restored.restore_usage(day, used);
        assert_eq!(restored.used_today(), 1);
        assert_eq!(restored.remaining_today(), 799);
    }

    #[test]
    fn status_classification() {
        assert_eq!(classify_status(200), StatusClass::Ok);
        assert_eq!(classify_status(204), StatusClass::Ok);
        assert_eq!(classify_status(429), StatusClass::RateLimited);
        assert_eq!(classify_status(461), StatusClass::RiskVerify);
        assert_eq!(classify_status(471), StatusClass::RiskVerify);
        assert_eq!(classify_status(404), StatusClass::NotFound);
        assert_eq!(classify_status(500), StatusClass::Retryable);
        assert_eq!(classify_status(503), StatusClass::Retryable);
        assert_eq!(classify_status(400), StatusClass::Fatal);
    }

    #[test]
    fn backoff_is_exponential_with_cap() {
        let policy = RetryPolicy::default();
        assert_eq!(policy.backoff_ms(1), 500);
        assert_eq!(policy.backoff_ms(2), 1_000);
        assert_eq!(policy.backoff_ms(3), 2_000);
        assert_eq!(policy.backoff_ms(4), 4_000);
        assert_eq!(policy.backoff_ms(5), 8_000);
        assert_eq!(policy.backoff_ms(6), 8_000, "封顶");
        // 抖动：unit=0 → base/2；unit=1 → base
        assert_eq!(policy.backoff_with_jitter_ms(1, 0.0), 250);
        assert_eq!(policy.backoff_with_jitter_ms(1, 1.0), 500);
        assert_eq!(policy.backoff_with_jitter_ms(2, 0.5), 750);
        assert_eq!(policy.backoff_with_jitter_ms(1, 5.0), 500, "unit 截断到 1");
    }

    #[test]
    fn retry_decisions() {
        let policy = RetryPolicy::default();
        // 429 / 500 可重试，最多 3 次
        assert!(policy.should_retry(429, 0));
        assert!(policy.should_retry(500, 2));
        assert!(!policy.should_retry(500, 3), "3 次后不再重试");
        // 461 / 471 永不重试
        assert!(!policy.should_retry(461, 0));
        assert!(!policy.should_retry(471, 0));
        // 400 / 404 不重试
        assert!(!policy.should_retry(400, 0));
        assert!(!policy.should_retry(404, 0));

        // next_action
        assert_eq!(
            next_action(&policy, 461, 0, 0.0),
            FailureAction::HaltRiskVerify
        );
        assert_eq!(
            next_action(&policy, 471, 2, 0.0),
            FailureAction::HaltRiskVerify
        );
        assert_eq!(
            next_action(&policy, 429, 0, 1.0),
            FailureAction::Retry {
                attempt: 1,
                delay_ms: 500
            }
        );
        assert_eq!(
            next_action(&policy, 500, 2, 0.0),
            FailureAction::Retry {
                attempt: 3,
                delay_ms: 1_000
            }
        );
        assert_eq!(next_action(&policy, 500, 3, 0.0), FailureAction::Fail);
        assert_eq!(next_action(&policy, 404, 0, 0.0), FailureAction::Fail);
    }

    #[test]
    fn clones_share_bucket_state() {
        let mut limiter = RateLimiter::new(RateLimitConfig::default());
        let mut clone = limiter.clone();
        let base = Instant::now();
        assert_eq!(limiter.try_acquire(base, DAY), Ok(None));
        assert_eq!(limiter.try_acquire(base, DAY), Ok(None));
        assert_eq!(limiter.try_acquire(base, DAY), Ok(None));
        // 克隆共享同一个桶：第 4 次必须等待，而不是重置出新的突发 3
        assert!(
            clone.try_acquire(base, DAY).expect("预算").is_some(),
            "克隆应共享令牌桶状态"
        );
        assert_eq!(clone.used_today(), 3);
        clone.halve();
        assert!((limiter.rate_scale() - 0.5).abs() < 1e-12, "halve 共享生效");
    }

    #[tokio::test]
    async fn acquire_passes_with_default_burst() {
        // 满桶 3 个令牌：连续 3 次 acquire 应立即返回
        let mut limiter = RateLimiter::new(RateLimitConfig::default());
        let started = Instant::now();
        for _ in 0..3 {
            limiter.acquire().await.expect("预算内");
        }
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "突发 3 次不应等待，实际 {:?}",
            started.elapsed()
        );
    }
}
