//! 浏览、搜索、笔记/用户查询、发现频道、短链解析与蒲公英/千帆只读接口。

use std::path::Path;

use serde_json::{Value, json};

use xhsctl_core::api::{
    ApiError, ApiResult, Collected, MAX_ITEMS_LIMIT, PcApi, PgyClient, QfClient, SearchNoteParams,
    TrendingQueriesParams, extract_first_url, is_short_link, parse_note_url, resolve_short_link,
};
use xhsctl_core::db::Db;
use xhsctl_core::error::CtlError;
use xhsctl_core::model::{
    normalize_note_detail, normalize_note_rows, note_item_id, note_item_title, note_item_user,
    note_item_xsec_token,
};
use xhsctl_core::store::{BudgetStore, IndexEntry, IndexStore, SessionStore};

use super::args::{DiscoverAction, PgyAction, QfAction};
use super::auth::{
    api_err, check_risk_guard, ensure_success, load_api, risk_rate_halved, store_err,
    test_endpoints_override,
};

pub(crate) struct SearchRequest {
    pub(crate) query: String,
    pub(crate) page: i64,
    pub(crate) sort: i64,
    pub(crate) note_type: i64,
    pub(crate) note_time: i64,
    pub(crate) note_range: i64,
    pub(crate) pos_distance: i64,
    pub(crate) geo: Option<Value>,
    pub(crate) limit: Option<usize>,
    pub(crate) users: bool,
}

pub(crate) async fn cmd_search(req: SearchRequest) -> Result<(Value, Value), CtlError> {
    let SearchRequest {
        query,
        page,
        sort,
        note_type,
        note_time,
        note_range,
        pos_distance,
        geo,
        limit,
        users,
    } = req;
    let mut api = load_api()?;
    if users {
        if let Some(limit) = limit {
            let limit = limit.clamp(1, MAX_ITEMS_LIMIT);
            let collected = api.search_some_user(&query, limit).await.map_err(api_err)?;
            ensure_collected(&collected)?;
            let count = collected.items.len();
            return Ok((
                json!({"items": collected.items}),
                json!({"count": count, "limit": limit, "truncated": collected.truncated}),
            ));
        }
        let result = api.search_user(&query, page).await.map_err(api_err)?;
        ensure_success(&result)?;
        let items = result
            .data()
            .get("users")
            .or_else(|| result.data().get("user_info_dtos"))
            .cloned()
            .unwrap_or_else(|| json!([]));
        let has_more = result
            .data()
            .get("has_more")
            .cloned()
            .unwrap_or(json!(false));
        let count = items.as_array().map_or(0, Vec::len);
        return Ok((
            json!({"items": items}),
            json!({"count": count, "has_more": has_more, "page": page}),
        ));
    }
    let params = SearchNoteParams {
        query: &query,
        page,
        sort_type_choice: sort,
        note_type,
        note_time,
        note_range,
        pos_distance,
        geo: geo.as_ref(),
        search_id: None,
    };
    if let Some(limit) = limit {
        let limit = limit.clamp(1, MAX_ITEMS_LIMIT);
        let collected = api
            .search_some_note(&params, limit)
            .await
            .map_err(api_err)?;
        ensure_collected(&collected)?;
        let items = collected.items;
        save_recent_index(&items, "pc_search");
        let rows = normalize_note_rows(&items, "pc_search");
        let count = items.len();
        return Ok((
            json!({"items": items, "rows": rows}),
            json!({"count": count, "limit": limit, "truncated": collected.truncated}),
        ));
    }
    let result = api.search_note(&params).await.map_err(api_err)?;
    ensure_success(&result)?;
    let items = result
        .data()
        .get("items")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let has_more = result
        .data()
        .get("has_more")
        .cloned()
        .unwrap_or(json!(false));
    let rows = items
        .as_array()
        .map(|array| normalize_note_rows(array, "pc_search"))
        .unwrap_or_default();
    if let Some(array) = items.as_array() {
        save_recent_index(array, "pc_search");
    }
    let count = items.as_array().map_or(0, Vec::len);
    Ok((
        json!({"items": items, "rows": rows}),
        json!({"count": count, "has_more": has_more, "page": page}),
    ))
}

