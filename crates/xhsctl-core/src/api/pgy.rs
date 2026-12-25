//! 蒲公英（pgy）：`PuGongYingAPI` 的 Rust 版（`docs/spec/09-api-pgy-qf.md` §3.2–3.7）。
//!
//! 要点：
//! - 请求体 JSON 用 **ensure_ascii 风格**（非 ASCII 转 `\uXXXX`），与 PC 模块不同；
//! - 签名只产出 `x-s`/`x-t`（`generate_xs` 轻量路径：`b1=''`、`dsl_pair=''`，无 `x-s-common`）；
//! - 签名 `api` **不含 query**（GET 的 query 另行拼接、不参与签名）；
//! - `content-type` GET 也带；不发送 `authority`（HTTP/2 由客户端填 :authority）。

use std::borrow::Cow;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use crate::api::ApiError;
use crate::http::client::{REQUEST_TIMEOUT, WireClient, WireRequest};
use crate::http::cookies::{cookie_header, parse_cookie_kv};
use crate::policy::{RateLimitConfig, RateLimiter};
use crate::session::{PcDeviceProfile, PcDeviceProfileInput};
use crate::sign::ids::generate_x_b3_traceid;
use crate::sign::mns::{DsSig, Keystreams};
use crate::sign::xs::{Body, SignFullInput, SignProfile, sign_full};
use crate::store::BudgetStore;

/// 蒲公英基址。
pub const PGY_BASE: &str = "https://pgy.xiaohongshu.com";
/// 蒲公英业务头模板的 `user-agent`（Edge/122）。
pub const PGY_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36 Edg/122.0.0.0";
/// 蒲公英业务头模板的 `sec-ch-ua`。
pub const PGY_SEC_CH_UA: &str =
    "\"Chromium\";v=\"122\", \"Not(A:Brand\";v=\"24\", \"Microsoft Edge\";v=\"122\"";
/// 蒲公英业务头模板的 `accept-language`。
pub const PGY_ACCEPT_LANGUAGE: &str = "zh-CN,zh;q=0.9,en;q=0.8,en-GB;q=0.7,en-US;q=0.6";
/// 不签名的 `user/info` 引导请求的 UA（Chrome/152）。
pub const PC_CURRENT_BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/152.0.0.0 Safari/537.36";
/// 引导头 `referer`。
pub const PGY_USER_INFO_REFERER: &str =
    "https://pgy.xiaohongshu.com/role-introduce?needLogout=needLogout";

