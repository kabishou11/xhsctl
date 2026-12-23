//! 千帆（qf）：`QianFanAPI` 的 Rust 版（`docs/spec/09-api-pgy-qf.md` §3.8–3.9）。
//!
//! 无签名：只带动态 `x-b3-traceid`，身份完全靠 Cookie。列表 POST **不带
//! `content-type`**；详情类请求带 `content-type: application/json;charset=UTF-8`。

use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use crate::api::ApiError;
use crate::api::pgy::ensure_ascii_json;
use crate::http::client::{REQUEST_TIMEOUT, WireClient, WireRequest};
use crate::http::cookies::{cookie_header, parse_cookie_kv};
use crate::policy::{RateLimitConfig, RateLimiter};
use crate::sign::ids::generate_x_b3_traceid;
use crate::store::BudgetStore;

/// 千帆基址（与蒲公英同域）。
pub const QF_BASE: &str = "https://pgy.xiaohongshu.com";
const QF_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36";
const QF_SEC_CH_UA: &str =
    "\"Chromium\";v=\"122\", \"Not(A:Brand\";v=\"24\", \"Google Chrome\";v=\"122\"";

fn trace_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
    generate_x_b3_traceid(&bytes)
}

fn random_seed() -> i64 {
    let mut bytes = [0u8; 2];
    getrandom::fill(&mut bytes).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
    let value = i64::from(u16::from_le_bytes(bytes) % 9000);
    1000 + value
}

/// 千帆列表头模板（无 `content-type`、无 `origin`）。
#[must_use]
pub fn list_headers() -> Vec<(String, String)> {
    vec![
        (
            "accept".to_owned(),
            "application/json, text/plain, */*".to_owned(),
        ),
        ("accept-language".to_owned(), "zh-CN,zh;q=0.9".to_owned()),
        ("cache-control".to_owned(), "no-cache".to_owned()),
        ("pragma".to_owned(), "no-cache".to_owned()),
        (
            "referer".to_owned(),
            "https://pgy.xiaohongshu.com/microapp/distribution/live-broadcast/kol".to_owned(),
        ),
        ("sec-ch-ua".to_owned(), QF_SEC_CH_UA.to_owned()),
        ("sec-ch-ua-mobile".to_owned(), "?0".to_owned()),
        ("sec-ch-ua-platform".to_owned(), "\"Windows\"".to_owned()),
        ("sec-fetch-dest".to_owned(), "empty".to_owned()),
        ("sec-fetch-mode".to_owned(), "cors".to_owned()),
        ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
        ("user-agent".to_owned(), QF_UA.to_owned()),
        ("x-b3-traceid".to_owned(), trace_id()),
    ]
}

/// 千帆详情头模板（带 `content-type` 与 `origin`，referer 带 `user_id`）。
#[must_use]
pub fn detail_headers(user_id: &str) -> Vec<(String, String)> {
    vec![
        (
            "accept".to_owned(),
            "application/json, text/plain, */*".to_owned(),
        ),
        ("accept-language".to_owned(), "zh-CN,zh;q=0.9".to_owned()),
        ("cache-control".to_owned(), "no-cache".to_owned()),
        (
            "content-type".to_owned(),
            "application/json;charset=UTF-8".to_owned(),
        ),
        (
            "origin".to_owned(),
            "https://pgy.xiaohongshu.com".to_owned(),
        ),
        ("pragma".to_owned(), "no-cache".to_owned()),
        (
            "referer".to_owned(),
            format!(
                "https://pgy.xiaohongshu.com/microapp/distribution/live-blogger-info/{user_id}"
            ),
        ),
        ("sec-ch-ua".to_owned(), QF_SEC_CH_UA.to_owned()),
        ("sec-ch-ua-mobile".to_owned(), "?0".to_owned()),
        ("sec-ch-ua-platform".to_owned(), "\"Windows\"".to_owned()),
        ("sec-fetch-dest".to_owned(), "empty".to_owned()),
        ("sec-fetch-mode".to_owned(), "cors".to_owned()),
        ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
        ("user-agent".to_owned(), QF_UA.to_owned()),
        ("x-b3-traceid".to_owned(), trace_id()),
    ]
}