/// 补全 `xsec_token`：本地已追踪 / 最近列表索引有记录时直接复用，否则抓笔记页 HTML 解析
/// （遇到风控仍直接返回错误）。返回 `(token, source)`。
pub(crate) async fn ensure_note_token(
    api: &mut PcApi,
    note_id: &str,
    token: String,
    source: String,
) -> Result<(String, String), CtlError> {
    if !token.is_empty() {
        return Ok((token, source));
    }
    // 先查本地已追踪 / 最近列表索引里的 token（新版笔记页不带 token 看不到内容）
    if let Some((cached, cached_source)) = XsecTokenCache::new().token_with_source(note_id) {
        let source = if cached_source.is_empty() {
            source
        } else {
            cached_source
        };
        return Ok((cached, source));
    }
    api.resolve_note_token_from_html(note_id)
        .await
        .map_err(api_err)
}

pub(crate) async fn cmd_note(
    url: &str,
    comments: bool,
    limit: Option<usize>,
    xsec_token: Option<&str>,
    xsec_source: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let (note_id, token, source) = resolve_note_ref(url, xsec_token, xsec_source).await?;
    let mut api = load_api()?;
    let (xsec_token, xsec_source) = ensure_note_token(&mut api, &note_id, token, source).await?;
    if comments {
        let max_items = limit.unwrap_or(100).clamp(1, MAX_ITEMS_LIMIT);
        api.aggregate_limits.max_items = max_items;
        let collected = api
            .get_note_all_comment(&note_id, &xsec_token)
            .await
            .map_err(api_err)?;
        ensure_collected(&collected)?;
        let count = collected.items.len();
        return Ok((
            json!({"items": collected.items}),
            json!({"count": count, "limit": max_items, "truncated": collected.truncated}),
        ));
    }
    let mut data = ensure_data(api.get_note_info(&note_id, &xsec_token, &xsec_source).await)?;
    let summary = normalize_note_detail(&data, &xsec_source);
    if let Some(map) = data.as_object_mut() {
        map.insert("summary".to_owned(), summary);
    }
    Ok((data, json!({})))
}

pub(crate) async fn cmd_user(
    url: &str,
    notes: bool,
    likes: bool,
    collects: bool,
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    let extracted = extract_first_url(url);
    let url = if extracted.is_empty() {
        url
    } else {
        extracted.as_str()
    };
    let modes = usize::from(notes) + usize::from(likes) + usize::from(collects);
    if modes > 1 {
        return Err(CtlError::usage("--notes / --likes / --collects 只能选一个"));
    }
    let profile_url = if url == "me" || url == "@me" {
        let Some(saved) = SessionStore::default_location().load().map_err(store_err)? else {
            return Err(CtlError::not_logged_in("尚未登录：本地没有会话")
                .with_hint("运行 xhsctl login 扫码登录"));
        };
        if saved.user_id.is_empty() {
            return Err(CtlError::failure("会话缺少 user_id，请重新登录"));
        }
        format!("https://www.xiaohongshu.com/user/profile/{}", saved.user_id)
    } else {
        let (parsed, _) = parse_note_url(url);
        if !parsed.is_empty() {
            url.to_owned()
        } else if !url.contains('/') && !url.contains('?') && !url.contains(':') {
            format!("https://www.xiaohongshu.com/user/profile/{}", url.trim())
        } else {
            return Err(CtlError::usage(
                "无法从链接解析 user_id（可传主页链接、user_id 或 me）",
            ));
        }
    };
    let (user_id, _xsec_token) = parse_note_url(&profile_url);
    if user_id.is_empty() {
        return Err(CtlError::usage("无法从链接解析 user_id"));
    }
    let mut api = load_api()?;
    let info = api.get_user_info(&user_id).await.map_err(api_err)?;
    ensure_success(&info)?;
    let max_items = limit.unwrap_or(100).clamp(1, MAX_ITEMS_LIMIT);
    api.aggregate_limits.max_items = max_items;
    let (kind, collected, index_source) = if notes {
        (
            "notes",
            api.get_user_all_notes(&profile_url)
                .await
                .map_err(api_err)?,
            "pc_search",
        )
    } else if likes {
        (
            "likes",
            api.get_user_all_like_note_info(&profile_url)
                .await
                .map_err(api_err)?,
            "pc_user",
        )
    } else if collects {
        (
            "collects",
            api.get_user_all_collect_note_info(&profile_url)
                .await
                .map_err(api_err)?,
            "pc_search",
        )
    } else {
        return Ok((info.data().clone(), json!({})));
    };
    ensure_collected(&collected)?;
    save_recent_index(&collected.items, index_source);
    let rows = normalize_note_rows(&collected.items, index_source);
    let count = collected.items.len();
    Ok((
        json!({"kind": kind, "info": info.data(), "items": collected.items, "rows": rows}),
        json!({"count": count, "limit": max_items, "truncated": collected.truncated}),
    ))
}

