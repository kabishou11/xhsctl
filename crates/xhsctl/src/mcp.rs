//! MCP 服务：把核心只读能力暴露为 49 个 `xhs_*` 工具（stdio / Streamable HTTP）。
//!
//! 每个返回列表的工具支持 `limit` / `fields` / `summary` 以控制上下文体积：
//! `limit` 前置到抓取阶段（并在超出时给出 `truncated`），`fields` 支持点路径投影
//! （如 `note_card.display_title`），`summary=true` 使用默认摘要字段集。
//!
//! 写操作（点赞/收藏/评论/关注/私信发送/发布提交/蒲公英邀请）不在 MCP 暴露；
//! 发布只提供 `xhs_publish_preview`（纯本地 dry-run 检查，不发送任何请求）。

use std::sync::{Arc, OnceLock};

use rmcp::ErrorData as McpError;
use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, GetPromptRequestParams,
    GetPromptResponse, GetPromptResult, JsonObject, ListPromptsResult, ListResourcesResult,
    ListToolsResult, PaginatedRequestParams, Prompt, PromptArgument, PromptMessage,
    ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
    ResourceContents, Role, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::{RequestContext, RoleServer};
use serde_json::{Map, Value, json};

use xhsctl_core::api::{
    LiveApi, PgyClient, QfClient, SearchNoteParams, TrendingQueriesParams, no_water_img_url,
    parse_note_url,
};
use xhsctl_core::error::CtlError;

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
        let info = ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .enable_resources()
                .build(),
        )
        .with_server_info(rmcp::model::Implementation::new(
            "xhsctl",
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(
            "xhsctl：小红书的控制面（仅学习/非商用）。这里只暴露只读工具：状态与自检、\
                 搜索（6 维筛选）/联想/onebox/filter/热搜/频道、笔记/评论聚合、用户信息与\
                 笔记/点赞/收藏、首页推荐、通知明细与待处理清单、选题调研与本地选题库/对标/\
                 追踪报表/审计/发布历史、Creator 只读（作品/话题）、直播信息、私信只读、\
                 蒲公英/千帆只读，以及 xhs_publish_preview（纯本地发布前检查，不发送请求）。\
                 写操作（点赞/收藏/评论/关注/私信发送/发布提交/蒲公英邀请）刻意不暴露：\
                 发布于 CLI 单次 --yes 执行并记审计；遇 HTTP 461/471 请停止并交人工处理。\
                 列表工具建议传 limit，必要时用 fields（支持点路径）或 summary=true 控制返回体积。\
                 另提供 prompts（调研简报/周复盘/发布前检查/账号审计）与 resources\
                 （xhsctl://guide、xhsctl://operations、xhsctl://status、xhsctl://doctor）。",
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
        "limit": {"type": "integer", "description": "最多返回条数（前置到抓取阶段，上限 500）"},
        "fields": {"type": "array", "items": {"type": "string"}, "description": "items 每条保留的字段（支持点路径，如 note_card.display_title）"},
        "summary": {"type": "boolean", "description": "true 时对含 note_card 的笔记条目使用默认摘要字段集（fields 优先）"}
    })
}

/// `{url, note_id, xsec_token}` 三件套（笔记类工具共用）。
fn note_ref_props() -> Value {
    json!({
        "url": {"type": "string"},
        "note_id": {"type": "string"},
        "xsec_token": {"type": "string"}
    })
}

/// `{url, user_id}` 两件套（用户类工具共用）。
fn user_ref_props() -> Value {
    json!({
        "url": {"type": "string"},
        "user_id": {"type": "string"}
    })
}

/// 无公共字段（不返回 items 或输入已经足够窄）的工具。
fn skips_common_fields(name: &str) -> bool {
    matches!(
        name,
        "xhs_status"
            | "xhs_get_me"
            | "xhs_get_notifications"
            | "xhs_search_suggest"
            | "xhs_get_trending"
            | "xhs_search_filter"
            | "xhs_report"
            | "xhs_doctor"
            | "xhs_risk_status"
            | "xhs_pgy_user_detail"
            | "xhs_live_room"
            | "xhs_publish_preview"
            | "xhs_get_creator_me"
            | "xhs_get_creator_profile"
            | "xhs_get_creator_stats"
            | "xhs_get_creator_note_detail"
            | "xhs_comment_analysis"
            | "xhs_get_inbox"
            | "xhs_search_onebox"
            | "xhs_get_feed_channels"
            | "xhs_get_user_board"
            | "xhs_live_categories"
    )
}

static TOOLS_CACHE: OnceLock<Vec<Tool>> = OnceLock::new();

fn tools() -> Vec<Tool> {
    TOOLS_CACHE.get_or_init(build_tools).clone()
}