/// 生成千帆列表请求体（§3.9 `generate_qianfan_data`）。
///
/// # Errors
/// 选择串格式非法或下标越界。
pub fn generate_qianfan_data(
    choice: &str,
    distribution_category: &[Value],
    page: i64,
) -> Result<Value, String> {
    let mut map = Map::new();
    map.insert("buyer_activity".to_owned(), json!([]));
    map.insert("live_plan_range".to_owned(), json!([]));
    if choice != "-1" {
        let mut first_categories: Vec<Value> = Vec::new();
        let mut second_categories: Vec<Value> = Vec::new();
        for segment in choice.split('-') {
            if segment.trim().is_empty() {
                return Err(format!("非法选择段: {segment:?}"));
            }
            let (index_part, inner) = match segment.split_once('(') {
                Some((index_part, rest)) => {
                    let rest = rest
                        .strip_suffix(')')
                        .ok_or_else(|| format!("缺少右括号: {segment}"))?;
                    (index_part, Some(rest))
                }
                None => (segment, None),
            };
            let index: usize = index_part
                .parse()
                .map_err(|_| format!("非法一级下标: {index_part}"))?;
            let category = distribution_category
                .get(index)
                .ok_or_else(|| format!("一级类目下标越界: {index}"))?;
            let first_name = category["first_category"].as_str().unwrap_or_default();
            first_categories.push(json!(first_name));
            match inner {
                Some(inner) => {
                    let seconds = category["second_category"]
                        .as_array()
                        .ok_or_else(|| "类目缺少 second_category".to_owned())?;
                    for second in inner.split(',') {
                        let second_index: usize = second
                            .trim()
                            .parse()
                            .map_err(|_| format!("非法二级下标: {second}"))?;
                        let name = seconds
                            .get(second_index)
                            .and_then(Value::as_str)
                            .ok_or_else(|| format!("二级类目下标越界: {second_index}"))?;
                        second_categories.push(json!(name));
                    }
                }
                None => {
                    if let Some(list) = category["second_category"].as_array() {
                        second_categories.extend(list.iter().cloned());
                    }
                }
            }
        }
        map.insert(
            "live_first_category".to_owned(),
            Value::Array(first_categories),
        );
        map.insert(
            "live_second_category".to_owned(),
            Value::Array(second_categories),
        );
    }
    map.insert("seed".to_owned(), json!(random_seed()));
    map.insert("page".to_owned(), json!(page));
    map.insert("limit".to_owned(), json!(20));
    Ok(Value::Object(map))
}

/// 千帆客户端（无签名会话状态）。
pub struct QfClient {
    http: WireClient,
    cookies: String,
    base_url: String,
    /// 限流器（默认 1 rps / 突发 3 / 日预算 800）。
    pub rate_limiter: RateLimiter,
    /// 日预算持久化（`None` 表示不落盘）。
    pub budget_store: Option<BudgetStore>,
}

impl QfClient {
    /// 由 Cookie 映射构造。
    ///
    /// # Errors
    /// 传输层构造失败。
    pub fn new(cookies: &IndexMap<String, String>) -> Result<Self, ApiError> {
        let http =
            WireClient::new("chrome146").map_err(|err| ApiError::Transport(err.to_string()))?;
        Ok(Self {
            http,
            cookies: cookie_header(cookies),
            base_url: QF_BASE.to_owned(),
            rate_limiter: RateLimiter::new(RateLimitConfig::default()),
            budget_store: None,
        })
    }

    /// 覆盖限流配置（测试可用高突发避免等待）。
    #[must_use]
    pub fn with_rate_limit(mut self, config: RateLimitConfig) -> Self {
        self.rate_limiter = RateLimiter::new(config);
        self
    }