/// 频道别名 → 频道名（常见热榜频道与参考仓库保持一致）。
pub(crate) fn normalize_feed_category(category: &str) -> String {
    match category.trim() {
        "fashion" => "homefeed.fashion_v3".to_owned(),
        "food" => "homefeed.food_v3".to_owned(),
        "cosmetics" => "homefeed.cosmetics_v3".to_owned(),
        "movie" | "movie_and_tv" => "homefeed.movie_and_tv_v3".to_owned(),
        "career" => "homefeed.career_v3".to_owned(),
        "love" => "homefeed.love_v3".to_owned(),
        "home" | "household" => "homefeed.household_product_v3".to_owned(),
        "gaming" => "homefeed.gaming_v3".to_owned(),
        "travel" => "homefeed.travel_v3".to_owned(),
        "fitness" => "homefeed.fitness_v3".to_owned(),
        other => other.to_owned(),
    }
}

pub(crate) async fn cmd_feed(category: &str, limit: usize) -> Result<(Value, Value), CtlError> {
    let limit = limit.clamp(1, MAX_ITEMS_LIMIT);
    let category = normalize_feed_category(category);
    let mut api = load_api()?;
    api.aggregate_limits.max_items = limit;
    let collected = api
        .get_homefeed_recommend_by_num(&category, limit)
        .await
        .map_err(api_err)?;
    ensure_collected(&collected)?;
    save_recent_index(&collected.items, "pc_feed");
    let rows = normalize_note_rows(&collected.items, "pc_feed");
    let count = collected.items.len();
    Ok((
        json!({"items": collected.items, "rows": rows}),
        json!({"count": count, "limit": limit, "truncated": collected.truncated}),
    ))
}

pub(crate) fn db_err(message: String) -> CtlError {
    CtlError::failure(message)
}

pub(crate) fn open_db() -> Result<Db, CtlError> {
    Db::open_default().map_err(db_err)
}

/// 循环聚合失败时转成通用错误（与逐处手写 `if !success` 完全一致）。
pub(crate) fn ensure_collected(collected: &Collected) -> Result<(), CtlError> {
    if collected.success {
        Ok(())
    } else {
        Err(CtlError::failure(collected.msg.clone()))
    }
}