#[expect(
    clippy::too_many_lines,
    reason = "全部只读工具的 schema 表驱动，纵向排列更易读"
)]
fn build_tools() -> Vec<Tool> {
    let mut list = vec![
        read_only_tool(
            "xhs_status",
            "查看登录状态（不联网）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_doctor",
            "本地自检（会话/风控/预算/数据库，不联网）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_risk_status",
            "风控暂停 / 恢复状态（不联网）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_get_me",
            "自己的信息（user/me）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_search_notes",
            "搜索笔记（支持 6 维筛选）",
            schema(
                json!({
                    "query": {"type": "string", "description": "搜索关键词"},
                    "page": {"type": "integer", "description": "页码，默认 1"},
                    "sort": {"type": "integer", "description": "0 综合 1 最新 2 最多点赞 3 最多评论 4 最多收藏"},
                    "note_type": {"type": "integer", "description": "0 不限 1 视频笔记 2 普通笔记"},
                    "note_time": {"type": "integer", "description": "0 不限 1 一天内 2 一周内 3 半年内"},
                    "note_range": {"type": "integer", "description": "0 不限 1 已看过 2 未看过 3 已关注"},
                    "pos_distance": {"type": "integer", "description": "0 不限 1 同城 2 附近"},
                    "geo": {"type": "string", "description": "地理范围（JSON 对象或字符串）"}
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
                    "page": {"type": "integer", "description": "页码，默认 1"}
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
            "xhs_search_filter",
            "搜索筛选项（需要 search_id）",
            schema(
                json!({
                    "keyword": {"type": "string"},
                    "search_id": {"type": "string"}
                }),
                &["keyword", "search_id"],
            ),
        ),
        read_only_tool(
            "xhs_get_trending",
            "热搜词（search/trending/query）",
            schema(
                json!({
                    "source": {"type": "string", "description": "默认 UserPage"},
                    "type": {"type": "string", "description": "默认 trend"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_search_onebox",
            "搜索 onebox（用户 / 话题直达）",
            schema(
                json!({
                    "query": {"type": "string"},
                    "biz_type": {"type": "string", "description": "默认 web_search_user"},
                    "search_id": {"type": "string"},
                    "request_id": {"type": "string"}
                }),
                &["query"],
            ),
        ),
        read_only_tool(
            "xhs_get_feed_channels",
            "首页全部频道（只读）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_get_user_board",
            "用户 board（user_id / num / page，只读）",
            schema(
                json!({
                    "user_id": {"type": "string"},
                    "num": {"type": "integer", "description": "每页条数，默认 15"},
                    "page": {"type": "integer", "description": "页码，默认 1"}
                }),
                &["user_id"],
            ),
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
            "笔记的评论（一级 + 二级；limit 前置上限）",
            schema(note_ref_props(), &[]),
        ),
        read_only_tool(
            "xhs_get_user",
            "用户信息（传 url 或 user_id）",
            schema(user_ref_props(), &[]),
        ),
        read_only_tool(
            "xhs_get_user_notes",
            "用户主页的笔记",
            schema(user_ref_props(), &[]),
        ),
        read_only_tool(
            "xhs_get_user_likes",
            "用户点赞过的笔记",
            schema(user_ref_props(), &[]),
        ),
        read_only_tool(
            "xhs_get_user_collects",
            "用户收藏的笔记",
            schema(user_ref_props(), &[]),
        ),
        read_only_tool(
            "xhs_get_feed",
            "首页推荐",
            schema(
                json!({
                    "category": {"type": "string", "description": "频道，默认 homefeed_recommend"},
                    "limit": {"type": "integer", "description": "条数，默认 20"}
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
            "xhs_get_notifications_detail",
            "通知明细：mentions / likes / connections",
            schema(
                json!({
                    "kind": {"type": "string", "description": "mentions | likes | connections"}
                }),
                &["kind"],
            ),
        ),
        read_only_tool(
            "xhs_get_inbox",
            "待处理清单（未读计数 + @ 提醒 + 私信未读会话聚合，只读）",
            schema(
                json!({"limit": {"type": "integer", "description": "每类最多条数，默认 20"}}),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_download_note",
            "笔记图片/视频的去水印链接（图片改写为 ci.xiaohongshu.com 直链）",
            schema(note_ref_props(), &[]),
        ),
        read_only_tool(
            "xhs_research",
            "选题调研：按关键词搜索并聚合（条数 + 互动分布 + 标题词频，支持排序/时间/类型筛选）",
            schema(
                json!({
                    "keyword": {"type": "string"},
                    "limit": {"type": "integer", "description": "默认 20"},
                    "sort": {"type": "integer", "description": "0 综合 1 最新 2 最多点赞 3 最多评论 4 最多收藏"},
                    "note_time": {"type": "integer", "description": "0 不限 1 一天内 2 一周内 3 半年内"},
                    "note_type": {"type": "integer", "description": "0 不限 1 视频 2 普通"}
                }),
                &["keyword"],
            ),
        ),
        read_only_tool(
            "xhs_get_creator_notes",
            "Creator 已发布作品（需要 creator 登录）",
            schema(
                json!({"tab": {"type": "integer", "description": "标签页，默认 0"}}),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_get_creator_me",
            "Creator 账号信息（user/info，需要 creator 登录）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_get_creator_profile",
            "Creator 账号资料（粉丝/关注/获赞/成长等级，需要 creator 登录）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_get_creator_stats",
            "Creator 数据总览（观看/曝光/完播/互动/涨粉与每日趋势，需要 creator 登录）",
            schema(
                json!({
                    "period": {"type": "string", "enum": ["seven", "thirty"], "description": "统计周期：seven 近 7 天（默认）| thirty 近 30 天"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_get_creator_note_detail",
            "Creator 单篇笔记数据详情（基础/互动/观看来源/观众画像/趋势，需要 creator 登录）",
            schema(
                json!({
                    "note_id": {"type": "string", "description": "笔记 ID"},
                    "url": {"type": "string", "description": "Creator 笔记详情链接（可替代 note_id）"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_get_creator_notes_metrics",
            "Creator 逐篇笔记数据指标（观看/点赞/收藏/评论/分享/曝光/涨粉/完播率，需要 creator 登录）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_comment_analysis",
            "评论只读聚合：高频词、作者回复率、待回复清单",
            schema(
                json!({
                    "url": {"type": "string"},
                    "note_id": {"type": "string"},
                    "xsec_token": {"type": "string"},
                    "limit": {"type": "integer", "description": "最多拉取一级评论条数，默认 100"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_get_creator_topics",
            "Creator 话题搜索（需要 creator 登录）",
            schema(json!({"keyword": {"type": "string"}}), &["keyword"]),
        ),
        read_only_tool(
            "xhs_list_tracked",
            "本地已追踪笔记清单（含最新互动快照，不联网）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_report",
            "本地追踪增长报告（速率/每日分桶/拐点/同账号排名，不联网）",
            schema(
                json!({"days": {"type": "integer", "description": "统计窗口（天），默认 7"}}),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_audit_list",
            "本地写操作审计记录（不联网）",
            schema(
                json!({
                    "action": {"type": "string", "description": "动作名，如 creator_publish / im_send"},
                    "days": {"type": "integer", "description": "最近 N 天，默认 30（0 不限）"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_list_topics",
            "本地选题库 / 内容日历（按状态或关键词过滤，不联网）",
            schema(
                json!({
                    "status": {"type": "string", "description": "idea | planned | drafted | published | dropped"},
                    "keyword": {"type": "string", "description": "关键词子串"},
                    "limit": {"type": "integer", "description": "最多条数，默认 50"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_topic_calendar",
            "本地内容日历：未来 N 天按计划日期分组 + 逾期未完成选题（不联网）",
            schema(
                json!({
                    "days": {"type": "integer", "description": "查看未来天数，默认 30（1-365）"},
                    "as_of": {"type": "string", "description": "基准日期 YYYY-MM-DD，默认 UTC 今天"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_list_benchmarks",
            "本地对标账号清单（不联网）",
            schema(
                json!({
                    "tag": {"type": "string", "description": "按标签子串过滤"},
                    "limit": {"type": "integer", "description": "最多条数，默认 50"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_list_assets",
            "本地素材库清单（图片/视频、尺寸、标签、视频封面缓存，不联网）",
            schema(
                json!({
                    "kind": {"type": "string", "description": "image | video"},
                    "tag": {"type": "string", "description": "按标签子串过滤"},
                    "limit": {"type": "integer", "description": "最多条数，默认 50"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_list_publish_history",
            "本地发布历史（状态、note_id、上传产物与 options，不联网）",
            schema(
                json!({
                    "limit": {"type": "integer", "description": "最多条数，默认 20"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_analyze_user",
            "抓取用户近期笔记并分析：互动分布（中位/P25/P75/最大）、标题高频词、按点赞排序的代表笔记（只读）",
            schema(
                json!({
                    "url": {"type": "string", "description": "用户主页链接"},
                    "user_id": {"type": "string"},
                    "limit": {"type": "integer", "description": "最多抓取条数，默认 30（上限 500）"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_pgy_users",
            "蒲公英博主列表（只读，需要已登录会话）",
            schema(
                json!({
                    "page": {"type": "integer", "description": "页码，默认 1"},
                    "content_tag": {"type": "string", "description": "内容标签 JSON"},
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_pgy_user_detail",
            "蒲公英博主数据（profile / fans / fans_history / notes）",
            schema(
                json!({
                    "user_id": {"type": "string"},
                    "section": {"type": "string", "description": "profile | fans | fans_history | notes"}
                }),
                &["user_id"],
            ),
        ),
        read_only_tool(
            "xhs_qf_users",
            "千帆分销博主列表（只读，需要已登录会话）",
            schema(
                json!({
                    "choice": {"type": "string", "description": "类目选择串，默认 -1"},
                    "page": {"type": "integer", "description": "页码，默认 1"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_live_categories",
            "直播分类（只读）",
            schema(json!({}), &[]),
        ),
        read_only_tool(
            "xhs_live_room",
            "直播间当前信息（只读）",
            schema(json!({"room_id": {"type": "string"}}), &["room_id"]),
        ),
        read_only_tool(
            "xhs_im_chats",
            "私信会话列表（只读）",
            schema(
                json!({
                    "page": {"type": "integer", "description": "页码，默认 0"},
                    "limit": {"type": "integer", "description": "条数，默认 100"}
                }),
                &[],
            ),
        ),
        read_only_tool(
            "xhs_im_history",
            "与某个用户的私信历史（只读）",
            schema(
                json!({
                    "user_id": {"type": "string"},
                    "limit": {"type": "integer", "description": "条数，默认 30"}
                }),
                &["user_id"],
            ),
        ),
        read_only_tool(
            "xhs_publish_preview",
            "发布前检查预览（纯本地：校验标题/正文/媒体/话题/隐私/定时/重复度，不发送任何请求）",
            schema(
                json!({
                    "title": {"type": "string"},
                    "desc": {"type": "string"},
                    "topics": {"type": "array", "items": {"type": "string"}},
                    "images": {"type": "array", "items": {"type": "string"}, "description": "本地图片路径"},
                    "video": {"type": "string", "description": "本地视频路径"},
                    "location": {"type": "string"},
                    "privacy": {"type": "integer", "description": "0 公开 / 1 仅自己 / 2 互关"},
                    "post_time": {"type": "string", "description": "定时发布毫秒时间戳"}
                }),
                &["title"],
            ),
        ),
    ];
    let common = common_fields();
    let common = common.as_object().cloned().unwrap_or_default();
    for tool in &mut list {
        if skips_common_fields(tool.name.as_ref()) {
            continue;
        }
        // 每个 schema 都是新建的独占 Arc：make_mut 原地补公共字段，不克隆整张表
        let schema_map = Arc::make_mut(&mut tool.input_schema);
        if let Some(properties) = schema_map
            .get_mut("properties")
            .and_then(Value::as_object_mut)
        {
            for (key, value) in &common {
                properties
                    .entry(key.clone())
                    .or_insert_with(|| value.clone());
            }
        }
    }
    list
}

static PROMPTS_CACHE: OnceLock<Vec<Prompt>> = OnceLock::new();

fn prompt_argument(name: &str, description: &str, required: bool) -> PromptArgument {
    PromptArgument::new(name)
        .with_description(description)
        .with_required(required)
}

fn prompts() -> Vec<Prompt> {
    PROMPTS_CACHE
        .get_or_init(|| {
            vec![
                Prompt::new(
                    "xhs-research-brief",
                    Some("按关键词做只读调研并输出结构化简报（互动分布 / 词频 / 选题建议）"),
                    Some(vec![
                        prompt_argument("keyword", "调研关键词", true),
                        prompt_argument("limit", "样本条数，默认 20", false),
                    ]),
                )
                .with_title("调研简报"),
                Prompt::new(
                    "xhs-weekly-review",
                    Some("用本地追踪/选题/发布/审计数据生成近 N 天周复盘（纯本地只读）"),
                    Some(vec![prompt_argument("days", "统计天数，默认 7", false)]),
                )
                .with_title("周复盘"),
                Prompt::new(
                    "xhs-publish-check",
                    Some("发布前检查工作流（纯本地 dry-run，不发送任何请求）"),
                    Some(vec![
                        prompt_argument("title", "笔记标题", true),
                        prompt_argument("desc", "正文（可选）", false),
                        prompt_argument("topics", "话题（逗号分隔，可选）", false),
                    ]),
                )
                .with_title("发布前检查"),
                Prompt::new(
                    "xhs-account-audit",
                    Some("账号内容与 Creator 数据审计（公开资料 + 数据总览 + 逐篇指标）"),
                    Some(vec![prompt_argument(
                        "account",
                        "user_id / 主页链接；留空表示当前登录账号",
                        false,
                    )]),
                )
                .with_title("账号审计"),
            ]
        })
        .clone()
}

fn prompt_arg(args: &JsonObject, key: &str) -> Option<String> {
    match args.get(key) {
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Some(Value::Number(number)) => Some(number.to_string()),
        Some(Value::Bool(flag)) => Some(flag.to_string()),
        _ => None,
    }
}

fn build_prompt(name: &str, args: &JsonObject) -> Result<String, McpError> {
    match name {
        "xhs-research-brief" => {
            let keyword = prompt_arg(args, "keyword").ok_or_else(|| {
                McpError::invalid_params("missing required argument: keyword", None)
            })?;
            let limit = prompt_arg(args, "limit").unwrap_or_else(|| "20".to_owned());
            Ok(format!(
                "你是小红书调研助手。请只使用 xhsctl MCP 的只读工具完成「{keyword}」调研：\n1. xhs_search_notes(query=\"{keyword}\", limit={limit}) 获取样本（必要时 summary=true 或 fields 投影）；\n2. xhs_research 汇总互动分布与标题高频词；\n3. 选 3–5 篇代表笔记，调用 xhs_get_note 与 xhs_get_note_comments，提炼受众痛点、爆款标题结构、内容缺口；\n4. 输出：3 条结论、支撑数据、5 个选题建议、风险/合规提醒。\n约束：只读；不自动互动或发布；遇 461/471 停止并提示人工验证。"
            ))
        }
        "xhs-weekly-review" => {
            let days = prompt_arg(args, "days").unwrap_or_else(|| "7".to_owned());
            Ok(format!(
                "请用 xhsctl MCP 的本地只读工具生成近 {days} 天复盘：\n1. xhs_list_tracked / xhs_report 获取追踪表现与增长拐点；\n2. xhs_list_topics / xhs_topic_calendar 获取选题库与待发日程；\n3. xhs_list_publish_history / xhs_audit_list 检查发布记录与写操作审计；\n4. xhs_doctor / xhs_risk_status 检查运维状态（登录、风控、预算、数据库）；\n输出：本周表现 Top、异常/待办、下周选题建议、风险提示。所有工具均为本地只读，不联网。"
            ))
        }
        "xhs-publish-check" => {
            let title = prompt_arg(args, "title").ok_or_else(|| {
                McpError::invalid_params("missing required argument: title", None)
            })?;
            let desc =
                prompt_arg(args, "desc").unwrap_or_else(|| "（未提供，请向用户确认）".to_owned());
            let topics = prompt_arg(args, "topics").unwrap_or_else(|| "（未提供）".to_owned());
            Ok(format!(
                "请对准备发布的笔记做发布前检查（纯本地、不发送任何请求）：\n标题：{title}\n正文：{desc}\n话题：{topics}\n1. 先确认图片/视频本地路径（缺少时向用户询问）；\n2. 调用 xhs_publish_preview 获取 7 项检查与 checklist_ok；\n3. 若未通过，逐项给出修改建议；\n4. 明确告知：MCP 不执行发布，发布只能在 CLI 单次 --yes 确认并写审计。"
            ))
        }
        "xhs-account-audit" => {
            let account = prompt_arg(args, "account").unwrap_or_else(|| "me".to_owned());
            Ok(format!(
                "请审计小红书账号 `{account}` 的内容与数据表现：\n1. 公开资料：xhs_get_me（me）或 xhs_get_user / xhs_get_user_notes 获取账号资料与近期笔记；\n2. 若 Creator 已登录：调用 xhs_get_creator_profile、xhs_get_creator_stats（period=seven 或 thirty）、xhs_get_creator_notes_metrics 获取粉丝、数据总览与逐篇指标；\n3. 如 Creator 未登录或数据不可用，明确说明缺口，不要臆造数字；\n4. 输出：账号定位与受众、内容结构、爆款与短板、下阶段 3 个可执行动作。只读；不自动互动或发布。"
            ))
        }
        other => Err(McpError::invalid_params(
            format!("unknown prompt: {other}"),
            None,
        )),
    }
}

/// 资源 URI 常量：`resources()` 与 `read_resource_contents()` 共用，避免两处失同步。
const RESOURCE_GUIDE: &str = "xhsctl://guide";
const RESOURCE_OPERATIONS: &str = "xhsctl://operations";
const RESOURCE_RESEARCH: &str = "xhsctl://research";
const RESOURCE_STRATEGY: &str = "xhsctl://strategy";
const RESOURCE_VOICE: &str = "xhsctl://voice";
const RESOURCE_VISUAL: &str = "xhsctl://visual";
const RESOURCE_PUBLISHING: &str = "xhsctl://publishing";
const RESOURCE_REVIEW: &str = "xhsctl://review";
const RESOURCE_STATUS: &str = "xhsctl://status";
const RESOURCE_DOCTOR: &str = "xhsctl://doctor";

static RESOURCES_CACHE: OnceLock<Vec<Resource>> = OnceLock::new();

fn resources() -> Vec<Resource> {
    RESOURCES_CACHE
        .get_or_init(|| {
            vec![
                Resource::new(RESOURCE_GUIDE, "xhsctl-guide")
                    .with_title("xhsctl 使用指南")
                    .with_description("xhsctl CLI 与 49 个只读 MCP 工具的使用说明和合规边界")
                    .with_mime_type("text/markdown"),
                Resource::new(RESOURCE_OPERATIONS, "xhsctl-operations")
                    .with_title("小红书运营流程入口")
                    .with_description("按需路由到研究、策略、写作、视觉、发布和复盘模块")
                    .with_mime_type("text/markdown"),
                Resource::new(RESOURCE_RESEARCH, "xhsctl-research")
                    .with_title("小红书研究")
                    .with_description("热点、对标样本与事实边界；只交证据，不代写")
                    .with_mime_type("text/markdown"),
                Resource::new(RESOURCE_STRATEGY, "xhsctl-strategy")
                    .with_title("小红书选题策略")
                    .with_description("受众、选题角度与可验证假设")
                    .with_mime_type("text/markdown"),
                Resource::new(RESOURCE_VOICE, "xhsctl-voice")
                    .with_title("本人声线写作")
                    .with_description("本人素材驱动采访、起草和编辑；不伪造经历或观点")
                    .with_mime_type("text/markdown"),
                Resource::new(RESOURCE_VISUAL, "xhsctl-visual")
                    .with_title("小红书视觉制作")
                    .with_description("封面和图文设计；真实标注素材来源，不套 AI 模板")
                    .with_mime_type("text/markdown"),
                Resource::new(RESOURCE_PUBLISHING, "xhsctl-publishing")
                    .with_title("小红书发布检查")
                    .with_description("dry-run、发布审查和单次用户授权")
                    .with_mime_type("text/markdown"),
                Resource::new(RESOURCE_REVIEW, "xhsctl-review")
                    .with_title("小红书数据复盘")
                    .with_description("官方指标、有限结论与可验证的下一步实验")
                    .with_mime_type("text/markdown"),
                Resource::new(RESOURCE_STATUS, "xhsctl-status")
                    .with_title("当前状态")
                    .with_description("登录/风控/预算/版本本地快照（不联网）")
                    .with_mime_type("application/json"),
                Resource::new(RESOURCE_DOCTOR, "xhsctl-doctor")
                    .with_title("本地自检")
                    .with_description("xhsctl doctor 的本地自检结果（不联网）")
                    .with_mime_type("application/json"),
            ]
        })
        .clone()
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "与 Result::map_err 的函数指针用法保持一致"
)]
fn mcp_internal(err: CtlError) -> McpError {
    // 与 call_tool 的错误输出保持同一格式，保留恢复指引。
    McpError::internal_error(
        format!("{}（提示：{}）", err.message(), err.hint_text()),
        None,
    )
}

fn read_resource_contents(uri: &str) -> Result<ResourceContents, McpError> {
    match uri {
        RESOURCE_GUIDE => Ok(ResourceContents::text(
            include_str!("../../../skills/xhsctl/SKILL.md"),
            uri,
        )
        .with_mime_type("text/markdown")),
        RESOURCE_OPERATIONS => Ok(ResourceContents::text(
            include_str!("../../../skills/xhs-operations/SKILL.md"),
            uri,
        )
        .with_mime_type("text/markdown")),
        RESOURCE_RESEARCH => Ok(ResourceContents::text(
            include_str!("../../../skills/xhs-research/SKILL.md"),
            uri,
        )
        .with_mime_type("text/markdown")),
        RESOURCE_STRATEGY => Ok(ResourceContents::text(
            include_str!("../../../skills/xhs-strategy/SKILL.md"),
            uri,
        )
        .with_mime_type("text/markdown")),
        RESOURCE_VOICE => Ok(ResourceContents::text(
            include_str!("../../../skills/xhs-voice/SKILL.md"),
            uri,
        )
        .with_mime_type("text/markdown")),
        RESOURCE_VISUAL => Ok(ResourceContents::text(
            include_str!("../../../skills/xhs-visual/SKILL.md"),
            uri,
        )
        .with_mime_type("text/markdown")),
        RESOURCE_PUBLISHING => Ok(ResourceContents::text(
            include_str!("../../../skills/xhs-publishing/SKILL.md"),
            uri,
        )
        .with_mime_type("text/markdown")),
        RESOURCE_REVIEW => Ok(ResourceContents::text(
            include_str!("../../../skills/xhs-review/SKILL.md"),
            uri,
        )
        .with_mime_type("text/markdown")),
        RESOURCE_STATUS => {
            let status = crate::cmd_status().map_err(mcp_internal)?.0;
            let risk = crate::risk_status_data().map_err(mcp_internal)?;
            let text = serde_json::to_string_pretty(&json!({
                "version": env!("CARGO_PKG_VERSION"),
                "status": status,
                "risk": risk,
                "budget": crate::budget_status_data(),
            }))
            .map_err(|err| McpError::internal_error(err.to_string(), None))?;
            Ok(ResourceContents::text(text, uri).with_mime_type("application/json"))
        }
        RESOURCE_DOCTOR => {
            let doctor = crate::cmd_doctor().map_err(mcp_internal)?.0;
            let text = serde_json::to_string_pretty(&doctor)
                .map_err(|err| McpError::internal_error(err.to_string(), None))?;
            Ok(ResourceContents::text(text, uri).with_mime_type("application/json"))
        }
        other => Err(McpError::invalid_params(
            format!("unknown resource: {other}"),
            None,
        )),
    }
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

    #[expect(clippy::unused_async_trait_impl, reason = "trait 方法要求返回 Future")]
    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, McpError> {
        Ok(ListPromptsResult {
            prompts: prompts(),
            ..Default::default()
        })
    }

    #[expect(clippy::unused_async_trait_impl, reason = "trait 方法要求返回 Future")]
    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, McpError> {
        let args = request.arguments.unwrap_or_default();
        let text = build_prompt(&request.name, &args)?;
        let result = GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
            .with_description(format!("xhsctl prompt: {}", request.name));
        Ok(result.into())
    }

    #[expect(clippy::unused_async_trait_impl, reason = "trait 方法要求返回 Future")]
    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        Ok(ListResourcesResult {
            resources: resources(),
            ..Default::default()
        })
    }

    #[expect(clippy::unused_async_trait_impl, reason = "trait 方法要求返回 Future")]
    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let content = read_resource_contents(&request.uri)?;
        Ok(ReadResourceResult::new(vec![content]).into())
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

/// 默认摘要字段集（用于 `summary=true` 且未给 `fields` 的笔记条目）。
const DEFAULT_NOTE_FIELDS: &[&str] = &[
    "id",
    "note_card.display_title",
    "note_card.user.nickname",
    "note_card.interact_info.liked_count",
    "note_card.interact_info.collected_count",
    "note_card.interact_info.comment_count",
    "xsec_token",
];

fn project_field(item: &Value, path: &str) -> Value {
    let mut current = item;
    for segment in path.split('.') {
        match current.get(segment) {
            Some(value) => current = value,
            None => return Value::Null,
        }
    }
    current.clone()
}

/// 应用 `limit` / `fields` / `summary`：作用于 `data.items`（若有）。
fn apply_controls(mut data: Value, args: &JsonObject) -> Value {
    if let Some(limit) = get_usize(args, "limit")
        && let Some(items) = data.get_mut("items").and_then(Value::as_array_mut)
    {
        let was_truncated = items.len() > limit;
        items.truncate(limit);
        let count = json!(items.len());
        if let Some(map) = data.as_object_mut() {
            map.insert("count".to_owned(), count);
            if was_truncated {
                map.insert("truncated".to_owned(), json!(true));
            }
        }
    }
    let explicit_fields = args.get("fields").and_then(Value::as_array);
    let use_summary = args.get("summary").and_then(Value::as_bool) == Some(true);
    let lists: Vec<String> = if let Some(fields) = explicit_fields {
        fields
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect()
    } else if use_summary {
        DEFAULT_NOTE_FIELDS
            .iter()
            .map(|field| (*field).to_owned())
            .collect()
    } else {
        Vec::new()
    };
    if !lists.is_empty()
        && let Some(items) = data.get_mut("items").and_then(Value::as_array_mut)
    {
        for item in items.iter_mut() {
            // 用 take 避免整条 JSON 深拷贝；未命中的条目不重建。
            let original = std::mem::take(item);
            if explicit_fields.is_none() && original.get("note_card").is_none() {
                *item = original;
                continue;
            }
            let Some(map) = original.as_object() else {
                *item = original;
                continue;
            };
            let mut filtered = Map::new();
            for path in &lists {
                if path.contains('.') {
                    let value = project_field(&original, path);
                    if !value.is_null() {
                        filtered.insert(path.clone(), value);
                    }
                } else if let Some(value) = map.get(path) {
                    filtered.insert(path.clone(), value.clone());
                }
            }
            *item = Value::Object(filtered);
        }
    }
    data
}

async fn note_ref(args: &JsonObject) -> Result<(String, String), CtlError> {
    if let Some(url) = get_str(args, "url") {
        let explicit = get_str(args, "xsec_token");
        let (note_id, token, _source) =
            crate::resolve_note_ref(&url, explicit.as_deref(), None).await?;
        return Ok((note_id, token));
    }
    let note_id = get_str(args, "note_id").ok_or_else(|| CtlError::usage("需要 url 或 note_id"))?;
    let token = get_str(args, "xsec_token")
        .filter(|token| !token.is_empty())
        .or_else(|| crate::cached_xsec_token(&note_id))
        .unwrap_or_default();
    Ok((note_id, token))
}

fn user_ref(args: &JsonObject) -> Result<String, CtlError> {
    if let Some(user_id) = get_str(args, "user_id") {
        return Ok(user_id);
    }
    if let Some(url) = get_str(args, "url") {
        let normalized = crate::normalize_user_ref(&url);
        let (user_id, _) = parse_note_url(&normalized);
        if !user_id.is_empty() {
            return Ok(user_id);
        }
    }
    Err(CtlError::usage("需要 url 或 user_id"))
}

fn search_params(args: &JsonObject) -> Result<SearchNoteParams<'static>, CtlError> {
    // 词与 geo 放进 Box::leak 供 &'static 借用（MCP 单进程内可接受）
    let query: &'static str = Box::leak(
        get_str(args, "query")
            .ok_or_else(|| CtlError::usage("缺少 query"))?
            .into_boxed_str(),
    );
    let geo: Option<&'static Value> = get_str(args, "geo").map(|text| {
        let value = serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text));
        &*Box::leak(Box::new(value))
    });
    Ok(SearchNoteParams {
        query,
        page: get_i64(args, "page").unwrap_or(1),
        sort_type_choice: get_i64(args, "sort").unwrap_or(0),
        note_type: get_i64(args, "note_type").unwrap_or(0),
        note_time: get_i64(args, "note_time").unwrap_or(0),
        note_range: get_i64(args, "note_range").unwrap_or(0),
        pos_distance: get_i64(args, "pos_distance").unwrap_or(0),
        geo,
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
        "xhs_doctor" => Ok(crate::cmd_doctor()?.0),
        "xhs_risk_status" => crate::risk_status_data(),
        "xhs_search_filter" => dispatch_search_filter(args).await,
        "xhs_get_trending" => dispatch_get_trending(args).await,
        "xhs_search_onebox" => dispatch_search_onebox(args).await,
        "xhs_get_feed_channels" => dispatch_get_feed_channels().await,
        "xhs_get_user_board" => dispatch_get_user_board(args).await,
        "xhs_get_user_likes" => dispatch_user_notes_list(args, true).await,
        "xhs_get_user_collects" => dispatch_user_notes_list(args, false).await,
        "xhs_get_notifications_detail" => dispatch_notifications_detail(args).await,
        "xhs_get_inbox" => dispatch_get_inbox(args).await,
        "xhs_get_creator_notes" => dispatch_creator_notes(args).await,
        "xhs_get_creator_me" => dispatch_creator_me().await,
        "xhs_get_creator_profile" => crate::creator_profile_data().await,
        "xhs_get_creator_stats" => dispatch_creator_stats(args).await,
        "xhs_get_creator_note_detail" => dispatch_creator_note_detail(args).await,
        "xhs_get_creator_notes_metrics" => dispatch_creator_notes_metrics(args).await,
        "xhs_comment_analysis" => dispatch_comment_analysis(args).await,
        "xhs_get_creator_topics" => dispatch_creator_topics(args).await,
        "xhs_list_tracked" => dispatch_list_tracked(args),
        "xhs_report" => dispatch_report(args),
        "xhs_audit_list" => dispatch_audit_list(args),
        "xhs_list_topics" => dispatch_list_topics(args),
        "xhs_topic_calendar" => dispatch_topic_calendar(args),
        "xhs_list_benchmarks" => dispatch_list_benchmarks(args),
        "xhs_list_assets" => dispatch_list_assets(args),
        "xhs_list_publish_history" => dispatch_list_publish_history(args),
        "xhs_analyze_user" => dispatch_analyze_user(args).await,
        "xhs_pgy_users" => dispatch_pgy_users(args).await,
        "xhs_pgy_user_detail" => dispatch_pgy_user_detail(args).await,
        "xhs_qf_users" => dispatch_qf_users(args).await,
        "xhs_live_categories" => dispatch_live_categories().await,
        "xhs_live_room" => dispatch_live_room(args).await,
        "xhs_im_chats" => dispatch_im_chats(args).await,
        "xhs_im_history" => dispatch_im_history(args).await,
        "xhs_publish_preview" => dispatch_publish_preview(args).await,
        other => Err(CtlError::usage(format!("未知工具: {other}"))),
    }
}

async fn dispatch_get_me() -> Result<Value, CtlError> {
    let mut api = load_api()?;
    let result = api.get_user_me().await.map_err(api_err)?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_search_notes(args: &JsonObject) -> Result<Value, CtlError> {
    let params = search_params(args)?;
    let mut api = load_api()?;
    if let Some(limit) = get_usize(args, "limit") {
        let limit = limit.clamp(1, 500);
        api.aggregate_limits.max_items = limit;
        let collected = api
            .search_some_note(&params, limit)
            .await
            .map_err(api_err)?;
        if !collected.success {
            return Err(CtlError::failure(collected.msg));
        }
        Ok(apply_controls(
            json!({"items": collected.items, "truncated": collected.truncated}),
            args,
        ))
    } else {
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
        Ok(apply_controls(
            json!({"items": items, "has_more": has_more}),
            args,
        ))
    }
}

async fn dispatch_search_users(args: &JsonObject) -> Result<Value, CtlError> {
    let query = get_str(args, "query").ok_or_else(|| CtlError::usage("缺少 query"))?;
    let page = get_i64(args, "page").unwrap_or(1);
    let mut api = load_api()?;
    if let Some(limit) = get_usize(args, "limit") {
        let limit = limit.clamp(1, 500);
        let collected = api.search_some_user(&query, limit).await.map_err(api_err)?;
        if !collected.success {
            return Err(CtlError::failure(collected.msg));
        }
        return Ok(apply_controls(
            json!({"items": collected.items, "truncated": collected.truncated}),
            args,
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
    Ok(apply_controls(
        json!({"items": items, "has_more": has_more}),
        args,
    ))
}

async fn dispatch_search_suggest(args: &JsonObject) -> Result<Value, CtlError> {
    let keyword = get_str(args, "keyword").ok_or_else(|| CtlError::usage("缺少 keyword"))?;
    let mut api = load_api()?;
    let result = api.get_search_keyword(&keyword).await.map_err(api_err)?;
    ensure_success(&result)?;
    // 与 CLI 对齐：统一成 `items`，不再暴露上游 `sug_items`。
    let items = result
        .data()
        .get("sug_items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(apply_controls(json!({"items": items}), args))
}

/// 补全 `xsec_token`：先查本地已追踪 / 最近列表索引，再退回笔记页 HTML。
async fn resolve_token_with_cache(
    api: &mut xhsctl_core::api::PcApi,
    note_id: &str,
    token: String,
) -> Result<String, CtlError> {
    if !token.is_empty() {
        return Ok(token);
    }
    if let Some(cached) = crate::cached_xsec_token(note_id) {
        return Ok(cached);
    }
    Ok(api
        .resolve_note_token_from_html(note_id)
        .await
        .map_err(api_err)?
        .0)
}

async fn dispatch_get_note(args: &JsonObject) -> Result<Value, CtlError> {
    let (note_id, mut xsec_token) = note_ref(args).await?;
    let mut api = load_api()?;
    xsec_token = resolve_token_with_cache(&mut api, &note_id, xsec_token).await?;
    let result = api
        .get_note_info(&note_id, &xsec_token, "pc_search")
        .await
        .map_err(api_err)?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_get_note_comments(args: &JsonObject) -> Result<Value, CtlError> {
    let (note_id, mut xsec_token) = note_ref(args).await?;
    let limit = get_usize(args, "limit").unwrap_or(100).clamp(1, 500);
    let mut api = load_api()?;
    xsec_token = resolve_token_with_cache(&mut api, &note_id, xsec_token).await?;
    api.aggregate_limits.max_items = limit;
    let collected = api
        .get_note_all_comment(&note_id, &xsec_token)
        .await
        .map_err(api_err)?;
    if !collected.success {
        return Err(CtlError::failure(collected.msg));
    }
    Ok(apply_controls(
        json!({"items": collected.items, "truncated": collected.truncated}),
        args,
    ))
}

async fn dispatch_get_user(args: &JsonObject) -> Result<Value, CtlError> {
    let user_id = user_ref(args)?;
    let mut api = load_api()?;
    let result = api.get_user_info(&user_id).await.map_err(api_err)?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

fn user_url_arg(args: &JsonObject) -> Result<String, CtlError> {
    if let Some(url) = get_str(args, "url") {
        return Ok(url);
    }
    if let Some(user_id) = get_str(args, "user_id") {
        return Ok(format!(
            "https://www.xiaohongshu.com/user/profile/{user_id}"
        ));
    }
    Err(CtlError::usage("需要 url 或 user_id"))
}

async fn dispatch_get_user_notes(args: &JsonObject) -> Result<Value, CtlError> {
    let url = user_url_arg(args)?;
    let limit = get_usize(args, "limit").unwrap_or(50).clamp(1, 500);
    let mut api = load_api()?;
    api.aggregate_limits.max_items = limit;
    let collected = api.get_user_all_notes(&url).await.map_err(api_err)?;
    if !collected.success {
        return Err(CtlError::failure(collected.msg));
    }
    Ok(apply_controls(
        json!({"items": collected.items, "truncated": collected.truncated}),
        args,
    ))
}

async fn dispatch_get_feed(args: &JsonObject) -> Result<Value, CtlError> {
    let category = get_str(args, "category").unwrap_or_else(|| "homefeed_recommend".to_owned());
    let category = crate::normalize_feed_category(&category);
    let limit = get_usize(args, "limit").unwrap_or(20).clamp(1, 500);
    let mut api = load_api()?;
    api.aggregate_limits.max_items = limit;
    let collected = api
        .get_homefeed_recommend_by_num(&category, limit)
        .await
        .map_err(api_err)?;
    if !collected.success {
        return Err(CtlError::failure(collected.msg));
    }
    Ok(apply_controls(
        json!({"items": collected.items, "truncated": collected.truncated}),
        args,
    ))
}

async fn dispatch_get_notifications() -> Result<Value, CtlError> {
    let mut api = load_api()?;
    let result = api.get_unread_message().await.map_err(api_err)?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_download_note(args: &JsonObject) -> Result<Value, CtlError> {
    let (note_id, mut xsec_token) = note_ref(args).await?;
    let mut api = load_api()?;
    xsec_token = resolve_token_with_cache(&mut api, &note_id, xsec_token).await?;
    let result = api
        .get_note_info(&note_id, &xsec_token, "pc_search")
        .await
        .map_err(api_err)?;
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
    let keyword = get_str(args, "keyword").ok_or_else(|| CtlError::usage("缺少 keyword"))?;
    let limit = get_usize(args, "limit").unwrap_or(20).clamp(1, 500);
    let params = SearchNoteParams {
        sort_type_choice: get_i64(args, "sort").unwrap_or(0).clamp(0, 4),
        note_time: get_i64(args, "note_time").unwrap_or(0).clamp(0, 3),
        note_type: get_i64(args, "note_type").unwrap_or(0).clamp(0, 2),
        ..SearchNoteParams::new(&keyword)
    };
    let mut api = load_api()?;
    let collected = api
        .search_some_note(&params, limit)
        .await
        .map_err(api_err)?;
    if !collected.success {
        return Err(CtlError::failure(collected.msg));
    }
    let items = xhsctl_core::model::dedupe_note_items(&collected.items);
    let analysis = xhsctl_core::model::analyze_notes(&items);
    Ok(apply_controls(
        json!({"keyword": keyword, "analysis": analysis, "items": items}),
        args,
    ))
}

async fn dispatch_search_filter(args: &JsonObject) -> Result<Value, CtlError> {
    let keyword = get_str(args, "keyword").ok_or_else(|| CtlError::usage("缺少 keyword"))?;
    let search_id = get_str(args, "search_id").ok_or_else(|| CtlError::usage("缺少 search_id"))?;
    let mut api = load_api()?;
    let result = api
        .search_filter(&keyword, &search_id)
        .await
        .map_err(api_err)?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_get_trending(args: &JsonObject) -> Result<Value, CtlError> {
    let source = get_str(args, "source").unwrap_or_else(|| "UserPage".to_owned());
    let search_type = get_str(args, "type").unwrap_or_else(|| "trend".to_owned());
    let params = TrendingQueriesParams {
        source: &source,
        search_type: &search_type,
        ..TrendingQueriesParams::default()
    };
    let mut api = load_api()?;
    let result = api.get_trending_queries(&params).await.map_err(api_err)?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_search_onebox(args: &JsonObject) -> Result<Value, CtlError> {
    let keyword = get_str(args, "query").ok_or_else(|| CtlError::usage("缺少 query"))?;
    let biz_type = get_str(args, "biz_type").unwrap_or_else(|| "web_search_user".to_owned());
    let search_id = get_str(args, "search_id");
    let request_id = get_str(args, "request_id");
    let mut api = load_api()?;
    let result = api
        .search_onebox(
            &keyword,
            search_id.as_deref(),
            &biz_type,
            request_id.as_deref(),
        )
        .await
        .map_err(api_err)?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_get_feed_channels() -> Result<Value, CtlError> {
    let mut api = load_api()?;
    let result = api.get_homefeed_all_channel().await.map_err(api_err)?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_get_user_board(args: &JsonObject) -> Result<Value, CtlError> {
    let user_id = get_str(args, "user_id").ok_or_else(|| CtlError::usage("缺少 user_id"))?;
    let num = get_i64(args, "num").unwrap_or(15).clamp(1, 100);
    let page = get_i64(args, "page").unwrap_or(1).max(1);
    let mut api = load_api()?;
    let result = api
        .get_user_board(&user_id, num, page)
        .await
        .map_err(api_err)?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_user_notes_list(args: &JsonObject, liked: bool) -> Result<Value, CtlError> {
    let url = user_url_arg(args)?;
    let limit = get_usize(args, "limit").unwrap_or(50).clamp(1, 500);
    let mut api = load_api()?;
    api.aggregate_limits.max_items = limit;
    let collected = if liked {
        api.get_user_all_like_note_info(&url).await
    } else {
        api.get_user_all_collect_note_info(&url).await
    }
    .map_err(api_err)?;
    if !collected.success {
        return Err(CtlError::failure(collected.msg));
    }
    Ok(apply_controls(
        json!({
            "kind": if liked { "likes" } else { "collects" },
            "items": collected.items,
            "truncated": collected.truncated,
        }),
        args,
    ))
}

async fn dispatch_notifications_detail(args: &JsonObject) -> Result<Value, CtlError> {
    let kind = get_str(args, "kind")
        .ok_or_else(|| CtlError::usage("缺少 kind（mentions|likes|connections）"))?;
    if !matches!(kind.as_str(), "mentions" | "likes" | "connections") {
        return Err(CtlError::usage(
            "kind 只能是 mentions / likes / connections",
        ));
    }
    let limit = get_usize(args, "limit").map(|value| value.clamp(1, 500));
    let (data, _) = crate::cmd_notify_list(&kind, limit).await?;
    Ok(apply_controls(data, args))
}

async fn dispatch_get_inbox(args: &JsonObject) -> Result<Value, CtlError> {
    let limit = get_usize(args, "limit").map(|value| value.clamp(1, 500));
    let (data, _) = crate::cmd_notify_inbox(limit).await?;
    Ok(data)
}

async fn dispatch_creator_notes(args: &JsonObject) -> Result<Value, CtlError> {
    let tab = get_i64(args, "tab").unwrap_or(0);
    let limit = get_usize(args, "limit").unwrap_or(20).clamp(1, 500);
    let mut api = crate::load_creator_api()?;
    let result = api.get_all_posted_notes(tab).await.map_err(api_err)?;
    ensure_success(&result)?;
    let mut notes = result
        .data()
        .get("notes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let was_truncated = notes.len() > limit;
    notes.truncate(limit);
    let mut data = apply_controls(json!({"items": notes, "platform": "creator"}), args);
    if was_truncated && let Some(map) = data.as_object_mut() {
        map.insert("truncated".to_owned(), json!(true));
    }
    Ok(data)
}

async fn dispatch_creator_me() -> Result<Value, CtlError> {
    let mut api = crate::load_creator_api()?;
    let result = api.get_user_info().await.map_err(api_err)?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

async fn dispatch_creator_stats(args: &JsonObject) -> Result<Value, CtlError> {
    let period = get_str(args, "period").unwrap_or_else(|| "seven".to_owned());
    crate::creator_stats_data(&period).await
}

async fn dispatch_creator_note_detail(args: &JsonObject) -> Result<Value, CtlError> {
    let note = get_str(args, "note_id")
        .or_else(|| get_str(args, "url"))
        .ok_or_else(|| CtlError::usage("需要 note_id 或 url"))?;
    crate::creator_note_detail_data(&note).await
}

async fn dispatch_creator_notes_metrics(args: &JsonObject) -> Result<Value, CtlError> {
    let (data, _) = crate::creator_notes_metrics_data(get_usize(args, "limit")).await?;
    Ok(apply_controls(data, args))
}

async fn dispatch_comment_analysis(args: &JsonObject) -> Result<Value, CtlError> {
    let (note_id, xsec_token) = note_ref(args).await?;
    let limit = get_usize(args, "limit");
    let (data, _) =
        crate::comments_analysis_data(&note_id, &xsec_token, "pc_search", limit, false).await?;
    Ok(data)
}

async fn dispatch_creator_topics(args: &JsonObject) -> Result<Value, CtlError> {
    let keyword = get_str(args, "keyword").ok_or_else(|| CtlError::usage("缺少 keyword"))?;
    let mut api = crate::load_creator_api()?;
    let result = api.get_topic(&keyword).await.map_err(api_err)?;
    ensure_success(&result)?;
    let items = result
        .data()
        .get("topic_info_dtos")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(apply_controls(json!({"items": items}), args))
}

fn dispatch_list_tracked(args: &JsonObject) -> Result<Value, CtlError> {
    let data = crate::tracked_list_data(get_usize(args, "limit"))?;
    Ok(apply_controls(data, args))
}

fn dispatch_report(args: &JsonObject) -> Result<Value, CtlError> {
    let days = get_i64(args, "days").unwrap_or(7);
    Ok(crate::cmd_report(days, None, None)?.0)
}

fn dispatch_audit_list(args: &JsonObject) -> Result<Value, CtlError> {
    let data = crate::audit_list_data(
        get_usize(args, "limit"),
        get_str(args, "action").as_deref(),
        get_i64(args, "days").unwrap_or(30),
    )?;
    Ok(apply_controls(data, args))
}

fn dispatch_list_topics(args: &JsonObject) -> Result<Value, CtlError> {
    let (data, _) = crate::topic_list_data(
        get_str(args, "status").as_deref(),
        get_str(args, "keyword").as_deref(),
        get_usize(args, "limit"),
    )?;
    Ok(apply_controls(data, args))
}

fn dispatch_topic_calendar(args: &JsonObject) -> Result<Value, CtlError> {
    let days = get_i64(args, "days").unwrap_or(30);
    let as_of = get_str(args, "as_of");
    let (data, _) = crate::topic_calendar(days, as_of.as_deref(), None)?;
    Ok(apply_controls(data, args))
}

fn dispatch_list_benchmarks(args: &JsonObject) -> Result<Value, CtlError> {
    let (data, _) =
        crate::benchmark_list_data(get_str(args, "tag").as_deref(), get_usize(args, "limit"))?;
    Ok(apply_controls(data, args))
}

fn dispatch_list_assets(args: &JsonObject) -> Result<Value, CtlError> {
    let (data, _) = crate::asset_list_data(
        get_str(args, "kind").as_deref(),
        get_str(args, "tag").as_deref(),
        get_usize(args, "limit"),
    )?;
    Ok(apply_controls(data, args))
}

fn dispatch_list_publish_history(args: &JsonObject) -> Result<Value, CtlError> {
    let (data, _) = crate::publish_history_data(get_usize(args, "limit"))?;
    Ok(apply_controls(data, args))
}

async fn dispatch_analyze_user(args: &JsonObject) -> Result<Value, CtlError> {
    let user = get_str(args, "user_id")
        .or_else(|| get_str(args, "url"))
        .ok_or_else(|| CtlError::usage("需要 url 或 user_id"))?;
    let (data, _) = crate::analyze_user_notes(&user, get_usize(args, "limit")).await?;
    Ok(apply_controls(data, args))
}

async fn dispatch_pgy_users(args: &JsonObject) -> Result<Value, CtlError> {
    let cookies = crate::load_session_cookies()?;
    let mut client = PgyClient::from_cookie_str(&cookies)
        .map_err(api_err)?
        .with_budget_store(xhsctl_core::store::BudgetStore::default_location());
    if let Some(endpoints) = crate::test_endpoints_override() {
        client = client.with_base_url(endpoints.pgy);
    }
    if crate::risk_rate_halved() {
        client.rate_limiter.halve();
    }
    client.rate_limiter = crate::mcp_share_limiter(client.rate_limiter.clone());
    let content_tag = match get_str(args, "content_tag") {
        Some(text) => Some(
            serde_json::from_str::<Value>(&text)
                .map_err(|err| CtlError::usage(format!("content_tag 不是合法 JSON: {err}")))?,
        ),
        None => None,
    };
    if let Some(limit) = get_usize(args, "limit") {
        let limit = limit.clamp(1, 500);
        let items = client
            .get_some_user(limit, content_tag.as_ref())
            .await
            .map_err(api_err)?;
        return Ok(apply_controls(json!({"items": items}), args));
    }
    let page = get_i64(args, "page").unwrap_or(1);
    let (items, total) = client
        .get_user_by_page(page, content_tag.as_ref())
        .await
        .map_err(api_err)?;
    Ok(apply_controls(
        json!({"items": items, "total": total, "page": page}),
        args,
    ))
}

async fn dispatch_pgy_user_detail(args: &JsonObject) -> Result<Value, CtlError> {
    let user_id = get_str(args, "user_id").ok_or_else(|| CtlError::usage("缺少 user_id"))?;
    let section = get_str(args, "section").unwrap_or_else(|| "profile".to_owned());
    let cookies = crate::load_session_cookies()?;
    let mut client = PgyClient::from_cookie_str(&cookies)
        .map_err(api_err)?
        .with_budget_store(xhsctl_core::store::BudgetStore::default_location());
    if let Some(endpoints) = crate::test_endpoints_override() {
        client = client.with_base_url(endpoints.pgy);
    }
    if crate::risk_rate_halved() {
        client.rate_limiter.halve();
    }
    client.rate_limiter = crate::mcp_share_limiter(client.rate_limiter.clone());
    let data = match section.as_str() {
        "profile" => client.get_user_detail(&user_id).await,
        "fans" => client.get_user_fans_detail(&user_id).await,
        "fans_history" => client.get_user_fans_history(&user_id).await,
        "notes" => client.get_user_notes_detail(&user_id).await,
        other => {
            return Err(CtlError::usage(format!(
                "未知 section: {other}（可用 profile / fans / fans_history / notes）"
            )));
        }
    }
    .map_err(api_err)?;
    Ok(data)
}

async fn dispatch_qf_users(args: &JsonObject) -> Result<Value, CtlError> {
    let choice = get_str(args, "choice").unwrap_or_else(|| "-1".to_owned());
    let cookies = crate::load_session_cookies()?;
    let mut client = QfClient::from_cookie_str(&cookies)
        .map_err(api_err)?
        .with_budget_store(xhsctl_core::store::BudgetStore::default_location());
    if let Some(endpoints) = crate::test_endpoints_override() {
        client = client.with_base_url(endpoints.pgy);
    }
    if crate::risk_rate_halved() {
        client.rate_limiter.halve();
    }
    client.rate_limiter = crate::mcp_share_limiter(client.rate_limiter.clone());
    let categories = client.get_all_categories().await.map_err(api_err)?;
    if let Some(limit) = get_usize(args, "limit") {
        let limit = limit.clamp(1, 500);
        let items = client
            .get_some_user(&choice, &categories, limit)
            .await
            .map_err(api_err)?;
        return Ok(apply_controls(json!({"items": items}), args));
    }
    let page = get_i64(args, "page").unwrap_or(1);
    let (items, total) = client
        .get_user_by_page(&choice, &categories, page)
        .await
        .map_err(api_err)?;
    Ok(apply_controls(
        json!({"items": items, "total": total, "page": page}),
        args,
    ))
}

async fn dispatch_live_categories() -> Result<Value, CtlError> {
    let mut live = LiveApi { pc: load_api()? };
    live.list_categories().await.map_err(api_err)
}

async fn dispatch_live_room(args: &JsonObject) -> Result<Value, CtlError> {
    let room_id = get_str(args, "room_id").ok_or_else(|| CtlError::usage("缺少 room_id"))?;
    let mut live = LiveApi { pc: load_api()? };
    live.current_room_info(&room_id, None, "web_live", 1)
        .await
        .map_err(api_err)
}

async fn dispatch_im_chats(args: &JsonObject) -> Result<Value, CtlError> {
    let limit = get_i64(args, "limit").unwrap_or(100);
    let page = get_i64(args, "page").unwrap_or(0);
    let mut live = LiveApi { pc: load_api()? };
    let data = live
        .get_chats(limit, true, page, "pc")
        .await
        .map_err(api_err)?;
    let data = crate::normalize_im_items(data, &["chats", "items"]);
    Ok(apply_controls(data, args))
}

async fn dispatch_im_history(args: &JsonObject) -> Result<Value, CtlError> {
    let user_id = get_str(args, "user_id").ok_or_else(|| CtlError::usage("缺少 user_id"))?;
    let limit = get_i64(args, "limit").unwrap_or(30);
    let mut live = LiveApi { pc: load_api()? };
    let data = live
        .get_message_history(&user_id, 0, 0, limit)
        .await
        .map_err(api_err)?;
    let data = crate::normalize_im_items(data, &["messages", "items"]);
    Ok(apply_controls(data, args))
}

async fn dispatch_publish_preview(args: &JsonObject) -> Result<Value, CtlError> {
    let title = get_str(args, "title").ok_or_else(|| CtlError::usage("缺少 title"))?;
    let desc = get_str(args, "desc").unwrap_or_default();
    let topics = args.get("topics").and_then(Value::as_array).map(|list| {
        list.iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(",")
    });
    let images: Vec<String> = args
        .get("images")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let video = get_str(args, "video");
    let location = get_str(args, "location");
    // 与 CLI `creator publish --privacy` 的默认值保持一致：0 公开
    let privacy = get_i64(args, "privacy").unwrap_or(0);
    let post_time = get_str(args, "post_time");
    let (data, _) = crate::cmd_creator_publish(
        &title,
        &desc,
        topics.as_deref(),
        &images,
        &[],
        video.as_deref(),
        location.as_deref(),
        privacy,
        post_time.as_deref(),
        true,
        false,
        None,
    )
    .await?;
    Ok(data)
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
        .map_err(|err| CtlError::failure(format!("MCP 初始化失败: {err}")))?;
    running
        .waiting()
        .await
        .map_err(|err| CtlError::failure(format!("MCP 服务异常结束: {err}")))?;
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

/// 常量时间比较（避免 token 前缀与长度的时序侧信道）。
fn constant_time_eq(expected: &str, provided: &str) -> bool {
    let expected = expected.as_bytes();
    let provided = provided.as_bytes();
    let mut diff = expected.len() ^ provided.len();
    for (index, &byte) in expected.iter().enumerate() {
        let other = provided.get(index).copied().unwrap_or(0);
        diff |= usize::from(byte ^ other);
    }
    diff == 0
}

/// 校验 HTTP MCP 请求的 `Origin` 头（存在时仅允许回环来源，防浏览器跨站/DNS 重绑定调用本地服务）。
fn is_allowed_origin(origin: &str) -> bool {
    let Some(rest) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    if rest.is_empty()
        || rest.contains(['/', '?', '#', '@', '\\'])
        || rest.bytes().any(|byte| byte.is_ascii_whitespace())
    {
        return false;
    }
    let host = if let Some(inner) = rest.strip_prefix('[') {
        let Some((ipv6, tail)) = inner.split_once(']') else {
            return false;
        };
        if !tail.is_empty() && !tail.starts_with(':') {
            return false;
        }
        ipv6
    } else {
        rest.rsplit_once(':').map_or(rest, |(host, _)| host)
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// HTTP MCP 单次请求体上限（1 MiB）。
const MAX_HTTP_MCP_BODY_BYTES: usize = 1024 * 1024;

/// HTTP MCP 安全护栏中间件：拒绝非回环浏览器 `Origin`（防跨站/DNS 重绑定）与超大请求体。
async fn guard_http_mcp_request(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse as _;

    if let Some(origin) = request
        .headers()
        .get(axum::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        && !is_allowed_origin(origin)
    {
        return (
            axum::http::StatusCode::FORBIDDEN,
            axum::Json(json!({
                "error": "forbidden_origin",
                "hint": "HTTP MCP 仅允许来自回环地址的浏览器 Origin"
            })),
        )
            .into_response();
    }
    if let Some(len) = request
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        && len > MAX_HTTP_MCP_BODY_BYTES
    {
        return (
            axum::http::StatusCode::PAYLOAD_TOO_LARGE,
            axum::Json(json!({
                "error": "payload_too_large",
                "max_bytes": MAX_HTTP_MCP_BODY_BYTES
            })),
        )
            .into_response();
    }
    next.run(request).await.into_response()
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
    if !is_loopback_host(addr) {
        if token.is_none() {
            return Err(CtlError::usage(format!("HTTP MCP 监听非回环地址 {addr} 时必须提供 --token"),
            )
            .with_hint(
                "加 --token <随机长串>，客户端用 Authorization: Bearer <token> 访问；或改绑 127.0.0.1:8765",
            ));
        }
        if token.is_some_and(|value| value.len() < 16) {
            return Err(
                CtlError::usage("HTTP MCP 监听非回环地址时 --token 至少 16 个字符")
                    .with_hint("用 openssl rand -hex 24 生成随机 token"),
            );
        }
    }
    let service = StreamableHttpService::new(
        || Ok(XhsMcp::new()),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default().with_json_response(true),
    );
    let mut app = axum::Router::new()
        .route("/mcp", axum::routing::any_service(service))
        .layer(axum::extract::DefaultBodyLimit::max(
            MAX_HTTP_MCP_BODY_BYTES,
        ))
        .layer(axum::middleware::from_fn(guard_http_mcp_request));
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
                            let (scheme, token) = value.split_once(' ')?;
                            scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
                        })
                        .or_else(|| {
                            request
                                .headers()
                                .get("x-xhsctl-token")
                                .and_then(|value| value.to_str().ok())
                        });
                    if provided.is_some_and(|provided| constant_time_eq(&expected, provided)) {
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
        .map_err(|err| CtlError::failure(format!("绑定 {addr} 失败: {err}")))?;
    let local = listener
        .local_addr()
        .map_err(|err| CtlError::failure(err.to_string()))?;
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
        .map_err(|err| CtlError::failure(format!("MCP HTTP 服务异常: {err}")))?;
    Ok(())
}

fn log(message: &str) {
    eprintln!("{message}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq_checks_full_token() {
        assert!(constant_time_eq("secret-token", "secret-token"));
        assert!(!constant_time_eq("secret-token", "secret-tokeX"));
        assert!(!constant_time_eq("secret-token", "secret"));
        assert!(!constant_time_eq("secret", "secret-token"));
        assert!(!constant_time_eq("secret", ""));
    }

    #[test]
    fn allowed_origin_permits_only_loopback() {
        assert!(is_allowed_origin("http://localhost:3000"));
        assert!(is_allowed_origin("http://127.0.0.1:8765"));
        assert!(is_allowed_origin("https://[::1]:8443"));
        assert!(!is_allowed_origin("https://evil.example"));
        assert!(!is_allowed_origin("http://localhost.evil.com"));
        assert!(!is_allowed_origin("null"));
    }

    #[test]
    fn apply_controls_projects_dotted_fields_and_summary() {
        let data = json!({"items": [
            {
                "id": "n1",
                "note_card": {
                    "display_title": "标题",
                    "user": {"nickname": "作者"},
                    "interact_info": {"liked_count": "10"}
                },
                "xsec_token": "tok",
                "extra": 1
            }
        ]});
        let args = serde_json::json!({"fields": ["id", "note_card.display_title", "note_card.user.nickname"]})
            .as_object()
            .expect("args")
            .clone();
        let out = apply_controls(data.clone(), &args);
        assert_eq!(out["items"][0]["id"], "n1");
        assert_eq!(out["items"][0]["note_card.display_title"], "标题");
        assert_eq!(out["items"][0]["note_card.user.nickname"], "作者");
        assert!(out["items"][0].get("extra").is_none());

        let summary_args = serde_json::json!({"summary": true})
            .as_object()
            .expect("args")
            .clone();
        let out = apply_controls(data, &summary_args);
        assert_eq!(out["items"][0]["id"], "n1");
        assert_eq!(out["items"][0]["note_card.display_title"], "标题");
        assert_eq!(out["items"][0]["xsec_token"], "tok");
        assert!(out["items"][0].get("extra").is_none());

        let limit_args = serde_json::json!({"limit": 0})
            .as_object()
            .expect("args")
            .clone();
        let out = apply_controls(json!({"items": [1, 2]}), &limit_args);
        assert_eq!(out["truncated"], true);
    }

    #[test]
    fn apply_controls_limit_boundaries_and_field_priority() {
        let items = |count: usize| {
            json!({
                "items": (0..count)
                    .map(|index| json!({
                        "id": index,
                        "note_card": {"display_title": format!("t{index}")}
                    }))
                    .collect::<Vec<_>>()
            })
        };
        let args = |value: Value| value.as_object().expect("args").clone();

        // limit == len：不截断、不标 truncated。
        let out = apply_controls(items(2), &args(json!({"limit": 2})));
        assert_eq!(out["items"].as_array().expect("items").len(), 2);
        assert_eq!(out["count"], 2);
        assert!(out.get("truncated").is_none(), "未超出不应标 truncated");

        // limit > len：不标 truncated，count 为实际条数。
        let out = apply_controls(items(2), &args(json!({"limit": 500})));
        assert_eq!(out["items"].as_array().expect("items").len(), 2);
        assert_eq!(out["count"], 2);
        assert!(out.get("truncated").is_none());

        // limit == 0：全部截断，仍标 truncated。
        let out = apply_controls(items(2), &args(json!({"limit": 0})));
        assert_eq!(out["items"].as_array().expect("items").len(), 0);
        assert_eq!(out["count"], 0);
        assert_eq!(out["truncated"], true);

        // fields 优先于 summary（同时给出时按 fields 投影）。
        let out = apply_controls(items(1), &args(json!({"fields": ["id"], "summary": true})));
        assert_eq!(out["items"][0], json!({"id": 0}));

        // summary=true 仅作用于含 note_card 的条目，其余条目原样保留。
        let out = apply_controls(
            json!({"items": [{"id": "a", "x": 1}]}),
            &args(json!({"summary": true})),
        );
        assert_eq!(out["items"][0], json!({"id": "a", "x": 1}));

        // 点路径未命中不产生 null 字段。
        let out = apply_controls(
            items(1),
            &args(json!({"fields": ["id", "note_card.missing.path"]})),
        );
        assert_eq!(out["items"][0], json!({"id": 0}));
    }
}
