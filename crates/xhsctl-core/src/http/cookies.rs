//! 有序 Cookie 存储：按 host 隔离、按首次出现顺序穿插。
//!
//! 语义逐字对应上游 `xhs_utils/xhs_core/cookies.py`（`docs/spec/01-http-wire.md` §3.3/§3.4）：
//! `acw_tc` 只发给首次下发它的 host；共享 Cookie 与 host 专属 Cookie 按登记序号穿插；
//! 首次登记决定位置，之后不变（除非显式 `move`）。

use std::collections::HashMap;

use indexmap::IndexMap;

/// 只按 host 存放的 Cookie 名。
pub const HOST_ONLY_COOKIE_NAMES: &[&str] = &["acw_tc"];

/// PC 签名用 `document.cookie` 的剔除清单（HttpOnly 等 7 项）。
pub const PC_DOCUMENT_COOKIE_HIDDEN: &[&str] = &[
    "acw_tc",
    "web_session",
    "web_session_sec",
    "secure_session",
    "id_token",
    "customer-sso-sid",
    "access-token-creator.xiaohongshu.com",
    "galaxy_creator_session_id",
];

/// Creator 签名用 Cookie 的白名单与固定顺序。
pub const CREATOR_DOCUMENT_COOKIE_ORDER: &[&str] = &[
    "ets",
    "a1",
    "webId",
    "gid",
    "abRequestId",
    "webBuild",
    "xsecappid",
    "websectiga",
    "sec_poison_id",
    "loadts",
];

/// 序号导出形态：`(scope, host, name)` 三元组列表。
pub type OrderState = Vec<(String, String, String)>;

/// 有序 Cookie 存储。
#[derive(Debug, Clone, Default)]
pub struct HostCookieStore {
    /// host 专属桶（目前只有 `acw_tc`）。
    values: IndexMap<String, IndexMap<String, String>>,
    /// 共享 Bucket 每个名字的登记序号（共享条目的 host 恒为空串）。
    order_shared: HashMap<String, u64>,
    /// host 专属桶的登记序号：host → name → seq。
    order_host: HashMap<String, HashMap<String, u64>>,
    next_order: u64,
}

/// URL 的 host，小写；解析失败返回空串。
#[must_use]
pub fn url_host(url: &str) -> String {
    // 常见固定 origin（纯 ASCII 域名 + http(s)）走免分配的字符串切片快路径；
    // 端口 / userinfo / IPv6 / IDN / 异常字符交回 Url::parse。
    if let Some(host) = simple_http_host(url) {
        return host.to_ascii_lowercase();
    }
    url::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(ToOwned::to_owned))
        .unwrap_or_default()
        .to_lowercase()
}

fn simple_http_host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..end];
    let valid = !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        });
    valid.then_some(host)
}

fn remember_shared(order: &mut HashMap<String, u64>, next_order: &mut u64, name: &str, mv: bool) {
    if mv {
        order.remove(name);
    }
    if !order.contains_key(name) {
        *next_order += 1;
        order.insert(name.to_owned(), *next_order);
    }
}

fn remember_host(
    order: &mut HashMap<String, HashMap<String, u64>>,
    next_order: &mut u64,
    host: &str,
    name: &str,
    mv: bool,
) {
    let bucket = order.entry(host.to_owned()).or_default();
    if mv {
        bucket.remove(name);
    }
    if !bucket.contains_key(name) {
        *next_order += 1;
        bucket.insert(name.to_owned(), *next_order);
    }
}

/// 把 `name=value; name2=value2` 形式的 Cookie 串解析成有序表。
///
/// core 版语义：段按 `;` 切并去空白，空段跳过；**有键即收录**（无 `=` 时值为空串）；
/// 重复键取后值、占先位。
#[must_use]
pub fn parse_cookie_kv(text: &str) -> IndexMap<String, String> {
    let mut out = IndexMap::new();
    for segment in text.split(';') {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        let (key, value) = segment.split_once('=').unwrap_or((segment, ""));
        if key.is_empty() {
            continue;
        }
        out.insert(key.to_owned(), value.to_owned());
    }
    out
}