/// 单次接口调用：错误映射 → `success` 校验 → 取 `data`。
pub(crate) fn ensure_data(result: Result<ApiResult, ApiError>) -> Result<Value, CtlError> {
    let result = result.map_err(api_err)?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

/// 写文本/二进制文件并把 IO 错误统一成 `{prefix}失败: {err}`（如 prefix = `"写导出文件"`）。
pub(crate) fn write_text_file(
    path: impl AsRef<Path>,
    content: impl AsRef<[u8]>,
    prefix: &str,
) -> Result<(), CtlError> {
    std::fs::write(path, content).map_err(|err| CtlError::failure(format!("{prefix}失败: {err}")))
}

/// `xsec_token` 失效时给用户的重新登记提示。
pub(crate) const TOKEN_HINT: &str =
    "xsec_token 可能已失效：重新复制笔记分享链接（含 xsec_token），再运行 xhsctl track <url>";

pub(crate) fn metrics_json(ts: i64, summary: &xhsctl_core::model::NoteSummary) -> Value {
    json!({
        "ts": ts,
        "liked": summary.liked,
        "collected": summary.collected,
        "comment": summary.comment,
        "share": summary.share,
    })
}

/// 本地 `xsec_token` 兜底查询：数据库与最近列表索引各只加载一次，批量循环可复用。
#[derive(Default)]
pub(crate) struct XsecTokenCache {
    pub(crate) db: Option<Db>,
    pub(crate) db_loaded: bool,
    pub(crate) index: Option<Vec<IndexEntry>>,
    pub(crate) index_loaded: bool,
}

impl XsecTokenCache {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 数据库里保存的 `xsec_token`（懒打开一次库）。
    fn db_token(&mut self, note_id: &str) -> Option<String> {
        if !self.db_loaded {
            self.db_loaded = true;
            self.db = Db::open_default().ok();
        }
        self.db
            .as_ref()?
            .xsec_token_for(note_id)
            .ok()
            .flatten()
            .filter(|token| !token.is_empty())
    }

    /// 最近列表索引条目（懒加载一次索引文件）。
    fn index_entry(&mut self, note_id: &str) -> Option<&IndexEntry> {
        if !self.index_loaded {
            self.index_loaded = true;
            self.index = IndexStore::default_location().load().ok();
        }
        self.index
            .as_ref()?
            .iter()
            .find(|entry| entry.note_id == note_id)
    }

    /// 已追踪笔记或最近列表索引保存的 `xsec_token`（空串视为未命中）。
    pub(crate) fn token(&mut self, note_id: &str) -> Option<String> {
        if let Some(token) = self.db_token(note_id) {
            return Some(token);
        }
        self.index_entry(note_id)
            .map(|entry| entry.xsec_token.clone())
            .filter(|token| !token.is_empty())
    }

    /// 同 [`Self::token`]，并返回索引条目的 `xsec_source`（可能为空串）。
    pub(crate) fn token_with_source(&mut self, note_id: &str) -> Option<(String, String)> {
        let token = self.token(note_id)?;
        let source = self
            .index_entry(note_id)
            .map(|entry| entry.xsec_source.clone())
            .unwrap_or_default();
        Some((token, source))
    }
}

/// 本地已追踪笔记或最近列表索引保存的 `xsec_token`（URL 未携带时兜底）。
pub(crate) fn cached_xsec_token(note_id: &str) -> Option<String> {
    XsecTokenCache::new().token(note_id)
}

/// 把最近一次列表结果写入短序号索引（`~/.xhsctl/index.json`）；空列表清空旧索引。
pub(crate) fn save_recent_index(items: &[Value], xsec_source: &str) {
    let entries: Vec<IndexEntry> = items
        .iter()
        .filter_map(|item| {
            let note_id = note_item_id(item);
            if note_id.is_empty() {
                return None;
            }
            let (user_id, user_name) = note_item_user(item);
            let token = note_item_xsec_token(item);
            Some(IndexEntry {
                note_id,
                xsec_source: if token.is_empty() {
                    String::new()
                } else {
                    xsec_source.to_owned()
                },
                xsec_token: token,
                title: note_item_title(item),
                user_id,
                user_name,
            })
        })
        .collect();
    let store = IndexStore::default_location();
    if entries.is_empty() {
        let _ = store.clear();
    } else {
        let _ = store.save(&entries);
    }
}

/// 解析笔记引用：短序号（最近列表第 N 条，1-based）/ 链接 / 裸 note_id。
///
/// 返回 `(note_id, xsec_token, xsec_source)`；token 缺省时依次回退最近列表索引与已追踪笔记。
pub(crate) fn short_link_endpoint_override() -> Option<String> {
    let raw = std::env::var("XHSCTL_TEST_ENDPOINTS").ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(&raw).ok()?;
    let base = value
        .get("short_link")
        .and_then(Value::as_str)?
        .trim_end_matches('/');
    (!base.is_empty()).then(|| base.to_owned())
}

/// 解析 `xhslink.com` 短链为真实目标链接（计入限流/日预算，受风控守卫约束）。
pub(crate) async fn resolve_short_link_ref(url: &str) -> Result<String, CtlError> {
    check_risk_guard()?;
    let target = if let Some(base) = short_link_endpoint_override() {
        url.find("xhslink.com").map_or_else(
            || url.to_owned(),
            |pos| format!("{base}{}", &url[pos + "xhslink.com".len()..]),
        )
    } else {
        url.to_owned()
    };
    let mut limiter =
        xhsctl_core::policy::RateLimiter::new(xhsctl_core::policy::RateLimitConfig::default());
    let budget = BudgetStore::default_location();
    budget.restore_into(&mut limiter);
    if let Err(err) = limiter.acquire().await {
        return Err(CtlError::rate_limited(err.to_string()));
    }
    budget.persist(&limiter);
    let location = resolve_short_link(&target).await.map_err(api_err)?;
    let location = extract_first_url(&location);
    if location.is_empty() {
        return Err(CtlError::failure("短链跳转地址无法解析"));
    }
    Ok(location)
}

pub(crate) fn xsec_source_from_url(url: &str) -> String {
    url.find("xsec_source=")
        .map(|start| {
            let rest = &url[start + "xsec_source=".len()..];
            rest.split(['&', '#']).next().unwrap_or_default().to_owned()
        })
        .filter(|source| !source.is_empty())
        .unwrap_or_else(|| "pc_search".to_owned())
}

/// 用户引用归一化：从分享文案中提取 URL，否则保留原输入。
pub(crate) fn normalize_user_ref(input: &str) -> String {
    let extracted = extract_first_url(input);
    if extracted.is_empty() {
        input.trim().to_owned()
    } else {
        extracted
    }
}

/// 解析笔记引用：支持短序号、note_id、分享链接、整段分享文案与 `xhslink.com` 短链。
pub(crate) async fn resolve_note_ref(
    input: &str,
    explicit_token: Option<&str>,
    explicit_source: Option<&str>,
) -> Result<(String, String, String), CtlError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(CtlError::usage("笔记引用不能为空"));
    }
    let extracted = extract_first_url(input);
    let input = if extracted.is_empty() {
        input
    } else {
        extracted.as_str()
    };
    if input.chars().all(|ch| ch.is_ascii_digit()) {
        let index = input.parse::<usize>().unwrap_or(0);
        let entries = IndexStore::default_location().load().map_err(store_err)?;
        let Some(entry) = index.checked_sub(1).and_then(|pos| entries.get(pos)) else {
            return Err(CtlError::usage(format!("短序号 {input} 不存在"),
            )
            .with_hint(
                "短序号对应最近一次列表结果的第 N 条（从 1 开始）：先运行 search / feed / user --notes / research",
            ));
        };
        let token = explicit_token
            .filter(|token| !token.is_empty())
            .map_or_else(|| entry.xsec_token.clone(), ToOwned::to_owned);
        let token = if token.is_empty() {
            // 索引条目的 token 已为空，只需回退到数据库中的已追踪 token
            XsecTokenCache::new()
                .db_token(&entry.note_id)
                .unwrap_or_default()
        } else {
            token
        };
        let mut source = if entry.xsec_source.is_empty() {
            "pc_search".to_owned()
        } else {
            entry.xsec_source.clone()
        };
        if let Some(explicit_source) = explicit_source.filter(|value| !value.is_empty()) {
            explicit_source.clone_into(&mut source);
        }
        return Ok((entry.note_id.clone(), token, source));
    }
    let resolved;
    let input = if is_short_link(input) {
        resolved = resolve_short_link_ref(input).await?;
        resolved.as_str()
    } else {
        input
    };
    let (parsed_id, url_token) = parse_note_url(input);
    let note_id = if !parsed_id.is_empty() {
        parsed_id
    } else if !input.contains('/') && !input.contains('?') && !input.contains(':') {
        input.to_owned()
    } else {
        return Err(CtlError::usage(
            "无法从链接解析 note_id（可传分享文案、分享链接、短链、note_id 或短序号）",
        ));
    };
    let explicit = explicit_token
        .filter(|token| !token.is_empty())
        .map(ToOwned::to_owned);
    let mut source = xsec_source_from_url(input);
    let token = if let Some(token) = explicit {
        token
    } else if !url_token.is_empty() {
        url_token
    } else if let Some((token, entry_source)) = XsecTokenCache::new().token_with_source(&note_id) {
        if !entry_source.is_empty() {
            source.clone_from(&entry_source);
        }
        token
    } else {
        "pc_search".clone_into(&mut source);
        String::new()
    };
    if let Some(explicit_source) = explicit_source.filter(|value| !value.is_empty()) {
        explicit_source.clone_into(&mut source);
    }
    Ok((note_id, token, source))
}

