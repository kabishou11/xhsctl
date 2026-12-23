//! MCP 服务：把核心读能力暴露为 13 个 `xhs_*` 工具（stdio 传输）。
//!
//! 每个工具支持 `limit` / `fields` 以控制上下文体积（计划 §5.7）：
//! `limit` 截断 `items`，`fields` 对 `items` 的每个对象做字段投影。

use std::sync::Arc;

use rmcp::ErrorData as McpError;
use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, JsonObject,
    ListToolsResult, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::{RequestContext, RoleServer};
use serde_json::{Map, Value, json};

use xhsctl_core::api::{SearchNoteParams, no_water_img_url, parse_note_url};
use xhsctl_core::error::{CtlError, ErrorKind};

use crate::{api_err, cmd_status, ensure_success, load_api};

/// MCP 服务器。
#[derive(Clone)]
pub struct XhsMcp {
    info: ServerConfig,
}

impl XhsMcp {
    /// 新建服务器。
    #[must_use]
    pub fn new() -> Self {
        let info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(rmcp::model::Implementation::new(
                "xhsctl",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "xhsctl：小红书的控制面。只读工具：状态、我的信息、搜索笔记/用户、\
                 笔记详情、评论、用户信息/笔记、首页推荐、通知、选题调研；\
                 下载工具返回去水印链接。写操作默认关闭。",
            );
        Self { info }
    }
}

impl Default for XhsMcp {
    fn default() -> Self {
        Self::new()
    }
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "调用点直接写 json! 字面量，按值传更简洁"
)]
fn schema(properties: Value, required: &[&str]) -> Arc<JsonObject> {
    let mut object = json!({
        "type": "object",
        "properties": properties,
        "additionalProperties": false,
    });
    if !required.is_empty() {
        object["required"] = json!(required);
    }
    Arc::new(object.as_object().expect("schema 是对象").clone())
}

fn read_only_tool(name: &'static str, description: &'static str, input: Arc<JsonObject>) -> Tool {
    let mut tool = Tool::new(name, description, input);
    let mut annotations = ToolAnnotations::new();
    annotations.read_only_hint = Some(true);
    annotations.title = Some(name.to_owned());
    tool.annotations = Some(annotations);
    tool
}