/// PC state 版语义：只有含 `=` 的段才收录。
#[must_use]
pub fn parse_cookie_kv_strict(text: &str) -> IndexMap<String, String> {
    let mut out = IndexMap::new();
    for segment in text.split(';') {
        let segment = segment.trim();
        if segment.is_empty() || !segment.contains('=') {
            continue;
        }
        let (key, value) = segment.split_once('=').unwrap_or((segment, ""));
        if key.is_empty() {
            continue;
        }
        out.insert(key.to_owned(), value.to_owned());
    }
    out
}

/// `trans_cookies` 语义：含 `"; "` 则按它切，否则按 `";"` 切；**不去空白**。
#[must_use]
pub fn parse_cookie_kv_trans(text: &str) -> IndexMap<String, String> {
    let separator = if text.contains("; ") { "; " } else { ";" };
    let mut out = IndexMap::new();
    for segment in text.split(separator) {
        if segment.is_empty() {
            continue;
        }
        let mut parts = segment.split('=');
        let key = parts.next().unwrap_or_default();
        if key.is_empty() {
            continue;
        }
        let value = parts.collect::<Vec<_>>().join("=");
        out.insert(key.to_owned(), value);
    }
    out
}

/// 把多种浏览器导出格式规范化为 `name=value; ...` Cookie 头。
///
/// 支持：
/// - 直接 Cookie 头字符串（可带 `Cookie:` 前缀）；
/// - Cookie-Editor / EditThisCookie 的 JSON 数组或 `{"cookies": [...]}`；
/// - 浏览器导出的 Netscape `cookies.txt`（含 `#HttpOnly_` 前缀行）。
///
/// 若导出文件包含域名信息，优先只取 `xiaohongshu.com` / `xhslink.com` 的 Cookie。
///
/// # Errors
/// 输入为空或不包含任何可用 Cookie 时返回错误文案。
#[expect(
    clippy::too_many_lines,
    reason = "兼容 Cookie 头 / JSON 导出 / Netscape cookies.txt 三种格式解析集中在一处"
)]
pub fn normalize_cookie_input(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Cookie 为空".to_owned());
    }
    if (trimmed.starts_with('[') || trimmed.starts_with('{'))
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        let mut filtered: Vec<(String, String)> = Vec::new();
        let mut all: Vec<(String, String)> = Vec::new();
        let push = |pairs: &mut Vec<(String, String)>, name: String, value: String| {
            if let Some(existing) = pairs.iter_mut().find(|(key, _)| key == &name) {
                existing.1 = value;
            } else {
                pairs.push((name, value));
            }
        };
        if let Some(items) = value
            .as_array()
            .or_else(|| value.get("cookies").and_then(serde_json::Value::as_array))
        {
            for item in items {
                let Some(name) = item.get("name").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                if name.is_empty() {
                    continue;
                }
                let value = item
                    .get("value")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let domain = item
                    .get("domain")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                push(&mut all, name.to_owned(), value.clone());
                let relevant = domain.is_empty()
                    || domain.contains("xiaohongshu.com")
                    || domain.contains("xhslink.com");
                if relevant {
                    push(&mut filtered, name.to_owned(), value);
                }
            }
        } else if let Some(map) = value.as_object() {
            if let (Some(name), Some(value)) = (
                map.get("name").and_then(serde_json::Value::as_str),
                map.get("value").and_then(serde_json::Value::as_str),
            ) {
                push(&mut all, name.to_owned(), value.to_owned());
                push(&mut filtered, name.to_owned(), value.to_owned());
            } else {
                for (key, val) in map {
                    if let Some(text) = val.as_str() {
                        push(&mut all, key.clone(), text.to_owned());
                        push(&mut filtered, key.clone(), text.to_owned());
                    }
                }
            }
        }
        let pairs = if filtered.is_empty() { all } else { filtered };
        if !pairs.is_empty() {
            return Ok(pairs
                .into_iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect::<Vec<_>>()
                .join("; "));
        }
    }
    // Netscape cookies.txt：7 列制表符分隔；#HttpOnly_ 前缀视为有效行
    if trimmed.lines().any(|line| line.matches('\t').count() >= 6) {
        let mut filtered: Vec<(String, String)> = Vec::new();
        let mut all: Vec<(String, String)> = Vec::new();
        for raw_line in trimmed.lines() {
            let line = raw_line.trim_end_matches('\r');
            if line.trim().is_empty() || (line.starts_with('#') && !line.starts_with("#HttpOnly_"))
            {
                continue;
            }
            let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() < 7 {
                continue;
            }
            let domain = fields[0];
            let name = fields[5].trim();
            let value = fields[6].trim();
            if name.is_empty() {
                continue;
            }
            let pair = (name.to_owned(), value.to_owned());
            all.push(pair.clone());
            if domain.contains("xiaohongshu.com") || domain.contains("xhslink.com") {
                filtered.push(pair);
            }
        }
        let pairs = if filtered.is_empty() { all } else { filtered };
        if !pairs.is_empty() {
            return Ok(pairs
                .into_iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect::<Vec<_>>()
                .join("; "));
        }
    }
    let mut text = trimmed;
    if text.len() >= 7 && text[..7].eq_ignore_ascii_case("cookie:") {
        text = text[7..].trim();
    }
    if text.is_empty() {
        return Err("Cookie 为空".to_owned());
    }
    Ok(text.to_owned())
}