pub(crate) async fn cmd_discover(action: DiscoverAction) -> Result<(Value, Value), CtlError> {
    let mut api = load_api()?;
    // 搜索下拉联想：统一成 `items`，不再暴露上游 `sug_items`（与 MCP 对齐）。
    if let DiscoverAction::Suggest { keyword } = &action {
        let result = api.get_search_keyword(keyword).await.map_err(api_err)?;
        ensure_success(&result)?;
        let items = result
            .data()
            .get("sug_items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let count = items.len();
        return Ok((json!({"items": items}), json!({"count": count})));
    }
    let result = match action {
        DiscoverAction::Trending {
            source,
            search_type,
        } => {
            let params = TrendingQueriesParams {
                source: &source,
                search_type: &search_type,
                ..TrendingQueriesParams::default()
            };
            api.get_trending_queries(&params).await
        }
        DiscoverAction::Channels => api.get_homefeed_all_channel().await,
        DiscoverAction::Onebox {
            keyword,
            biz_type,
            search_id,
            request_id,
        } => {
            api.search_onebox(
                &keyword,
                search_id.as_deref(),
                &biz_type,
                request_id.as_deref(),
            )
            .await
        }
        DiscoverAction::Filter { keyword, search_id } => {
            api.search_filter(&keyword, &search_id).await
        }
        DiscoverAction::Board { user_id, num, page } => {
            api.get_user_board(&user_id, num, page).await
        }
        DiscoverAction::Dqa { source } => api.get_dqa_recommend(&source).await,
        DiscoverAction::Suggest { keyword } => api.get_search_keyword(&keyword).await,
    }
    .map_err(api_err)?;
    ensure_success(&result)?;
    Ok((result.data().clone(), json!({})))
}

pub(crate) fn simple_result(result: Result<Value, ApiError>) -> Result<(Value, Value), CtlError> {
    let data = result.map_err(api_err)?;
    Ok((data, json!({})))
}

pub(crate) fn load_session_cookies() -> Result<String, CtlError> {
    let store = SessionStore::default_location();
    let Some(saved) = store.load().map_err(store_err)? else {
        return Err(CtlError::not_logged_in("尚未登录：本地没有会话")
            .with_hint("运行 xhsctl login 扫码登录"));
    };
    check_risk_guard()?;
    Ok(saved.cookies)
}

pub(crate) async fn cmd_pgy(action: PgyAction) -> Result<(Value, Value), CtlError> {
    let cookies = load_session_cookies()?;
    let mut client = PgyClient::from_cookie_str(&cookies)
        .map_err(api_err)?
        .with_budget_store(BudgetStore::default_location());
    if let Some(endpoints) = test_endpoints_override() {
        client = client.with_base_url(endpoints.pgy);
    }
    if risk_rate_halved() {
        client.rate_limiter.halve();
    }
    match action {
        PgyAction::Categories => {
            let raw = client.get_all_categories().await.map_err(api_err)?;
            let categories = PgyClient::categories_from_response(&raw);
            let list: Vec<Value> = categories
                .iter()
                .map(|category| json!({"name": category.name, "children": category.children}))
                .collect();
            let count = list.len();
            Ok((json!({"items": list, "raw": raw}), json!({"count": count})))
        }
        PgyAction::Users {
            page,
            limit,
            content_tag,
        } => {
            let tag = match content_tag {
                Some(text) => Some(serde_json::from_str::<Value>(&text).map_err(|err| {
                    CtlError::usage(format!("--content-tag 不是合法 JSON: {err}"))
                })?),
                None => None,
            };
            if let Some(limit) = limit {
                let limit = limit.clamp(1, MAX_ITEMS_LIMIT);
                let items = client
                    .get_some_user(limit, tag.as_ref())
                    .await
                    .map_err(api_err)?;
                let count = items.len();
                return Ok((
                    json!({"items": items}),
                    json!({"count": count, "limit": limit}),
                ));
            }
            let (items, total) = client
                .get_user_by_page(page, tag.as_ref())
                .await
                .map_err(api_err)?;
            let count = items.len();
            Ok((
                json!({"items": items, "page": page, "total": total}),
                json!({"count": count, "page": page}),
            ))
        }
        PgyAction::User { user_id } => simple_result(client.get_user_detail(&user_id).await),
        PgyAction::Fans { user_id } => simple_result(client.get_user_fans_detail(&user_id).await),
        PgyAction::FansHistory { user_id } => {
            simple_result(client.get_user_fans_history(&user_id).await)
        }
        PgyAction::Notes { user_id } => simple_result(client.get_user_notes_detail(&user_id).await),
        PgyAction::SelfInfo => simple_result(client.get_self_info().await),
    }
}

pub(crate) async fn cmd_qf(action: QfAction) -> Result<(Value, Value), CtlError> {
    let cookies = load_session_cookies()?;
    let mut client = QfClient::from_cookie_str(&cookies)
        .map_err(api_err)?
        .with_budget_store(BudgetStore::default_location());
    if let Some(endpoints) = test_endpoints_override() {
        client = client.with_base_url(endpoints.pgy);
    }
    if risk_rate_halved() {
        client.rate_limiter.halve();
    }
    match action {
        QfAction::Categories => {
            let items = client.get_all_categories().await.map_err(api_err)?;
            let count = items.len();
            Ok((json!({"items": items}), json!({"count": count})))
        }
        QfAction::Users {
            choice,
            page,
            limit,
        } => {
            let categories = client.get_all_categories().await.map_err(api_err)?;
            if let Some(limit) = limit {
                let limit = limit.clamp(1, MAX_ITEMS_LIMIT);
                let items = client
                    .get_some_user(&choice, &categories, limit)
                    .await
                    .map_err(api_err)?;
                let count = items.len();
                return Ok((
                    json!({"items": items}),
                    json!({"count": count, "limit": limit}),
                ));
            }
            let (items, total) = client
                .get_user_by_page(&choice, &categories, page)
                .await
                .map_err(api_err)?;
            let count = items.len();
            Ok((
                json!({"items": items, "page": page, "total": total}),
                json!({"count": count, "page": page}),
            ))
        }
        QfAction::User { user_id } => simple_result(client.get_user_detail(&user_id).await),
        QfAction::Cooperation { user_id } => {
            simple_result(client.get_user_cooperation(&user_id).await)
        }
        QfAction::Shop { user_id } => simple_result(client.get_user_shop(&user_id).await),
        QfAction::Item { user_id } => simple_result(client.get_user_item(&user_id).await),
        QfAction::Fans { user_id } => simple_result(client.get_user_fans(&user_id).await),
    }
}