    /// 覆盖站点基址（测试 mock 用；默认 [`QF_BASE`]）。
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        let base: String = base_url.into();
        base.trim_end_matches('/').clone_into(&mut self.base_url);
        self
    }

    /// 启用日预算跨进程持久化。
    #[must_use]
    pub fn with_budget_store(mut self, store: BudgetStore) -> Self {
        store.restore_into(&mut self.rate_limiter);
        self.budget_store = Some(store);
        self
    }

    /// 获取一个限流令牌并把 `(day, used)` 写回预算文件。
    async fn acquire_token(&mut self) -> Result<(), ApiError> {
        self.rate_limiter
            .acquire()
            .await
            .map_err(|err| ApiError::RateLimited(err.to_string()))?;
        if let Some(store) = &self.budget_store {
            store.persist(&self.rate_limiter);
        }
        Ok(())
    }

    /// 由 Cookie 头串构造。
    ///
    /// # Errors
    /// 同 [`QfClient::new`]。
    pub fn from_cookie_str(cookie_text: &str) -> Result<Self, ApiError> {
        let map = parse_cookie_kv(cookie_text);
        Self::new(&map)
    }

    async fn send(
        &mut self,
        method: &str,
        path: &str,
        mut headers: Vec<(String, String)>,
        body: Option<String>,
    ) -> Result<Value, ApiError> {
        headers.push(("cookie".to_owned(), self.cookies.clone()));
        let request = WireRequest {
            method: method.to_owned(),
            url: format!("{}{path}", self.base_url),
            headers,
            body: body.map(String::into_bytes),
            timeout: Some(REQUEST_TIMEOUT),
        };
        self.acquire_token().await?;
        let response = self
            .http
            .execute(&request)
            .await
            .map_err(|err| ApiError::Transport(err.to_string()))?;
        if matches!(response.status, 461 | 471) {
            return Err(crate::api::pc::risk_verify_error(
                response.status,
                &response,
            ));
        }
        serde_json::from_slice(&response.body).map_err(|err| ApiError::BadResponse(err.to_string()))
    }

    /// §3.9 `get_all_categories`：GET `/api/draco/distributor-square/distributors-tags`。
    ///
    /// 返回 `data.distributor_tag_map.distribution_category` 数组。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_all_categories(&mut self) -> Result<Vec<Value>, ApiError> {
        let path = "/api/draco/distributor-square/distributors-tags?types=content_category,distribution_category,user_design_tag,content_tag";
        let response = self.send("GET", path, list_headers(), None).await?;
        Ok(
            response["data"]["distributor_tag_map"]["distribution_category"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        )
    }

    /// §3.9 `get_user_by_page`：POST `/api/draco/distributor-square/distributors`
    /// （列表头：**无 content-type**）。
    ///
    /// # Errors
    /// 选择串非法或见 [`ApiError`]。
    pub async fn get_user_by_page(
        &mut self,
        choice: &str,
        distribution_category: &[Value],
        page: i64,
    ) -> Result<(Vec<Value>, f64), ApiError> {
        let data =
            generate_qianfan_data(choice, distribution_category, page).map_err(ApiError::Api)?;
        let body = ensure_ascii_json(&data);
        let response = self
            .send(
                "POST",
                "/api/draco/distributor-square/distributors",
                list_headers(),
                Some(body),
            )
            .await?;
        let total = response["data"]["total"].as_f64().unwrap_or(0.0);
        let users = response["data"]["list"]
            .as_array()
            .cloned()
            .ok_or_else(|| ApiError::Api("distributors 缺少 data.list".to_owned()))?;
        Ok((users, total))
    }

    /// §3.9 `get_some_user`：分页聚合（与蒲公英同规则）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_some_user(
        &mut self,
        choice: &str,
        distribution_category: &[Value],
        num: usize,
    ) -> Result<Vec<Value>, ApiError> {
        let mut users: Vec<Value> = Vec::new();
        let mut page = 1i64;
        while users.len() < num {
            let (batch, total) = self
                .get_user_by_page(choice, distribution_category, page)
                .await?;
            users.extend(batch);
            page += 1;
            #[expect(clippy::cast_precision_loss, reason = "页码远小于 2^53")]
            if (page as f64) > total / 20.0 + 1.0 {
                break;
            }
        }
        if users.len() > num {
            users.truncate(num);
        }
        Ok(users)
    }

    /// §3.9 `get_user_detail`：POST `…/distributor/detail/overview/v2`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_detail(&mut self, user_id: &str) -> Result<Value, ApiError> {
        let body = ensure_ascii_json(&json!({"buyer_id": user_id, "date_type": 2}));
        self.send(
            "POST",
            "/api/draco/distributor-square/distributor/detail/overview/v2",
            detail_headers(user_id),
            Some(body),
        )
        .await
    }

    fn cooperation_body(user_id: &str) -> String {
        ensure_ascii_json(&json!({
            "buyer_id": user_id,
            "first_live_category": "",
            "second_live_category": "",
            "date_type": 2,
            "page": 1,
            "size": 10
        }))
    }

    /// §3.9 `get_user_cooperation`：POST `…/cooperative/category/v2`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_cooperation(&mut self, user_id: &str) -> Result<Value, ApiError> {
        self.send(
            "POST",
            "/api/draco/distributor-square/distributor/cooperative/category/v2",
            detail_headers(user_id),
            Some(Self::cooperation_body(user_id)),
        )
        .await
    }

    /// §3.9 `get_user_shop`：POST `…/cooperative/shop/v2`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_shop(&mut self, user_id: &str) -> Result<Value, ApiError> {
        self.send(
            "POST",
            "/api/draco/distributor-square/distributor/cooperative/shop/v2",
            detail_headers(user_id),
            Some(Self::cooperation_body(user_id)),
        )
        .await
    }

    /// §3.9 `get_user_item`：POST `…/cooperative/item/v2`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_item(&mut self, user_id: &str) -> Result<Value, ApiError> {
        self.send(
            "POST",
            "/api/draco/distributor-square/distributor/cooperative/item/v2",
            detail_headers(user_id),
            Some(Self::cooperation_body(user_id)),
        )
        .await
    }

    /// §3.9 `get_user_fans`：GET `…/distribuitor/detail/fans`（拼写原样保留）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_fans(&mut self, user_id: &str) -> Result<Value, ApiError> {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        serializer.append_pair("distributor_id", user_id);
        serializer.append_pair("date_type", "2");
        let path = format!(
            "/api/draco/distributor-square/distribuitor/detail/fans?{}",
            serializer.finish()
        );
        self.send("GET", &path, detail_headers(user_id), None).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn categories() -> Vec<Value> {
        vec![
            json!({"first_category": "美妆", "second_category": ["护肤", "彩妆"]}),
            json!({"first_category": "服饰", "second_category": ["男装"]}),
        ]
    }

    #[test]
    fn qianfan_data_all_categories() {
        let data = generate_qianfan_data("-1", &categories(), 3).expect("生成");
        let keys: Vec<&str> = data
            .as_object()
            .expect("对象")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            ["buyer_activity", "live_plan_range", "seed", "page", "limit"]
        );
        assert_eq!(data["page"], 3);
        assert_eq!(data["limit"], 20);
        let seed = data["seed"].as_i64().expect("seed");
        assert!((1000..=9999).contains(&seed), "seed 范围: {seed}");
    }

    #[test]
    fn qianfan_data_with_choice() {
        let data = generate_qianfan_data("0(1)-1", &categories(), 1).expect("生成");
        let keys: Vec<&str> = data
            .as_object()
            .expect("对象")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "buyer_activity",
                "live_plan_range",
                "live_first_category",
                "live_second_category",
                "seed",
                "page",
                "limit"
            ]
        );
        assert_eq!(data["live_first_category"], json!(["美妆", "服饰"]));
        assert_eq!(data["live_second_category"], json!(["彩妆", "男装"]));
        // 一级整体：并入其全部二级
        let data = generate_qianfan_data("0", &categories(), 1).expect("生成");
        assert_eq!(data["live_first_category"], json!(["美妆"]));
        assert_eq!(data["live_second_category"], json!(["护肤", "彩妆"]));
        assert!(generate_qianfan_data("9", &categories(), 1).is_err());
    }

    #[test]
    fn budget_store_restores_limiter_usage() {
        let dir = std::env::temp_dir().join(format!("xhsctl-qf-budget-{}", uuid::Uuid::new_v4()));
        let store = BudgetStore::new(dir.join("budget.json"));
        store
            .save(&crate::store::BudgetState {
                day: 20_000,
                used: 9,
            })
            .expect("写入预算");
        let cookies = IndexMap::from([("a1".to_owned(), "a".to_owned())]);
        let client = QfClient::new(&cookies)
            .expect("客户端")
            .with_budget_store(store);
        assert_eq!(client.rate_limiter.usage(), (20_000, 9));
        assert_eq!(client.rate_limiter.remaining_today(), 791);
    }

    #[test]
    fn qianfan_headers_templates() {
        let list = list_headers();
        let names: Vec<&str> = list.iter().map(|(key, _)| key.as_str()).collect();
        assert!(!names.contains(&"content-type"), "列表头无 content-type");
        assert!(!names.contains(&"origin"));
        assert_eq!(names.last().copied(), Some("x-b3-traceid"));
        assert_eq!(list.last().map(|(_, value)| value.len()), Some(16));

        let detail = detail_headers("u1");
        let names: Vec<&str> = detail.iter().map(|(key, _)| key.as_str()).collect();
        assert!(names.contains(&"content-type"));
        assert!(names.contains(&"origin"));
        let referer = detail
            .iter()
            .find(|(key, _)| key == "referer")
            .map(|(_, value)| value.clone())
            .expect("referer");
        assert!(referer.ends_with("/live-blogger-info/u1"), "{referer}");
    }
}