/// 有序表拼回 `name=value; name2=value2`。
#[must_use]
pub fn cookie_header(map: &IndexMap<String, String>) -> String {
    map.iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// PC 签名用 Cookie 视图：按原顺序剔除黑名单。
#[must_use]
pub fn pc_document_cookie(map: &IndexMap<String, String>) -> String {
    let filtered: IndexMap<String, String> = map
        .iter()
        .filter(|(key, _)| !PC_DOCUMENT_COOKIE_HIDDEN.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    cookie_header(&filtered)
}

/// Creator 签名用 Cookie 视图：白名单固定顺序，只输出存在的名字。
#[must_use]
pub fn creator_document_cookie(map: &IndexMap<String, String>) -> String {
    let mut ordered = IndexMap::new();
    for name in CREATOR_DOCUMENT_COOKIE_ORDER {
        if let Some(value) = map.get(*name) {
            ordered.insert((*name).to_owned(), value.clone());
        }
    }
    cookie_header(&ordered)
}

impl HostCookieStore {
    /// 空存储。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 由“host → Cookie 串”构造；host 可传 URL 或裸域名。
    #[must_use]
    pub fn from_cookies(host_cookies: &IndexMap<String, String>) -> Self {
        let mut store = Self::new();
        for (host, cookies) in host_cookies {
            let normalized = {
                let parsed = url_host(host);
                if parsed.is_empty() {
                    host.trim().to_lowercase()
                } else {
                    parsed
                }
            };
            if normalized.is_empty() {
                continue;
            }
            for (name, value) in parse_cookie_kv(cookies) {
                store.insert_host_cookie(&normalized, name, value);
            }
        }
        store
    }

    /// 由导出的状态恢复（序号按列表顺序重放）。
    #[must_use]
    pub fn from_state(values: &IndexMap<String, String>, order: &OrderState) -> Self {
        let mut store = Self::from_cookies(values);
        if !order.is_empty() {
            store.order_shared.clear();
            store.order_host.clear();
            store.next_order = 0;
            for (scope, host, name) in order {
                if scope == "host" {
                    remember_host(
                        &mut store.order_host,
                        &mut store.next_order,
                        host,
                        name,
                        false,
                    );
                } else {
                    remember_shared(&mut store.order_shared, &mut store.next_order, name, false);
                }
            }
        }
        store
    }

    fn insert_host_cookie(&mut self, host: &str, name: String, value: String) {
        remember_host(
            &mut self.order_host,
            &mut self.next_order,
            host,
            &name,
            false,
        );
        self.values
            .entry(host.to_owned())
            .or_default()
            .insert(name, value);
    }

    /// 用一段响应 Cookie 更新指定 host 的桶。
    ///
    /// # Errors
    /// host 与 URL 都解析不出 host 时报错。
    pub fn update(&mut self, host_or_url: &str, cookies: &str) -> Result<(), String> {
        let host = {
            let parsed = url_host(host_or_url);
            if parsed.is_empty() {
                host_or_url.trim().to_lowercase()
            } else {
                parsed
            }
        };
        if host.is_empty() {
            return Err("host Cookie update requires a host or URL".to_owned());
        }
        for (name, value) in parse_cookie_kv(cookies) {
            self.insert_host_cookie(&host, name, value);
        }
        Ok(())
    }

    /// 把共享桶里的 host 专属 Cookie（`acw_tc`）弹出到指定 host 的桶。
    ///
    /// 原地修改 `shared`。
    pub fn extract_host_only(&mut self, shared: &mut IndexMap<String, String>, source_url: &str) {
        let host = url_host(source_url);
        for &name in HOST_ONLY_COOKIE_NAMES {
            let Some(value) = shared.shift_remove_entry(name).map(|(_, value)| value) else {
                continue;
            };
            if host.is_empty() {
                remember_shared(&mut self.order_shared, &mut self.next_order, name, false);
                shared.insert(name.to_owned(), value);
            } else {
                self.insert_host_cookie(&host, name.to_owned(), value);
            }
        }
    }

    /// 组装某个 URL 的线上 Cookie：共享桶 + 该 host 的专属桶，按登记序穿插。
    ///
    /// 读取时补登记未登记的名字（共享名与该 host 的桶名），首次读取决定位置——
    /// 对应上游 `cookies_for_url` 里的 `_sync_shared` 与桶内 `_remember`。
    pub fn cookies_for_url(
        &mut self,
        url: &str,
        shared: &IndexMap<String, String>,
    ) -> IndexMap<String, String> {
        let host = url_host(url);
        {
            // 只借用 order/next_order 字段：边遍历 values 边补登记不冲突
            let Self {
                values,
                order_shared,
                order_host,
                next_order,
                ..
            } = self;
            for name in shared.keys() {
                remember_shared(order_shared, next_order, name, false);
            }
            if let Some(bucket) = values.get(&host) {
                let names: Vec<&str> = bucket.keys().map(String::as_str).collect();
                for name in names {
                    remember_host(order_host, next_order, &host, name, false);
                }
            }
        }
        let mut entries: Vec<(u64, &str, &str)> =
            Vec::with_capacity(shared.len() + self.values.get(&host).map_or(0, IndexMap::len));
        for (name, value) in shared {
            let seq = self.order_shared.get(name).copied().unwrap_or(u64::MAX);
            entries.push((seq, name.as_str(), value.as_str()));
        }
        if let Some(bucket) = self.values.get(&host) {
            let host_order = self.order_host.get(&host);
            for (name, value) in bucket {
                let seq = host_order
                    .and_then(|map| map.get(name))
                    .copied()
                    .unwrap_or(u64::MAX);
                entries.push((seq, name.as_str(), value.as_str()));
            }
        }
        entries.sort_by_key(|(seq, _, _)| *seq);
        let mut combined = IndexMap::with_capacity(entries.len());
        for (_, name, value) in entries {
            combined.insert(name.to_owned(), value.to_owned());
        }
        combined
    }

    /// 合并响应 Cookie：host 专属名进 host 桶，其余进共享桶。
    ///
    /// `append_shared` 里的名字若已在共享桶，则移到末尾（登录成功响应用它
    /// 把 `web_session` 等挪到最后）。
    pub fn merge_response(
        &mut self,
        shared: &mut IndexMap<String, String>,
        response_host: &str,
        response_cookies: &[(String, String)],
        append_shared: &[&str],
    ) {
        let host = url_host(response_host);
        // 现有共享名先登记（同步语义）
        for name in shared.keys() {
            remember_shared(&mut self.order_shared, &mut self.next_order, name, false);
        }
        for (name, value) in response_cookies {
            if HOST_ONLY_COOKIE_NAMES.contains(&name.as_str()) {
                if !host.is_empty() {
                    self.insert_host_cookie(&host, name.clone(), value.clone());
                }
                continue;
            }
            if append_shared.contains(&name.as_str()) && shared.contains_key(name) {
                shared.shift_remove(name);
                remember_shared(&mut self.order_shared, &mut self.next_order, name, true);
            } else {
                remember_shared(&mut self.order_shared, &mut self.next_order, name, false);
            }
            shared.insert(name.clone(), value.clone());
        }
    }

    /// 导出 host 桶。
    #[must_use]
    pub fn host_cookies_snapshot(&self) -> IndexMap<String, String> {
        self.values
            .iter()
            .map(|(host, bucket)| {
                (
                    host.clone(),
                    bucket
                        .iter()
                        .map(|(name, value)| format!("{name}={value}"))
                        .collect::<Vec<_>>()
                        .join("; "),
                )
            })
            .collect()
    }

    /// 每个 host 的 Cookie 名字列表（`state_snapshot` 用）。
    #[must_use]
    pub fn host_cookie_names(&self) -> IndexMap<String, Vec<String>> {
        self.values
            .iter()
            .map(|(host, bucket)| (host.clone(), bucket.keys().cloned().collect()))
            .collect()
    }

    /// 导出登记序（用于持久化）。
    #[must_use]
    pub fn order_state(&self) -> OrderState {
        let mut entries: Vec<(u64, &str, &str, &str)> = Vec::new();
        for (name, seq) in &self.order_shared {
            entries.push((*seq, "shared", "", name.as_str()));
        }
        for (host, bucket) in &self.order_host {
            for (name, seq) in bucket {
                entries.push((*seq, "host", host.as_str(), name.as_str()));
            }
        }
        entries.sort_by_key(|(seq, _, _, _)| *seq);
        entries
            .into_iter()
            .map(|(_, scope, host, name)| (scope.to_owned(), host.to_owned(), name.to_owned()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> IndexMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn parse_variants() {
        let core = parse_cookie_kv("a=1; b; c=3;  d=4 ");
        assert_eq!(core.get("a").map(String::as_str), Some("1"));
        assert_eq!(core.get("b").map(String::as_str), Some(""));
        assert_eq!(core.get("d").map(String::as_str), Some("4"));

        let strict = parse_cookie_kv_strict("a=1; b; c=3");
        assert_eq!(strict.len(), 2);

        let trans = parse_cookie_kv_trans(" a = 1 ;b=2");
        assert_eq!(trans.get(" a ").map(String::as_str), Some(" 1 "));
        assert_eq!(trans.get("b").map(String::as_str), Some("2"));
    }

    #[test]
    fn normalize_cookie_input_formats() {
        // 直接 Cookie 头
        assert_eq!(
            normalize_cookie_input("Cookie: a1=v1; web_session=s1").expect("header"),
            "a1=v1; web_session=s1"
        );
        // Cookie-Editor JSON 数组：按小红书域名过滤并保持顺序
        let json = r#"[
            {"name":"a1","value":"v1","domain":".xiaohongshu.com"},
            {"name":"other","value":"x","domain":".example.com"},
            {"name":"web_session","value":"s1","domain":".xiaohongshu.com"}
        ]"#;
        assert_eq!(
            normalize_cookie_input(json).expect("json"),
            "a1=v1; web_session=s1"
        );
        // {"cookies": [...]} 包装；无小红书域名时回退全部
        let wrapped = r#"{"cookies":[{"name":"b1","value":"2","domain":".example.com"}]}"#;
        assert_eq!(normalize_cookie_input(wrapped).expect("wrapped"), "b1=2");
        // 简单对象
        assert_eq!(
            normalize_cookie_input(r#"{"a1":"v1","web_session":"s1"}"#).expect("object"),
            "a1=v1; web_session=s1"
        );
        // Netscape cookies.txt（含 #HttpOnly_ 前缀与注释行）
        let netscape = "# Netscape HTTP Cookie File\n\
.xiaohongshu.com\tTRUE\t/\tTRUE\t0\ta1\tv1\n\
#HttpOnly_.xiaohongshu.com\tTRUE\t/\tTRUE\t0\tweb_session\ts1\n\
.example.com\tTRUE\t/\tFALSE\t0\tother\tx\n";
        assert_eq!(
            normalize_cookie_input(netscape).expect("netscape"),
            "a1=v1; web_session=s1"
        );
        assert!(normalize_cookie_input("   ").is_err());
    }

    #[test]
    fn host_only_cookie_goes_to_its_host() {
        let mut store = HostCookieStore::new();
        let mut shared = map(&[
            ("a1", "xxx"),
            ("abRequestId", "abc"),
            ("acw_tc", "token1"),
            ("web_session", "sess"),
        ]);
        store.extract_host_only(&mut shared, "https://edith.xiaohongshu.com/api");

        let edith = store.cookies_for_url("https://edith.xiaohongshu.com/x", &shared);
        assert_eq!(edith.get("acw_tc").map(String::as_str), Some("token1"));
        let www = store.cookies_for_url("https://www.xiaohongshu.com/x", &shared);
        assert!(www.get("acw_tc").is_none());
        // 弹出后 shared 里不再有 acw_tc
        assert!(!shared.contains_key("acw_tc"));
    }

    #[test]
    fn interleaving_follows_registration_order() {
        let mut store = HostCookieStore::new();
        // 先读一次，把共享名登记（模拟 Python 在 cookies_for_url 里的补登记）
        let mut shared = map(&[("a1", "first"), ("web_session", "second"), ("acw_tc", "t")]);
        let _ = store.cookies_for_url("https://www.xiaohongshu.com/", &shared);
        store.extract_host_only(&mut shared, "https://edith.xiaohongshu.com/");
        // 响应在 acw_tc 之后又下发一个共享 Cookie
        store.merge_response(
            &mut shared,
            "https://edith.xiaohongshu.com/",
            &[("new_cookie".to_owned(), "v".to_owned())],
            &[],
        );
        let combined = store.cookies_for_url("https://edith.xiaohongshu.com/x", &shared);
        let names: Vec<&str> = combined.keys().map(String::as_str).collect();
        assert_eq!(names, ["a1", "web_session", "acw_tc", "new_cookie"]);
    }

    #[test]
    fn merge_response_moves_append_shared_to_end() {
        let mut store = HostCookieStore::new();
        let mut shared = map(&[("a1", "x"), ("web_session", "old")]);
        store.merge_response(
            &mut shared,
            "https://www.xiaohongshu.com/",
            &[("web_session".to_owned(), "new".to_owned())],
            &["web_session"],
        );
        let names: Vec<&str> = shared.keys().map(String::as_str).collect();
        assert_eq!(names, ["a1", "web_session"]);
        assert_eq!(shared.get("web_session").map(String::as_str), Some("new"));
    }

    #[test]
    fn document_cookie_views() {
        let pc = map(&[
            ("a1", "1"),
            ("acw_tc", "t"),
            ("web_session", "s"),
            ("webBuild", "6.57.6"),
        ]);
        assert_eq!(pc_document_cookie(&pc), "a1=1; webBuild=6.57.6");

        let creator = map(&[
            ("loadts", "123"),
            ("webId", "w"),
            ("a1", "1"),
            ("unknown", "u"),
            ("gid", "g"),
        ]);
        assert_eq!(
            creator_document_cookie(&creator),
            "a1=1; webId=w; gid=g; loadts=123"
        );
    }

    #[test]
    fn state_roundtrip_preserves_order() {
        let mut store = HostCookieStore::new();
        let mut shared = map(&[("a1", "1"), ("acw_tc", "t"), ("web_session", "s")]);
        store.extract_host_only(&mut shared, "https://edith.xiaohongshu.com/");
        let snapshot = store.host_cookies_snapshot();
        let order = store.order_state();

        let mut restored = HostCookieStore::from_state(&snapshot, &order);
        assert_eq!(
            restored.cookies_for_url("https://edith.xiaohongshu.com/x", &shared),
            store.cookies_for_url("https://edith.xiaohongshu.com/x", &shared)
        );
    }

    #[test]
    fn url_host_extraction() {
        assert_eq!(
            url_host("https://Edit.XIAOHONGSHU.com/path"),
            "edit.xiaohongshu.com"
        );
        assert_eq!(url_host("edith.xiaohongshu.com"), "");
        assert_eq!(url_host("not a url"), "");
    }

    #[test]
    fn url_host_fast_path_matches_url_parser() {
        for url in [
            "https://edith.xiaohongshu.com/api/sns/web/v1/feed",
            "https://EDIT.XIAOHONGSHU.COM/path",
            "http://www.xiaohongshu.com/?a=1",
            "https://www.xiaohongshu.com/x#frag",
            "https://edith.xiaohongshu.com:8443/x",
            "https://user@edith.xiaohongshu.com/x",
            "https://[::1]/x",
            "https://例え.jp/x",
            "https://example..com/x",
            "https://example.com\\x",
            "edith.xiaohongshu.com",
            "not a url",
        ] {
            let expected = url::Url::parse(url)
                .ok()
                .and_then(|parsed| parsed.host_str().map(ToOwned::to_owned))
                .unwrap_or_default()
                .to_lowercase();
            assert_eq!(url_host(url), expected, "url={url}");
        }
    }

    #[test]
    fn full_cookie_header_format() {
        let m = map(&[("a", "1"), ("b", "2")]);
        assert_eq!(cookie_header(&m), "a=1; b=2");
    }
}