fn common_fields() -> Value {
    json!({
        "limit": {"type": "integer", "description": "最多返回条数"},
        "fields": {"type": "array", "items": {"type": "string"}, "description": "items 每条保留的字段（投影）"}
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "13 个工具的 schema 表驱动，纵向排列更易读"
)]
fn tools() -> Vec<Tool> {
    let mut list = vec![
        read_only_tool(
            "xhs_status",
            "查看登录状态（不联网）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_get_me",
            "自己的信息（user/me）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_search_notes",
            "搜索笔记",
            schema(
                json!({
                    "query": {"type": "string", "description": "搜索关键词"},
                    "page": {"type": "integer", "description": "页码，默认 1"},
                    "sort": {"type": "integer", "description": "0 综合 1 最新 2 最多点赞 3 最多评论 4 最多收藏"},
                    "note_type": {"type": "integer", "description": "0 不限 1 视频笔记 2 普通笔记"},
                    "limit": {"type": "integer", "description": "翻页拉取到指定条数（默认单页 20）"},
                    "fields": {"type": "array", "items": {"type": "string"}}
                }),
                &["query"],
            ),
        ),
        read_only_tool(
            "xhs_search_users",
            "搜索用户",
            schema(
                json!({
                    "query": {"type": "string"},
                    "page": {"type": "integer", "description": "页码，默认 1"},
                    "limit": {"type": "integer"},
                    "fields": {"type": "array", "items": {"type": "string"}}
                }),
                &["query"],
            ),
        ),
        read_only_tool(
            "xhs_search_suggest",
            "搜索联想词（search/recommend）",
            schema(json!({"keyword": {"type": "string"}}), &["keyword"]),
        ),
        read_only_tool(
            "xhs_get_note",
            "笔记详情（传 url 或 note_id）",
            schema(
                json!({
                    "url": {"type": "string", "description": "笔记链接（含 xsec_token）"},
                    "note_id": {"type": "string"},
                    "xsec_token": {"type": "string"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_get_note_comments",
            "笔记的全部评论（一级 + 二级）",
            schema(
                json!({
                    "url": {"type": "string"},
                    "note_id": {"type": "string"},
                    "xsec_token": {"type": "string"},
                    "limit": {"type": "integer"},
                    "fields": {"type": "array", "items": {"type": "string"}}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_get_user",
            "用户信息（传 url 或 user_id）",
            schema(
                json!({
                    "url": {"type": "string"},
                    "user_id": {"type": "string"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_get_user_notes",
            "用户主页的全部笔记",
            schema(
                json!({
                    "url": {"type": "string"},
                    "limit": {"type": "integer"},
                    "fields": {"type": "array", "items": {"type": "string"}}
                }),
                &["url"],
            ),
        ),
        read_only_tool(
            "xhs_get_feed",
            "首页推荐",
            schema(
                json!({
                    "category": {"type": "string", "description": "频道，默认 homefeed_recommend"},
                    "limit": {"type": "integer", "description": "条数，默认 20"},
                    "fields": {"type": "array", "items": {"type": "string"}}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_get_notifications",
            "未读通知计数（unread_count）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_download_note",
            "笔记图片/视频的去水印链接（图片改写为 ci.xiaohongshu.com 直链）",
            schema(json!({"url": {"type": "string"}}), &["url"]),
        ),
        read_only_tool(
            "xhs_research",
            "选题调研：按关键词搜索并聚合（条数 + 条目）",
            schema(
                json!({
                    "keyword": {"type": "string"},
                    "limit": {"type": "integer", "description": "默认 20"},
                    "fields": {"type": "array", "items": {"type": "string"}}
                }),
                &["keyword"],
            ),
        ),
    ];
    // 给需要控制体积的工具补上公共字段描述（已有则覆盖）
    for tool in &mut list {
        if !matches!(
            tool.name.as_ref(),
            "xhs_status" | "xhs_get_me" | "xhs_get_notifications" | "xhs_search_suggest"
        ) {
            let mut schema_map = (*tool.input_schema).clone();
            if let Some(properties) = schema_map
                .get_mut("properties")
                .and_then(Value::as_object_mut)
                && let Some(common) = common_fields().as_object()
            {
                for (key, value) in common {
                    properties
                        .entry(key.clone())
                        .or_insert_with(|| value.clone());
                }
            }
            tool.input_schema = Arc::new(schema_map);
        }
    }
    list
}

impl ServerHandler for XhsMcp {
    fn get_info(&self) -> ServerConfig {
        self.info.clone()
    }

    #[expect(clippy::unused_async_trait_impl, reason = "trait 方法要求返回 Future")]
    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult {
            tools: tools(),
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let name = request.name.to_string();
        let args = request.arguments.unwrap_or_default();
        match Box::pin(dispatch(&name, &args)).await {
            Ok(data) => {
                let text = serde_json::to_string(&data).unwrap_or_else(|_| "{}".to_owned());
                Ok(CallToolResult::success(vec![ContentBlock::text(text)]).into())
            }
            Err(err) => Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                "{}（提示：{}）",
                err.message(),
                err.hint_text()
            ))])
            .into()),
        }
    }
}

fn get_str(args: &JsonObject, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn get_i64(args: &JsonObject, key: &str) -> Option<i64> {
    args.get(key).and_then(Value::as_i64)
}

fn get_usize(args: &JsonObject, key: &str) -> Option<usize> {
    args.get(key)
        .and_then(Value::as_u64)
        .map(|value| usize::try_from(value).unwrap_or(usize::MAX))
}

/// 应用 `limit` 与 `fields`：只作用于 `data.items`（若有）。
fn apply_controls(mut data: Value, args: &JsonObject) -> Value {
    if let Some(limit) = get_usize(args, "limit")
        && let Some(items) = data.get_mut("items").and_then(Value::as_array_mut)
    {
        items.truncate(limit);
        let count = json!(items.len());
        if let Some(map) = data.as_object_mut() {
            map.insert("count".to_owned(), count);
        }
    }
    if let Some(fields) = args.get("fields").and_then(Value::as_array) {
        let keep: Vec<&str> = fields.iter().filter_map(Value::as_str).collect();
        if !keep.is_empty()
            && let Some(items) = data.get_mut("items").and_then(Value::as_array_mut)
        {
            for item in items.iter_mut() {
                if let Some(map) = item.as_object() {
                    let filtered: Map<String, Value> = map
                        .iter()
                        .filter(|(key, _)| keep.contains(&key.as_str()))
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect();
                    *item = Value::Object(filtered);
                }
            }
        }
    }
    data
}

fn note_ref(args: &JsonObject) -> Result<(String, String), CtlError> {
    if let Some(url) = get_str(args, "url") {
        let (note_id, token) = parse_note_url(&url);
        if note_id.is_empty() {
            return Err(CtlError::new(ErrorKind::Usage, "无法从 url 解析 note_id"));
        }
        let token = get_str(args, "xsec_token").unwrap_or(token);
        return Ok((note_id, token));
    }
    let note_id = get_str(args, "note_id")
        .ok_or_else(|| CtlError::new(ErrorKind::Usage, "需要 url 或 note_id"))?;
    Ok((note_id, get_str(args, "xsec_token").unwrap_or_default()))
}

fn user_ref(args: &JsonObject) -> Result<String, CtlError> {
    if let Some(user_id) = get_str(args, "user_id") {
        return Ok(user_id);
    }
    if let Some(url) = get_str(args, "url") {
        let (user_id, _) = parse_note_url(&url);
        if !user_id.is_empty() {
            return Ok(user_id);
        }
    }
    Err(CtlError::new(ErrorKind::Usage, "需要 url 或 user_id"))
}

fn search_params(args: &JsonObject) -> Result<SearchNoteParams<'static>, CtlError> {
    // 词本身放进 Box::leak 供 &'static str 借用（MCP 调用生命期内有效）
    let query: &'static str = Box::leak(
        get_str(args, "query")
            .ok_or_else(|| CtlError::new(ErrorKind::Usage, "缺少 query"))?
            .into_boxed_str(),
    );
    Ok(SearchNoteParams {
        query,
        page: get_i64(args, "page").unwrap_or(1),
        sort_type_choice: get_i64(args, "sort").unwrap_or(0),
        note_type: get_i64(args, "note_type").unwrap_or(0),
        note_time: 0,
        note_range: 0,
        pos_distance: 0,
        geo: None,
        search_id: None,
    })
}

async fn dispatch(name: &str, args: &JsonObject) -> Result<Value, CtlError> {
    match name {
        "xhs_status" => Ok(cmd_status()?.0),
        "xhs_get_me" => dispatch_get_me().await,
        "xhs_search_notes" => dispatch_search_notes(args).await,
        "xhs_search_users" => dispatch_search_users(args).await,
        "xhs_search_suggest" => dispatch_search_suggest(args).await,
        "xhs_get_note" => dispatch_get_note(args).await,
        "xhs_get_note_comments" => dispatch_get_note_comments(args).await,
        "xhs_get_user" => dispatch_get_user(args).await,
        "xhs_get_user_notes" => dispatch_get_user_notes(args).await,
        "xhs_get_feed" => dispatch_get_feed(args).await,
        "xhs_get_notifications" => dispatch_get_notifications().await,
        "xhs_download_note" => dispatch_download_note(args).await,
        "xhs_research" => dispatch_research(args).await,
        other => Err(CtlError::new(
            ErrorKind::Usage,
            format!("未知工具: {other}"),
        )),
    }
}

async fn dispatch_get_me() -> Result<Value, CtlError> {
    let mut api = load_api()?;
    let result = api.get_user_me().await.map_err(|err| api_err(&err))?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_search_notes(args: &JsonObject) -> Result<Value, CtlError> {
    let params = search_params(args)?;
    let mut api = load_api()?;
    if let Some(limit) = get_usize(args, "limit") {
        let collected = api
            .search_some_note(&params, limit)
            .await
            .map_err(|err| api_err(&err))?;
        if !collected.success {
            return Err(CtlError::new(ErrorKind::Failure, collected.msg));
        }
        Ok(apply_controls(json!({"items": collected.items}), args))
    } else {
        let result = api
            .search_note(&params)
            .await
            .map_err(|err| api_err(&err))?;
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
        Ok(apply_controls(
            json!({"items": items, "has_more": has_more}),
            args,
        ))
    }
}

async fn dispatch_search_users(args: &JsonObject) -> Result<Value, CtlError> {
    let query =
        get_str(args, "query").ok_or_else(|| CtlError::new(ErrorKind::Usage, "缺少 query"))?;
    let page = get_i64(args, "page").unwrap_or(1);
    let mut api = load_api()?;
    let result = api
        .search_user(&query, page)
        .await
        .map_err(|err| api_err(&err))?;
    ensure_success(&result)?;
    let items = result
        .data()
        .get("users")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let has_more = result
        .data()
        .get("has_more")
        .cloned()
        .unwrap_or(json!(false));
    Ok(apply_controls(
        json!({"items": items, "has_more": has_more}),
        args,
    ))
}

async fn dispatch_search_suggest(args: &JsonObject) -> Result<Value, CtlError> {
    let keyword =
        get_str(args, "keyword").ok_or_else(|| CtlError::new(ErrorKind::Usage, "缺少 keyword"))?;
    let mut api = load_api()?;
    let result = api
        .get_search_keyword(&keyword)
        .await
        .map_err(|err| api_err(&err))?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_get_note(args: &JsonObject) -> Result<Value, CtlError> {
    let (note_id, xsec_token) = note_ref(args)?;
    let mut api = load_api()?;
    let result = api
        .get_note_info(&note_id, &xsec_token, "pc_search")
        .await
        .map_err(|err| api_err(&err))?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_get_note_comments(args: &JsonObject) -> Result<Value, CtlError> {
    let (note_id, xsec_token) = note_ref(args)?;
    let mut api = load_api()?;
    let collected = api
        .get_note_all_comment(&note_id, &xsec_token)
        .await
        .map_err(|err| api_err(&err))?;
    if !collected.success {
        return Err(CtlError::new(ErrorKind::Failure, collected.msg));
    }
    Ok(apply_controls(json!({"items": collected.items}), args))
}

async fn dispatch_get_user(args: &JsonObject) -> Result<Value, CtlError> {
    let user_id = user_ref(args)?;
    let mut api = load_api()?;
    let result = api
        .get_user_info(&user_id)
        .await
        .map_err(|err| api_err(&err))?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_get_user_notes(args: &JsonObject) -> Result<Value, CtlError> {
    let url = get_str(args, "url").ok_or_else(|| CtlError::new(ErrorKind::Usage, "缺少 url"))?;
    let mut api = load_api()?;
    let collected = api
        .get_user_all_notes(&url)
        .await
        .map_err(|err| api_err(&err))?;
    if !collected.success {
        return Err(CtlError::new(ErrorKind::Failure, collected.msg));
    }
    Ok(apply_controls(json!({"items": collected.items}), args))
}

async fn dispatch_get_feed(args: &JsonObject) -> Result<Value, CtlError> {
    let category = get_str(args, "category").unwrap_or_else(|| "homefeed_recommend".to_owned());
    let limit = get_usize(args, "limit").unwrap_or(20);
    let mut api = load_api()?;
    let collected = api
        .get_homefeed_recommend_by_num(&category, limit)
        .await
        .map_err(|err| api_err(&err))?;
    if !collected.success {
        return Err(CtlError::new(ErrorKind::Failure, collected.msg));
    }
    Ok(apply_controls(json!({"items": collected.items}), args))
}

async fn dispatch_get_notifications() -> Result<Value, CtlError> {
    let mut api = load_api()?;
    let result = api
        .get_unread_message()
        .await
        .map_err(|err| api_err(&err))?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_download_note(args: &JsonObject) -> Result<Value, CtlError> {
    let (note_id, xsec_token) = note_ref(args)?;
    let mut api = load_api()?;
    let result = api
        .get_note_info(&note_id, &xsec_token, "pc_search")
        .await
        .map_err(|err| api_err(&err))?;
    ensure_success(&result)?;
    let urls = xhsctl_core::model::extract_xhscdn_urls(result.data());
    let mut images: Vec<String> = Vec::new();
    let mut videos: Vec<String> = Vec::new();
    for url in urls {
        if url.contains(".mp4") {
            if !videos.contains(&url) {
                videos.push(url);
            }
        } else {
            let clean = no_water_img_url(&url);
            if !images.contains(&clean) {
                images.push(clean);
            }
        }
    }
    Ok(json!({"note_id": note_id, "images": images, "videos": videos}))
}

async fn dispatch_research(args: &JsonObject) -> Result<Value, CtlError> {
    let keyword =
        get_str(args, "keyword").ok_or_else(|| CtlError::new(ErrorKind::Usage, "缺少 keyword"))?;
    let limit = get_usize(args, "limit").unwrap_or(20).clamp(1, 100);
    let params = SearchNoteParams::new(&keyword);
    let mut api = load_api()?;
    let collected = api
        .search_some_note(&params, limit)
        .await
        .map_err(|err| api_err(&err))?;
    if !collected.success {
        return Err(CtlError::new(ErrorKind::Failure, collected.msg));
    }
    let items = xhsctl_core::model::dedupe_note_items(&collected.items);
    let analysis = xhsctl_core::model::analyze_notes(&items);
    Ok(apply_controls(
        json!({"keyword": keyword, "analysis": analysis, "items": items}),
        args,
    ))
}

/// 启动 stdio MCP 服务并阻塞到客户端断开。
///
/// # Errors
/// 传输 / 初始化失败。
pub async fn serve_stdio() -> Result<(), CtlError> {
    use rmcp::ServiceExt as _;
    let server = XhsMcp::new();
    let running = server
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|err| CtlError::new(ErrorKind::Failure, format!("MCP 初始化失败: {err}")))?;
    running
        .waiting()
        .await
        .map_err(|err| CtlError::new(ErrorKind::Failure, format!("MCP 服务异常结束: {err}")))?;
    Ok(())
}

/// 判断监听地址是否为回环地址（`localhost` / `127.*` / `::1`）。
fn is_loopback_host(addr: &str) -> bool {
    let host = if let Some(rest) = addr.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        addr.rsplit_once(':').map_or(addr, |(host, _)| host)
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// 启动 Streamable HTTP MCP 服务（默认只绑回环地址，如 `127.0.0.1:8765`）。
///
/// 路由：`POST/GET/DELETE /mcp`（rmcp `StreamableHttpService`，内存会话）。
/// 非回环地址必须提供 `token`；提供后所有请求需带
/// `Authorization: Bearer <token>`（或 `x-xhsctl-token: <token>`）。
///
/// # Errors
/// 参数不合法、绑定端口或服务异常。
pub async fn serve_http(addr: &str, token: Option<&str>) -> Result<(), CtlError> {
    use axum::response::IntoResponse as _;
    use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
    use rmcp::transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService,
    };

    let token = token.map(str::trim).filter(|value| !value.is_empty());
    if !is_loopback_host(addr) && token.is_none() {
        return Err(CtlError::new(
            ErrorKind::Usage,
            format!("HTTP MCP 监听非回环地址 {addr} 时必须提供 --token"),
        )
        .with_hint(
            "加 --token <随机长串>，客户端用 Authorization: Bearer <token> 访问；或改绑 127.0.0.1:8765",
        ));
    }
    let service = StreamableHttpService::new(
        || Ok(XhsMcp::new()),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default().with_json_response(true),
    );
    let mut app = axum::Router::new().route("/mcp", axum::routing::any_service(service));
    if let Some(expected) = token {
        let expected = expected.to_owned();
        app = app.layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| {
                let expected = expected.clone();
                async move {
                    let provided = request
                        .headers()
                        .get(axum::http::header::AUTHORIZATION)
                        .and_then(|value| value.to_str().ok())
                        .and_then(|value| {
                            value
                                .strip_prefix("Bearer ")
                                .or_else(|| value.strip_prefix("bearer "))
                        })
                        .or_else(|| {
                            request
                                .headers()
                                .get("x-xhsctl-token")
                                .and_then(|value| value.to_str().ok())
                        });
                    if provided.is_some_and(|provided| provided == expected) {
                        next.run(request).await.into_response()
                    } else {
                        (
                            axum::http::StatusCode::UNAUTHORIZED,
                            axum::Json(json!({
                                "error": "unauthorized",
                                "hint": "需要 Authorization: Bearer <token>"
                            })),
                        )
                            .into_response()
                    }
                }
            },
        ));
    }
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|err| CtlError::new(ErrorKind::Failure, format!("绑定 {addr} 失败: {err}")))?;
    let local = listener
        .local_addr()
        .map_err(|err| CtlError::new(ErrorKind::Failure, err.to_string()))?;
    let auth_note = if token.is_some() {
        "（已启用 Bearer token 校验）"
    } else {
        "（仅回环地址，无 token）"
    };
    log(&format!(
        "xhsctl MCP HTTP 服务监听 http://{local}/mcp {auth_note}"
    ));
    axum::serve(listener, app)
        .await
        .map_err(|err| CtlError::new(ErrorKind::Failure, format!("MCP HTTP 服务异常: {err}")))?;
    Ok(())
}

fn log(message: &str) {
    eprintln!("{message}");
}