/// 把 JSON 值紧凑序列化并转义非 ASCII（模拟 Python `json.dumps(..., separators=(',', ':'))`
/// 的 `ensure_ascii=True` 默认行为：非 BMP 字符输出 UTF-16 代理对）。
#[must_use]
pub fn ensure_ascii_json(value: &Value) -> String {
    let text = serde_json::to_string(value).unwrap_or_default();
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            let mut units = [0u16; 2];
            for unit in ch.encode_utf16(&mut units) {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    out
}

/// 随机 16 字节（traceid 等）。
fn random16() -> [u8; 16] {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
    bytes
}

fn random32() -> u32 {
    let mut bytes = [0u8; 4];
    getrandom::fill(&mut bytes).unwrap_or_else(|err| panic!("系统熵源失败: {err}"));
    u32::from_le_bytes(bytes)
}

fn trace_id() -> String {
    generate_x_b3_traceid(&random16())
}

fn encode_query(pairs: &[(&str, &str)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

/// 一个蒲公英类目（一级名 + 二级名列表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgyCategory {
    /// 一级类目名（`taxonomy1Tag`）。
    pub name: String,
    /// 二级类目名列表（`taxonomy2Tags`）。
    pub children: Vec<String>,
}

/// 解析类目选择串（纯函数，替代上游交互 `choose_categories` 的 `input()`）。
///
/// - `"-1"` → `Ok(None)`（全部类目）；
/// - `"1-2-4"` → 三个一级类目名；
/// - `"1(1,3,4)-2"` → 第 1 个一级下的第 1/3/4 个二级名 + 第 2 个一级名。
///
/// # Errors
/// 下标越界或格式非法。
pub fn parse_choice(
    choice: &str,
    categories: &[PgyCategory],
) -> Result<Option<Vec<String>>, String> {
    if choice == "-1" {
        return Ok(None);
    }
    let mut out = Vec::new();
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
        let category = categories
            .get(index)
            .ok_or_else(|| format!("一级类目下标越界: {index}"))?;
        match inner {
            Some(inner) => {
                for second in inner.split(',') {
                    let second_index: usize = second
                        .trim()
                        .parse()
                        .map_err(|_| format!("非法二级下标: {second}"))?;
                    let name = category
                        .children
                        .get(second_index)
                        .ok_or_else(|| format!("二级类目下标越界: {second_index}"))?;
                    out.push(name.clone());
                }
            }
            None => out.push(category.name.clone()),
        }
    }
    Ok(Some(out))
}

/// 蒲公英客户端（复用同一签名会话：`profile` 的 MNS 序号连续递增）。
pub struct PgyClient {
    /// 设备档案（Cookie 视图 / 签名上下文）。
    pub profile: PcDeviceProfile,
    http: WireClient,
    base_url: String,
    /// 限流器（默认 1 rps / 突发 3 / 日预算 800）。
    pub rate_limiter: RateLimiter,
    /// 日预算持久化（`None` 表示不落盘）。
    pub budget_store: Option<BudgetStore>,
}

impl PgyClient {
    /// 由 Cookie 映射构造。
    ///
    /// # Errors
    /// 传输层构造或档案构造失败。
    pub fn new(cookies: &IndexMap<String, String>) -> Result<Self, ApiError> {
        let profile = PcDeviceProfile::new(&PcDeviceProfileInput {
            cookies: cookie_header(cookies),
            ..PcDeviceProfileInput::default()
        })?;
        let http =
            WireClient::new("chrome146").map_err(|err| ApiError::Transport(err.to_string()))?;
        Ok(Self {
            profile,
            http,
            base_url: PGY_BASE.to_owned(),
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

    /// 覆盖站点基址（测试 mock 用；默认 [`PGY_BASE`]）。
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
    /// 同 [`PgyClient::new`]。
    pub fn from_cookie_str(cookie_text: &str) -> Result<Self, ApiError> {
        let map = parse_cookie_kv(cookie_text);
        Self::new(&map)
    }

    /// 同步最新 Cookie（只增改）。
    pub fn update_cookies(&mut self, cookies: &IndexMap<String, String>) {
        self.profile.update_cookies(&cookie_header(cookies));
    }

    /// 当前 Cookie 映射。
    #[must_use]
    pub fn cookie_map(&self) -> &IndexMap<String, String> {
        &self.profile.cookie_map
    }

    /// 组装签名头（`generate_pugongying_headers`）：`x-s` 只签 `x-s`/`x-t`，无 `x-s-common`。
    fn signed_headers(&mut self, api: &str, data: &str) -> Result<Vec<(String, String)>, ApiError> {
        let a1 = self
            .profile
            .cookie_map
            .get("a1")
            .filter(|value| !value.is_empty())
            .cloned()
            .ok_or_else(|| ApiError::Api("cookie 须含 a1".to_owned()))?;
        let cookie_str = cookie_header(&self.profile.cookie_map);
        let context = self
            .profile
            .next_sign_context(api, None, None, None, None)?;
        let body = if data.is_empty() {
            Body::None
        } else {
            Body::Raw(data)
        };
        let output = sign_full(&SignFullInput {
            api,
            body,
            a1: &a1,
            loadts: u64::try_from(context.loadts).unwrap_or(0),
            now: u64::try_from(context.now).unwrap_or(0),
            xt: None,
            version: context.version,
            seq: u32::try_from(context.seq).unwrap_or(0),
            env_const: context.env_const,
            env_fp_tail: context.env_fp_tail,
            tier: context.tier,
            device_tag: crate::session::PC_DSN_STATIC,
            ds_sig: DsSig::Static,
            b1: None,
            dsl_pair: "",
            keystreams: Keystreams::embedded(),
            sign_count: 0,
            b1b1: None,
            web_ssk: None,
            ssk_random: random32(),
            profile: SignProfile {
                sign_version: &context.release.sign_version,
                app_id: &context.release.app_id,
                platform: &context.release.platform,
                web_build: context.web_build.as_ref(),
            },
        })
        .map_err(|err| ApiError::Api(format!("JS X-s 生成失败: {err}")))?;
        let x_b3 = trace_id();
        // 键顺序即发送顺序（与上游模板一致；不发送 authority）
        let pairs: [(&str, Cow<'_, str>); 19] = [
            ("accept", Cow::Borrowed("application/json, text/plain, */*")),
            ("accept-language", Cow::Borrowed(PGY_ACCEPT_LANGUAGE)),
            ("authorization", Cow::Borrowed("")),
            ("cache-control", Cow::Borrowed("no-cache")),
            (
                "content-type",
                Cow::Borrowed("application/json;charset=UTF-8"),
            ),
            ("origin", Cow::Borrowed("https://pgy.xiaohongshu.com")),
            ("pragma", Cow::Borrowed("no-cache")),
            (
                "referer",
                Cow::Borrowed("https://pgy.xiaohongshu.com/solar/pre-trade/kol"),
            ),
            ("sec-ch-ua", Cow::Borrowed(PGY_SEC_CH_UA)),
            ("sec-ch-ua-mobile", Cow::Borrowed("?0")),
            ("sec-ch-ua-platform", Cow::Borrowed("\"Windows\"")),
            ("sec-fetch-dest", Cow::Borrowed("empty")),
            ("sec-fetch-mode", Cow::Borrowed("cors")),
            ("sec-fetch-site", Cow::Borrowed("same-origin")),
            ("user-agent", Cow::Borrowed(PGY_UA)),
            ("x-b3-traceid", Cow::Owned(x_b3)),
            ("x-s", Cow::Owned(output.xs)),
            ("x-t", Cow::Owned(output.xt)),
            ("cookie", Cow::Owned(cookie_str)),
        ];
        Ok(pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.into_owned()))
            .collect())
    }

    async fn send(
        &mut self,
        method: &str,
        path: &str,
        headers: Vec<(String, String)>,
        body: Option<String>,
    ) -> Result<Value, ApiError> {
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

    /// §3.3 `get_all_categories`：GET `/api/solar/cooperator/content/tag_tree`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_all_categories(&mut self) -> Result<Value, ApiError> {
        let api = "/api/solar/cooperator/content/tag_tree";
        let headers = self.signed_headers(api, "")?;
        self.send("GET", api, headers, None).await
    }

    /// 解析 `tag_tree` 响应为类目列表（`taxonomy1Tag` / `taxonomy2Tags`）。
    #[must_use]
    pub fn categories_from_response(response: &Value) -> Vec<PgyCategory> {
        let list = response["data"]
            .as_array()
            .cloned()
            .or_else(|| response["data"]["list"].as_array().cloned())
            .unwrap_or_default();
        list.iter()
            .map(|item| PgyCategory {
                name: item["taxonomy1Tag"].as_str().unwrap_or_default().to_owned(),
                children: item["taxonomy2Tags"]
                    .as_array()
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(|value| value.as_str().map(ToOwned::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
            })
            .collect()
    }

    /// §3.5 `get_track`：POST `/api/solar/cooperator/blogger/track`（body 参与签名）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_track(&mut self, data: &Value) -> Result<Value, ApiError> {
        let api = "/api/solar/cooperator/blogger/track";
        let body = ensure_ascii_json(data);
        let headers = self.signed_headers(api, &body)?;
        self.send("POST", api, headers, Some(body)).await
    }

    /// 组装博主列表请求体（键顺序逐字对应 §3.5 表）。
    #[must_use]
    pub fn blogger_body(page: i64, brand_user_id: &str, content_tag: Option<&Value>) -> Value {
        let mut map = Map::new();
        map.insert("searchType".to_owned(), json!(1));
        map.insert("column".to_owned(), json!("comprehensiverank"));
        map.insert("sort".to_owned(), json!("desc"));
        map.insert("pageNum".to_owned(), json!(page));
        map.insert("pageSize".to_owned(), json!(20));
        map.insert("brandUserId".to_owned(), json!(brand_user_id));
        map.insert("personalTags".to_owned(), json!([]));
        map.insert("featureTags".to_owned(), json!([]));
        map.insert("estimatePicReadPrice".to_owned(), json!([]));
        map.insert("estimateVideoReadPrice".to_owned(), json!([]));
        map.insert("fansNumberLower".to_owned(), Value::Null);
        map.insert("fansNumberUpper".to_owned(), Value::Null);
        map.insert("noteType".to_owned(), json!(0));
        map.insert("gender".to_owned(), Value::Null);
        map.insert("location".to_owned(), Value::Null);
        map.insert("tradeType".to_owned(), json!("不限"));
        map.insert("fansAge".to_owned(), json!(0));
        map.insert("fansGender".to_owned(), json!(0));
        map.insert("fansNumUp".to_owned(), json!(0));
        map.insert("cpc".to_owned(), json!(false));
        map.insert("excludeLowActive".to_owned(), json!(false));
        map.insert("newHighQuality".to_owned(), json!(0));
        map.insert("efficiencyValid".to_owned(), json!(0));
        map.insert("clothingIndustry".to_owned(), json!(0));
        map.insert("firstIndustry".to_owned(), json!(""));
        map.insert("secondIndustry".to_owned(), json!(""));
        map.insert("activityCodes".to_owned(), json!([]));
        if let Some(tag) = content_tag {
            map.insert("contentTag".to_owned(), tag.clone());
        }
        Value::Object(map)
    }

    /// §3.5 `get_user_by_page`：三步请求（`user/info` → `track` → `blogger/v2`）。
    ///
    /// # Errors
    /// 见 [`ApiError`]；响应缺 `data.userId` / `data.trackId` 时返回业务错误。
    pub async fn get_user_by_page(
        &mut self,
        page: i64,
        content_tag: Option<&Value>,
    ) -> Result<(Vec<Value>, f64), ApiError> {
        let self_info = self.get_self_info().await?;
        let brand_user_id = self_info["data"]["userId"]
            .as_str()
            .ok_or_else(|| ApiError::Api("user/info 缺少 data.userId".to_owned()))?
            .to_owned();
        let mut data = Self::blogger_body(page, &brand_user_id, content_tag);
        let track = self.get_track(&data).await?;
        let track_id = track["data"]["trackId"].clone();
        if track_id.is_null() {
            return Err(ApiError::Api("track 响应缺少 data.trackId".to_owned()));
        }
        data.as_object_mut()
            .expect("对象")
            .insert("trackId".to_owned(), track_id);
        let api = "/api/solar/cooperator/blogger/v2";
        let body = ensure_ascii_json(&data);
        let headers = self.signed_headers(api, &body)?;
        let response = self.send("POST", api, headers, Some(body)).await?;
        let data_obj = &response["data"];
        let total = data_obj["total"].as_f64().unwrap_or(0.0);
        let users = data_obj["kols"]
            .as_array()
            .cloned()
            .ok_or_else(|| ApiError::Api("blogger/v2 缺少 data.kols".to_owned()))?;
        Ok((users, total))
    }

    /// §3.5 `get_some_user`：分页聚合（`len < num` 循环；`page > total/20 + 1` 结束）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_some_user(
        &mut self,
        num: usize,
        content_tag: Option<&Value>,
    ) -> Result<Vec<Value>, ApiError> {
        let mut users: Vec<Value> = Vec::new();
        let mut page = 1i64;
        while users.len() < num {
            let (batch, total) = self.get_user_by_page(page, content_tag).await?;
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

    /// 带 query 的签名 GET（签名 api 不含 query）。
    async fn signed_get(&mut self, api: &str, query: &[(&str, &str)]) -> Result<Value, ApiError> {
        let headers = self.signed_headers(api, "")?;
        let path = if query.is_empty() {
            api.to_owned()
        } else {
            format!("{api}?{}", encode_query(query))
        };
        self.send("GET", &path, headers, None).await
    }

    /// §3.3 `get_user_detail`：GET `/api/solar/kol/dataV3/dataSummary?userId=&business=0`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_detail(&mut self, user_id: &str) -> Result<Value, ApiError> {
        self.signed_get(
            "/api/solar/kol/dataV3/dataSummary",
            &[("userId", user_id), ("business", "0")],
        )
        .await
    }

    /// §3.3 `get_user_fans_detail`：GET `/api/solar/kol/dataV3/fansSummary?userId=`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_fans_detail(&mut self, user_id: &str) -> Result<Value, ApiError> {
        self.signed_get("/api/solar/kol/dataV3/fansSummary", &[("userId", user_id)])
            .await
    }

    /// §3.3 `get_user_fans_history`：GET `/api/solar/kol/data/{user_id}/fans_overall_new_history`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_fans_history(&mut self, user_id: &str) -> Result<Value, ApiError> {
        let api = format!("/api/solar/kol/data/{user_id}/fans_overall_new_history");
        self.signed_get(&api, &[("dateType", "1"), ("increaseType", "1")])
            .await
    }

    /// §3.3 `get_user_notes_detail`：GET `/api/solar/kol/dataV3/notesRate`。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_user_notes_detail(&mut self, user_id: &str) -> Result<Value, ApiError> {
        self.signed_get(
            "/api/solar/kol/dataV3/notesRate",
            &[
                ("userId", user_id),
                ("business", "0"),
                ("noteType", "3"),
                ("dateType", "1"),
                ("advertiseSwitch", "1"),
            ],
        )
        .await
    }

    /// §3.3 `get_self_info`：**不签名**的引导请求（引导头）。
    ///
    /// # Errors
    /// 见 [`ApiError`]。
    pub async fn get_self_info(&mut self) -> Result<Value, ApiError> {
        let headers = vec![
            ("x-b3-traceid".to_owned(), trace_id()),
            ("referer".to_owned(), PGY_USER_INFO_REFERER.to_owned()),
            ("user-agent".to_owned(), PC_CURRENT_BROWSER_UA.to_owned()),
            (
                "accept".to_owned(),
                "application/json, text/plain, */*".to_owned(),
            ),
            ("cookie".to_owned(), cookie_header(&self.profile.cookie_map)),
        ];
        self.send("GET", "/api/solar/user/info", headers, None)
            .await
    }

    /// §3.6 `get_self_info_signed`：原样回放浏览器抓到的签名头（不做签名计算）。
    ///
    /// # Errors
    /// 四个抓包头任一缺失返回业务错误。
    pub async fn get_self_info_signed(
        &mut self,
        captured: &CapturedPgyHeaders,
    ) -> Result<Value, ApiError> {
        for (name, value) in [
            ("x-s", &captured.x_s),
            ("x-t", &captured.x_t),
            ("x-s-common", &captured.x_s_common),
            ("x-b3-traceid", &captured.x_b3_traceid),
        ] {
            if value.is_empty() {
                return Err(ApiError::Api(format!(
                    "captured_headers 缺少必要键: {name}"
                )));
            }
        }
        let referer = if captured.referer.is_empty() {
            PGY_USER_INFO_REFERER.to_owned()
        } else {
            captured.referer.clone()
        };
        let headers = vec![
            ("authorization".to_owned(), String::new()),
            ("referer".to_owned(), referer),
            ("x-t".to_owned(), captured.x_t.clone()),
            ("x-b3-traceid".to_owned(), captured.x_b3_traceid.clone()),
            ("x-s-common".to_owned(), captured.x_s_common.clone()),
            ("user-agent".to_owned(), PC_CURRENT_BROWSER_UA.to_owned()),
            (
                "accept".to_owned(),
                "application/json, text/plain, */*".to_owned(),
            ),
            ("x-s".to_owned(), captured.x_s.clone()),
            ("cookie".to_owned(), cookie_header(&self.profile.cookie_map)),
        ];
        self.send("GET", "/api/solar/user/info", headers, None)
            .await
    }

    /// §3.7 `send_invite`：POST `/api/solar/invite/initiate_invite`（签名不覆盖 body）。
    ///
    /// 写操作（发起蒲公英合作邀请）：按合规约定仅库内保留，CLI / MCP 不暴露。
    ///
    /// # Errors
    /// `user/info` 缺字段或见 [`ApiError`]。
    #[allow(dead_code, reason = "写门：仅库内保留，CLI / MCP 不暴露")]
    pub(crate) async fn send_invite(
        &mut self,
        user_id: &str,
        product_name: &str,
        time: (&Value, &Value),
        invite_content: &str,
        contact_info: &str,
    ) -> Result<Value, ApiError> {
        let self_info = self.get_self_info().await?;
        let brand_id = self_info["data"]["userId"]
            .as_str()
            .ok_or_else(|| ApiError::Api("user/info 缺少 data.userId".to_owned()))?
            .to_owned();
        let brand_name = self_info["data"]["nickName"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut map = Map::new();
        map.insert("kolId".to_owned(), json!(user_id));
        map.insert("cooperateBrandId".to_owned(), json!(brand_id));
        map.insert("cooperateBrandName".to_owned(), json!(brand_name));
        map.insert("inviteType".to_owned(), json!(1));
        map.insert("productName".to_owned(), json!(product_name));
        map.insert("expectedPublishTimeStart".to_owned(), time.0.clone());
        map.insert("expectedPublishTimeEnd".to_owned(), time.1.clone());
        map.insert("inviteContent".to_owned(), json!(invite_content));
        map.insert("contactInfo".to_owned(), json!(contact_info));
        map.insert("contactType".to_owned(), json!(1));
        map.insert("brandUserId".to_owned(), json!(brand_id));
        let body = ensure_ascii_json(&Value::Object(map));
        let api = "/api/solar/invite/initiate_invite";
        // 注意：上游 `_signed_headers(cookies, api)` 未传 data，签名用 data=''
        let headers = self.signed_headers(api, "")?;
        self.send("POST", api, headers, Some(body)).await
    }
}

/// 浏览器抓包得到的蒲公英签名头（`get_self_info_signed` 回放用）。
#[derive(Debug, Clone, Default)]
pub struct CapturedPgyHeaders {
    /// `x-s`。
    pub x_s: String,
    /// `x-t`。
    pub x_t: String,
    /// `x-s-common`。
    pub x_s_common: String,
    /// `x-b3-traceid`。
    pub x_b3_traceid: String,
    /// `referer`（缺省用 `role-introduce` 页）。
    pub referer: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_ascii_escapes_non_ascii() {
        let value = json!({"tradeType": "不限", "n": 1});
        assert_eq!(
            ensure_ascii_json(&value),
            r#"{"tradeType":"\u4e0d\u9650","n":1}"#
        );
        // 非 BMP 字符输出 UTF-16 代理对
        let emoji = json!({"e": "😀"});
        assert_eq!(ensure_ascii_json(&emoji), r#"{"e":"\ud83d\ude00"}"#);
        assert_eq!(ensure_ascii_json(&json!({"a": 1})), r#"{"a":1}"#);
    }

    #[test]
    fn choice_parsing() {
        let categories = vec![
            PgyCategory {
                name: "美妆".to_owned(),
                children: vec!["护肤".to_owned(), "彩妆".to_owned(), "香水".to_owned()],
            },
            PgyCategory {
                name: "服饰".to_owned(),
                children: vec!["男装".to_owned()],
            },
        ];
        assert_eq!(parse_choice("-1", &categories), Ok(None));
        assert_eq!(
            parse_choice("0-1", &categories),
            Ok(Some(vec!["美妆".to_owned(), "服饰".to_owned()]))
        );
        assert_eq!(
            parse_choice("0(0,2)-1", &categories),
            Ok(Some(vec![
                "护肤".to_owned(),
                "香水".to_owned(),
                "服饰".to_owned()
            ]))
        );
        assert!(parse_choice("9", &categories).is_err(), "越界报错");
        assert!(parse_choice("0(9)", &categories).is_err());
        assert!(parse_choice("x", &categories).is_err());
    }

    #[test]
    fn blogger_body_key_order() {
        let body = PgyClient::blogger_body(2, "brand-1", None);
        let keys: Vec<&str> = body
            .as_object()
            .expect("对象")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys.first().copied(), Some("searchType"));
        assert_eq!(keys.last().copied(), Some("activityCodes"));
        assert_eq!(keys.len(), 27);
        assert_eq!(body["tradeType"], "不限");
        assert_eq!(body["fansNumberLower"], Value::Null);
        assert_eq!(body["pageNum"], 2);
        assert_eq!(body["brandUserId"], "brand-1");
        assert!(body.get("contentTag").is_none());
        let with_tag = PgyClient::blogger_body(1, "b", Some(&json!(["t1"])));
        let keys2: Vec<&str> = with_tag
            .as_object()
            .expect("对象")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys2.last().copied(), Some("contentTag"));
    }

    #[test]
    fn categories_from_response() {
        let response =
            json!({"data": [{"taxonomy1Tag": "美妆", "taxonomy2Tags": ["护肤", "彩妆"]}]});
        let categories = PgyClient::categories_from_response(&response);
        assert_eq!(categories.len(), 1);
        assert_eq!(categories[0].name, "美妆");
        assert_eq!(
            categories[0].children,
            vec!["护肤".to_owned(), "彩妆".to_owned()]
        );
        // 也接受 data.list 形态
        let alt = json!({"data": {"list": [{"taxonomy1Tag": "x", "taxonomy2Tags": []}]}});
        assert_eq!(PgyClient::categories_from_response(&alt).len(), 1);
    }

    #[tokio::test]
    async fn missing_a1_is_rejected() {
        let cookies = IndexMap::from([("web_session".to_owned(), "s".to_owned())]);
        let mut client = PgyClient::new(&cookies).expect("客户端");
        let error = client.signed_headers("/api/x", "").expect_err("缺 a1");
        assert!(error.to_string().contains("a1"), "{error}");
    }

    #[test]
    fn budget_store_restores_limiter_usage() {
        let dir = std::env::temp_dir().join(format!("xhsctl-pgy-budget-{}", uuid::Uuid::new_v4()));
        let store = BudgetStore::new(dir.join("budget.json"));
        store
            .save(&crate::store::BudgetState {
                day: 20_000,
                used: 7,
            })
            .expect("写入预算");
        let cookies = IndexMap::from([("a1".to_owned(), "a".to_owned())]);
        let client = PgyClient::new(&cookies)
            .expect("客户端")
            .with_budget_store(store);
        assert_eq!(client.rate_limiter.usage(), (20_000, 7));
        assert_eq!(client.rate_limiter.remaining_today(), 793);
    }
}
