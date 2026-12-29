//! `xhsctl` 命令行入口：登录、状态、读接口与输出信封。
//!
//! 输出约定（计划 §5.4）：
//! - `--format auto`：tty → 表格/摘要；管道 → JSON；
//! - 成功：`{ok:true, schema_version:1, data, error:null, meta}` 写 stdout；
//! - 失败：按退出码 0–8 退出，JSON 模式下 error 也走信封，提示写 stderr。

use std::fmt::Write as _;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::{CommandFactory, Parser, Subcommand};
use serde::Serialize;
use serde_json::{Value, json};

use xhsctl_core::analytics::{assign_ranks, note_report, previous_comparison, render_report_html};
use xhsctl_core::api::{
    ApiError, ApiResult, AuthError, Collected, CreatorApi, CreatorLoginClient, CreatorLoginError,
    CreatorProfile, CreatorUserInfo, LiveApi, MAX_ITEMS_LIMIT, PcApi, PcAuth, PcAuthInput,
    PcLoginClient, PgyClient, PostNoteInput, PushClient, QfClient, SearchNoteParams, SignFormat,
    TrendingQueriesParams, UploadMediaResult, extract_first_url, is_short_link, no_water_img_url,
    parse_note_url, resolve_short_link,
};
use xhsctl_core::calendar::{add_days, datetime_from_ms, days_from_date, today_from_ms};
use xhsctl_core::creator_analytics::{
    normalize_creator_note_analytics, normalize_creator_note_detail, normalize_creator_profile,
    normalize_creator_stats, parse_creator_note_id,
};
use xhsctl_core::db::{Db, MetricPoint, NewPublish, TrackedNote};
use xhsctl_core::download::{DownloadLimits, download_media_to_dir_with};
use xhsctl_core::error::{CtlError, ErrorKind};
use xhsctl_core::http::HostCookieStore;
use xhsctl_core::http::cookies::{cookie_header, normalize_cookie_input};
use xhsctl_core::model::{
    analyze_comments, analyze_notes, dedupe_note_items, extract_note_summary, extract_xhscdn_urls,
    normalize_comment_rows, normalize_note_detail, normalize_note_rows, note_item_id,
    note_item_title, note_item_user, note_item_xsec_token, sanitize_segment,
};
use xhsctl_core::publish_check::{ImageInfo, PublishCheckInput, VideoInfo, check_publish};
use xhsctl_core::session::now_ms;
use xhsctl_core::store::{
    BudgetStore, CreatorSessionStore, IndexEntry, IndexStore, RiskState, RiskStore,
    SavedCreatorSession, SavedSession, SearchSessionStore, SessionStore,
};
use xhsctl_core::vm::WebsectigaVm;
use xhsctl_core::xlsx::{Cell, Sheet, Workbook};

mod mcp;

const SCHEMA_VERSION: u32 = 1;

#[derive(Parser)]
#[command(
    name = "xhsctl",
    version,
    about = "小红书的控制面：CLI + MCP（学习用途，禁止商用）"
)]
struct Cli {
    /// 输出格式：auto | json | table
    #[arg(long, global = true, default_value = "auto")]
    format: String,
    /// 签名格式：xys（默认）| xyw（仅对 user_posted/otherinfo/like/collect 数据接口生效）
    #[arg(long, global = true, default_value = "xys", value_parser = ["xys", "xyw"])]
    sign_format: String,
    #[command(subcommand)]
    command: Command,
}

/// 全局签名格式（CLI 单次进程内有效；`load_api` 读取）。
static SIGN_FORMAT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// 是否运行在 MCP 常驻服务模式（跨工具调用共享限流桶）。
static MCP_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// MCP 进程内共享的令牌桶（跨工具调用保持 1 rps / 突发 3 / 日预算）。
static MCP_SHARED_LIMITER: std::sync::OnceLock<xhsctl_core::policy::RateLimiter> =
    std::sync::OnceLock::new();

/// MCP 模式下复用进程级共享限流器；CLI 单次进程保持独立限流器。
pub(crate) fn mcp_share_limiter(
    limiter: xhsctl_core::policy::RateLimiter,
) -> xhsctl_core::policy::RateLimiter {
    if MCP_MODE.load(std::sync::atomic::Ordering::SeqCst) {
        MCP_SHARED_LIMITER.get_or_init(|| limiter).clone()
    } else {
        limiter
    }
}

fn selected_sign_format() -> SignFormat {
    if SIGN_FORMAT.get().is_some_and(|value| value == "xyw") {
        SignFormat::Xyw
    } else {
        SignFormat::Xys
    }
}

/// MCP 子命令（缺省时启动服务）。
#[derive(Subcommand)]
enum McpAction {
    /// 把 xhsctl mcp 写入各 Agent 的 MCP 配置（先备份原文件）
    Install {
        /// 目标客户端：auto | claude-code | claude-desktop | cursor | gemini | codex
        #[arg(long, default_value = "auto")]
        client: String,
    },
}

/// 技能子命令。
#[derive(Subcommand)]
enum SkillAction {
    /// 安装全部内置技能到 ~/.agents/skills/，并创建空白本机账号资料模板
    Install {
        /// 技能根目录（缺省 ~/.agents/skills/；技能按名称安装到子目录）
        #[arg(long)]
        dir: Option<String>,
    },
}

/// 创作者平台（Creator）子命令。
#[derive(Subcommand)]
enum CreatorAction {
    /// 登录创作者平台并保存会话（默认扫码；--phone 手机号验证码）
    Login {
        /// 手机号（未给 --code 时发送验证码并从 stdin 读取）
        #[arg(long)]
        phone: Option<String>,
        /// 短信验证码（给出后不再重复发送）
        #[arg(long)]
        code: Option<String>,
        /// 手机区号
        #[arg(long, default_value = "86")]
        zone: String,
        /// 扫码时把二维码另存为 SVG 图片文件（无头/远程扫码用；仅扫码模式）
        #[arg(long)]
        qr_out: Option<PathBuf>,
    },
    /// 查看 Creator 会话状态
    Status,
    /// 清除 Creator 会话
    Logout,
    /// 创作者账号信息（user/info）
    Me,
    /// 创作者账号资料（粉丝/关注/获赞/成长等级）
    Profile,
    /// 创作者数据总览（观看/曝光/完播/互动/涨粉，含每日趋势）
    Stats {
        /// 统计周期：seven（7 天）| thirty（30 天）
        #[arg(long, default_value = "seven", value_parser = ["seven", "thirty"])]
        period: String,
    },
    /// 单篇笔记数据详情（基础/互动/观看来源/观众画像/趋势）
    NoteDetail {
        /// 笔记 ID 或 Creator 笔记详情 URL
        note: String,
    },
    /// 已发布作品列表
    Notes {
        /// 标签页
        #[arg(long, default_value_t = 0)]
        tab: i64,
        /// 最多返回条数
        #[arg(long)]
        limit: Option<usize>,
        /// 拉取 Creator 数据中心逐篇指标（观看/点赞/收藏/粉丝增长/完播等）
        #[arg(long)]
        with_metrics: bool,
    },
    /// 搜索话题
    Topics {
        /// 话题关键词
        keyword: String,
    },
    /// 发布图文/视频笔记（默认 dry-run 预览；加 --yes 才真正发布，单次执行）
    Publish {
        /// 标题（使用 --from-topic 时可省略，默认取选题关键词）
        #[arg(long)]
        title: Option<String>,
        /// 正文
        #[arg(long, default_value = "")]
        desc: String,
        /// 话题（逗号分隔）
        #[arg(long)]
        topics: Option<String>,
        /// 图片路径（逗号分隔，可重复 --images）
        #[arg(long, value_delimiter = ',')]
        images: Vec<String>,
        /// 从素材库按 ID 复用图片（逗号分隔）
        #[arg(long, value_delimiter = ',')]
        asset_ids: Vec<i64>,
        /// 视频路径（视频发布；与 --images 二选一）
        #[arg(long)]
        video: Option<String>,
        /// 地点关键词
        #[arg(long)]
        location: Option<String>,
        /// 可见范围：0 公开（默认）/ 1 仅自己 / 2 互关
        #[arg(long, default_value_t = 0)]
        privacy: i64,
        /// 定时发布（毫秒时间戳字符串）
        #[arg(long)]
        post_time: Option<String>,
        /// 只预览，不发送任何请求（默认也是预览）
        #[arg(long)]
        dry_run: bool,
        /// 关联选题库 ID（发布成功后自动把该选题标记为 published 并记录 note_id）
        #[arg(long)]
        topic_id: Option<i64>,
        /// 从选题库 ID 带入标题/正文（未给 --title 时用选题关键词，未给 --desc 时用调研结论），并关联该选题
        #[arg(long)]
        from_topic: Option<i64>,
        /// 确认执行写操作（一次性）
        #[arg(long)]
        yes: bool,
    },
    /// 本地发布历史（publish_history）
    History {
        /// 最多返回条数（默认 20，上限 500）
        #[arg(long)]
        limit: Option<usize>,
    },
    /// 用已上传的 fileIds 重试提交一条失败的发布记录（写操作：需要 --yes 单次执行）
    Retry {
        /// 发布历史 ID（creator history 中的 id）
        history_id: i64,
        /// 确认执行写操作（一次性）
        #[arg(long)]
        yes: bool,
    },
}

/// 素材库子命令（本地 SQLite assets 表）。
#[derive(Subcommand)]
enum AssetAction {
    /// 登记图片 / 视频到素材库（视频自动抽取首帧封面缓存）
    Add {
        /// 文件路径（可多个）
        #[arg(required = true)]
        paths: Vec<String>,
        /// 标签（逗号分隔）
        #[arg(long, default_value = "")]
        tags: String,
    },
    /// 列出素材
    List {
        /// 过滤类型：image / video
        #[arg(long)]
        kind: Option<String>,
        /// 按标签子串过滤
        #[arg(long)]
        tag: Option<String>,
        /// 最多返回条数（默认 50，上限 500）
        #[arg(long)]
        limit: Option<usize>,
    },
    /// 递归扫描目录，批量登记受支持的图片 / 视频
    Scan {
        /// 目录路径
        dir: String,
        /// 标签（逗号分隔）
        #[arg(long, default_value = "")]
        tags: String,
        /// 递归子目录
        #[arg(long)]
        recursive: bool,
    },
    /// 移除素材登记（不删除磁盘文件）
    Remove {
        /// 素材 ID
        id: i64,
    },
}

/// 直播域子命令。
#[derive(Subcommand)]
enum LiveAction {
    /// 直播分类
    Categories,
    /// 广场直播列表
    Square {
        /// 来源
        #[arg(long, default_value_t = 13)]
        source: i64,
        /// 分类
        #[arg(long, default_value = "")]
        category: String,
        /// 前置来源
        #[arg(long, default_value = "")]
        pre_source: String,
        /// 条数
        #[arg(long, default_value_t = 27)]
        size: i64,
    },
    /// 直播间当前信息
    Room {
        /// 直播间 ID
        room_id: String,
    },
    /// 直播间只读监听（接收弹幕/礼物/进场事件，不发任何消息；有界时长）
    Listen {
        /// 直播间 ID
        room_id: String,
        /// 监听秒数（上限 300）
        #[arg(long, default_value_t = 30)]
        seconds: u64,
        /// 最多记录事件数（默认 200，上限 500）
        #[arg(long)]
        max_events: Option<usize>,
    },
}

/// 通知只读子命令（@ / 赞藏 / 新关注 / 待处理清单）。
#[derive(Subcommand)]
enum NotifyAction {
    /// 未读计数（unread_count）
    Unread,
    /// @ 我的提醒
    Mentions {
        /// 最多返回条数（默认 50，上限 500）
        #[arg(long)]
        limit: Option<usize>,
    },
    /// 赞与收藏
    Likes {
        /// 最多返回条数（默认 50，上限 500）
        #[arg(long)]
        limit: Option<usize>,
    },
    /// 新增关注
    Connections {
        /// 最多返回条数（默认 50，上限 500）
        #[arg(long)]
        limit: Option<usize>,
    },
    /// 待处理清单（未读计数 + @ 提醒 + 私信未读会话聚合，只读）
    Inbox {
        /// 每类最多条数（默认 20，上限 500）
        #[arg(long)]
        limit: Option<usize>,
    },
}

/// 私信（IM）子命令。
#[derive(Subcommand)]
enum ImAction {
    /// 会话列表
    Chats {
        /// 条数
        #[arg(long, default_value_t = 100)]
        limit: i64,
        /// 页码
        #[arg(long, default_value_t = 0)]
        page: i64,
    },
    /// 与某个用户的私信历史
    History {
        /// 对方 user_id
        user_id: String,
        /// 条数
        #[arg(long, default_value_t = 30)]
        limit: i64,
    },
    /// 未读消息
    Unread,
    /// 关注列表
    Following {
        /// 页码
        #[arg(long, default_value_t = 1)]
        page: i64,
        /// 每页条数
        #[arg(long, default_value_t = 200)]
        size: i64,
    },
    /// 未读聚合 + 待处理会话清单（只读）
    Inbox {
        /// 最多返回条数（默认 20，上限 500）
        #[arg(long)]
        limit: Option<usize>,
    },
    /// 发送一条私信（写操作：需要 --yes，单次执行并写审计）
    Send {
        /// 接收方 user_id
        receiver: String,
        /// 文本内容
        #[arg(long)]
        content: String,
        /// 确认执行写操作
        #[arg(long)]
        yes: bool,
    },
}

/// 可选外部扩展桥子命令。
#[derive(Subcommand)]
enum ExtAction {
    /// 检测 OpenCLI 是否安装及可桥接的只读命令
    Status,
    /// 通过 OpenCLI 执行小红书只读命令（白名单；写入/互动命令不桥接）
    Opencli {
        /// 例如：xiaohongshu ask "问题" --timeout 90
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        args: Vec<String>,
    },
}

/// 风控状态子命令（461/471 后的人工验证交接）。
#[derive(Subcommand)]
enum RiskAction {
    /// 查看当前风控暂停/恢复状态
    Status,
    /// 显示人工验证步骤；加 --qr 启动官方 redcaptcha 二维码验证（需 App 扫码）
    Verify {
        /// 启动官方二维码验证流程（需要已登录会话与待验证的 461/471 记录）
        #[arg(long)]
        qr: bool,
        /// 把验证二维码另存为 SVG 图片文件（无头/远程扫码用；给出时等同 --qr）
        #[arg(long)]
        qr_out: Option<PathBuf>,
    },
    /// 人工验证完成后解除暂停并启用限流减半
    Clear,
}

/// 审计日志子命令（只读）。
#[derive(Subcommand)]
enum AuditAction {
    /// 查看本地审计记录（最新在前）
    List {
        /// 最多返回条数（默认 50，上限 500）
        #[arg(long)]
        limit: Option<usize>,
        /// 只看某个动作（如 creator_publish / im_send）
        #[arg(long)]
        action: Option<String>,
        /// 最近 N 天（0 表示不限时间）
        #[arg(long, default_value_t = 30)]
        days: i64,
    },
}

/// 选题库（本地）子命令。
#[derive(Subcommand)]
enum TopicAction {
    /// 新增选题
    Add {
        /// 选题关键词
        keyword: String,
        /// 调研结论 / 备注
        #[arg(long, default_value = "")]
        conclusion: String,
        /// 关联笔记 ID
        #[arg(long)]
        note_id: Option<String>,
        /// 关联笔记标题
        #[arg(long)]
        note_title: Option<String>,
        /// 状态：idea / planned / drafted / published / dropped
        #[arg(long, default_value = "idea")]
        status: String,
        /// 计划发布日期（YYYY-MM-DD）
        #[arg(long)]
        plan_date: Option<String>,
    },
    /// 列出选题（可按状态 / 关键词过滤）
    List {
        /// 按状态过滤
        #[arg(long)]
        status: Option<String>,
        /// 按关键词子串过滤（本地检索）
        #[arg(long)]
        keyword: Option<String>,
        /// 最多返回条数（默认 50，上限 500）
        #[arg(long)]
        limit: Option<usize>,
    },
    /// 更新选题
    Update {
        /// 选题 ID
        id: i64,
        /// 状态：idea / planned / drafted / published / dropped
        #[arg(long)]
        status: Option<String>,
        /// 调研结论 / 备注
        #[arg(long)]
        conclusion: Option<String>,
        /// 计划发布日期
        #[arg(long)]
        plan_date: Option<String>,
        /// 关联笔记 ID
        #[arg(long)]
        note_id: Option<String>,
        /// 关联笔记标题
        #[arg(long)]
        note_title: Option<String>,
    },
    /// 删除选题
    Remove {
        /// 选题 ID
        id: i64,
    },
    /// 内容日历：按计划发布日分组（未来 N 天 + 逾期未完成）
    Calendar {
        /// 查看未来天数（默认 30，范围 1–365）
        #[arg(long, default_value_t = 30)]
        days: i64,
        /// 以指定日期作为今天（YYYY-MM-DD，默认 UTC 今天；便于复盘/测试）
        #[arg(long)]
        as_of: Option<String>,
        /// 额外输出 Markdown 内容日历
        #[arg(long)]
        md: Option<String>,
    },
}

/// 对标账号（本地）子命令。
#[derive(Subcommand)]
enum BenchmarkAction {
    /// 新增 / 更新对标账号
    Add {
        /// 用户主页链接或 user_id
        user: String,
        /// 昵称
        #[arg(long, default_value = "")]
        name: String,
        /// 备注（关注点 / 对标原因）
        #[arg(long, default_value = "")]
        note: String,
        /// 标签（逗号分隔）
        #[arg(long, default_value = "")]
        tags: String,
    },
    /// 列出对标账号
    List {
        /// 按标签子串过滤
        #[arg(long)]
        tag: Option<String>,
        /// 最多返回条数（默认 50，上限 500）
        #[arg(long)]
        limit: Option<usize>,
    },
    /// 删除对标账号
    Remove {
        /// 对标账号 user_id
        user_id: String,
    },
    /// 抓取对标账号近期笔记并分析（互动分布 / 标题高频词 / 代表笔记，只读）
    Analyze {
        /// 用户主页链接或 user_id
        user: String,
        /// 最多抓取条数（默认 30，上限 500）
        #[arg(long)]
        limit: Option<usize>,
        /// 额外输出 Markdown 对标分析简报
        #[arg(long)]
        md: Option<String>,
    },
}

/// 发现类只读接口子命令（热搜 / 频道 / onebox / 筛选 / board / dqa）。
#[derive(Subcommand)]
enum DiscoverAction {
    /// 热搜词（search/trending/query）
    Trending {
        /// 来源
        #[arg(long, default_value = "UserPage")]
        source: String,
        /// 类型
        #[arg(long = "type", default_value = "trend")]
        search_type: String,
    },
    /// 首页全部频道
    Channels,
    /// 搜索 onebox（用户 / 话题直达）
    Onebox {
        /// 关键词
        keyword: String,
        /// 业务类型
        #[arg(long, default_value = "web_search_user")]
        biz_type: String,
        /// 复用已有 search_id
        #[arg(long)]
        search_id: Option<String>,
        /// 复用已有 request_id
        #[arg(long)]
        request_id: Option<String>,
    },
    /// 搜索筛选项（需要 search_id）
    Filter {
        /// 关键词
        keyword: String,
        /// 搜索返回的 search_id
        #[arg(long)]
        search_id: String,
    },
    /// 用户 board（user_id / num / page）
    Board {
        /// 用户 ID
        user_id: String,
        /// 每页条数
        #[arg(long, default_value_t = 15)]
        num: i64,
        /// 页码
        #[arg(long, default_value_t = 1)]
        page: i64,
    },
    /// dqa 推荐（需要浏览器捕获的 source，如 diandian）
    Dqa {
        /// 来源标识
        source: String,
    },
    /// 搜索联想词（search/recommend）
    Suggest {
        /// 关键词
        keyword: String,
    },
}

/// 蒲公英（只读）子命令。
#[derive(Subcommand)]
enum PgyAction {
    /// 内容类目树
    Categories,
    /// 博主列表（默认单页；--limit 自动翻页聚合）
    Users {
        /// 页码
        #[arg(long, default_value_t = 1)]
        page: i64,
        /// 聚合到指定条数（设置后忽略 page）
        #[arg(long)]
        limit: Option<usize>,
        /// 内容标签 JSON（如 {"taxonomy1Tag":"美妆"}）
        #[arg(long)]
        content_tag: Option<String>,
    },
    /// 博主数据概览
    User {
        /// 博主 user_id
        user_id: String,
    },
    /// 粉丝画像
    Fans {
        /// 博主 user_id
        user_id: String,
    },
    /// 粉丝趋势
    FansHistory {
        /// 博主 user_id
        user_id: String,
    },
    /// 笔记数据
    Notes {
        /// 博主 user_id
        user_id: String,
    },
    /// 当前蒲公英账号信息（user/info）
    SelfInfo,
}

/// 千帆（只读）子命令。
#[derive(Subcommand)]
enum QfAction {
    /// 类目列表
    Categories,
    /// 分销博主列表（choice 形如 -1 / 0 / 0(1,2)-1）
    Users {
        /// 类目选择串
        #[arg(long, default_value = "-1")]
        choice: String,
        /// 页码
        #[arg(long, default_value_t = 1)]
        page: i64,
        /// 聚合到指定条数（设置后忽略 page）
        #[arg(long)]
        limit: Option<usize>,
    },
    /// 博主详情概览
    User {
        /// 博主 user_id
        user_id: String,
    },
    /// 合作类目
    Cooperation {
        /// 博主 user_id
        user_id: String,
    },
    /// 合作店铺
    Shop {
        /// 博主 user_id
        user_id: String,
    },
    /// 合作商品
    Item {
        /// 博主 user_id
        user_id: String,
    },
    /// 粉丝画像
    Fans {
        /// 博主 user_id
        user_id: String,
    },
}

/// 批量采集导出子命令（按 `昵称_user_id/标题_note_id` 建目录 + info.json + detail.txt + CSV）。
#[derive(Subcommand)]
enum CollectAction {
    /// 采集单条笔记（链接 / note_id / 短序号）
    Note {
        /// 笔记链接 / note_id / 短序号
        note: String,
        /// 输出根目录
        #[arg(long, default_value = "xhsctl-collect")]
        out: String,
        /// 同时下载图片 / 视频到 media/ 目录
        #[arg(long)]
        with_media: bool,
        /// 额外写出 notes.xlsx（Excel 汇总表）
        #[arg(long)]
        xlsx: bool,
        /// 显式 xsec_token（覆盖 URL / 缓存中的 token）
        #[arg(long)]
        xsec_token: Option<String>,
        /// 显式 xsec_source（默认 pc_search）
        #[arg(long)]
        xsec_source: Option<String>,
    },
    /// 采集用户主页的全部笔记
    User {
        /// 用户主页链接
        url: String,
        /// 输出根目录
        #[arg(long, default_value = "xhsctl-collect")]
        out: String,
        /// 最多采集条数（默认 20，上限 500）
        #[arg(long)]
        limit: Option<usize>,
        /// 同时下载图片 / 视频到每条笔记的 media/ 目录
        #[arg(long)]
        with_media: bool,
        /// 额外写出 notes.xlsx（Excel 汇总表）
        #[arg(long)]
        xlsx: bool,
        /// 不抓取每条笔记详情（更快、更省预算；列表条目信息直接归档；与 --with-media 互斥）
        #[arg(long)]
        no_detail: bool,
    },
    /// 按关键词搜索采集
    Search {
        /// 搜索关键词
        keyword: String,
        /// 输出根目录
        #[arg(long, default_value = "xhsctl-collect")]
        out: String,
        /// 采集条数（默认 20，上限 500）
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// 同时下载图片 / 视频到每条笔记的 media/ 目录
        #[arg(long)]
        with_media: bool,
        /// 额外写出 notes.xlsx（Excel 汇总表）
        #[arg(long)]
        xlsx: bool,
        /// 不抓取每条笔记详情（更快、更省预算；列表条目信息直接归档；与 --with-media 互斥）
        #[arg(long)]
        no_detail: bool,
        /// 排序：0 综合 1 最新 2 最多点赞 3 最多评论 4 最多收藏
        #[arg(long, default_value_t = 0)]
        sort: i64,
        /// 时间范围：0 不限 1 一天内 2 一周内 3 半年内
        #[arg(long, default_value_t = 0)]
        note_time: i64,
        /// 笔记类型：0 不限 1 视频 2 普通
        #[arg(long, default_value_t = 0)]
        note_type: i64,
    },
}

/// 配置展示子命令（只读）。
#[derive(Subcommand)]
enum ConfigAction {
    /// 显示默认限流 / 重试参数与本地文件路径
    Show,
}

/// 指标库维护子命令。
#[derive(Subcommand)]
enum DbAction {
    /// 备份指标库（VACUUM INTO，不覆盖已有文件）
    Backup {
        /// 备份文件路径
        #[arg(long, default_value = "xhsctl-backup.db")]
        out: String,
    },
    /// 用备份文件恢复指标库（先自动备份当前库；需要 --yes）
    Restore {
        /// 备份文件路径
        file: String,
        /// 确认覆盖当前指标库
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum Command {
    /// 登录并保存会话（默认扫码；--phone 手机号；--cookie 从文件/字符串导入）
    Login {
        /// 手机号（配合验证码登录；未给 --code 时发送验证码并从 stdin 读取）
        #[arg(long)]
        phone: Option<String>,
        /// 短信验证码（给出后不再重复发送）
        #[arg(long)]
        code: Option<String>,
        /// 手机区号
        #[arg(long, default_value = "86")]
        zone: String,
        /// Cookie 导入（文件路径或 "a1=...; web_session=..." 字符串）
        #[arg(long)]
        cookie: Option<String>,
        /// 扫码时把二维码另存为 SVG 图片文件（无头/远程扫码用；仅扫码模式）
        #[arg(long)]
        qr_out: Option<PathBuf>,
    },
    /// 清除本地会话
    Logout,
    /// 查看登录状态
    Status {
        /// 联网校验会话是否仍然有效（消耗 1 次请求预算；默认只读本地会话文件）
        #[arg(long)]
        verify: bool,
    },
    /// 自己的信息（user/me）
    Me,
    /// 搜索笔记（--users 搜用户；支持 6 维筛选）
    Search {
        /// 关键词
        query: String,
        /// 页码
        #[arg(long, default_value_t = 1)]
        page: i64,
        /// 排序：0 综合 1 最新 2 最多点赞 3 最多评论 4 最多收藏
        #[arg(long, default_value_t = 0)]
        sort: i64,
        /// 笔记类型：0 不限 1 视频笔记 2 普通笔记
        #[arg(long, default_value_t = 0)]
        note_type: i64,
        /// 时间范围：0 不限 1 一天内 2 一周内 3 半年内
        #[arg(long, default_value_t = 0)]
        note_time: i64,
        /// 已看范围：0 不限 1 已看过 2 未看过 3 已关注
        #[arg(long, default_value_t = 0)]
        note_range: i64,
        /// 距离：0 不限 1 同城 2 附近（别名 --pos-distance）
        #[arg(long = "distance", alias = "pos-distance", default_value_t = 0)]
        pos_distance: i64,
        /// 地理范围（JSON 对象或字符串）
        #[arg(long)]
        geo: Option<String>,
        /// 翻页拉取到指定条数（不设则单页）
        #[arg(long)]
        limit: Option<usize>,
        /// 搜用户而非笔记
        #[arg(long)]
        users: bool,
    },
    /// 评论只读聚合：高频词、作者回复率、待回复清单
    Comments {
        /// 笔记链接 / note_id / 短序号（最近列表第 N 条）
        url: String,
        /// 最多拉取一级评论条数（默认 100，上限 500）
        #[arg(long)]
        limit: Option<usize>,
        /// 额外输出 Markdown 评论分析简报
        #[arg(long)]
        md: Option<String>,
        /// 显式 xsec_token（覆盖 URL / 缓存中的 token）
        #[arg(long)]
        xsec_token: Option<String>,
        /// 显式 xsec_source（默认 pc_search）
        #[arg(long)]
        xsec_source: Option<String>,
    },
    /// 查看某条评论的二级回复（支持短序号 / URL / note_id）
    SubComments {
        /// 笔记链接 / note_id / 短序号（最近列表第 N 条）
        note: String,
        /// 一级评论 ID
        comment_id: String,
        /// 最多返回条数（默认 100，上限 500）
        #[arg(long)]
        limit: Option<usize>,
        /// 显式 xsec_token（覆盖 URL / 缓存中的 token）
        #[arg(long)]
        xsec_token: Option<String>,
        /// 显式 xsec_source（默认 pc_search）
        #[arg(long)]
        xsec_source: Option<String>,
    },
    /// 通知只读：unread / mentions / likes / connections / inbox
    Notify {
        #[command(subcommand)]
        action: NotifyAction,
    },
    /// 笔记详情（--comments 拉评论，可配合 --limit）
    Note {
        /// 笔记链接（含 xsec_token）、裸 note_id 或短序号（最近列表第 N 条）
        url: String,
        /// 拉取评论（一级 + 二级）
        #[arg(long)]
        comments: bool,
        /// 评论最多返回条数（默认 100，上限 500）
        #[arg(long)]
        limit: Option<usize>,
        /// 显式 xsec_token（覆盖 URL / 缓存中的 token）
        #[arg(long)]
        xsec_token: Option<String>,
        /// 显式 xsec_source（默认 pc_search）
        #[arg(long)]
        xsec_source: Option<String>,
    },
    /// 用户信息（--notes / --likes / --collects 拉对应列表）
    User {
        /// 用户主页链接
        url: String,
        /// 拉取全部笔记
        #[arg(long)]
        notes: bool,
        /// 拉取点赞过的笔记
        #[arg(long)]
        likes: bool,
        /// 拉取收藏的笔记
        #[arg(long)]
        collects: bool,
        /// 翻页聚合的最大条数（默认 100，上限 500）
        #[arg(long)]
        limit: Option<usize>,
    },
    /// 首页推荐
    Feed {
        /// 频道（homefeed_recommend / homefeed.food_v3 等，也可用别名 food/fashion/cosmetics/movie/career/love/home/gaming/travel/fitness）
        #[arg(long, default_value = "homefeed_recommend")]
        category: String,
        /// 拉取条数
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// 自检
    Doctor,
    /// 输出 shell 补全脚本（bash / zsh / fish / powershell / elvish）
    Completions {
        /// Shell 名称
        #[arg(value_parser = ["bash", "zsh", "fish", "powershell", "elvish"])]
        shell: String,
    },
    /// MCP 服务（stdio，或 --http 启动 Streamable HTTP）
    Mcp {
        /// 用 Streamable HTTP 监听（如 127.0.0.1:8765）；缺省 stdio
        #[arg(long)]
        http: Option<String>,
        /// HTTP 模式的访问令牌（Authorization: Bearer <token>；非回环地址必填）
        #[arg(long)]
        token: Option<String>,
        #[command(subcommand)]
        action: Option<McpAction>,
    },
    /// Agent 技能（SKILL.md）安装
    Skill {
        #[command(subcommand)]
        action: SkillAction,
    },
    /// 追踪笔记互动数据（写入本地 SQLite 指标库）；--all 刷新全部已追踪笔记
    Track {
        /// 笔记链接（含 xsec_token）
        url: Option<String>,
        /// 刷新全部已追踪笔记（复用库内 xsec_token）
        #[arg(long)]
        all: bool,
        /// --all 时最多刷新条数（默认 100，上限 500）
        #[arg(long)]
        limit: Option<usize>,
        /// 仅刷新超过 N 小时未采样的笔记（配合 --all，节省预算）
        #[arg(long)]
        stale_hours: Option<i64>,
        /// 从文件批量登记/更新笔记（每行一个链接/分享文案/短序号，# 开头为注释）
        #[arg(long)]
        file: Option<String>,
        /// 显式 xsec_token（仅配合单个笔记链接，覆盖 URL / 缓存中的 token）
        #[arg(long)]
        xsec_token: Option<String>,
        /// 显式 xsec_source（仅配合单个笔记链接，默认 pc_search）
        #[arg(long)]
        xsec_source: Option<String>,
    },
    /// 生成追踪笔记的增长报告（速率 / 每日分桶 / 拐点 / 同账号排名）
    Report {
        /// 统计窗口（天）
        #[arg(long, default_value_t = 7)]
        days: i64,
        /// 额外输出自包含 HTML 报告到指定文件
        #[arg(long)]
        html: Option<String>,
        /// 额外输出 XLSX 复盘工作簿到指定文件（Summary / Notes / Daily 工作表）
        #[arg(long)]
        xlsx: Option<String>,
    },
    /// 导出追踪数据（默认最新快照 CSV；--series 时间序列；--json 写 JSON；--xlsx 写 Excel）
    Export {
        /// 输出文件（默认 xhsctl-export.csv；--xlsx 时默认 xhsctl-export.xlsx）
        #[arg(long, default_value = "xhsctl-export.csv")]
        out: String,
        /// 导出时间序列（每行一个采样点 / JSON 内嵌全部采样 / XLSX 增加 Series 工作表）
        #[arg(long)]
        series: bool,
        /// 以 JSON 写出（默认 CSV）
        #[arg(long)]
        json: bool,
        /// 以 XLSX（Excel）写出；Notes 快照表 + 可选的 Series 时间序列表
        #[arg(long, conflicts_with = "json")]
        xlsx: bool,
    },
    /// 账号概览：近 N 天追踪表现 + 通知计数（--offline 只用本地库）
    Overview {
        /// 统计窗口（天）
        #[arg(long, default_value_t = 7)]
        days: i64,
        /// 不联网（只读本地指标库）
        #[arg(long)]
        offline: bool,
        /// 额外输出 Markdown 运营概览
        #[arg(long)]
        md: Option<String>,
    },
    /// 指标库维护：backup（备份）/ restore（恢复，需 --yes）
    Db {
        #[command(subcommand)]
        action: DbAction,
    },
    /// 配置与本地路径（只读）
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// 选题调研：搜索 + 聚合统计（中位数/分位数/标题词频）；--save 写入选题库
    Research {
        /// 关键词
        keyword: String,
        /// 搜索条数
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// 把本次调研结论写入本地选题库（topics）
        #[arg(long)]
        save: bool,
        /// 额外输出 Markdown 调研简报（结论/互动分布/高频词/代表笔记）
        #[arg(long)]
        md: Option<String>,
        /// 排序：0 综合 1 最新 2 最多点赞 3 最多评论 4 最多收藏
        #[arg(long, default_value_t = 0)]
        sort: i64,
        /// 时间范围：0 不限 1 一天内 2 一周内 3 半年内
        #[arg(long, default_value_t = 0)]
        note_time: i64,
        /// 笔记类型：0 不限 1 视频 2 普通
        #[arg(long, default_value_t = 0)]
        note_type: i64,
    },
    /// 选题库 / 内容日历（本地 SQLite）
    Topic {
        #[command(subcommand)]
        action: TopicAction,
    },
    /// 对标账号清单（本地 SQLite）
    Benchmark {
        #[command(subcommand)]
        action: BenchmarkAction,
    },
    /// 发现类只读接口：trending / channels / onebox / filter / board / dqa / suggest
    Discover {
        #[command(subcommand)]
        action: DiscoverAction,
    },
    /// 蒲公英（只读）：类目 / 博主列表 / 博主数据 / 粉丝
    Pgy {
        #[command(subcommand)]
        action: PgyAction,
    },
    /// 千帆（只读）：类目 / 分销博主列表 / 详情 / 合作 / 粉丝
    Qf {
        #[command(subcommand)]
        action: QfAction,
    },
    /// 批量采集导出（用户 / 搜索）：目录 + info.json + detail.txt + CSV
    Collect {
        #[command(subcommand)]
        action: CollectAction,
    },
    /// 风控状态：status / verify（人工验证步骤）/ clear（恢复并限流减半）
    Risk {
        #[command(subcommand)]
        action: RiskAction,
    },
    /// 审计日志（本地写操作记录）
    Audit {
        #[command(subcommand)]
        action: AuditAction,
    },
    /// 直播域读接口
    Live {
        #[command(subcommand)]
        action: LiveAction,
    },
    /// 私信（IM）读接口与单次发送
    Im {
        #[command(subcommand)]
        action: ImAction,
    },
    /// 创作者平台（Creator）：登录、作品、话题、发布、发布历史
    Creator {
        #[command(subcommand)]
        action: CreatorAction,
    },
    /// 素材库（本地登记、封面缓存、发布复用）
    Asset {
        #[command(subcommand)]
        action: AssetAction,
    },
    /// 下载笔记的图片/视频（去水印）
    Download {
        /// 笔记链接 / note_id / 短序号
        url: String,
        /// 输出目录
        #[arg(long, default_value = "xhsctl-downloads")]
        out: String,
        /// 显式 xsec_token（覆盖 URL / 缓存中的 token）
        #[arg(long)]
        xsec_token: Option<String>,
        /// 显式 xsec_source（默认 pc_search）
        #[arg(long)]
        xsec_source: Option<String>,
    },
    /// 点点 AI 问答（可选 OpenCLI 浏览器桥；需本机安装 opencli 与 Chrome 扩展）
    Ask {
        /// 问题
        query: String,
        /// 最长等待秒数（默认 90，1–180）
        #[arg(long)]
        timeout: Option<u32>,
        /// 最多引用来源数（默认 10，1–50）
        #[arg(long)]
        source_limit: Option<u32>,
    },
    /// 可选外部扩展桥（OpenCLI 只读能力）
    Ext {
        #[command(subcommand)]
        action: ExtAction,
    },
}

fn generate_completions(shell_name: &str) -> Result<String, CtlError> {
    let shell = shell_name.parse::<clap_complete::Shell>().map_err(|_| {
        CtlError::usage(format!(
            "不支持的 shell: {shell_name}（可用 bash / zsh / fish / powershell / elvish）"
        ))
    })?;
    let mut command = Cli::command();
    let mut buffer = Vec::new();
    clap_complete::generate(shell, &mut command, "xhsctl", &mut buffer);
    String::from_utf8(buffer).map_err(|err| CtlError::failure(format!("生成补全脚本失败: {err}")))
}

fn main() {
    let cli = Cli::parse();
    let _ = SIGN_FORMAT.set(cli.sign_format.clone());
    let json_mode = match cli.format.as_str() {
        "json" => true,
        "table" => false,
        _ => !std::io::stdout().is_terminal(),
    };
    let format = cli.format.clone();
    // 补全脚本直接写 stdout（不包 JSON 信封），便于重定向到 shell 配置
    if let Command::Completions { shell } = &cli.command {
        match generate_completions(shell) {
            Ok(script) => print!("{script}"),
            Err(err) => {
                eprintln!("错误: {}", err.message());
                std::process::exit(i32::from(err.exit_code().code()));
            }
        }
        return;
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("无法启动运行时: {err}");
            std::process::exit(i32::from(ErrorKind::Failure.exit_code().code()));
        }
    };
    // MCP 服务：stdout 是协议通道，日志只走 stderr
    if let Command::Mcp {
        http,
        token,
        action: None,
    } = &cli.command
    {
        MCP_MODE.store(true, std::sync::atomic::Ordering::SeqCst);
        let outcome = match http {
            Some(addr) => runtime.block_on(mcp::serve_http(addr, token.as_deref())),
            None => runtime.block_on(mcp::serve_stdio()),
        };
        if let Err(err) = outcome {
            eprintln!("错误: {}", err.message());
            eprintln!("提示: {}", err.hint_text());
            std::process::exit(i32::from(err.exit_code().code()));
        }
        return;
    }
    let outcome = runtime.block_on(run(cli));
    match outcome {
        Ok((data, meta)) => {
            if json_mode {
                print_envelope(true, &data, None, &meta);
            } else {
                print_table(&data, &meta);
            }
            let _ = format;
        }
        Err(err) => {
            let exit = err.exit_code();
            if json_mode {
                print_envelope(
                    false,
                    &Value::Null,
                    Some(&json!({
                        "kind": exit.name(),
                        "message": err.message(),
                        "hint": err.hint_text(),
                    })),
                    &json!({}),
                );
            }
            eprintln!("错误: {}", err.message());
            eprintln!("提示: {}", err.hint_text());
            std::process::exit(i32::from(exit.code()));
        }
    }
}

/// 输出信封：借用 `data` / `error` / `meta` 直接序列化，避免 `json!` 对整棵 JSON 树深拷贝。
#[derive(Serialize)]
struct Envelope<'a> {
    ok: bool,
    schema_version: u32,
    data: &'a Value,
    error: Option<&'a Value>,
    meta: &'a Value,
}

fn print_envelope(ok: bool, data: &Value, error: Option<&Value>, meta: &Value) {
    let envelope = Envelope {
        ok,
        schema_version: SCHEMA_VERSION,
        data,
        error,
        meta,
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let _ = writeln!(
        out,
        "{}",
        serde_json::to_string_pretty(&envelope).unwrap_or_default()
    );
}

#[expect(clippy::too_many_lines, reason = "终端表格按数据形状分支渲染")]
fn print_table(data: &Value, meta: &Value) {
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    // 复盘报告（report）：notes 数组 + summary
    if let Some(notes) = data.get("notes").and_then(Value::as_array) {
        let summary = data.get("summary").cloned().unwrap_or(Value::Null);
        let _ = writeln!(
            out,
            "近 {} 天 · 笔记 {} / 追踪 {} · 最新互动 {} · 增量 {} · 陈旧 {}",
            data.get("days").and_then(Value::as_i64).unwrap_or(0),
            summary.get("notes").and_then(Value::as_i64).unwrap_or(0),
            summary
                .get("tracked_total")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            summary
                .get("engagement_total_latest")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            summary
                .get("engagement_delta")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            summary.get("stale").and_then(Value::as_i64).unwrap_or(0),
        );
        if let Some(html_out) = data.get("html_out").and_then(Value::as_str) {
            let _ = writeln!(out, "HTML 报告: {html_out}");
        }
        let _ = writeln!(
            out,
            "{:<4} {:<36} {:>10} {:>8} {:>10} 陈旧",
            "#", "标题", "最新互动", "增量", "增量/小时"
        );
        for note in notes {
            let title: String = note
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("-")
                .chars()
                .take(34)
                .collect();
            let latest = note
                .pointer("/latest/engagement_total")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let delta = note
                .pointer("/delta/engagement")
                .and_then(Value::as_i64)
                .map_or_else(|| "-".to_owned(), |value| format!("{value:+}"));
            let rate = note
                .pointer("/rates/engagement_per_hour")
                .and_then(Value::as_f64)
                .map_or_else(|| "-".to_owned(), |value| format!("{value:.2}"));
            let stale = if note.get("stale").and_then(Value::as_bool).unwrap_or(false) {
                "陈旧"
            } else {
                ""
            };
            let rank = note.get("rank").and_then(Value::as_i64).unwrap_or(0);
            let _ = writeln!(
                out,
                "{rank:<4} {title:<36} {latest:>10} {delta:>8} {rate:>10} {stale}"
            );
        }
        return;
    }
    // 运营总览（overview）：notes 对象 + ops
    if let (Some(notes), Some(ops)) = (
        data.get("notes").and_then(Value::as_object),
        data.get("ops").and_then(Value::as_object),
    ) {
        let _ = writeln!(
            out,
            "近 {} 天 · 追踪 {} 篇 · 最新互动 {} · 增量 {}",
            data.get("days").and_then(Value::as_i64).unwrap_or(0),
            notes
                .get("tracked_total")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            notes
                .get("engagement_total_latest")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            notes
                .get("engagement_delta")
                .and_then(Value::as_i64)
                .unwrap_or(0),
        );
        let risk_label = if ops.get("risk_active").and_then(Value::as_bool) == Some(true) {
            ops.get("risk_status")
                .and_then(Value::as_i64)
                .map_or_else(|| "暂停".to_owned(), |status| format!("暂停({status})"))
        } else if ops.get("risk_rate_halved").and_then(Value::as_bool) == Some(true) {
            "正常(限流减半)".to_owned()
        } else {
            "正常".to_owned()
        };
        let _ = writeln!(
            out,
            "运维: 风控={risk_label} 预算已用/剩余={}/{} 发布失败={} 对标账号={}",
            ops.get("budget_used_today")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            ops.get("budget_remaining_today")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            ops.get("publish_failed")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            ops.get("benchmarks").and_then(Value::as_i64).unwrap_or(0),
        );
        if let Some(upcoming) = ops.get("upcoming_topics").and_then(Value::as_array) {
            for topic in upcoming {
                let _ = writeln!(
                    out,
                    "  待发: {} {} [{}]",
                    topic
                        .get("plan_date")
                        .and_then(Value::as_str)
                        .unwrap_or("-"),
                    topic.get("keyword").and_then(Value::as_str).unwrap_or("-"),
                    topic.get("status").and_then(Value::as_str).unwrap_or("-"),
                );
            }
        }
        if let Some(account) = data.get("account").and_then(Value::as_object) {
            let _ = writeln!(
                out,
                "账号: {} ({})",
                account
                    .get("nickname")
                    .and_then(Value::as_str)
                    .unwrap_or("-"),
                account
                    .get("user_id")
                    .and_then(Value::as_str)
                    .unwrap_or("-")
            );
        }
        if let Some(top) = notes.get("top").and_then(Value::as_array) {
            for note in top {
                let _ = writeln!(
                    out,
                    "  Top: {}\t{}",
                    note.get("title").and_then(Value::as_str).unwrap_or("-"),
                    note.pointer("/latest/engagement_total")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                );
            }
        }
        if let Some(notifications) = data.get("notifications").filter(|value| !value.is_null()) {
            let _ = writeln!(
                out,
                "通知: {}",
                serde_json::to_string(notifications).unwrap_or_default()
            );
        }
        if let Some(reason) = data.get("notifications_skipped").and_then(Value::as_str) {
            let _ = writeln!(out, "通知（跳过）: {reason}");
        }
        return;
    }
    // 评论分析（comments）：note_id + analysis.top_comments
    if let (Some(note_id), Some(analysis)) = (
        data.get("note_id").and_then(Value::as_str),
        data.get("analysis"),
    ) && analysis.get("top_comments").is_some()
    {
        let rate = analysis["author_reply_rate"]
            .as_f64()
            .map_or_else(|| "-".to_owned(), |rate| format!("{:.1}%", rate * 100.0));
        let _ = writeln!(
            out,
            "评论分析 {note_id}: 一级 {} · 二级 {} · 参与用户 {} · 作者回复率 {rate}",
            analysis["top_comments"].as_u64().unwrap_or(0),
            analysis["sub_comments"].as_u64().unwrap_or(0),
            analysis["authors"].as_u64().unwrap_or(0)
        );
        if let Some(words) = analysis["top_words"].as_array()
            && !words.is_empty()
        {
            let list: Vec<String> = words
                .iter()
                .take(10)
                .filter_map(|word| {
                    Some(format!(
                        "{}（{}）",
                        word["word"].as_str()?,
                        word["count"].as_u64()?
                    ))
                })
                .collect();
            let _ = writeln!(out, "高频词: {}", list.join("、"));
        }
        if let Some(pending) = analysis["pending_replies"].as_array() {
            let _ = writeln!(out, "待回复: {}", pending.len());
            for item in pending.iter().take(10) {
                let _ = writeln!(
                    out,
                    "  [{}] {}: {}",
                    item["like_count"],
                    item["user_name"].as_str().unwrap_or("-"),
                    item["content"].as_str().unwrap_or_default()
                );
            }
        }
        return;
    }
    // 内容日历（topic calendar）：groups + overdue
    if let Some(groups) = data.get("groups").and_then(Value::as_array) {
        let _ = writeln!(
            out,
            "内容日历 {} ~ {}",
            data.get("today").and_then(Value::as_str).unwrap_or("-"),
            data.get("to").and_then(Value::as_str).unwrap_or("-")
        );
        if let Some(overdue) = data.get("overdue").and_then(Value::as_array)
            && !overdue.is_empty()
        {
            let _ = writeln!(out, "逾期未完成: {}", overdue.len());
            for item in overdue {
                let _ = writeln!(
                    out,
                    "  逾期 {} [{}] {}",
                    item.get("plan_date").and_then(Value::as_str).unwrap_or("-"),
                    item.get("status").and_then(Value::as_str).unwrap_or("-"),
                    item.get("keyword").and_then(Value::as_str).unwrap_or("-"),
                );
            }
        }
        for group in groups {
            let _ = writeln!(
                out,
                "{}",
                group.get("date").and_then(Value::as_str).unwrap_or("-")
            );
            for item in group
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let _ = writeln!(
                    out,
                    "  [{}] {}",
                    item.get("status").and_then(Value::as_str).unwrap_or("-"),
                    item.get("keyword").and_then(Value::as_str).unwrap_or("-"),
                );
            }
        }
        return;
    }
    if let Some(items) = data.get("items").and_then(Value::as_array) {
        let _ = writeln!(out, "共 {} 条", items.len());
        for item in items {
            let _ = writeln!(out, "{}", compact_item(item));
        }
        if let Some(count) = meta.get("count") {
            let _ = writeln!(out, "count: {count}");
        }
        return;
    }
    if let Some(map) = data.as_object() {
        for (key, value) in map {
            let text = if value.is_string() {
                value.as_str().unwrap_or_default().to_owned()
            } else {
                value.to_string()
            };
            let _ = writeln!(out, "{key}: {text}");
        }
        return;
    }
    let _ = writeln!(out, "{}", serde_json::to_string(data).unwrap_or_default());
}

fn compact_item(item: &Value) -> String {
    let text = |key: &str| -> String {
        item.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    // 审计日志
    if item.get("action").is_some() && item.get("state").is_some() {
        return format!(
            "#{}\t{}\t{}\t{}\t{}",
            item["id"],
            text("action"),
            text("state"),
            text("target"),
            text("detail")
        );
    }
    // 选题库
    if item.get("keyword").is_some() && item.get("status").is_some() {
        return format!(
            "#{}\t{}\t{}\t{}\t{}",
            item["id"],
            text("keyword"),
            text("status"),
            text("plan_date"),
            text("conclusion")
        );
    }
    // 对标账号
    if item.get("user_id").is_some() && item.get("tags").is_some() {
        return format!(
            "{}\t{}\t{}\t{}",
            text("user_id"),
            text("user_name"),
            text("tags"),
            text("note")
        );
    }
    // 素材库
    if item.get("path").is_some() && item.get("kind").is_some() {
        return format!(
            "#{}\t{}\t{}x{}\t{}\t{}",
            item["id"],
            text("kind"),
            item["width"],
            item["height"],
            item["bytes"],
            text("path")
        );
    }
    // 发布历史
    if item.get("media_kind").is_some() && item.get("status").is_some() {
        return format!(
            "#{}\t{}\t{}\t{}\t{}",
            item["id"],
            text("status"),
            text("media_kind"),
            text("title"),
            text("note_id")
        );
    }
    // Creator 逐篇指标（creator notes --with-metrics）
    if item.get("impressions").is_some() && item.get("cover_ctr").is_some() {
        let num = |key: &str| -> String {
            item.get(key)
                .and_then(Value::as_i64)
                .map_or_else(|| "-".to_owned(), |value| value.to_string())
        };
        let ctr = item
            .get("cover_ctr")
            .and_then(Value::as_f64)
            .map_or_else(|| "-".to_owned(), |value| format!("{value:.1}%"));
        return format!(
            "#{}\t{}\t曝光:{}\t观看:{}\tCTR:{}\t赞:{}\t藏:{}\t评:{}\t涨粉:{}\t{}",
            item["rank"],
            text("date"),
            num("impressions"),
            num("views"),
            ctr,
            num("likes"),
            num("collects"),
            num("comments"),
            num("followers_gained"),
            text("title")
        );
    }
    let pick = |keys: &[&str]| -> Option<String> {
        for key in keys {
            if let Some(value) = item.get(*key).and_then(Value::as_str) {
                return Some(value.to_owned());
            }
        }
        None
    };
    let id = pick(&["id", "note_id", "user_id"]).unwrap_or_default();
    let title = pick(&["title", "nickname", "display_title"])
        .or_else(|| {
            item.get("note_card")
                .and_then(|card| card.get("display_title"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .unwrap_or_default();
    format!("{id}\t{title}")
}

#[expect(clippy::too_many_lines, reason = "CLI 命令分发中心，按命令逐项列出")]
async fn run(cli: Cli) -> Result<(Value, Value), CtlError> {
    match cli.command {
        Command::Login {
            phone,
            code,
            zone,
            cookie,
            qr_out,
        } => {
            cmd_login(
                phone.as_deref(),
                code.as_deref(),
                &zone,
                cookie.as_deref(),
                qr_out.as_deref(),
            )
            .await
        }
        Command::Logout => {
            SessionStore::default_location()
                .clear()
                .map_err(store_err)?;
            write_audit("session_logout", "pc", "{}", "success", "session cleared")?;
            Ok((json!({"cleared": true}), json!({})))
        }
        Command::Status { verify } => {
            if !verify {
                return cmd_status();
            }
            let (mut data, meta) = cmd_status()?;
            if data.get("logged_in").and_then(Value::as_bool) != Some(true) {
                data["session_valid"] = json!(false);
                return Ok((data, meta));
            }
            // 联网验收：只有会话类错误才判定为失效；限流/风控等不能推断会话状态。
            let verified = match load_api() {
                Ok(mut api) => match api.get_user_me().await {
                    Ok(result) => ensure_success(&result),
                    Err(err) => Err(api_err(err)),
                },
                Err(err) => Err(err),
            };
            match verified {
                Ok(()) => data["session_valid"] = json!(true),
                Err(err) if err.kind() == ErrorKind::NotLoggedIn => {
                    data["logged_in"] = json!(false);
                    data["session_valid"] = json!(false);
                    data["verify_error"] = json!(err.message());
                }
                Err(err) => {
                    data["session_valid"] = Value::Null;
                    data["verify_error"] = json!(err.message());
                }
            }
            Ok((data, meta))
        }
        Command::Me => {
            let mut api = load_api()?;
            Ok((ensure_data(api.get_user_me().await)?, json!({})))
        }
        Command::Search {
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
        } => {
            let geo_value =
                geo.map(|text| serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text)));
            cmd_search(SearchRequest {
                query,
                page,
                sort,
                note_type,
                note_time,
                note_range,
                pos_distance,
                geo: geo_value,
                limit,
                users,
            })
            .await
        }
        Command::Comments {
            url,
            limit,
            md,
            xsec_token,
            xsec_source,
        } => {
            cmd_comments(
                &url,
                limit,
                md.as_deref(),
                xsec_token.as_deref(),
                xsec_source.as_deref(),
            )
            .await
        }
        Command::SubComments {
            note,
            comment_id,
            limit,
            xsec_token,
            xsec_source,
        } => {
            cmd_sub_comments(
                &note,
                &comment_id,
                limit,
                xsec_token.as_deref(),
                xsec_source.as_deref(),
            )
            .await
        }
        Command::Notify { action } => cmd_notify(action).await,
        Command::Note {
            url,
            comments,
            limit,
            xsec_token,
            xsec_source,
        } => {
            cmd_note(
                &url,
                comments,
                limit,
                xsec_token.as_deref(),
                xsec_source.as_deref(),
            )
            .await
        }
        Command::User {
            url,
            notes,
            likes,
            collects,
            limit,
        } => cmd_user(&url, notes, likes, collects, limit).await,
        Command::Feed { category, limit } => cmd_feed(&category, limit).await,
        Command::Doctor => cmd_doctor(),
        Command::Completions { shell } => {
            let _ = generate_completions(&shell)?;
            Ok((json!({"shell": shell}), json!({})))
        }
        Command::Mcp {
            action: Some(McpAction::Install { client }),
            ..
        } => cmd_mcp_install(&client),
        Command::Mcp { action: None, .. } => unreachable!("mcp 服务在 main 中特判"),
        Command::Skill {
            action: SkillAction::Install { dir },
        } => cmd_skill_install(dir.as_deref()),
        Command::Track {
            url,
            all,
            limit,
            stale_hours,
            file,
            xsec_token,
            xsec_source,
        } => {
            cmd_track(
                url.as_deref(),
                all,
                limit,
                stale_hours,
                file.as_deref(),
                xsec_token.as_deref(),
                xsec_source.as_deref(),
            )
            .await
        }
        Command::Report { days, html, xlsx } => cmd_report(days, html.as_deref(), xlsx.as_deref()),
        Command::Export {
            out,
            series,
            json,
            xlsx,
        } => cmd_export(&out, series, json, xlsx),
        Command::Overview { days, offline, md } => cmd_overview(days, offline, md.as_deref()).await,
        Command::Db { action } => cmd_db(&action),
        Command::Config { action } => cmd_config(&action),
        Command::Research {
            keyword,
            limit,
            save,
            md,
            sort,
            note_time,
            note_type,
        } => {
            cmd_research(
                &keyword,
                limit,
                save,
                md.as_deref(),
                sort,
                note_time,
                note_type,
            )
            .await
        }
        Command::Topic { action } => cmd_topic(&action),
        Command::Benchmark { action } => cmd_benchmark(&action).await,
        Command::Discover { action } => cmd_discover(action).await,
        Command::Pgy { action } => cmd_pgy(action).await,
        Command::Qf { action } => cmd_qf(action).await,
        Command::Collect { action } => cmd_collect(action).await,
        Command::Download {
            url,
            out,
            xsec_token,
            xsec_source,
        } => cmd_download(&url, &out, xsec_token.as_deref(), xsec_source.as_deref()).await,
        Command::Creator { action } => cmd_creator(action).await,
        Command::Asset { action } => cmd_asset(&action),
        Command::Live { action } => cmd_live(action).await,
        Command::Risk { action } => cmd_risk(&action).await,
        Command::Audit { action } => cmd_audit(&action),
        Command::Im { action } => cmd_im(action).await,
        Command::Ask {
            query,
            timeout,
            source_limit,
        } => cmd_ask(&query, timeout, source_limit),
        Command::Ext { action } => cmd_ext(action),
    }
}

fn store_err(message: String) -> CtlError {
    CtlError::failure(message)
}

/// 写一条审计记录；失败时打印警告并返回错误（写操作会因此以非零退出）。
fn write_audit(
    action: &str,
    target: &str,
    args: &str,
    state: &str,
    detail: &str,
) -> Result<(), CtlError> {
    let db = Db::open_default().map_err(|err| {
        let message = format!("写入审计失败（{action}/{state}）: {err}");
        eprintln!("警告: {message}");
        CtlError::failure(message)
    })?;
    db.log_audit_state(now_ms(), action, target, args, state, detail)
        .map_err(|err| {
            eprintln!("警告: {err}");
            CtlError::failure(err)
        })
}

/// 写操作响应是否成功：优先看 `success` 布尔，其次看 `code == 0`，都没有时按成功处理。
fn response_ok(value: &Value) -> bool {
    if let Some(flag) = value.get("success").and_then(Value::as_bool) {
        return flag;
    }
    match value.get("code") {
        Some(Value::Number(code)) => code.as_i64() == Some(0),
        _ => true,
    }
}

pub(crate) fn audit_list_data(
    limit: Option<usize>,
    action: Option<&str>,
    days: i64,
) -> Result<Value, CtlError> {
    let db = open_db()?;
    let limit = limit.unwrap_or(50).clamp(1, MAX_ITEMS_LIMIT);
    let since = if days > 0 {
        Some(now_ms() - days * 86_400_000)
    } else {
        None
    };
    let entries = db.audit_query(since, action, None, limit).map_err(db_err)?;
    let items: Vec<Value> = entries
        .iter()
        .map(|entry| {
            json!({
                "id": entry.id,
                "ts": entry.ts,
                "action": entry.action,
                "target": entry.target,
                "args": entry.args,
                "state": entry.state,
                "ok": entry.ok,
                "detail": entry.detail,
            })
        })
        .collect();
    let count = items.len();
    Ok(json!({"items": items, "count": count, "limit": limit}))
}

pub(crate) fn tracked_list_data(limit: Option<usize>) -> Result<Value, CtlError> {
    let db = open_db()?;
    let notes = db.tracked_notes().map_err(db_err)?;
    let limit = limit.unwrap_or(100).clamp(1, MAX_ITEMS_LIMIT);
    let mut items = Vec::new();
    for note in notes.into_iter().take(limit) {
        let latest = db.latest_metrics(&note.note_id).map_err(db_err)?;
        items.push(json!({
            "note_id": note.note_id,
            "title": note.title,
            "user_id": note.user_id,
            "user_name": note.user_name,
            "updated_at": note.updated_at,
            "has_xsec_token": !note.xsec_token.is_empty(),
            "latest": latest.map(|point| json!({
                "ts": point.ts, "liked": point.liked, "collected": point.collected,
                "comment": point.comment, "share": point.share,
            })),
        }));
    }
    let count = items.len();
    Ok(json!({"items": items, "count": count}))
}

fn cmd_audit(action: &AuditAction) -> Result<(Value, Value), CtlError> {
    match action {
        AuditAction::List {
            limit,
            action,
            days,
        } => {
            let data = audit_list_data(*limit, action.as_deref(), *days)?;
            let count = data["count"].as_u64().unwrap_or(0);
            let limit = data["limit"].as_u64().unwrap_or(0);
            Ok((data, json!({"count": count, "limit": limit})))
        }
    }
}

fn auth_kind(err: &AuthError) -> ErrorKind {
    match err {
        AuthError::MissingA1 | AuthError::MissingWebSession | AuthError::MissingUserId => {
            ErrorKind::NotLoggedIn
        }
        _ => ErrorKind::Failure,
    }
}

pub(crate) fn auth_err(err: &AuthError) -> CtlError {
    CtlError::new(auth_kind(err), err.to_string())
}

pub(crate) fn api_err(err: ApiError) -> CtlError {
    match err {
        ApiError::Auth(auth) => CtlError::new(auth_kind(&auth), auth.to_string()),
        ApiError::RateLimited(message) => CtlError::rate_limited(format!("限流: {message}")),
        ApiError::RiskVerify {
            status,
            verify_uuid,
            verify_type,
            body,
        } => {
            let message = format!(
                "触发风控验证（HTTP {status}）：verifyuuid={verify_uuid:?}，verifytype={verify_type:?}，响应={body}"
            );
            record_risk_event(status, verify_uuid, verify_type);
            CtlError::risk_verify(message)
        }
        ApiError::WireHeader(error) => CtlError::protocol_drift(error.to_string()),
        ApiError::MissingUserId => CtlError::not_logged_in("bootstrap: user/me 未返回 user_id"),
        other => CtlError::failure(other.to_string()),
    }
}

pub(crate) fn ensure_success(result: &ApiResult) -> Result<(), CtlError> {
    if result.success {
        return Ok(());
    }
    let message = if result.msg.is_empty() {
        "接口返回 success=false".to_owned()
    } else {
        result.msg.clone()
    };
    // 业务层会话失效：映射为退出码 3，提示重新登录
    let code = result.json.get("code").and_then(Value::as_i64);
    let login_expired = code == Some(-100)
        || ["登录已过期", "登录失效", "未登录", "请先登录"]
            .iter()
            .any(|needle| message.contains(needle));
    if login_expired {
        return Err(CtlError::not_logged_in(message)
            .with_hint("会话可能已过期：运行 xhsctl login 重新扫码登录"));
    }
    Err(CtlError::failure(message))
}

/// 测试 / 自托管代理用端点覆盖：`XHSCTL_TEST_ENDPOINTS` 为 JSON 对象（字段同 `Endpoints`）。
///
/// 仅在显式设置该环境变量时生效；未设置时一律使用线上默认域名。
pub(crate) fn test_endpoints_override() -> Option<xhsctl_core::profile::Endpoints> {
    let raw = std::env::var("XHSCTL_TEST_ENDPOINTS").ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(&raw).ok()?;
    let object = value.as_object()?;
    let mut endpoints = xhsctl_core::profile::Endpoints::default();
    let apply = |field: &str, target: &mut String| {
        if let Some(text) = object.get(field).and_then(Value::as_str)
            && !text.is_empty()
        {
            text.clone_into(target);
        }
    };
    apply("web", &mut endpoints.web);
    apply("api", &mut endpoints.api);
    apply("search", &mut endpoints.search);
    apply("login", &mut endpoints.login);
    apply("security", &mut endpoints.security);
    apply("captcha", &mut endpoints.captcha);
    apply("sem", &mut endpoints.sem);
    apply("creator_api", &mut endpoints.creator_api);
    apply("live", &mut endpoints.live);
    apply("pgy", &mut endpoints.pgy);
    apply("upload", &mut endpoints.upload);
    apply("push", &mut endpoints.push);
    Some(endpoints)
}

pub(crate) fn load_api() -> Result<PcApi, CtlError> {
    let store = SessionStore::default_location();
    let Some(saved) = store.load().map_err(store_err)? else {
        return Err(CtlError::not_logged_in("尚未登录：本地没有会话")
            .with_hint("运行 xhsctl login 扫码登录"));
    };
    let risk = check_risk_guard()?;
    let mut auth = PcAuth::new(&saved.to_input()).map_err(|err| auth_err(&err))?;
    if !saved.user_id.is_empty() {
        let _ = auth.set_user_id(&saved.user_id);
    }
    let session_path = SessionStore::default_location().path().to_path_buf();
    let mut api = PcApi::new(auth)
        .map_err(api_err)?
        .with_budget_store(BudgetStore::default_location())
        .with_search_session_store(SearchSessionStore::default_location())
        .with_sign_format(selected_sign_format())
        .with_session_path(session_path);
    if let Some(endpoints) = test_endpoints_override() {
        api.endpoints = endpoints;
    }
    if risk.rate_halved {
        api.rate_limiter.halve();
    }
    api.rate_limiter = mcp_share_limiter(api.rate_limiter.clone());
    Ok(api)
}

fn record_risk_event(status: u16, verify_uuid: Option<String>, verify_type: Option<String>) {
    let mut state = RiskStore::default_location()
        .load()
        .ok()
        .flatten()
        .unwrap_or_default();
    state.record(status, verify_uuid, verify_type, now_ms());
    let _ = RiskStore::default_location().save(&state);
}

/// 风控暂停守卫：处于暂停状态的账户拒绝发请求（退出码 6）。
fn check_risk_guard() -> Result<RiskState, CtlError> {
    let Ok(Some(state)) = RiskStore::default_location().load() else {
        return Ok(RiskState::default());
    };
    if state.active() {
        let status = state
            .status
            .map_or_else(|| "风控验证".to_owned(), |code| format!("HTTP {code}"));
        return Err(CtlError::risk_verify(format!("账户处于风控暂停状态（{status}）"),
        )
        .with_hint(
            "先在官方 App 人工完成安全验证；运行 xhsctl risk verify 查看步骤，完成后运行 xhsctl risk clear 恢复（限流减半）",
        ));
    }
    Ok(state)
}

/// 是否处于「风控恢复后限流减半」状态。
pub(crate) fn risk_rate_halved() -> bool {
    RiskStore::default_location()
        .load()
        .ok()
        .flatten()
        .is_some_and(|state| state.rate_halved)
}

pub(crate) fn risk_status_data() -> Result<Value, CtlError> {
    let store = RiskStore::default_location();
    let state = store.load().map_err(store_err)?.unwrap_or_default();
    let history: Vec<Value> = state
        .history
        .iter()
        .map(|event| {
            json!({
                "triggered_at": event.triggered_at,
                "status": event.status,
                "recovered_at": event.recovered_at,
            })
        })
        .collect();
    Ok(json!({
        "active": state.active(),
        "triggered_at": state.triggered_at,
        "status": state.status,
        "verify_uuid": state.verify_uuid,
        "verify_type": state.verify_type,
        "recovered_at": state.recovered_at,
        "rate_halved": state.rate_halved,
        "trigger_count": history.len(),
        "history": history,
        "risk_file": store.path().display().to_string(),
    }))
}

/// 官方 redcaptcha 二维码验证（人工用 App 扫码确认；成功后解除本地暂停并启用限流减半）。
#[expect(clippy::too_many_lines)]
async fn cmd_risk_verify_qr(qr_out: Option<&Path>) -> Result<(Value, Value), CtlError> {
    let store = RiskStore::default_location();
    let mut state = store.load().map_err(store_err)?.unwrap_or_default();
    let Some(verify_uuid) = state.verify_uuid.clone().filter(|value| !value.is_empty()) else {
        return Err(CtlError::usage("当前没有待验证的 461/471 记录")
            .with_hint("先运行 xhsctl risk status 查看状态；触发风控请求后会自动记录 verifyuuid"));
    };
    let verify_type = state
        .verify_type
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "124".to_owned());
    let verify_biz = state
        .status
        .map_or_else(|| "461".to_owned(), |status| status.to_string());
    let Some(session) = SessionStore::default_location().load().map_err(store_err)? else {
        return Err(CtlError::not_logged_in("尚未登录：本地没有会话")
            .with_hint("运行 xhsctl login 扫码登录后再验证"));
    };
    let vm = WebsectigaVm::new();
    let mut client = PcLoginClient::new().map_err(|err| login_err(&err))?;
    if let Some(endpoints) = test_endpoints_override() {
        client = client.with_endpoints(endpoints);
    }
    log("正在重新执行安全引导以生成官方风控验证二维码...");
    client
        .risk_verify_prepare(&session.cookies, &vm)
        .await
        .map_err(|err| login_err(&err))?;
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        if Instant::now() >= deadline {
            return Err(CtlError::failure(
                "风控二维码验证超时（180 秒），请重新运行 xhsctl risk verify --qr",
            ));
        }
        let rid = match client
            .risk_qr_init(&verify_uuid, &verify_type, &verify_biz)
            .await
        {
            Ok(rid) => rid,
            // 平台拒发验证码：多为新注册/低信任账号连自助验证通道都没有。
            Err(xhsctl_core::api::PcLoginError::BadResponse(msg)) if msg.contains("未返回 rid") =>
            {
                return Err(CtlError::failure(format!(
                    "生成验证二维码失败：平台拒绝为本会话签发验证码（{msg}）"
                ))
                .with_hint(
                    "这通常不是工具故障：浏览器与 me 接口均正常时，多为新注册账号/低信任环境被风控拒绝自助验证（App 内没有验证入口是同一原因）。建议先在官方 App 正常使用数天（完善资料、浏览、发布）后再 risk clear 重试；期间保持本地暂停与降速保护，不要反复触发请求",
                ));
            }
            Err(err) => return Err(login_err(&err)),
        };
        let qr_url = format!(
            "https://www.xiaohongshu.com/web-login/qrcode-transfer?rid={rid}&verifyUuid={verify_uuid}&verifyType={verify_type}"
        );
        log_qr(&qr_url, qr_out);
        loop {
            if Instant::now() >= deadline {
                return Err(CtlError::failure(
                    "风控二维码验证超时（180 秒），请重新运行 xhsctl risk verify --qr",
                ));
            }
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let status = client
                .risk_qr_poll(&verify_uuid, &verify_type, &verify_biz, &rid)
                .await
                .map_err(|err| login_err(&err))?;
            match status {
                2 => log("已扫码，等待手机确认..."),
                4 => {
                    log("风控验证通过");
                    state.recover(now_ms());
                    store.save(&state).map_err(store_err)?;
                    write_audit(
                        "risk_verify_qr",
                        "risk",
                        &json!({"status": verify_biz, "verify_type": verify_type}).to_string(),
                        "success",
                        "官方二维码验证通过，解除暂停并启用限流减半",
                    )?;
                    return Ok((
                        json!({
                            "verified": true,
                            "cleared": true,
                            "recovered_at": state.recovered_at,
                            "rate_halved": state.rate_halved,
                            "effective_requests_per_second": 0.5,
                        }),
                        json!({}),
                    ));
                }
                3 | 6 => {
                    log("验证已取消或失败，重新生成二维码...");
                    break;
                }
                5 => {
                    log("二维码已过期，重新生成...");
                    break;
                }
                _ => {}
            }
        }
    }
}

async fn cmd_risk(action: &RiskAction) -> Result<(Value, Value), CtlError> {
    let store = RiskStore::default_location();
    match action {
        RiskAction::Status => Ok((risk_status_data()?, json!({}))),
        RiskAction::Verify { qr, qr_out } => {
            if *qr || qr_out.is_some() {
                return cmd_risk_verify_qr(qr_out.as_deref()).await;
            }
            let state = store.load().map_err(store_err)?.unwrap_or_default();
            Ok((
                json!({
                    "active": state.active(),
                    "status": state.status,
                    "verify_uuid": state.verify_uuid,
                    "verify_type": state.verify_type,
                    "steps": [
                        "461/471 是 Web 接口 antiSpider 风控验证（verifytype 常见 124），不是账号封禁；App 通知中心可能没有任何消息提示，这是正常现象",
                        "可直接运行 xhsctl risk verify --qr 启动官方 redcaptcha 二维码验证（需人工用 App 扫码并在手机确认；不自动重试、不绕过）",
                        "也可用浏览器打开 https://www.xiaohongshu.com 并登录，在网页端搜索或访问触发安全验证，按页面提示用官方 App 扫码完成",
                        "验证完成后运行 xhsctl risk clear（--qr 成功后会自动解除）：后续请求限流降为默认的一半（0.5 rps）",
                        "随后用单条低频只读命令（如 xhsctl me）确认恢复；若再次触发 461/471 会重新进入暂停，不会自动重试",
                    ],
                }),
                json!({}),
            ))
        }
        RiskAction::Clear => {
            let mut state = store.load().map_err(store_err)?.unwrap_or_default();
            let previous_status = state.status;
            state.recover(now_ms());
            store.save(&state).map_err(store_err)?;
            write_audit(
                "risk_clear",
                "risk",
                &json!({"previous_status": previous_status}).to_string(),
                "success",
                "人工验证完成，解除暂停并启用限流减半",
            )?;
            Ok((
                json!({
                    "cleared": true,
                    "recovered_at": state.recovered_at,
                    "rate_halved": state.rate_halved,
                    "effective_requests_per_second": 0.5,
                }),
                json!({}),
            ))
        }
    }
}

fn log(message: &str) {
    eprintln!("{message}");
}

/// 终端半块字符渲染二维码（兼容大多数终端；扫描失败时仍会打印 URL）。
fn render_qr_half_blocks(text: &str) -> Option<String> {
    let code =
        qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).ok()?;
    let width = code.width();
    let colors = code.to_colors();
    let border = 2usize;
    let total = width + border * 2;
    let is_dark = |x: usize, y: usize| -> bool {
        if x < border || y < border || x >= border + width || y >= border + width {
            return false;
        }
        colors[(y - border) * width + (x - border)] == qrcode::Color::Dark
    };
    let mut out = String::new();
    let mut y = 0usize;
    while y < total {
        let mut line = String::new();
        for x in 0..total {
            let top = is_dark(x, y);
            let bottom = y + 1 < total && is_dark(x, y + 1);
            line.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push_str(line.trim_end());
        out.push('\n');
        y += 2;
    }
    Some(out)
}

/// 把登录链接渲染为 SVG 二维码字符串（480×480，带 quiet zone 便于扫码识别）。
fn qr_svg_string(url: &str) -> Option<String> {
    let code =
        qrcode::QrCode::with_error_correction_level(url.as_bytes(), qrcode::EcLevel::M).ok()?;
    Some(
        code.render::<qrcode::render::svg::Color>()
            .min_dimensions(480, 480)
            .quiet_zone(true)
            .build(),
    )
}

/// 把二维码 SVG 写入文件（父目录不存在时创建）。
fn write_qr_image(url: &str, path: &Path) -> std::io::Result<()> {
    let svg = qr_svg_string(url)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "二维码生成失败"))?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, svg)
}

fn log_qr(url: &str, qr_out: Option<&Path>) {
    log("请使用小红书 App 扫描以下二维码：");
    if let Some(rendered) = render_qr_half_blocks(url) {
        eprint!("{rendered}");
    }
    log(url);
    if let Some(path) = qr_out {
        // 图片写入失败不中断登录：终端二维码与链接仍可扫码，只告警。
        match write_qr_image(url, path) {
            Ok(()) => log(&format!("二维码图片已写入: {}", path.display())),
            Err(err) => log(&format!(
                "警告：二维码图片写入失败（{err}），请改用终端二维码或上方链接扫码"
            )),
        }
    }
}

fn read_code_from_stdin() -> Result<String, CtlError> {
    eprintln!("请输入手机收到的验证码后回车：");
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|err| CtlError::failure(format!("读取验证码失败: {err}")))?;
    let code = line.trim().to_owned();
    if code.is_empty() {
        return Err(CtlError::usage("验证码为空"));
    }
    Ok(code)
}

async fn cmd_login(
    phone: Option<&str>,
    code: Option<&str>,
    zone: &str,
    cookie: Option<&str>,
    qr_out: Option<&Path>,
) -> Result<(Value, Value), CtlError> {
    if qr_out.is_some() && (phone.is_some() || cookie.is_some()) {
        return Err(CtlError::usage("--qr-out 仅适用于扫码登录"));
    }
    if let Some(cookie) = cookie {
        return cmd_login_cookie(cookie).await;
    }
    if let Some(phone) = phone {
        return cmd_login_phone(phone, code, zone).await;
    }
    cmd_login_qrcode(qr_out).await
}

async fn cmd_login_cookie(cookie_arg: &str) -> Result<(Value, Value), CtlError> {
    let raw = if Path::new(cookie_arg).is_file() {
        std::fs::read_to_string(cookie_arg)
            .map_err(|err| CtlError::failure(format!("读取 Cookie 文件失败: {err}")))?
    } else {
        cookie_arg.to_owned()
    };
    let cookie_text = normalize_cookie_input(&raw).map_err(|message| {
        CtlError::usage(format!(
            "{message}（传文件路径、Cookie 头字符串、JSON 导出或 Netscape cookies.txt）"
        ))
    })?;
    let input = PcAuthInput {
        cookies: cookie_text,
        login_source: "cookie".to_owned(),
        ..PcAuthInput::default()
    };
    let auth = PcAuth::new(&input).map_err(|err| auth_err(&err))?;
    let mut api = PcApi::new(auth).map_err(api_err)?;
    api.bootstrap().await.map_err(api_err)?;
    let saved = SavedSession::from_auth(&api.auth);
    let user_id = saved.user_id.clone();
    SessionStore::default_location()
        .save(&saved)
        .map_err(store_err)?;
    write_audit("login_cookie", "pc", "{}", "success", "cookie imported")?;
    Ok((
        json!({"logged_in": true, "user_id": user_id, "login_source": "cookie"}),
        json!({}),
    ))
}

async fn cmd_login_phone(
    phone: &str,
    code: Option<&str>,
    zone: &str,
) -> Result<(Value, Value), CtlError> {
    let mut client = PcLoginClient::new().map_err(|err| login_err(&err))?;
    let vm = WebsectigaVm::new();
    log("[1/4] 正在初始化匿名设备...");
    client
        .generate_init_cookies(&vm)
        .await
        .map_err(|err| login_err(&err))?;
    log("[2/4] 正在验证本地指纹环境...");
    client
        .ensure_webprofile()
        .await
        .map_err(|err| login_err(&err))?;
    let code = if let Some(code) = code {
        code.to_owned()
    } else {
        log("[3/4] 正在发送手机验证码...");
        let sent = client
            .send_phone_code(phone, zone)
            .await
            .map_err(|err| login_err(&err))?;
        if sent.get("success").and_then(Value::as_bool) != Some(true) {
            let msg = sent
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("未知错误");
            return Err(CtlError::failure(format!("发送验证码失败: {msg}")));
        }
        read_code_from_stdin()?
    };
    log("[4/4] 正在校验验证码并换取会话...");
    client
        .login_by_phone(phone, &code, zone)
        .await
        .map_err(|err| login_err(&err))?;
    let info = client
        .get_user_info()
        .await
        .map_err(|err| login_err(&err))?;
    if !info.verified() {
        return Err(CtlError::failure("正式会话验证失败，拒绝返回访客 Cookie"));
    }
    let user_id = save_pc_session(&client, "phone").await?;
    Ok((
        json!({
            "logged_in": true,
            "user_id": user_id,
            "login_source": "phone",
            "nickname": info.data.get("nickname").cloned().unwrap_or(Value::Null),
        }),
        json!({}),
    ))
}

/// 由登录客户端装配鉴权对象、bootstrap 取 user_id 并落盘会话。
async fn save_pc_session(client: &PcLoginClient, login_source: &str) -> Result<String, CtlError> {
    let profile = client.profile();
    let input = PcAuthInput {
        cookies: profile.cookie_header(),
        login_source: login_source.to_owned(),
        host_cookies: client.cookie_store().host_cookies_snapshot(),
        host_cookie_order: client.cookie_store().order_state(),
        cookie_source_url: String::new(),
        local_storage: profile.local_storage.clone(),
        session_storage: profile.session_storage.clone(),
        dsl: profile.dsl.clone(),
        fixed_b1: String::new(),
        web_build: profile.web_build.to_string(),
    };
    let auth = PcAuth::new(&input).map_err(|err| auth_err(&err))?;
    let mut api = PcApi::new(auth).map_err(api_err)?;
    api.bootstrap().await.map_err(api_err)?;
    let saved = SavedSession::from_auth(&api.auth);
    let user_id = saved.user_id.clone();
    SessionStore::default_location()
        .save(&saved)
        .map_err(store_err)?;
    Ok(user_id)
}

async fn cmd_login_qrcode(qr_out: Option<&Path>) -> Result<(Value, Value), CtlError> {
    let mut client = PcLoginClient::new().map_err(|err| login_err(&err))?;
    let vm = WebsectigaVm::new();
    log("[1/5] 正在初始化匿名设备...");
    client
        .generate_init_cookies(&vm)
        .await
        .map_err(|err| login_err(&err))?;
    log("[2/5] 正在获取二维码...");
    let qr = client
        .generate_qrcode()
        .await
        .map_err(|err| login_err(&err))?;
    // 展示前预检查：必须是「请扫描二维码」
    let pre = client
        .check_qrcode_status(&qr.qr_id, &qr.code)
        .await
        .map_err(|err| login_err(&err))?;
    if pre.done {
        return Err(CtlError::failure(
            "二维码在展示前已被确认，拒绝复用异常登录状态",
        ));
    }
    if pre.msg != "请扫描二维码" {
        return Err(CtlError::failure(format!(
            "二维码预检查状态异常: {}",
            pre.msg
        )));
    }
    log("[3/5] 正在验证本地指纹环境...");
    client
        .ensure_webprofile()
        .await
        .map_err(|err| login_err(&err))?;
    log_qr(&qr.qr_url, qr_out);
    log("[4/5] 等待扫码和手机确认...");
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        if Instant::now() >= deadline {
            return Err(CtlError::failure("等待扫码超时，请重新生成二维码"));
        }
        let check = client
            .check_qrcode_status(&qr.qr_id, &qr.code)
            .await
            .map_err(|err| login_err(&err))?;
        if check.done {
            break;
        }
        if check.msg == "二维码已过期" {
            return Err(CtlError::failure("二维码已过期"));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    log("[5/5] 正在验证正式登录状态...");
    client
        .login_by_qrcode_status(&qr.qr_id, &qr.code)
        .await
        .map_err(|err| login_err(&err))?;
    let info = client
        .get_user_info()
        .await
        .map_err(|err| login_err(&err))?;
    if !info.verified() {
        return Err(CtlError::failure("正式会话验证失败，拒绝返回访客 Cookie"));
    }
    let user_id = save_pc_session(&client, "qrcode").await?;
    Ok((
        json!({
            "logged_in": true,
            "user_id": user_id,
            "login_source": "qrcode",
            "nickname": info.data.get("nickname").cloned().unwrap_or(Value::Null),
        }),
        json!({}),
    ))
}

fn login_err(err: &xhsctl_core::api::PcLoginError) -> CtlError {
    CtlError::failure(err.to_string())
}

pub(crate) fn cmd_status() -> Result<(Value, Value), CtlError> {
    let store = SessionStore::default_location();
    let saved = store.load().map_err(store_err)?;
    match saved {
        Some(session) => Ok((
            json!({
                "logged_in": true,
                "user_id": session.user_id,
                "login_source": session.login_source,
                "session_file": store.path().display().to_string(),
            }),
            json!({}),
        )),
        None => Ok((
            json!({"logged_in": false, "session_file": store.path().display().to_string()}),
            json!({}),
        )),
    }
}

/// 今日预算快照（只读本地 `budget.json`，不联网；供 MCP status 资源使用）。
pub(crate) fn budget_status_data() -> Value {
    let store = BudgetStore::default_location();
    let today = xhsctl_core::policy::unix_day_from_ms(now_ms());
    let used_today = store
        .load()
        .ok()
        .flatten()
        .filter(|state| state.day == today)
        .map_or(0, |state| state.used);
    json!({
        "used_today": used_today,
        "daily_limit": xhsctl_core::policy::DEFAULT_DAILY_BUDGET,
        "remaining_today": xhsctl_core::policy::DEFAULT_DAILY_BUDGET.saturating_sub(used_today),
    })
}

pub(crate) fn cmd_doctor() -> Result<(Value, Value), CtlError> {
    let store = SessionStore::default_location();
    let session = store.load().map_err(store_err)?;
    let mut report = serde_json::Map::new();
    report.insert("version".to_owned(), json!(env!("CARGO_PKG_VERSION")));
    report.insert(
        "home".to_owned(),
        json!(xhsctl_core::store::app_dir().display().to_string()),
    );
    report.insert(
        "session_file".to_owned(),
        json!(store.path().display().to_string()),
    );
    report.insert("session_present".to_owned(), json!(session.is_some()));
    let db_path = xhsctl_core::store::app_dir().join("xhsctl.db");
    report.insert("db_path".to_owned(), json!(db_path.display().to_string()));
    report.insert("db_present".to_owned(), json!(db_path.exists()));
    if let Some(saved) = &session {
        report.insert("user_id".to_owned(), json!(saved.user_id));
        report.insert("login_source".to_owned(), json!(saved.login_source));
        report.insert("has_a1".to_owned(), json!(saved.cookies.contains("a1=")));
        report.insert(
            "has_web_session".to_owned(),
            json!(saved.cookies.contains("web_session=")),
        );
        report.insert(
            "has_web_ssk".to_owned(),
            json!(saved.local_storage.contains_key("webSsk")),
        );
    }
    let creator_store = CreatorSessionStore::default_location();
    let creator_present = creator_store
        .load()
        .ok()
        .flatten()
        .is_some_and(|saved| !saved.cookies.is_empty());
    report.insert("creator_session_present".to_owned(), json!(creator_present));
    let risk_store = RiskStore::default_location();
    let risk = risk_store.load().ok().flatten().unwrap_or_default();
    report.insert(
        "risk_file".to_owned(),
        json!(risk_store.path().display().to_string()),
    );
    report.insert("risk_active".to_owned(), json!(risk.active()));
    report.insert("risk_status".to_owned(), json!(risk.status));
    report.insert("risk_triggered_at".to_owned(), json!(risk.triggered_at));
    report.insert("risk_recovered_at".to_owned(), json!(risk.recovered_at));
    report.insert("risk_rate_halved".to_owned(), json!(risk.rate_halved));
    let budget_store = BudgetStore::default_location();
    let today = xhsctl_core::policy::unix_day_from_ms(now_ms());
    let used_today = budget_store
        .load()
        .ok()
        .flatten()
        .filter(|state| state.day == today)
        .map_or(0, |state| state.used);
    report.insert(
        "budget_file".to_owned(),
        json!(budget_store.path().display().to_string()),
    );
    report.insert("budget_used_today".to_owned(), json!(used_today));
    report.insert(
        "budget_remaining_today".to_owned(),
        json!(xhsctl_core::policy::DEFAULT_DAILY_BUDGET.saturating_sub(used_today)),
    );
    let mut audit_count = None;
    let mut tracked_notes = None;
    let mut db_integrity_ok = None;
    if db_path.exists()
        && let Ok(db) = Db::open(&db_path)
    {
        audit_count = db.audit_count().ok();
        tracked_notes = db.tracked_notes().ok().map(|notes| notes.len());
        db_integrity_ok = db.integrity_check().ok();
    }
    report.insert("audit_count".to_owned(), json!(audit_count));
    report.insert("tracked_notes".to_owned(), json!(tracked_notes));
    report.insert("db_integrity_ok".to_owned(), json!(db_integrity_ok));
    report.insert(
        "db_bytes".to_owned(),
        json!(std::fs::metadata(&db_path).map_or(0, |meta| meta.len())),
    );
    let skill_path = home_dir().join(".agents/skills/xhsctl/SKILL.md");
    report.insert("skill_installed".to_owned(), json!(skill_path.exists()));
    let mcp_targets = mcp_config_targets("auto");
    let mcp_clients: Vec<Value> = mcp_targets
        .iter()
        .map(|(name, path)| {
            let installed = std::fs::read_to_string(path).is_ok_and(|text| {
                if path.extension().is_some_and(|ext| ext == "toml") {
                    text.contains("[mcp_servers.xhsctl]")
                } else {
                    text.contains("\"xhsctl\"")
                }
            });
            json!({"client": name, "config": path.display().to_string(), "installed": installed})
        })
        .collect();
    report.insert("mcp_clients".to_owned(), json!(mcp_clients));
    Ok((Value::Object(report), json!({})))
}

struct SearchRequest {
    query: String,
    page: i64,
    sort: i64,
    note_type: i64,
    note_time: i64,
    note_range: i64,
    pos_distance: i64,
    geo: Option<Value>,
    limit: Option<usize>,
    users: bool,
}

async fn cmd_search(req: SearchRequest) -> Result<(Value, Value), CtlError> {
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
async fn ensure_note_token(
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

async fn cmd_note(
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

async fn cmd_user(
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

async fn cmd_feed(category: &str, limit: usize) -> Result<(Value, Value), CtlError> {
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

fn db_err(message: String) -> CtlError {
    CtlError::failure(message)
}

fn open_db() -> Result<Db, CtlError> {
    Db::open_default().map_err(db_err)
}

/// 循环聚合失败时转成通用错误（与逐处手写 `if !success` 完全一致）。
fn ensure_collected(collected: &Collected) -> Result<(), CtlError> {
    if collected.success {
        Ok(())
    } else {
        Err(CtlError::failure(collected.msg.clone()))
    }
}

/// 单次接口调用：错误映射 → `success` 校验 → 取 `data`。
fn ensure_data(result: Result<ApiResult, ApiError>) -> Result<Value, CtlError> {
    let result = result.map_err(api_err)?;
    ensure_success(&result)?;
    Ok(result.data().clone())
}

/// 写文本/二进制文件并把 IO 错误统一成 `{prefix}失败: {err}`（如 prefix = `"写导出文件"`）。
fn write_text_file(
    path: impl AsRef<Path>,
    content: impl AsRef<[u8]>,
    prefix: &str,
) -> Result<(), CtlError> {
    std::fs::write(path, content).map_err(|err| CtlError::failure(format!("{prefix}失败: {err}")))
}

/// `xsec_token` 失效时给用户的重新登记提示。
const TOKEN_HINT: &str =
    "xsec_token 可能已失效：重新复制笔记分享链接（含 xsec_token），再运行 xhsctl track <url>";

fn metrics_json(ts: i64, summary: &xhsctl_core::model::NoteSummary) -> Value {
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
struct XsecTokenCache {
    db: Option<Db>,
    db_loaded: bool,
    index: Option<Vec<IndexEntry>>,
    index_loaded: bool,
}

impl XsecTokenCache {
    fn new() -> Self {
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
    fn token(&mut self, note_id: &str) -> Option<String> {
        if let Some(token) = self.db_token(note_id) {
            return Some(token);
        }
        self.index_entry(note_id)
            .map(|entry| entry.xsec_token.clone())
            .filter(|token| !token.is_empty())
    }

    /// 同 [`Self::token`]，并返回索引条目的 `xsec_source`（可能为空串）。
    fn token_with_source(&mut self, note_id: &str) -> Option<(String, String)> {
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
fn save_recent_index(items: &[Value], xsec_source: &str) {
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
fn short_link_endpoint_override() -> Option<String> {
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
async fn resolve_short_link_ref(url: &str) -> Result<String, CtlError> {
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

fn xsec_source_from_url(url: &str) -> String {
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

/// 批量追踪文件中的笔记：同一进程共享限流/预算；风险/限流错误立即停止，其余单条失败继续。
#[expect(
    clippy::too_many_lines,
    reason = "批量追踪含逐条解析、失败汇总与防风控传播逻辑"
)]
async fn track_batch(refs: &[String]) -> Result<(Value, Value), CtlError> {
    let mut api = load_api()?;
    let db = open_db()?;
    let mut items = Vec::new();
    let mut ok_count = 0usize;
    let mut failed_count = 0usize;
    for raw in refs {
        let (note_id, token, source) = match resolve_note_ref(raw, None, None).await {
            Ok(value) => value,
            Err(err) => {
                if matches!(err.kind(), ErrorKind::RiskVerify | ErrorKind::RateLimited) {
                    return Err(err);
                }
                failed_count += 1;
                items.push(json!({
                    "input": raw,
                    "status": "failed",
                    "error": err.message(),
                }));
                continue;
            }
        };
        let (xsec_token, xsec_source) =
            match ensure_note_token(&mut api, &note_id, token, source).await {
                Ok(value) => value,
                Err(err) => {
                    if matches!(err.kind(), ErrorKind::RiskVerify | ErrorKind::RateLimited) {
                        return Err(err);
                    }
                    failed_count += 1;
                    items.push(json!({
                        "note_id": note_id,
                        "status": "failed",
                        "error": err.message(),
                    }));
                    continue;
                }
            };
        let result = match api.get_note_info(&note_id, &xsec_token, &xsec_source).await {
            Ok(result) => result,
            Err(err) => {
                let risk = matches!(err, ApiError::RiskVerify { .. } | ApiError::RateLimited(_));
                let ctl = api_err(err);
                if ctl.kind() == ErrorKind::RiskVerify || risk {
                    return Err(ctl);
                }
                failed_count += 1;
                items.push(json!({
                    "note_id": note_id,
                    "status": "failed",
                    "error": ctl.message(),
                    "hint": TOKEN_HINT,
                }));
                continue;
            }
        };
        if !result.success {
            failed_count += 1;
            items.push(json!({
                "note_id": note_id,
                "status": "failed",
                "error": result.msg,
                "hint": TOKEN_HINT,
            }));
            continue;
        }
        let Some(summary) = extract_note_summary(result.data()) else {
            failed_count += 1;
            items.push(json!({
                "note_id": note_id,
                "status": "failed",
                "error": "响应中找不到笔记卡片（xsec_token 可能失效）",
                "hint": TOKEN_HINT,
            }));
            continue;
        };
        let ts = now_ms();
        db.upsert_note(&TrackedNote {
            note_id: summary.note_id.clone(),
            xsec_token,
            title: summary.title.clone(),
            user_id: summary.user_id.clone(),
            user_name: summary.user_name.clone(),
            updated_at: ts,
        })
        .map_err(db_err)?;
        db.record_metrics(
            &summary.note_id,
            &MetricPoint {
                ts,
                liked: summary.liked,
                collected: summary.collected,
                comment: summary.comment,
                share: summary.share,
            },
        )
        .map_err(db_err)?;
        ok_count += 1;
        items.push(json!({
            "note_id": summary.note_id,
            "title": summary.title,
            "status": "ok",
            "metrics": metrics_json(ts, &summary),
        }));
    }
    let count = items.len();
    Ok((
        json!({
            "tracked": ok_count > 0,
            "batch": true,
            "items": items,
            "ok_count": ok_count,
            "failed_count": failed_count,
        }),
        json!({"count": count, "ok": ok_count, "failed": failed_count}),
    ))
}

async fn cmd_track(
    url: Option<&str>,
    all: bool,
    limit: Option<usize>,
    stale_hours: Option<i64>,
    file: Option<&str>,
    xsec_token: Option<&str>,
    xsec_source: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    if (xsec_token.is_some() || xsec_source.is_some()) && (all || file.is_some() || url.is_none()) {
        return Err(CtlError::usage(
            "--xsec-token / --xsec-source 只能配合单个笔记链接使用",
        ));
    }
    if let Some(path) = file {
        if all || url.is_some() || stale_hours.is_some() {
            return Err(CtlError::usage(
                "--file 不能与笔记链接、--all 或 --stale-hours 同时使用",
            ));
        }
        let raw = std::fs::read_to_string(path)
            .map_err(|err| CtlError::failure(format!("读取批量文件失败 {path}: {err}")))?;
        let refs: Vec<String> = raw
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(ToOwned::to_owned)
            .collect();
        if refs.is_empty() {
            return Err(CtlError::usage(format!(
                "批量文件 {path} 中没有可用笔记链接"
            )));
        }
        return track_batch(&refs).await;
    }
    if all {
        if stale_hours.is_some_and(|hours| hours <= 0) {
            return Err(CtlError::usage("--stale-hours 必须大于 0"));
        }
        let max = limit.unwrap_or(100).clamp(1, MAX_ITEMS_LIMIT);
        return refresh_tracked_notes(max, stale_hours).await;
    }
    if stale_hours.is_some() {
        return Err(CtlError::usage("--stale-hours 只能与 --all 一起使用"));
    }
    let Some(url) = url else {
        return Err(CtlError::usage(
            "需要提供笔记链接，或用 --all 刷新全部已追踪笔记",
        ));
    };
    let (note_id, token, source) = resolve_note_ref(url, xsec_token, xsec_source).await?;
    let mut api = load_api()?;
    let (xsec_token, xsec_source) = ensure_note_token(&mut api, &note_id, token, source).await?;
    let result = api
        .get_note_info(&note_id, &xsec_token, &xsec_source)
        .await
        .map_err(api_err)?;
    if !result.success {
        return Err(CtlError::failure(result.msg.clone()).with_hint(TOKEN_HINT));
    }
    let Some(summary) = extract_note_summary(result.data()) else {
        return Err(
            CtlError::failure("响应中找不到笔记卡片（xsec_token 可能失效）").with_hint(TOKEN_HINT),
        );
    };
    let ts = now_ms();
    let db = open_db()?;
    db.upsert_note(&TrackedNote {
        note_id: summary.note_id.clone(),
        xsec_token,
        title: summary.title.clone(),
        user_id: summary.user_id.clone(),
        user_name: summary.user_name.clone(),
        updated_at: ts,
    })
    .map_err(db_err)?;
    db.record_metrics(
        &summary.note_id,
        &MetricPoint {
            ts,
            liked: summary.liked,
            collected: summary.collected,
            comment: summary.comment,
            share: summary.share,
        },
    )
    .map_err(db_err)?;
    Ok((
        json!({
            "tracked": true,
            "note_id": summary.note_id,
            "title": summary.title,
            "metrics": metrics_json(ts, &summary),
        }),
        json!({}),
    ))
}

/// `track --all`：复用库内 `xsec_token` 逐条刷新（令牌桶 + 风控守卫；遇 461/471 立即停止）。
#[expect(
    clippy::too_many_lines,
    reason = "批量刷新含过期过滤、逐条请求、失败汇总与输出信封"
)]
async fn refresh_tracked_notes(
    max: usize,
    stale_hours: Option<i64>,
) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let notes = db.tracked_notes().map_err(db_err)?;
    let tracked_total = notes.len();
    let now = now_ms();
    let threshold = stale_hours.map(|hours| hours.saturating_mul(3_600_000));
    let mut skipped_fresh = 0usize;
    let mut candidates = Vec::new();
    for note in notes {
        if let Some(threshold) = threshold {
            let fresh = db
                .latest_metrics(&note.note_id)
                .map_err(db_err)?
                .is_some_and(|point| now.saturating_sub(point.ts) < threshold);
            if fresh {
                skipped_fresh += 1;
                continue;
            }
        }
        candidates.push(note);
    }
    if candidates.is_empty() {
        return Ok((
            json!({
                "refreshed": true,
                "tracked_total": tracked_total,
                "skipped_fresh": skipped_fresh,
                "items": [],
                "ok_count": 0,
                "failed_count": 0,
            }),
            json!({"count": 0, "failed": 0, "skipped_fresh": skipped_fresh}),
        ));
    }
    let mut api = load_api()?;
    let mut items = Vec::new();
    let mut ok_count = 0usize;
    let mut failed_count = 0usize;
    for note in candidates.into_iter().take(max) {
        let note_id = note.note_id.clone();
        let title = note.title.clone();
        let mut xsec_token = note.xsec_token.clone();
        let mut xsec_source = "pc_search".to_owned();
        if xsec_token.is_empty() {
            match ensure_note_token(&mut api, &note_id, String::new(), String::new()).await {
                Ok((resolved, source)) => {
                    xsec_token = resolved;
                    if !source.is_empty() {
                        xsec_source = source;
                    }
                }
                Err(ctl) => {
                    if matches!(ctl.kind(), ErrorKind::RiskVerify | ErrorKind::RateLimited) {
                        return Err(ctl);
                    }
                    failed_count += 1;
                    items.push(json!({
                        "note_id": note_id,
                        "title": title,
                        "status": "failed",
                        "error": ctl.message(),
                        "hint": "笔记页未解析到 xsec_token；请用带 xsec_token 的分享链接重新 track，或先运行 user me --notes 缓存 token 后再试",
                    }));
                    continue;
                }
            }
        }
        let result = api
            .get_note_info(&note_id, &xsec_token, &xsec_source)
            .await
            .map_err(api_err)?;
        if !result.success {
            failed_count += 1;
            items.push(json!({
                "note_id": note_id,
                "title": title,
                "status": "failed",
                "error": result.msg,
                "hint": TOKEN_HINT,
            }));
            continue;
        }
        let Some(summary) = extract_note_summary(result.data()) else {
            failed_count += 1;
            items.push(json!({
                "note_id": note_id,
                "title": title,
                "status": "failed",
                "error": "响应中找不到笔记卡片",
                "hint": TOKEN_HINT,
            }));
            continue;
        };
        let ts = now_ms();
        db.upsert_note(&TrackedNote {
            note_id: summary.note_id.clone(),
            xsec_token,
            title: summary.title.clone(),
            user_id: summary.user_id.clone(),
            user_name: summary.user_name.clone(),
            updated_at: ts,
        })
        .map_err(db_err)?;
        db.record_metrics(
            &summary.note_id,
            &MetricPoint {
                ts,
                liked: summary.liked,
                collected: summary.collected,
                comment: summary.comment,
                share: summary.share,
            },
        )
        .map_err(db_err)?;
        ok_count += 1;
        items.push(json!({
            "note_id": summary.note_id,
            "title": summary.title,
            "status": "ok",
            "metrics": metrics_json(ts, &summary),
        }));
    }
    let count = items.len();
    Ok((
        json!({
            "refreshed": true,
            "tracked_total": tracked_total,
            "skipped_fresh": skipped_fresh,
            "attempted": count,
            "ok_count": ok_count,
            "failed_count": failed_count,
            "items": items,
        }),
        json!({
            "count": count,
            "failed": failed_count,
            "skipped_fresh": skipped_fresh,
            "truncated": tracked_total > count + skipped_fresh,
        }),
    ))
}

pub(crate) fn cmd_report(
    days: i64,
    html_out: Option<&str>,
    xlsx_out: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let now = now_ms();
    let window_days = days.max(1);
    let window_ms = window_days.saturating_mul(86_400_000);
    let since = now - window_ms;
    let notes = db.tracked_notes().map_err(db_err)?;
    let tracked_total = notes.len();
    let mut rows = Vec::new();
    for note in &notes {
        let series = db.metrics_between(&note.note_id, since).map_err(db_err)?;
        let latest = db.latest_metrics(&note.note_id).map_err(db_err)?;
        let mut row = note_report(note, &series, latest.as_ref(), now);
        let previous_all = db
            .metrics_between(&note.note_id, since.saturating_sub(window_ms))
            .map_err(db_err)?;
        let previous_points: Vec<MetricPoint> = previous_all
            .into_iter()
            .filter(|point| point.ts < since)
            .collect();
        let current_delta = row["delta"]["engagement"].as_i64();
        if let Some(map) = row.as_object_mut() {
            map.insert(
                "previous".to_owned(),
                previous_comparison(&previous_points, current_delta),
            );
        }
        rows.push(row);
    }
    assign_ranks(&mut rows);
    let total_latest: i64 = rows
        .iter()
        .filter_map(|row| row["latest"]["engagement_total"].as_i64())
        .sum();
    let total_delta: i64 = rows
        .iter()
        .filter_map(|row| row["delta"]["engagement"].as_i64())
        .sum();
    let stale_count = rows
        .iter()
        .filter(|row| row["stale"].as_bool().unwrap_or(false))
        .count();
    let summary = json!({
        "notes": rows.len(),
        "tracked_total": tracked_total,
        "engagement_total_latest": total_latest,
        "engagement_delta": total_delta,
        "stale": stale_count,
    });
    let mut html_written: Option<String> = None;
    if let Some(path) = html_out {
        let html = render_report_html(window_days, now, &summary, &rows);
        write_text_file(path, html, "写 HTML 报告")?;
        html_written = Some(path.to_owned());
    }
    let mut xlsx_written: Option<String> = None;
    if let Some(path) = xlsx_out {
        let workbook = build_report_workbook(now, window_days, &summary, &rows);
        write_text_file(path, workbook.to_bytes(), "写 XLSX 报告")?;
        xlsx_written = Some(path.to_owned());
    }
    let count = rows.len();
    Ok((
        json!({
            "days": window_days,
            "generated_at": now,
            "summary": summary,
            "notes": rows,
            "html_out": html_written,
            "xlsx_out": xlsx_written,
        }),
        json!({"count": count}),
    ))
}

fn report_int_cell(row: &Value, pointer: &str) -> Cell {
    row.pointer(pointer)
        .and_then(Value::as_i64)
        .map_or_else(|| Cell::from(""), Cell::Int)
}

fn report_float_cell(row: &Value, pointer: &str) -> Cell {
    row.pointer(pointer)
        .and_then(Value::as_f64)
        .map_or_else(|| Cell::from(""), Cell::Float)
}

/// 构造复盘 XLSX：Summary（总览指标）+ Notes（每篇快照/增量/速率）+ Daily（每日分桶）。
#[expect(
    clippy::too_many_lines,
    reason = "复盘工作簿 Summary/Notes/Daily 三表构建集中在一处"
)]
fn build_report_workbook(
    generated_at: i64,
    days: i64,
    summary: &Value,
    rows: &[Value],
) -> Workbook {
    let mut summary_sheet = Sheet::new("Summary");
    summary_sheet.push_row(vec![Cell::from("metric"), Cell::from("value")]);
    for (key, value) in [
        ("generated_at", json!(generated_at)),
        ("days", json!(days)),
        ("notes", summary["notes"].clone()),
        ("tracked_total", summary["tracked_total"].clone()),
        (
            "engagement_total_latest",
            summary["engagement_total_latest"].clone(),
        ),
        ("engagement_delta", summary["engagement_delta"].clone()),
        ("stale", summary["stale"].clone()),
    ] {
        summary_sheet.push_row(vec![
            Cell::from(key),
            value.as_i64().map_or_else(|| Cell::from(""), Cell::Int),
        ]);
    }
    let mut notes_sheet = Sheet::new("Notes");
    notes_sheet.push_row(vec![
        "rank".into(),
        "note_id".into(),
        "title".into(),
        "user_id".into(),
        "user_name".into(),
        "latest_liked".into(),
        "latest_collected".into(),
        "latest_comment".into(),
        "latest_share".into(),
        "latest_engagement_total".into(),
        "delta_liked".into(),
        "delta_collected".into(),
        "delta_comment".into(),
        "delta_share".into(),
        "delta_engagement".into(),
        "previous_engagement".into(),
        "delta_change".into(),
        "engagement_per_hour".into(),
        "stale".into(),
        "samples".into(),
    ]);
    let mut daily_sheet = Sheet::new("Daily");
    daily_sheet.push_row(vec![
        "note_id".into(),
        "title".into(),
        "day_start_ts".into(),
        "samples".into(),
        "liked".into(),
        "collected".into(),
        "comment".into(),
        "share".into(),
        "engagement".into(),
    ]);
    for row in rows {
        let title = row["title"].as_str().unwrap_or_default();
        notes_sheet.push_row(vec![
            report_int_cell(row, "/rank"),
            Cell::from(row["note_id"].as_str().unwrap_or_default()),
            Cell::from(title),
            Cell::from(row["user_id"].as_str().unwrap_or_default()),
            Cell::from(row["user_name"].as_str().unwrap_or_default()),
            report_int_cell(row, "/latest/liked"),
            report_int_cell(row, "/latest/collected"),
            report_int_cell(row, "/latest/comment"),
            report_int_cell(row, "/latest/share"),
            report_int_cell(row, "/latest/engagement_total"),
            report_int_cell(row, "/delta/liked"),
            report_int_cell(row, "/delta/collected"),
            report_int_cell(row, "/delta/comment"),
            report_int_cell(row, "/delta/share"),
            report_int_cell(row, "/delta/engagement"),
            report_int_cell(row, "/previous/engagement"),
            report_int_cell(row, "/previous/delta_engagement"),
            report_float_cell(row, "/rates/engagement_per_hour"),
            Cell::from(if row["stale"].as_bool().unwrap_or(false) {
                "yes"
            } else {
                "no"
            }),
            report_int_cell(row, "/samples"),
        ]);
        if let Some(daily) = row["daily"].as_array() {
            for bucket in daily {
                daily_sheet.push_row(vec![
                    Cell::from(row["note_id"].as_str().unwrap_or_default()),
                    Cell::from(title),
                    report_int_cell(bucket, "/day_start_ts"),
                    report_int_cell(bucket, "/samples"),
                    report_int_cell(bucket, "/liked"),
                    report_int_cell(bucket, "/collected"),
                    report_int_cell(bucket, "/comment"),
                    report_int_cell(bucket, "/share"),
                    report_int_cell(bucket, "/engagement"),
                ]);
            }
        }
    }
    Workbook::new()
        .with_sheet(summary_sheet)
        .with_sheet(notes_sheet)
        .with_sheet(daily_sheet)
}

fn latest_json(point: &MetricPoint) -> Value {
    json!({
        "ts": point.ts,
        "liked": point.liked,
        "collected": point.collected,
        "comment": point.comment,
        "share": point.share,
    })
}

/// CSV 字段转义：加引号、双引号翻倍；对公式起始字符加 `'` 防 Excel 公式注入。
fn csv_field(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 4);
    out.push('"');
    if text
        .chars()
        .next()
        .is_some_and(|ch| matches!(ch, '=' | '+' | '-' | '@' | '\t' | '\r'))
    {
        out.push('\'');
    }
    for ch in text.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

#[expect(
    clippy::too_many_lines,
    reason = "导出四种格式（CSV 快照/序列、JSON、XLSX）共用一次库读取与输出信封"
)]
fn cmd_export(
    out: &str,
    series: bool,
    json_format: bool,
    xlsx: bool,
) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let notes = db.tracked_notes().map_err(db_err)?;
    if xlsx {
        let target = if out == "xhsctl-export.csv" {
            "xhsctl-export.xlsx"
        } else {
            out
        };
        let mut notes_sheet = Sheet::new("Notes");
        notes_sheet.push_row(vec![
            "note_id".into(),
            "title".into(),
            "user_id".into(),
            "user_name".into(),
            "updated_at".into(),
            "liked".into(),
            "collected".into(),
            "comment".into(),
            "share".into(),
            "latest_ts".into(),
        ]);
        let mut series_sheet = Sheet::new("Series");
        if series {
            series_sheet.push_row(vec![
                "note_id".into(),
                "title".into(),
                "user_id".into(),
                "user_name".into(),
                "ts".into(),
                "liked".into(),
                "collected".into(),
                "comment".into(),
                "share".into(),
            ]);
        }
        let mut sample_total = 0usize;
        for note in &notes {
            let latest = db.latest_metrics(&note.note_id).map_err(db_err)?;
            let (liked, collected, comment, share, ts) = latest.map_or((0, 0, 0, 0, 0), |point| {
                (
                    point.liked,
                    point.collected,
                    point.comment,
                    point.share,
                    point.ts,
                )
            });
            notes_sheet.push_row(vec![
                Cell::from(note.note_id.as_str()),
                Cell::from(note.title.as_str()),
                Cell::from(note.user_id.as_str()),
                Cell::from(note.user_name.as_str()),
                Cell::Int(note.updated_at),
                Cell::Int(liked),
                Cell::Int(collected),
                Cell::Int(comment),
                Cell::Int(share),
                Cell::Int(ts),
            ]);
            if series {
                let points = db.metrics_between(&note.note_id, 0).map_err(db_err)?;
                for point in points {
                    sample_total += 1;
                    series_sheet.push_row(vec![
                        Cell::from(note.note_id.as_str()),
                        Cell::from(note.title.as_str()),
                        Cell::from(note.user_id.as_str()),
                        Cell::from(note.user_name.as_str()),
                        Cell::Int(point.ts),
                        Cell::Int(point.liked),
                        Cell::Int(point.collected),
                        Cell::Int(point.comment),
                        Cell::Int(point.share),
                    ]);
                }
            }
        }
        let mut workbook = Workbook::new().with_sheet(notes_sheet);
        if series {
            workbook = workbook.with_sheet(series_sheet);
        }
        write_text_file(target, workbook.to_bytes(), "写导出文件")?;
        let rows = notes.len() + sample_total;
        return Ok((
            json!({
                "out": target,
                "rows": rows,
                "format": "xlsx",
                "series": series,
                "notes_rows": notes.len(),
                "series_rows": sample_total,
            }),
            json!({"count": rows}),
        ));
    }
    if json_format {
        let mut note_values = Vec::with_capacity(notes.len());
        let mut sample_total = 0usize;
        for note in &notes {
            let latest = db.latest_metrics(&note.note_id).map_err(db_err)?;
            let mut entry = json!({
                "note_id": note.note_id,
                "title": note.title,
                "user_id": note.user_id,
                "user_name": note.user_name,
                "updated_at": note.updated_at,
                "latest": latest.map(|point| latest_json(&point)),
            });
            if series {
                let points = db.metrics_between(&note.note_id, 0).map_err(db_err)?;
                sample_total += points.len();
                let values: Vec<Value> = points.iter().map(latest_json).collect();
                if let Some(map) = entry.as_object_mut() {
                    map.insert("metrics".to_owned(), json!(values));
                }
            }
            note_values.push(entry);
        }
        let payload = json!({"generated_at": now_ms(), "notes": note_values});
        let text = serde_json::to_string_pretty(&payload)
            .map_err(|err| CtlError::failure(format!("序列化 JSON 失败: {err}")))?;
        write_text_file(out, text, "写导出文件")?;
        let rows = if series { sample_total } else { notes.len() };
        return Ok((
            json!({"out": out, "rows": rows, "format": "json", "series": series}),
            json!({"count": rows}),
        ));
    }
    if series {
        let mut csv =
            String::from("note_id,title,user_id,user_name,ts,liked,collected,comment,share\n");
        let mut rows = 0usize;
        for note in &notes {
            let points = db.metrics_between(&note.note_id, 0).map_err(db_err)?;
            for point in points {
                let _ = writeln!(
                    csv,
                    "{},{},{},{},{},{},{},{},{}",
                    csv_field(&note.note_id),
                    csv_field(&note.title),
                    csv_field(&note.user_id),
                    csv_field(&note.user_name),
                    point.ts,
                    point.liked,
                    point.collected,
                    point.comment,
                    point.share
                );
                rows += 1;
            }
        }
        write_text_file(out, csv, "写导出文件")?;
        return Ok((
            json!({"out": out, "rows": rows, "format": "csv", "series": true}),
            json!({"count": rows}),
        ));
    }
    let mut csv = String::from(
        "note_id,title,user_id,user_name,updated_at,liked,collected,comment,share,latest_ts\n",
    );
    for note in &notes {
        let latest = db.latest_metrics(&note.note_id).map_err(db_err)?;
        let (liked, collected, comment, share, ts) = latest.map_or((0, 0, 0, 0, 0), |point| {
            (
                point.liked,
                point.collected,
                point.comment,
                point.share,
                point.ts,
            )
        });
        let _ = writeln!(
            csv,
            "{},{},{},{},{},{liked},{collected},{comment},{share},{ts}",
            csv_field(&note.note_id),
            csv_field(&note.title),
            csv_field(&note.user_id),
            csv_field(&note.user_name),
            note.updated_at
        );
    }
    write_text_file(out, csv, "写导出文件")?;
    let count = notes.len();
    Ok((json!({"out": out, "rows": count}), json!({"count": count})))
}

#[expect(
    clippy::too_many_lines,
    reason = "运营总览聚合本地指标、运维状态与在线账号/通知"
)]
fn render_overview_markdown(data: &Value) -> String {
    let mut out = String::new();
    let days = data["days"].as_i64().unwrap_or(7);
    let _ = writeln!(out, "# 账号运营概览（近 {days} 天）\n");
    let _ = writeln!(
        out,
        "- 生成时间: {}",
        datetime_from_ms(data["generated_at"].as_i64().unwrap_or(0))
    );
    let _ = writeln!(
        out,
        "- 模式: {}",
        if data["offline"].as_bool().unwrap_or(false) {
            "离线（仅本地）"
        } else {
            "在线"
        }
    );
    let notes = &data["notes"];
    let _ = writeln!(out, "\n## 追踪表现\n");
    let _ = writeln!(
        out,
        "- 追踪 {} 篇 · 最新互动总量 {} · 窗口增量 {}",
        notes["tracked_total"].as_u64().unwrap_or(0),
        notes["engagement_total_latest"].as_i64().unwrap_or(0),
        notes["engagement_delta"].as_i64().unwrap_or(0)
    );
    if let Some(top) = notes["top"].as_array()
        && !top.is_empty()
    {
        let _ = writeln!(out, "\n| 排名 | 标题 | 最新互动 | 窗口增量 |");
        let _ = writeln!(out, "|---|---|---|---|");
        for row in top {
            let delta = row["delta"]["engagement"]
                .as_i64()
                .map_or_else(|| "-".to_owned(), |value| format!("{value:+}"));
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} |",
                row["rank"].as_i64().unwrap_or(0),
                md_cell(row["title"].as_str().unwrap_or("-")),
                row["latest"]["engagement_total"].as_i64().unwrap_or(0),
                delta
            );
        }
    }
    let ops = &data["ops"];
    let _ = writeln!(out, "\n## 运维状态\n");
    let risk = if ops["risk_active"].as_bool().unwrap_or(false) {
        ops["risk_status"].as_i64().map_or_else(
            || "暂停".to_owned(),
            |status| format!("暂停（HTTP {status}）"),
        )
    } else {
        "正常".to_owned()
    };
    let _ = writeln!(
        out,
        "- 风控: {risk} · 限流减半: {}",
        if ops["risk_rate_halved"].as_bool().unwrap_or(false) {
            "是"
        } else {
            "否"
        }
    );
    let _ = writeln!(
        out,
        "- 今日预算: 已用 {} / 剩余 {}",
        ops["budget_used_today"].as_i64().unwrap_or(0),
        ops["budget_remaining_today"].as_i64().unwrap_or(0)
    );
    let last_publish = if ops["last_publish"].is_null() {
        "无".to_owned()
    } else {
        format!(
            "#{} {} [{}] note_id={}",
            ops["last_publish"]["id"].as_i64().unwrap_or(0),
            ops["last_publish"]["title"].as_str().unwrap_or("-"),
            ops["last_publish"]["status"].as_str().unwrap_or("-"),
            ops["last_publish"]["note_id"].as_str().unwrap_or("-")
        )
    };
    let _ = writeln!(
        out,
        "- 发布失败: {} · 最近发布: {last_publish}",
        ops["publish_failed"].as_i64().unwrap_or(0)
    );
    if let Some(topics) = ops["topics"].as_object() {
        let summary: Vec<String> = topics
            .iter()
            .map(|(status, count)| format!("{status} {}", count.as_u64().unwrap_or(0)))
            .collect();
        let _ = writeln!(out, "- 选题: {}", summary.join(" · "));
    }
    if let Some(upcoming) = ops["upcoming_topics"].as_array()
        && !upcoming.is_empty()
    {
        let list: Vec<String> = upcoming
            .iter()
            .map(|topic| {
                format!(
                    "{} {} [{}]",
                    topic["plan_date"].as_str().unwrap_or("-"),
                    topic["keyword"].as_str().unwrap_or("-"),
                    topic["status"].as_str().unwrap_or("-")
                )
            })
            .collect();
        let _ = writeln!(out, "- 待发选题: {}", list.join("、"));
    }
    let _ = writeln!(
        out,
        "- 对标账号: {}",
        ops["benchmarks"].as_u64().unwrap_or(0)
    );
    let _ = writeln!(out, "\n## 账号与通知\n");
    if let Some(account) = data["account"].as_object() {
        let _ = writeln!(
            out,
            "- 账号: {} ({})",
            account["nickname"].as_str().unwrap_or("-"),
            account["user_id"].as_str().unwrap_or("-")
        );
    } else if let Some(reason) = data["account_skipped"].as_str() {
        let _ = writeln!(out, "- 账号（跳过）: {reason}");
    }
    if data["notifications"].is_null() {
        if let Some(reason) = data["notifications_skipped"].as_str() {
            let _ = writeln!(out, "- 通知（跳过）: {reason}");
        } else {
            let _ = writeln!(out, "- 通知: -");
        }
    } else {
        let _ = writeln!(
            out,
            "- 通知: {}",
            serde_json::to_string(&data["notifications"]).unwrap_or_default()
        );
    }
    out
}

#[expect(
    clippy::too_many_lines,
    reason = "运营总览聚合本地指标、运维状态与在线账号/通知"
)]
async fn cmd_overview(
    days: i64,
    offline: bool,
    md_out: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let now = now_ms();
    let window_days = days.max(1);
    let since = now - window_days * 86_400_000;
    let notes = db.tracked_notes().map_err(db_err)?;
    let tracked_total = notes.len();
    let mut rows = Vec::new();
    for note in &notes {
        let series = db.metrics_between(&note.note_id, since).map_err(db_err)?;
        let latest = db.latest_metrics(&note.note_id).map_err(db_err)?;
        rows.push(note_report(note, &series, latest.as_ref(), now));
    }
    assign_ranks(&mut rows);
    let total_latest: i64 = rows
        .iter()
        .filter_map(|row| row["latest"]["engagement_total"].as_i64())
        .sum();
    let total_delta: i64 = rows
        .iter()
        .filter_map(|row| row["delta"]["engagement"].as_i64())
        .sum();
    // Top 5：只排序索引再克隆 5 行；稳定排序保持同分原序。
    let mut top_indices: Vec<usize> = (0..rows.len()).collect();
    top_indices.sort_by(|&a, &b| {
        rows[b]["latest"]["engagement_total"]
            .as_i64()
            .unwrap_or(0)
            .cmp(&rows[a]["latest"]["engagement_total"].as_i64().unwrap_or(0))
    });
    top_indices.truncate(5);
    let top: Vec<Value> = top_indices
        .into_iter()
        .map(|index| rows[index].clone())
        .collect();
    let budget_store = BudgetStore::default_location();
    let today = xhsctl_core::policy::unix_day_from_ms(now);
    let budget_used = budget_store
        .load()
        .ok()
        .flatten()
        .filter(|state| state.day == today)
        .map_or(0, |state| state.used);
    let risk = RiskStore::default_location()
        .load()
        .ok()
        .flatten()
        .unwrap_or_default();
    let publish_records = db.list_publish(50).map_err(db_err)?;
    let failed_publishes = publish_records
        .iter()
        .filter(|record| record.status == "failed")
        .count();
    let last_publish = publish_records.first().map(|record| {
        json!({
            "id": record.id,
            "title": record.title,
            "status": record.status,
            "note_id": record.note_id,
        })
    });
    let topics = db.list_topics(None, None, 500).map_err(db_err)?;
    let mut topic_counts = serde_json::Map::new();
    for status in ["idea", "planned", "drafted", "published", "dropped"] {
        let count = topics.iter().filter(|topic| topic.status == status).count();
        topic_counts.insert(status.to_owned(), json!(count));
    }
    let benchmarks = db.list_benchmarks(None, 500).map_err(db_err)?.len();
    let mut upcoming_topics: Vec<Value> = topics
        .iter()
        .filter(|topic| {
            !topic.plan_date.is_empty()
                && matches!(topic.status.as_str(), "planned" | "drafted" | "idea")
        })
        .map(|topic| {
            json!({
                "id": topic.id,
                "keyword": topic.keyword,
                "status": topic.status,
                "plan_date": topic.plan_date,
            })
        })
        .collect();
    upcoming_topics.sort_by(|a, b| {
        a["plan_date"]
            .as_str()
            .unwrap_or("")
            .cmp(b["plan_date"].as_str().unwrap_or(""))
            .then_with(|| a["id"].as_i64().cmp(&b["id"].as_i64()))
    });
    upcoming_topics.truncate(5);
    let mut account = Value::Null;
    let mut account_skipped: Option<String> = None;
    let mut notifications = Value::Null;
    let mut notifications_skipped: Option<String> = None;
    if !offline {
        match load_api() {
            Ok(mut api) => {
                let mut stop = false;
                match api.get_unread_message().await {
                    Ok(result) if result.success => notifications = result.data().clone(),
                    Ok(result) => {
                        notifications_skipped = Some(format!("通知接口返回失败: {}", result.msg));
                    }
                    Err(err) => {
                        let risk =
                            matches!(err, ApiError::RiskVerify { .. } | ApiError::RateLimited(_));
                        let ctl = api_err(err);
                        stop = ctl.kind() == ErrorKind::RiskVerify || risk;
                        notifications_skipped = Some(ctl.message().to_owned());
                    }
                }
                if !stop {
                    match api.get_user_me().await {
                        Ok(result) if result.success => account = result.data().clone(),
                        Ok(result) => {
                            account_skipped = Some(format!("user/me 返回失败: {}", result.msg));
                        }
                        Err(err) => {
                            let ctl = api_err(err);
                            account_skipped = Some(ctl.message().to_owned());
                        }
                    }
                }
            }
            Err(err) => notifications_skipped = Some(err.message().to_owned()),
        }
    }
    let count = rows.len();
    let mut data = json!({
        "generated_at": now,
        "days": window_days,
        "offline": offline,
        "notes": {
            "tracked_total": tracked_total,
            "engagement_total_latest": total_latest,
            "engagement_delta": total_delta,
            "top": top,
        },
        "ops": {
            "risk_active": risk.active(),
            "risk_status": risk.status,
            "risk_rate_halved": risk.rate_halved,
            "budget_used_today": budget_used,
            "budget_remaining_today": xhsctl_core::policy::DEFAULT_DAILY_BUDGET.saturating_sub(budget_used),
            "publish_failed": failed_publishes,
            "last_publish": last_publish,
            "topics": topic_counts,
            "upcoming_topics": upcoming_topics,
            "benchmarks": benchmarks,
        },
        "account": account,
        "account_skipped": account_skipped,
        "notifications": notifications,
        "notifications_skipped": notifications_skipped,
    });
    if let Some(path) = md_out {
        let markdown = render_overview_markdown(&data);
        write_text_file(path, markdown, "写运营概览")?;
        if let Some(map) = data.as_object_mut() {
            map.insert("md_out".to_owned(), json!(path));
        }
    }
    Ok((data, json!({"count": count})))
}

fn cmd_db(action: &DbAction) -> Result<(Value, Value), CtlError> {
    match action {
        DbAction::Backup { out } => {
            let db = open_db()?;
            let out_path = PathBuf::from(out);
            db.backup_to(&out_path).map_err(db_err)?;
            let size = std::fs::metadata(&out_path).map_or(0, |meta| meta.len());
            Ok((
                json!({
                    "backed_up": true,
                    "out": out_path.display().to_string(),
                    "bytes": size,
                }),
                json!({}),
            ))
        }
        DbAction::Restore { file, yes } => {
            if !yes {
                return Err(CtlError::write_blocked(
                    "恢复数据库会覆盖当前指标库：加上 --yes 才会执行（会先自动备份当前库）",
                ));
            }
            let target = xhsctl_core::store::app_dir().join("xhsctl.db");
            let auto_backup = Db::restore_from(Path::new(file), &target).map_err(db_err)?;
            let auto = auto_backup.as_ref().map(|path| path.display().to_string());
            write_audit(
                "db_restore",
                file,
                &json!({"auto_backup": auto}).to_string(),
                "success",
                "database restored",
            )?;
            Ok((
                json!({"restored": true, "file": file, "auto_backup": auto}),
                json!({}),
            ))
        }
    }
}

fn research_summary(analysis: &Value) -> String {
    let samples = analysis["count"].as_u64().unwrap_or(0);
    let liked_med = &analysis["liked"]["median"];
    let liked_p75 = &analysis["liked"]["p75"];
    let liked_max = &analysis["liked"]["max"];
    let collected_med = &analysis["collected"]["median"];
    let comment_med = &analysis["comment"]["median"];
    let words: Vec<String> = analysis["top_words"]
        .as_array()
        .map(|list| {
            list.iter()
                .take(5)
                .filter_map(|word| word["word"].as_str())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    format!(
        "样本 {samples}；点赞 中位 {liked_med} / P75 {liked_p75} / 最大 {liked_max}；收藏中位 {collected_med}；评论中位 {comment_med}；高频词：{}",
        words.join("、")
    )
}

fn md_cell(text: &str) -> String {
    text.replace('|', "\\|")
        .replace(['\n', '\r'], " ")
        .trim()
        .to_owned()
}

struct ResearchRow {
    liked: i64,
    collected: i64,
    comment: i64,
    title: String,
    link: String,
}

fn render_notes_brief_markdown(
    heading: &str,
    limit: usize,
    truncated: bool,
    analysis: &Value,
    items: &[Value],
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# {heading}\n");
    let _ = writeln!(out, "- 生成时间: {}", now_ms());
    let _ = writeln!(
        out,
        "- 样本数: {}（limit {limit}{}）",
        analysis["count"].as_u64().unwrap_or(0),
        if truncated { "，已截断" } else { "" }
    );
    let _ = writeln!(out, "- 结论: {}\n", research_summary(analysis));
    let _ = writeln!(out, "## 互动分布\n");
    let _ = writeln!(out, "| 指标 | 中位 | P25 | P75 | 最大 |");
    let _ = writeln!(out, "|---|---|---|---|---|");
    for (label, key) in [
        ("点赞", "liked"),
        ("收藏", "collected"),
        ("评论", "comment"),
        ("分享", "share"),
    ] {
        let stats = &analysis[key];
        let _ = writeln!(
            out,
            "| {label} | {} | {} | {} | {} |",
            stats["median"], stats["p25"], stats["p75"], stats["max"]
        );
    }
    out.push('\n');
    let _ = writeln!(out, "## 标题高频词\n");
    if let Some(words) = analysis["top_words"].as_array() {
        if words.is_empty() {
            let _ = writeln!(out, "（无）");
        } else {
            let list: Vec<String> = words
                .iter()
                .filter_map(|word| {
                    Some(format!(
                        "{}（{}）",
                        word["word"].as_str()?,
                        word["count"].as_u64()?
                    ))
                })
                .collect();
            let _ = writeln!(out, "{}", list.join("、"));
        }
    }
    out.push('\n');
    let _ = writeln!(out, "## 代表笔记（按点赞降序）\n");
    let _ = writeln!(out, "| 点赞 | 收藏 | 评论 | 标题 | 链接 |");
    let _ = writeln!(out, "|---|---|---|---|---|");
    let mut rows: Vec<ResearchRow> = items
        .iter()
        .map(|item| {
            let summary = extract_note_summary(&json!({"items": [item]}));
            let note_id = note_item_id(item);
            let token = note_item_xsec_token(item);
            let link = if note_id.is_empty() {
                String::new()
            } else if token.is_empty() {
                format!("https://www.xiaohongshu.com/explore/{note_id}")
            } else {
                format!("https://www.xiaohongshu.com/explore/{note_id}?xsec_token={token}&xsec_source=pc_search")
            };
            let (liked, collected, comment, title) = summary.map_or_else(
                || {
                    (
                        0,
                        0,
                        0,
                        note_item_title(item),
                    )
                },
                |s| (s.liked, s.collected, s.comment, s.title),
            );
            ResearchRow {
                liked,
                collected,
                comment,
                title,
                link,
            }
        })
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.liked));
    for row in rows.iter().take(10) {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} |",
            row.liked,
            row.collected,
            row.comment,
            md_cell(&row.title),
            md_cell(&row.link)
        );
    }
    out
}

async fn cmd_research(
    keyword: &str,
    limit: usize,
    save: bool,
    md_out: Option<&str>,
    sort: i64,
    note_time: i64,
    note_type: i64,
) -> Result<(Value, Value), CtlError> {
    let sort = sort.clamp(0, 4);
    let note_time = note_time.clamp(0, 3);
    let note_type = note_type.clamp(0, 2);
    let params = SearchNoteParams {
        sort_type_choice: sort,
        note_time,
        note_type,
        ..SearchNoteParams::new(keyword)
    };
    let limit = limit.clamp(1, MAX_ITEMS_LIMIT);
    let mut api = load_api()?;
    let collected = api
        .search_some_note(&params, limit)
        .await
        .map_err(api_err)?;
    ensure_collected(&collected)?;
    let items = dedupe_note_items(&collected.items);
    save_recent_index(&items, "pc_search");
    let analysis = analyze_notes(&items);
    let mut saved_topic_id: Option<i64> = None;
    if save {
        let db = open_db()?;
        let top_note = items.first();
        let note_id = top_note.map(note_item_id).unwrap_or_default();
        let note_title = top_note.map(note_item_title).unwrap_or_default();
        let summary = research_summary(&analysis);
        let id = db
            .insert_topic(
                keyword,
                &summary,
                &note_id,
                &note_title,
                "idea",
                "",
                now_ms(),
            )
            .map_err(db_err)?;
        saved_topic_id = Some(id);
    }
    let mut md_written: Option<String> = None;
    if let Some(path) = md_out {
        let heading = format!("选题调研：{keyword}");
        let markdown =
            render_notes_brief_markdown(&heading, limit, collected.truncated, &analysis, &items);
        write_text_file(path, markdown, "写 Markdown 简报")?;
        md_written = Some(path.to_owned());
    }
    let count = items.len();
    Ok((
        json!({
            "keyword": keyword,
            "filters": {"sort": sort, "note_time": note_time, "note_type": note_type},
            "analysis": analysis,
            "items": items,
            "saved_topic_id": saved_topic_id,
            "md_out": md_written,
        }),
        json!({"count": count, "limit": limit, "truncated": collected.truncated}),
    ))
}

const TOPIC_STATUSES: &[&str] = &["idea", "planned", "drafted", "published", "dropped"];

fn validate_plan_date(plan_date: &str) -> Result<(), CtlError> {
    if plan_date.trim().is_empty() || days_from_date(plan_date).is_some() {
        return Ok(());
    }
    Err(CtlError::usage(format!(
        "计划日期格式应为 YYYY-MM-DD（日历上存在的日期）: {plan_date}"
    )))
}

fn validate_topic_status(status: &str) -> Result<(), CtlError> {
    if TOPIC_STATUSES.contains(&status) {
        Ok(())
    } else {
        Err(CtlError::usage(format!(
            "未知选题状态 {status}（可用：{}）",
            TOPIC_STATUSES.join(" / ")
        )))
    }
}

/// 本地选题列表（CLI `topic list` 与 MCP `xhs_list_topics` 共用）。
pub(crate) fn topic_list_data(
    status: Option<&str>,
    keyword: Option<&str>,
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    if let Some(status) = status {
        validate_topic_status(status)?;
    }
    let db = open_db()?;
    let limit = limit.unwrap_or(50).clamp(1, MAX_ITEMS_LIMIT);
    let topics = db.list_topics(status, keyword, limit).map_err(db_err)?;
    let items: Vec<Value> = topics
        .iter()
        .map(|topic| {
            json!({
                "id": topic.id,
                "keyword": topic.keyword,
                "conclusion": topic.conclusion,
                "note_id": topic.note_id,
                "note_title": topic.note_title,
                "status": topic.status,
                "plan_date": topic.plan_date,
                "created_at": topic.created_at,
                "updated_at": topic.updated_at,
            })
        })
        .collect();
    let count = items.len();
    Ok((
        json!({"items": items}),
        json!({"count": count, "limit": limit}),
    ))
}

/// 本地对标账号列表（CLI `benchmark list` 与 MCP `xhs_list_benchmarks` 共用）。
pub(crate) fn benchmark_list_data(
    tag: Option<&str>,
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let limit = limit.unwrap_or(50).clamp(1, MAX_ITEMS_LIMIT);
    let rows = db.list_benchmarks(tag, limit).map_err(db_err)?;
    let items: Vec<Value> = rows
        .iter()
        .map(|benchmark| {
            json!({
                "user_id": benchmark.user_id,
                "user_name": benchmark.user_name,
                "note": benchmark.note,
                "tags": benchmark.tags,
                "created_at": benchmark.created_at,
                "updated_at": benchmark.updated_at,
            })
        })
        .collect();
    let count = items.len();
    Ok((
        json!({"items": items}),
        json!({"count": count, "limit": limit}),
    ))
}

/// 本地素材库列表（CLI `asset list` 与 MCP `xhs_list_assets` 共用）。
pub(crate) fn asset_list_data(
    kind: Option<&str>,
    tag: Option<&str>,
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    if let Some(kind) = kind
        && kind != "image"
        && kind != "video"
    {
        return Err(CtlError::usage("kind 只能是 image 或 video"));
    }
    let db = open_db()?;
    let limit = limit.unwrap_or(50).clamp(1, MAX_ITEMS_LIMIT);
    let assets = db.list_assets(kind, tag, limit).map_err(db_err)?;
    let items: Vec<Value> = assets
        .iter()
        .map(|asset| {
            json!({
                "id": asset.id,
                "path": asset.path,
                "kind": asset.kind,
                "width": asset.width,
                "height": asset.height,
                "bytes": asset.bytes,
                "tags": asset.tags,
                "cover_path": asset.cover_path,
                "created_at": asset.created_at,
                "last_used_at": asset.last_used_at,
            })
        })
        .collect();
    let count = items.len();
    Ok((
        json!({"items": items}),
        json!({"count": count, "limit": limit}),
    ))
}

/// 本地发布历史列表（CLI `creator history` 与 MCP `xhs_list_publish_history` 共用）。
pub(crate) fn publish_history_data(limit: Option<usize>) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let limit = limit.unwrap_or(20).clamp(1, MAX_ITEMS_LIMIT);
    let records = db.list_publish(limit).map_err(db_err)?;
    let items: Vec<Value> = records
        .iter()
        .map(|record| {
            json!({
                "id": record.id,
                "created_at": record.created_at,
                "updated_at": record.updated_at,
                "title": record.title,
                "desc": record.desc,
                "topics": record.topics,
                "media_kind": record.media_kind,
                "media_count": record.media_count,
                "media_paths": record.media_paths,
                "status": record.status,
                "note_id": record.note_id,
                "error": record.error,
                "uploads": record.uploads,
                "options": record.options,
            })
        })
        .collect();
    let count = items.len();
    Ok((
        json!({"items": items}),
        json!({"count": count, "limit": limit}),
    ))
}

/// 内容日历：按计划发布日分组（未来 N 天 + 逾期未完成），可选写出 Markdown。
#[expect(
    clippy::too_many_lines,
    reason = "内容日历分组、逾期判断与 Markdown 渲染集中在一处"
)]
pub(crate) fn topic_calendar(
    days: i64,
    as_of: Option<&str>,
    md: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let days = days.clamp(1, 365);
    let today = if let Some(date) = as_of {
        if days_from_date(date).is_none() {
            return Err(CtlError::usage(format!(
                "--as-of 不是合法日期（YYYY-MM-DD）: {date}"
            )));
        }
        date.to_owned()
    } else {
        today_from_ms(now_ms())
    };
    let today_days = days_from_date(&today).ok_or_else(|| CtlError::failure("无法解析当前日期"))?;
    let to = add_days(&today, days).unwrap_or_else(|| today.clone());
    let topics = db
        .list_topics(None, None, MAX_ITEMS_LIMIT)
        .map_err(db_err)?;
    let mut groups: std::collections::BTreeMap<String, Vec<Value>> =
        std::collections::BTreeMap::new();
    let mut overdue: Vec<Value> = Vec::new();
    let mut scheduled_count = 0usize;
    for topic in &topics {
        if topic.status == "dropped" {
            continue;
        }
        let Some(plan_days) = days_from_date(&topic.plan_date) else {
            continue;
        };
        let item = json!({
            "id": topic.id,
            "keyword": topic.keyword,
            "conclusion": topic.conclusion,
            "note_id": topic.note_id,
            "note_title": topic.note_title,
            "status": topic.status,
            "plan_date": topic.plan_date,
        });
        if plan_days < today_days {
            if matches!(topic.status.as_str(), "planned" | "drafted" | "idea") {
                overdue.push(item);
            }
            continue;
        }
        if plan_days <= today_days.saturating_add(days) {
            scheduled_count += 1;
            groups
                .entry(topic.plan_date.clone())
                .or_default()
                .push(item);
        }
    }
    overdue.sort_by_key(|item| {
        (
            item["plan_date"].as_str().unwrap_or_default().to_owned(),
            item["id"].as_i64().unwrap_or(0),
        )
    });
    let groups: Vec<Value> = groups
        .into_iter()
        .map(|(date, items)| json!({"date": date, "items": items}))
        .collect();
    let mut md_written: Option<String> = None;
    if let Some(path) = md {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "# 内容日历（{today} 起 {days} 天）\n\n- 今天: {today}\n- 范围: {today} ~ {to}\n- 待发: {scheduled_count} · 逾期未完成: {}\n",
            overdue.len()
        );
        let _ = writeln!(out, "## 逾期未完成\n");
        if overdue.is_empty() {
            let _ = writeln!(out, "（无）\n");
        } else {
            let _ = writeln!(out, "| 计划日期 | 状态 | 选题 | 结论 |");
            let _ = writeln!(out, "|---|---|---|---|");
            for item in &overdue {
                let _ = writeln!(
                    out,
                    "| {} | {} | {} | {} |",
                    item["plan_date"].as_str().unwrap_or("-"),
                    item["status"].as_str().unwrap_or("-"),
                    md_cell(item["keyword"].as_str().unwrap_or("-")),
                    md_cell(item["conclusion"].as_str().unwrap_or_default())
                );
            }
            out.push('\n');
        }
        let _ = writeln!(out, "## 按日期\n");
        if groups.is_empty() {
            let _ = writeln!(out, "（无）");
        } else {
            for group in &groups {
                let date = group["date"].as_str().unwrap_or("-");
                let _ = writeln!(out, "### {date}\n");
                let _ = writeln!(out, "| 状态 | 选题 | 结论 | 关联笔记 |");
                let _ = writeln!(out, "|---|---|---|---|");
                for item in group["items"].as_array().into_iter().flatten() {
                    let note = item["note_title"]
                        .as_str()
                        .filter(|text| !text.is_empty())
                        .or_else(|| item["note_id"].as_str())
                        .unwrap_or("");
                    let _ = writeln!(
                        out,
                        "| {} | {} | {} | {} |",
                        item["status"].as_str().unwrap_or("-"),
                        md_cell(item["keyword"].as_str().unwrap_or("-")),
                        md_cell(item["conclusion"].as_str().unwrap_or_default()),
                        md_cell(note)
                    );
                }
                out.push('\n');
            }
        }
        write_text_file(path, out, "写内容日历")?;
        md_written = Some(path.to_owned());
    }
    let count = scheduled_count + overdue.len();
    Ok((
        json!({
            "today": today,
            "days": days,
            "to": to,
            "groups": groups,
            "overdue": overdue,
            "md_out": md_written,
        }),
        json!({
            "count": count,
            "scheduled": scheduled_count,
            "overdue": count - scheduled_count,
            "days": days,
        }),
    ))
}

fn cmd_topic(action: &TopicAction) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let ts = now_ms();
    match action {
        TopicAction::Add {
            keyword,
            conclusion,
            note_id,
            note_title,
            status,
            plan_date,
        } => {
            validate_topic_status(status)?;
            if let Some(date) = plan_date {
                validate_plan_date(date)?;
            }
            let id = db
                .insert_topic(
                    keyword,
                    conclusion,
                    note_id.as_deref().unwrap_or_default(),
                    note_title.as_deref().unwrap_or_default(),
                    status,
                    plan_date.as_deref().unwrap_or_default(),
                    ts,
                )
                .map_err(db_err)?;
            Ok((
                json!({"added": true, "id": id, "keyword": keyword, "status": status}),
                json!({}),
            ))
        }
        TopicAction::List {
            status,
            keyword,
            limit,
        } => topic_list_data(status.as_deref(), keyword.as_deref(), *limit),
        TopicAction::Update {
            id,
            status,
            conclusion,
            plan_date,
            note_id,
            note_title,
        } => {
            if let Some(status) = status {
                validate_topic_status(status)?;
            }
            if let Some(date) = plan_date {
                validate_plan_date(date)?;
            }
            if status.is_none()
                && conclusion.is_none()
                && plan_date.is_none()
                && note_id.is_none()
                && note_title.is_none()
            {
                return Err(CtlError::usage("至少提供一个要更新的字段"));
            }
            let updated = db
                .update_topic(
                    *id,
                    status.as_deref(),
                    conclusion.as_deref(),
                    plan_date.as_deref(),
                    note_id.as_deref(),
                    note_title.as_deref(),
                    ts,
                )
                .map_err(db_err)?;
            if !updated {
                return Err(CtlError::not_found(format!("未找到选题 #{id}")));
            }
            Ok((json!({"updated": true, "id": id}), json!({})))
        }
        TopicAction::Remove { id } => {
            let deleted = db.delete_topic(*id).map_err(db_err)?;
            if !deleted {
                return Err(CtlError::not_found(format!("未找到选题 #{id}")));
            }
            Ok((json!({"removed": true, "id": id}), json!({})))
        }
        TopicAction::Calendar { days, as_of, md } => {
            topic_calendar(*days, as_of.as_deref(), md.as_deref())
        }
    }
}

struct BenchmarkTopNote {
    liked: i64,
    collected: i64,
    comment: i64,
    title: String,
    note_id: String,
}

/// 抓取用户近期笔记并做互动分析（CLI `benchmark analyze` 与 MCP `xhs_analyze_user` 共用）。
pub(crate) async fn analyze_user_notes(
    user: &str,
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    let user = normalize_user_ref(user);
    let (user_id, _) = parse_note_url(&user);
    let user_id = if user_id.is_empty() {
        if user.starts_with("http") || user.contains('/') {
            return Err(CtlError::usage(
                "无法从链接解析 user_id（可传主页链接、分享文案或 user_id）",
            ));
        }
        user.trim().to_owned()
    } else {
        user_id
    };
    if user_id.is_empty() {
        return Err(CtlError::usage(
            "缺少 user_id（可传主页链接、分享文案或 user_id）",
        ));
    }
    let profile_url = if user.starts_with("http") {
        user
    } else {
        format!("https://www.xiaohongshu.com/user/profile/{user_id}")
    };
    let max_items = limit.unwrap_or(30).clamp(1, MAX_ITEMS_LIMIT);
    let mut api = load_api()?;
    let info = api.get_user_info(&user_id).await.map_err(api_err)?;
    ensure_success(&info)?;
    api.aggregate_limits.max_items = max_items;
    let collected = api
        .get_user_all_notes(&profile_url)
        .await
        .map_err(api_err)?;
    ensure_collected(&collected)?;
    let items = collected.items;
    let analysis = analyze_notes(&items);
    let mut top_notes: Vec<BenchmarkTopNote> = items
        .iter()
        .filter_map(|item| {
            let summary = extract_note_summary(&json!({"items": [item]}))?;
            Some(BenchmarkTopNote {
                liked: summary.liked,
                collected: summary.collected,
                comment: summary.comment,
                title: summary.title,
                note_id: summary.note_id,
            })
        })
        .collect();
    top_notes.sort_by_key(|note| std::cmp::Reverse(note.liked));
    let top_notes: Vec<Value> = top_notes
        .into_iter()
        .take(10)
        .map(|note| {
            json!({
                "note_id": note.note_id,
                "title": note.title,
                "liked": note.liked,
                "collected": note.collected,
                "comment": note.comment,
            })
        })
        .collect();
    let count = items.len();
    Ok((
        json!({
            "user_id": user_id,
            "profile": info.data(),
            "analysis": analysis,
            "top_notes": top_notes,
            "items": items,
        }),
        json!({"count": count, "limit": max_items, "truncated": collected.truncated}),
    ))
}

async fn cmd_benchmark(action: &BenchmarkAction) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let ts = now_ms();
    match action {
        BenchmarkAction::Add {
            user,
            name,
            note,
            tags,
        } => {
            let user_ref = normalize_user_ref(user);
            let user_id = if user_ref.starts_with("http") {
                let (parsed, _) = parse_note_url(&user_ref);
                parsed
            } else {
                user_ref
            };
            if user_id.is_empty() {
                return Err(CtlError::usage("无法解析用户 ID（请传主页链接或 user_id）"));
            }
            db.upsert_benchmark(&user_id, name, note, tags, ts)
                .map_err(db_err)?;
            Ok((json!({"saved": true, "user_id": user_id}), json!({})))
        }
        BenchmarkAction::List { tag, limit } => benchmark_list_data(tag.as_deref(), *limit),
        BenchmarkAction::Remove { user_id } => {
            let deleted = db.delete_benchmark(user_id).map_err(db_err)?;
            if !deleted {
                return Err(CtlError::not_found(format!("未找到对标账号 {user_id}")));
            }
            Ok((json!({"removed": true, "user_id": user_id}), json!({})))
        }
        BenchmarkAction::Analyze { user, limit, md } => {
            let (mut data, meta) = analyze_user_notes(user, *limit).await?;
            if let Some(path) = md {
                let user_label = data["user_id"].as_str().unwrap_or_default().to_owned();
                let heading = format!("对标分析：{user_label}");
                let limit_value =
                    usize::try_from(meta["limit"].as_u64().unwrap_or(30)).unwrap_or(30);
                let truncated = meta["truncated"].as_bool().unwrap_or(false);
                let analysis = data["analysis"].clone();
                let items: Vec<Value> = data["items"].as_array().cloned().unwrap_or_default();
                let markdown = render_notes_brief_markdown(
                    &heading,
                    limit_value,
                    truncated,
                    &analysis,
                    &items,
                );
                write_text_file(path, markdown, "写 Markdown 简报")?;
                if let Some(map) = data.as_object_mut() {
                    map.insert("md_out".to_owned(), json!(path));
                }
            }
            Ok((data, meta))
        }
    }
}

async fn cmd_discover(action: DiscoverAction) -> Result<(Value, Value), CtlError> {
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

fn simple_result(result: Result<Value, ApiError>) -> Result<(Value, Value), CtlError> {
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

async fn cmd_pgy(action: PgyAction) -> Result<(Value, Value), CtlError> {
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

async fn cmd_qf(action: QfAction) -> Result<(Value, Value), CtlError> {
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

async fn cmd_collect(action: CollectAction) -> Result<(Value, Value), CtlError> {
    match action {
        CollectAction::Note {
            note,
            out,
            with_media,
            xlsx,
            xsec_token,
            xsec_source,
        } => {
            collect_note(
                &note,
                &out,
                with_media,
                xlsx,
                xsec_token.as_deref(),
                xsec_source.as_deref(),
            )
            .await
        }
        CollectAction::User {
            url,
            out,
            limit,
            with_media,
            xlsx,
            no_detail,
        } => {
            if no_detail && with_media {
                return Err(CtlError::usage("--no-detail 与 --with-media 不能同时使用"));
            }
            collect_user(
                &url,
                &out,
                limit.unwrap_or(20).clamp(1, MAX_ITEMS_LIMIT),
                with_media,
                xlsx,
                !no_detail,
            )
            .await
        }
        CollectAction::Search {
            keyword,
            out,
            limit,
            with_media,
            xlsx,
            no_detail,
            sort,
            note_time,
            note_type,
        } => {
            if no_detail && with_media {
                return Err(CtlError::usage("--no-detail 与 --with-media 不能同时使用"));
            }
            collect_search(
                &keyword,
                &out,
                limit.clamp(1, MAX_ITEMS_LIMIT),
                with_media,
                xlsx,
                !no_detail,
                sort,
                note_time,
                note_type,
            )
            .await
        }
    }
}

async fn collect_note(
    note: &str,
    out: &str,
    with_media: bool,
    xlsx: bool,
    xsec_token: Option<&str>,
    xsec_source: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let (note_id, token, _source) = resolve_note_ref(note, xsec_token, xsec_source).await?;
    let item = json!({"id": note_id, "xsec_token": token});
    let mut api = load_api()?;
    let root = Path::new(out);
    let (rows, csv_path, xlsx_path) = collect_items(
        &mut api,
        &[item],
        root,
        with_media,
        true,
        xlsx,
        "notes.csv",
        None,
    )
    .await?;
    let count = rows.len();
    Ok((
        json!({
            "kind": "note",
            "out": root.display().to_string(),
            "csv": csv_path.display().to_string(),
            "xlsx": xlsx_path.map(|path| path.display().to_string()),
            "items": rows,
        }),
        json!({"count": count}),
    ))
}

async fn collect_user(
    url: &str,
    out: &str,
    max: usize,
    with_media: bool,
    xlsx: bool,
    fetch_detail: bool,
) -> Result<(Value, Value), CtlError> {
    let url = normalize_user_ref(url);
    let (user_id, _) = parse_note_url(&url);
    if user_id.is_empty() {
        return Err(CtlError::usage(
            "无法从链接解析 user_id（可传主页链接、分享文案或 user_id）",
        ));
    }
    let mut api = load_api()?;
    let info = api.get_user_info(&user_id).await.map_err(api_err)?;
    ensure_success(&info)?;
    let nickname = info
        .data()
        .get("basic_info")
        .and_then(|basic| basic.get("nickname"))
        .or_else(|| {
            info.data()
                .get("user")
                .unwrap_or(info.data())
                .get("nickname")
        })
        .or_else(|| info.data().get("nickname"))
        .and_then(Value::as_str)
        .unwrap_or("user")
        .to_owned();
    api.aggregate_limits.max_items = max;
    let collected = api.get_user_all_notes(&url).await.map_err(api_err)?;
    ensure_collected(&collected)?;
    let truncated = collected.truncated;
    let items: Vec<Value> = collected.items.into_iter().take(max).collect();
    let root = Path::new(out);
    let (rows, csv_path, xlsx_path) = collect_items(
        &mut api,
        &items,
        root,
        with_media,
        fetch_detail,
        xlsx,
        "notes.csv",
        Some((&user_id, &nickname)),
    )
    .await?;
    let count = rows.len();
    Ok((
        json!({
            "kind": "user",
            "user_id": user_id,
            "user_name": nickname,
            "out": root.display().to_string(),
            "csv": csv_path.display().to_string(),
            "xlsx": xlsx_path.map(|path| path.display().to_string()),
            "items": rows,
        }),
        json!({"count": count, "truncated": truncated}),
    ))
}

#[expect(
    clippy::too_many_arguments,
    reason = "批量采集搜索参数（媒体/表格/详情/排序/时间/类型）集中传递"
)]
async fn collect_search(
    keyword: &str,
    out: &str,
    max: usize,
    with_media: bool,
    xlsx: bool,
    fetch_detail: bool,
    sort: i64,
    note_time: i64,
    note_type: i64,
) -> Result<(Value, Value), CtlError> {
    let sort = sort.clamp(0, 4);
    let note_time = note_time.clamp(0, 3);
    let note_type = note_type.clamp(0, 2);
    let params = SearchNoteParams {
        sort_type_choice: sort,
        note_time,
        note_type,
        ..SearchNoteParams::new(keyword)
    };
    let mut api = load_api()?;
    let collected = api.search_some_note(&params, max).await.map_err(api_err)?;
    ensure_collected(&collected)?;
    let truncated = collected.truncated;
    let items = dedupe_note_items(&collected.items);
    let root = Path::new(out);
    let (rows, csv_path, xlsx_path) = collect_items(
        &mut api,
        &items,
        root,
        with_media,
        fetch_detail,
        xlsx,
        "notes.csv",
        None,
    )
    .await?;
    let count = rows.len();
    Ok((
        json!({
            "kind": "search",
            "keyword": keyword,
            "filters": {"sort": sort, "note_time": note_time, "note_type": note_type},
            "out": root.display().to_string(),
            "csv": csv_path.display().to_string(),
            "xlsx": xlsx_path.map(|path| path.display().to_string()),
            "items": rows,
        }),
        json!({"count": count, "truncated": truncated}),
    ))
}

#[expect(
    clippy::too_many_lines,
    reason = "采集单条笔记的落盘流程集中在一处便于核对输出结构"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "采集选项（媒体/详情/表格/CSV 名/作者回退）集中传递"
)]
async fn collect_items(
    api: &mut PcApi,
    items: &[Value],
    root: &Path,
    with_media: bool,
    fetch_detail: bool,
    xlsx: bool,
    csv_name: &str,
    fallback: Option<(&str, &str)>,
) -> Result<(Vec<Value>, PathBuf, Option<PathBuf>), CtlError> {
    std::fs::create_dir_all(root)
        .map_err(|err| CtlError::failure(format!("创建输出目录失败: {err}")))?;
    let mut rows = Vec::new();
    let mut limiter = api.rate_limiter.clone();
    let budget = api.budget_store.clone();
    // 循环内每条笔记都可能回退查本地 token：数据库与索引只加载一次
    let mut token_cache = XsecTokenCache::new();
    for item in items {
        let note_id = note_item_id(item);
        let mut title = note_item_title(item);
        let (mut user_id, mut user_name) = note_item_user(item);
        if let Some((fallback_id, fallback_name)) = fallback {
            if user_id.is_empty() {
                user_id = fallback_id.to_owned();
            }
            if user_name.is_empty() {
                user_name = fallback_name.to_owned();
            }
        }
        let token = {
            let token = note_item_xsec_token(item);
            if token.is_empty() {
                token_cache.token(&note_id).unwrap_or_default()
            } else {
                token
            }
        };
        let mut detail_value = Value::Null;
        let mut detail_error: Option<String> = None;
        if fetch_detail && !note_id.is_empty() {
            match api.get_note_info(&note_id, &token, "pc_search").await {
                Ok(result) if result.success => detail_value = result.data().clone(),
                Ok(result) => detail_error = Some(result.msg),
                Err(err) => return Err(api_err(err)),
            }
        }
        let summary = extract_note_summary(&detail_value)
            .or_else(|| extract_note_summary(&json!({"items": [item]})));
        if let Some(detail) = &summary {
            if title.is_empty() {
                title.clone_from(&detail.title);
            }
            if user_id.is_empty() {
                user_id.clone_from(&detail.user_id);
            }
            if user_name.is_empty() {
                user_name.clone_from(&detail.user_name);
            }
        }
        let (liked, collected_count, comment, share) = summary
            .as_ref()
            .map_or((0, 0, 0, 0), |s| (s.liked, s.collected, s.comment, s.share));
        let user_dir = root.join(format!(
            "{}_{}",
            sanitize_segment(&user_name, "user", 40),
            sanitize_segment(&user_id, "id", 40)
        ));
        let note_dir = user_dir.join(format!(
            "{}_{}",
            sanitize_segment(&title, "note", 60),
            sanitize_segment(&note_id, "id", 40)
        ));
        std::fs::create_dir_all(&note_dir)
            .map_err(|err| CtlError::failure(format!("创建笔记目录失败: {err}")))?;
        let link = if note_id.is_empty() {
            String::new()
        } else if token.is_empty() {
            format!("https://www.xiaohongshu.com/explore/{note_id}")
        } else {
            format!(
                "https://www.xiaohongshu.com/explore/{note_id}?xsec_token={token}&xsec_source=pc_search"
            )
        };
        let media_urls = extract_xhscdn_urls(&detail_value);
        let mut media_saved: Vec<String> = Vec::new();
        if with_media && !media_urls.is_empty() {
            let media_dir = note_dir.join("media");
            let media: Vec<String> = media_urls
                .iter()
                .map(|url| {
                    if url.contains(".mp4") {
                        url.clone()
                    } else {
                        no_water_img_url(url)
                    }
                })
                .collect();
            match download_media_to_dir_with(
                &media,
                &media_dir,
                &DownloadLimits::default(),
                &mut limiter,
                budget.as_ref(),
            )
            .await
            {
                Ok(saved) => {
                    media_saved = saved.iter().map(|p| p.display().to_string()).collect();
                }
                Err(err) => detail_error = Some(format!("媒体下载失败: {err}")),
            }
        }
        let collected_at = now_ms();
        let info = json!({
            "collected_at": collected_at,
            "note_id": note_id,
            "title": title,
            "user_id": user_id,
            "user_name": user_name,
            "link": link,
            "item": item,
            "detail": detail_value,
            "detail_error": detail_error,
            "media_urls": media_urls,
            "media_saved": media_saved,
        });
        write_text_file(
            note_dir.join("info.json"),
            serde_json::to_string_pretty(&info).unwrap_or_default(),
            "写 info.json ",
        )?;
        let desc = detail_value
            .pointer("/items/0/note_card/desc")
            .or_else(|| item.pointer("/note_card/desc"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let tags: Vec<String> = detail_value
            .pointer("/items/0/note_card/tag_list")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|tag| tag.get("name").and_then(Value::as_str))
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let media_lines = if media_urls.is_empty() {
            "- (无)".to_owned()
        } else {
            media_urls
                .iter()
                .map(|url| format!("- {url}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let collected_text = datetime_from_ms(collected_at);
        let detail_txt = format!(
            "标题: {title}\n笔记ID: {note_id}\n作者: {user_name} ({user_id})\n链接: {link}\n采集时间: {collected_text} ({collected_at})\n互动: 点赞 {liked} / 收藏 {collected_count} / 评论 {comment} / 分享 {share}\n话题: {}\n媒体:\n{media_lines}\n正文:\n{desc}\n",
            tags.join(", ")
        );
        write_text_file(note_dir.join("detail.txt"), detail_txt, "写 detail.txt ")?;
        let display_title = if title.is_empty() {
            "(无标题)"
        } else {
            &title
        };
        let desc_text = if desc.is_empty() { "(无正文)" } else { desc };
        let tags_text = if tags.is_empty() {
            "(无)".to_owned()
        } else {
            tags.join(", ")
        };
        let archive_md = format!(
            "# {display_title}\n\n- 笔记ID: {note_id}\n- 作者: {user_name} ({user_id})\n- 链接: {link}\n- 采集时间: {collected_text}\n- 互动: 点赞 {liked} · 收藏 {collected_count} · 评论 {comment} · 分享 {share}\n- 话题: {tags_text}\n\n## 正文\n\n{desc_text}\n\n## 媒体\n\n{media_lines}\n"
        );
        write_text_file(note_dir.join("note.md"), archive_md, "写 note.md ")?;
        rows.push(json!({
            "note_id": note_id,
            "title": title,
            "user_id": user_id,
            "user_name": user_name,
            "liked": liked,
            "collected": collected_count,
            "comment": comment,
            "share": share,
            "link": link,
            "dir": note_dir.display().to_string(),
        }));
    }
    let csv_path = root.join(csv_name);
    let mut csv =
        String::from("note_id,title,user_id,user_name,liked,collected,comment,share,link,dir\n");
    for row in &rows {
        let _ = writeln!(
            csv,
            "{},{},{},{},{},{},{},{},{},{}",
            csv_field(row["note_id"].as_str().unwrap_or_default()),
            csv_field(row["title"].as_str().unwrap_or_default()),
            csv_field(row["user_id"].as_str().unwrap_or_default()),
            csv_field(row["user_name"].as_str().unwrap_or_default()),
            row["liked"].as_i64().unwrap_or(0),
            row["collected"].as_i64().unwrap_or(0),
            row["comment"].as_i64().unwrap_or(0),
            row["share"].as_i64().unwrap_or(0),
            csv_field(row["link"].as_str().unwrap_or_default()),
            csv_field(row["dir"].as_str().unwrap_or_default()),
        );
    }
    write_text_file(&csv_path, csv, "写 CSV ")?;
    let xlsx_path = if xlsx {
        let path = root.join(Path::new(csv_name).with_extension("xlsx"));
        let mut sheet = Sheet::new("Notes");
        sheet.push_row(vec![
            "note_id".into(),
            "title".into(),
            "user_id".into(),
            "user_name".into(),
            "liked".into(),
            "collected".into(),
            "comment".into(),
            "share".into(),
            "link".into(),
            "dir".into(),
        ]);
        for row in &rows {
            sheet.push_row(vec![
                Cell::from(row["note_id"].as_str().unwrap_or_default()),
                Cell::from(row["title"].as_str().unwrap_or_default()),
                Cell::from(row["user_id"].as_str().unwrap_or_default()),
                Cell::from(row["user_name"].as_str().unwrap_or_default()),
                Cell::Int(row["liked"].as_i64().unwrap_or(0)),
                Cell::Int(row["collected"].as_i64().unwrap_or(0)),
                Cell::Int(row["comment"].as_i64().unwrap_or(0)),
                Cell::Int(row["share"].as_i64().unwrap_or(0)),
                Cell::from(row["link"].as_str().unwrap_or_default()),
                Cell::from(row["dir"].as_str().unwrap_or_default()),
            ]);
        }
        write_text_file(
            &path,
            Workbook::new().with_sheet(sheet).to_bytes(),
            "写 XLSX ",
        )?;
        Some(path)
    } else {
        None
    };
    Ok((rows, csv_path, xlsx_path))
}

async fn cmd_download(
    url: &str,
    out: &str,
    xsec_token: Option<&str>,
    xsec_source: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let (note_id, token, source) = resolve_note_ref(url, xsec_token, xsec_source).await?;
    let mut api = load_api()?;
    let (xsec_token, xsec_source) = ensure_note_token(&mut api, &note_id, token, source).await?;
    let result = api
        .get_note_info(&note_id, &xsec_token, &xsec_source)
        .await
        .map_err(api_err)?;
    ensure_success(&result)?;
    let urls = extract_xhscdn_urls(result.data());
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
    // 视频链接兜底：详情里没有 .mp4 但笔记类型是视频时，取笔记页 og:video
    let is_video_note = result
        .data()
        .pointer("/items/0/note_card/type")
        .and_then(Value::as_str)
        == Some("video")
        || result.data().pointer("/items/0/note_card/video").is_some();
    if videos.is_empty() && is_video_note {
        if let Err(err) = api.rate_limiter.acquire().await {
            return Err(CtlError::rate_limited(err.to_string()));
        }
        if let Some(store) = &api.budget_store {
            store.persist(&api.rate_limiter);
        }
        match xhsctl_core::api::fetch_note_video_url(&note_id).await {
            Ok(url) if !url.is_empty() => videos.push(url),
            Ok(_) => {}
            Err(err) => log(&format!("视频链接兜底（og:video）失败: {err}")),
        }
    }
    let mut media = images.clone();
    media.extend(videos.iter().cloned());
    // 下载复用 API 客户端的限流状态（含风控恢复后的减半）与预算持久化
    let mut limiter = api.rate_limiter.clone();
    let budget = api.budget_store.clone();
    let saved = download_media_to_dir_with(
        &media,
        Path::new(out),
        &DownloadLimits::default(),
        &mut limiter,
        budget.as_ref(),
    )
    .await
    .map_err(CtlError::failure)?;
    let saved_paths: Vec<String> = saved.iter().map(|p| p.display().to_string()).collect();
    Ok((
        json!({
            "note_id": note_id,
            "images": images.len(),
            "videos": videos.len(),
            "saved": saved_paths,
        }),
        json!({"count": saved.len()}),
    ))
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "与其它命令函数保持统一签名，便于 run() 分发"
)]
fn cmd_config(action: &ConfigAction) -> Result<(Value, Value), CtlError> {
    match action {
        ConfigAction::Show => {
            let rate = xhsctl_core::policy::RateLimitConfig::default();
            let retry = xhsctl_core::policy::RetryPolicy::default();
            let dir = xhsctl_core::store::app_dir();
            Ok((
                json!({
                    "rate_limit": {
                        "requests_per_second": rate.requests_per_second,
                        "burst": rate.burst,
                        "daily_budget": rate.daily_budget,
                        "jitter_fraction": rate.jitter_fraction,
                    },
                    "retry": {
                        "max_retries": retry.max_retries,
                        "base_delay_ms": retry.base_delay_ms,
                        "max_delay_ms": retry.max_delay_ms,
                    },
                    "overrides": {
                        "env": [
                            "XHSCTL_HOME：会话 / 指标库 / 预算 / 封面缓存目录（默认 ~/.xhsctl）",
                            "XHSCTL_LIVE=1：允许运行真实账号只读冒烟测试",
                        ],
                        "note": "限流与重试为内置保守默认值，不提供在线调大参数的命令",
                    },
                    "files": {
                        "home": dir.display().to_string(),
                        "session": dir.join("session.json").display().to_string(),
                        "creator_session": dir.join("creator_session.json").display().to_string(),
                        "risk": dir.join("risk.json").display().to_string(),
                        "budget": dir.join("budget.json").display().to_string(),
                        "db": dir.join("xhsctl.db").display().to_string(),
                        "covers": dir.join("covers").display().to_string(),
                    },
                }),
                json!({}),
            ))
        }
    }
}

/// 内嵌的技能文件；`skill install` 与 MCP Resources 共用仓库源文件。
const SKILL_FILES: &[(&str, &str)] = &[
    ("xhsctl", include_str!("../../../skills/xhsctl/SKILL.md")),
    (
        "xhs-operations",
        include_str!("../../../skills/xhs-operations/SKILL.md"),
    ),
    (
        "xhs-research",
        include_str!("../../../skills/xhs-research/SKILL.md"),
    ),
    (
        "xhs-strategy",
        include_str!("../../../skills/xhs-strategy/SKILL.md"),
    ),
    (
        "xhs-voice",
        include_str!("../../../skills/xhs-voice/SKILL.md"),
    ),
    (
        "xhs-visual",
        include_str!("../../../skills/xhs-visual/SKILL.md"),
    ),
    (
        "xhs-publishing",
        include_str!("../../../skills/xhs-publishing/SKILL.md"),
    ),
    (
        "xhs-review",
        include_str!("../../../skills/xhs-review/SKILL.md"),
    ),
];
const OPERATOR_PROFILE_TEMPLATE: &str =
    include_str!("../../../skills/xhs-operations/profile-template.md");

fn home_dir() -> std::path::PathBuf {
    std::env::var("HOME").map_or_else(|_| std::path::PathBuf::from("."), std::path::PathBuf::from)
}

fn xhsctl_bin() -> String {
    std::env::current_exe().map_or_else(|_| "xhsctl".to_owned(), |path| path.display().to_string())
}

fn mcp_config_targets(client: &str) -> Vec<(&'static str, std::path::PathBuf)> {
    let home = home_dir();
    let claude_code = home.join(".claude.json");
    let claude_desktop = home.join("Library/Application Support/Claude/claude_desktop_config.json");
    let cursor = home.join(".cursor/mcp.json");
    let gemini = home.join(".gemini/settings.json");
    let codex = home.join(".codex/config.toml");
    match client {
        "claude-code" => vec![("claude-code", claude_code)],
        "claude-desktop" => vec![("claude-desktop", claude_desktop)],
        "cursor" => vec![("cursor", cursor)],
        "gemini" => vec![("gemini", gemini)],
        "codex" => vec![("codex", codex)],
        "auto" => {
            let mut targets = Vec::new();
            if claude_code.exists() || home.join(".claude").exists() {
                targets.push(("claude-code", claude_code));
            }
            if home.join("Library/Application Support/Claude").exists() {
                targets.push(("claude-desktop", claude_desktop));
            }
            if home.join(".cursor").exists() {
                targets.push(("cursor", cursor));
            }
            if home.join(".gemini").exists() {
                targets.push(("gemini", gemini));
            }
            if home.join(".codex").exists() {
                targets.push(("codex", codex));
            }
            targets
        }
        _ => Vec::new(),
    }
}

/// 写入 Codex CLI 的 TOML 配置：`[mcp_servers.xhsctl] command/args`（写前备份）。
fn install_mcp_toml_entry(path: &Path, entry: &Value) -> Result<(), String> {
    let existed = path.exists();
    let mut doc = if existed {
        let text = std::fs::read_to_string(path)
            .map_err(|err| format!("读取 {} 失败: {err}", path.display()))?;
        text.parse::<toml_edit::DocumentMut>()
            .map_err(|err| format!("解析 {} 失败: {err}", path.display()))?
    } else {
        toml_edit::DocumentMut::new()
    };
    if existed {
        let backup = path.with_extension("xhsctl.bak");
        std::fs::copy(path, &backup)
            .map_err(|err| format!("备份 {} 失败: {err}", backup.display()))?;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("创建目录失败: {err}"))?;
    }
    let command = entry["command"]
        .as_str()
        .ok_or_else(|| "MCP 配置缺少 command".to_owned())?;
    let args: Vec<String> = entry["args"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let servers = doc
        .as_table_mut()
        .entry("mcp_servers")
        .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
    let Some(servers_table) = servers.as_table_mut() else {
        return Err(format!("{} 的 mcp_servers 不是表", path.display()));
    };
    let mut server = toml_edit::Table::new();
    server.insert("command", toml_edit::value(command));
    let mut args_array = toml_edit::Array::new();
    for arg in args {
        args_array.push(arg);
    }
    server.insert("args", toml_edit::value(args_array));
    servers_table.insert("xhsctl", toml_edit::Item::Table(server));
    std::fs::write(path, doc.to_string())
        .map_err(|err| format!("写入 {} 失败: {err}", path.display()))?;
    Ok(())
}

fn install_mcp_entry(path: &Path, entry: &Value) -> Result<(), String> {
    if path.extension().is_some_and(|ext| ext == "toml") {
        return install_mcp_toml_entry(path, entry);
    }
    let existed = path.exists();
    let mut root: Value = if existed {
        let text = std::fs::read_to_string(path)
            .map_err(|err| format!("读取 {} 失败: {err}", path.display()))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|err| format!("解析 {} 失败: {err}", path.display()))?;
        if !value.is_object() {
            return Err(format!("{} 不是 JSON 对象", path.display()));
        }
        value
    } else {
        json!({})
    };
    if existed {
        let backup = path.with_extension("xhsctl.bak");
        std::fs::copy(path, &backup)
            .map_err(|err| format!("备份 {} 失败: {err}", backup.display()))?;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("创建目录失败: {err}"))?;
    }
    let root_map = root.as_object_mut().expect("已校验为对象");
    let servers = root_map
        .entry("mcpServers".to_owned())
        .or_insert_with(|| json!({}));
    let Some(servers_map) = servers.as_object_mut() else {
        return Err(format!("{} 的 mcpServers 不是对象", path.display()));
    };
    servers_map.insert("xhsctl".to_owned(), entry.clone());
    let text = serde_json::to_string_pretty(&root).map_err(|err| format!("序列化失败: {err}"))?;
    std::fs::write(path, text).map_err(|err| format!("写入 {} 失败: {err}", path.display()))?;
    Ok(())
}

fn cmd_mcp_install(client: &str) -> Result<(Value, Value), CtlError> {
    let targets = mcp_config_targets(client);
    if targets.is_empty() {
        return Err(
            CtlError::usage(format!("未知客户端或未检测到可安装的客户端: {client}"))
                .with_hint("可用：auto | claude-code | claude-desktop | cursor | gemini | codex"),
        );
    }
    let entry = json!({"command": xhsctl_bin(), "args": ["mcp"], "env": {}});
    let mut results = Vec::new();
    for (name, path) in targets {
        let record = match install_mcp_entry(&path, &entry) {
            Ok(()) => {
                json!({"client": name, "path": path.display().to_string(), "installed": true})
            }
            Err(err) => {
                json!({"client": name, "path": path.display().to_string(), "installed": false, "error": err})
            }
        };
        results.push(record);
    }
    let count = results.len();
    let state = if results
        .iter()
        .all(|record| record.get("installed").and_then(Value::as_bool) == Some(true))
    {
        "success"
    } else {
        "failed"
    };
    write_audit(
        "mcp_install",
        client,
        &json!({"clients": results}).to_string(),
        state,
        "MCP 配置写入（写前备份 *.xhsctl.bak）",
    )?;
    Ok((json!({"clients": results}), json!({"count": count})))
}

fn create_private_profile_template(path: &Path) -> Result<bool, CtlError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| CtlError::failure(format!("创建本机资料目录失败: {err}")))?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(mut file) => {
            file.write_all(OPERATOR_PROFILE_TEMPLATE.as_bytes())
                .map_err(|err| CtlError::failure(format!("写本机账号资料模板失败: {err}")))?;
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(CtlError::failure(format!(
            "创建本机账号资料模板失败: {err}"
        ))),
    }
}

fn cmd_skill_install(dir: Option<&str>) -> Result<(Value, Value), CtlError> {
    let target_root = match dir {
        Some(dir) => std::path::PathBuf::from(dir),
        None => home_dir().join(".agents/skills"),
    };
    let mut installed = Vec::with_capacity(SKILL_FILES.len());
    for (name, contents) in SKILL_FILES {
        let skill_dir = target_root.join(name);
        std::fs::create_dir_all(&skill_dir)
            .map_err(|err| CtlError::failure(format!("创建技能目录失败: {err}")))?;
        let path = skill_dir.join("SKILL.md");
        write_text_file(&path, contents, "写 SKILL.md ")?;
        installed.push(json!({"name": name, "path": path.display().to_string()}));
    }

    let profile_home = std::env::var_os("XHSCTL_HOME")
        .map_or_else(|| home_dir().join(".xhsctl"), std::path::PathBuf::from);
    let profile_template = profile_home.join("operator-profile.template.md");
    let template_created = create_private_profile_template(&profile_template)?;
    let audit_target = target_root.display().to_string();
    write_audit(
        "skill_install",
        &audit_target,
        &json!({"skills": installed.len(), "profile_template_created": template_created})
            .to_string(),
        "success",
        "built-in skills installed",
    )?;
    Ok((
        json!({
            "installed": true,
            "skills": installed,
            "profile_template": profile_template.display().to_string(),
            "profile_template_created": template_created,
            "note": "账号资料模板仅在本机创建；填入个人信息后请勿提交到 GitHub"
        }),
        json!({"count": SKILL_FILES.len()}),
    ))
}

fn creator_login_err(err: CreatorLoginError) -> CtlError {
    match err {
        CreatorLoginError::Core(api) => api_err(api),
        other => CtlError::failure(other.to_string()),
    }
}

/// 解析发布参数：`--from-topic` 带入选题关键词/结论，并推导关联 `topic_id`。
fn resolve_publish_topic(
    title: Option<String>,
    desc: String,
    topic_id: Option<i64>,
    from_topic: Option<i64>,
) -> Result<(String, String, Option<i64>), CtlError> {
    if let (Some(from_id), Some(topic_id)) = (from_topic, topic_id)
        && from_id != topic_id
    {
        return Err(CtlError::usage("--from-topic 与 --topic-id 指向不同选题"));
    }
    let mut title_value = title;
    let mut desc_value = desc;
    let mut effective_topic = topic_id;
    if let Some(from_id) = from_topic {
        let db = open_db()?;
        let Some(topic) = db.get_topic(from_id).map_err(db_err)? else {
            return Err(CtlError::not_found(format!("未找到选题 #{from_id}")));
        };
        if title_value.is_none() {
            title_value = Some(topic.keyword);
        }
        if desc_value.is_empty() {
            desc_value = topic.conclusion;
        }
        if effective_topic.is_none() {
            effective_topic = Some(from_id);
        }
    }
    let Some(title_value) = title_value else {
        return Err(CtlError::usage(
            "需要 --title，或用 --from-topic <id> 从选题库带入标题/正文",
        ));
    };
    Ok((title_value, desc_value, effective_topic))
}

/// 经 OpenCLI 桥接的只读/问答命令白名单（写入/互动命令刻意不桥接）。
const OPENCLI_READ_COMMANDS: &[&str] = &[
    "ask",
    "suggest",
    "search",
    "note",
    "comments",
    "user",
    "user-info",
    "feed",
    "notifications",
    "saved",
    "liked",
    "live-comments",
    "user-following",
    "creator-notes",
    "creator-note-detail",
    "creator-notes-summary",
    "creator-profile",
    "creator-stats",
];

fn opencli_bin() -> String {
    std::env::var("XHSCTL_OPENCLI_BIN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "opencli".to_owned())
}

fn opencli_error(value: &Value) -> CtlError {
    let error = value.get("error").unwrap_or(&Value::Null);
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| error.as_str())
        .filter(|text| !text.is_empty())
        .unwrap_or("OpenCLI 执行失败")
        .to_owned();
    let kind = match code.to_ascii_uppercase().as_str() {
        "AUTH_REQUIRED" | "AUTH" => ErrorKind::NotLoggedIn,
        "SECURITY_BLOCK" => ErrorKind::RiskVerify,
        "ARGUMENT" | "ARGUMENT_ERROR" => ErrorKind::Usage,
        "NOT_FOUND" | "EMPTY_RESULT" => ErrorKind::NotFound,
        _ => ErrorKind::Failure,
    };
    let mut ctl = CtlError::new(kind, message);
    if let Some(hint) = error
        .get("hint")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    {
        ctl = ctl.with_hint(hint);
    }
    ctl
}

fn validate_opencli_args(args: &[String]) -> Result<(), CtlError> {
    if args.is_empty() {
        return Err(CtlError::usage(
            "缺少 OpenCLI 子命令，例如: xhsctl ext opencli xiaohongshu ask \"问题\"",
        ));
    }
    if args.first().map(String::as_str) != Some("xiaohongshu") {
        return Err(CtlError::usage(format!(
            "ext opencli 仅桥接小红书只读命令（xiaohongshu <command>）；站点 `{}` 请直接运行 opencli",
            args.first().map(String::as_str).unwrap_or_default()
        ))
        .with_hint("xhsctl 的定位是小红书控制面；其他站点请继续使用 OpenCLI 原生 CLI"));
    }
    let Some(command) = args.get(1) else {
        return Err(CtlError::usage(
            "缺少 OpenCLI 命令，例如: xhsctl ext opencli xiaohongshu ask \"问题\"",
        ));
    };
    if !OPENCLI_READ_COMMANDS.contains(&command.as_str()) {
        return Err(CtlError::usage(format!(
            "OpenCLI 命令 `xiaohongshu {command}` 不在只读白名单中（写入/互动命令不桥接）"
        ))
        .with_hint("只桥接小红书只读/问答命令；互动、发布、删除等请遵循 xhsctl 的合规边界"));
    }
    Ok(())
}

fn run_opencli_bridge(args: Vec<String>) -> Result<(Value, Value), CtlError> {
    validate_opencli_args(&args)?;
    check_risk_guard()?;
    let bin = opencli_bin();
    let mut final_args = args;
    let has_format = final_args.iter().skip(2).any(|arg| {
        matches!(arg.as_str(), "-f" | "--format")
            || arg.starts_with("--format=")
            || arg.starts_with("-f=")
    });
    if !has_format {
        final_args.push("-f".to_owned());
        final_args.push("json".to_owned());
    }
    let output = match std::process::Command::new(&bin).args(&final_args).output() {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(CtlError::failure(format!(
                "未找到 OpenCLI 可执行文件 `{bin}`"
            ))
            .with_hint(
                "可选安装 OpenCLI 浏览器桥：npm install -g @jackwener/opencli，并在 Chrome 安装 OpenCLI Browser Bridge 扩展（详见 README「与 OpenCLI 共存」）",
            ));
        }
        Err(err) => return Err(CtlError::failure(format!("启动 OpenCLI 失败: {err}"))),
    };
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let parsed = serde_json::from_str::<Value>(&stdout).ok();
    if let Some(value) = &parsed
        && value.get("ok") == Some(&Value::Bool(false))
    {
        return Err(opencli_error(value));
    }
    if !output.status.success() {
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(CtlError::failure(format!(
            "OpenCLI 执行失败（退出码 {:?}）: {detail}",
            output.status.code()
        )));
    }
    let Some(value) = parsed else {
        if stdout.is_empty() {
            return Err(CtlError::failure("OpenCLI 没有返回 JSON 输出"));
        }
        return Ok((
            json!({"raw": stdout, "provider": "opencli"}),
            json!({"provider": "opencli"}),
        ));
    };
    let data = if value.get("ok") == Some(&Value::Bool(true)) {
        value.get("data").cloned().unwrap_or(Value::Null)
    } else {
        value
    };
    Ok((data, json!({"provider": "opencli"})))
}

fn cmd_ask(
    query: &str,
    timeout: Option<u32>,
    source_limit: Option<u32>,
) -> Result<(Value, Value), CtlError> {
    if query.trim().is_empty() {
        return Err(CtlError::usage("问题不能为空"));
    }
    let mut args = vec!["xiaohongshu".to_owned(), "ask".to_owned(), query.to_owned()];
    if let Some(timeout) = timeout {
        if !(1..=180).contains(&timeout) {
            return Err(CtlError::usage("--timeout 必须在 1–180 秒之间"));
        }
        args.push("--timeout".to_owned());
        args.push(timeout.to_string());
    }
    if let Some(limit) = source_limit {
        if !(1..=50).contains(&limit) {
            return Err(CtlError::usage("--source-limit 必须在 1–50 之间"));
        }
        args.push("--source-limit".to_owned());
        args.push(limit.to_string());
    }
    run_opencli_bridge(args)
}

fn cmd_ext(action: ExtAction) -> Result<(Value, Value), CtlError> {
    match action {
        ExtAction::Status => {
            let bin = opencli_bin();
            match std::process::Command::new(&bin).arg("--version").output() {
                Ok(output) if output.status.success() => {
                    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                    Ok((
                        json!({
                            "opencli_installed": true,
                            "opencli_bin": bin,
                            "version": version,
                            "bridge_commands": OPENCLI_READ_COMMANDS,
                            "note": "浏览器命令需要 OpenCLI Browser Bridge 扩展并登录小红书网页版；写入/互动命令不在桥接白名单中"
                        }),
                        json!({}),
                    ))
                }
                Ok(output) => {
                    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                    Ok((
                        json!({
                            "opencli_installed": false,
                            "opencli_bin": bin,
                            "error": stderr,
                        }),
                        json!({}),
                    ))
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok((
                    json!({
                        "opencli_installed": false,
                        "opencli_bin": bin,
                        "hint": "可选安装：npm install -g @jackwener/opencli，并在 Chrome 安装 OpenCLI Browser Bridge 扩展"
                    }),
                    json!({}),
                )),
                Err(err) => Err(CtlError::failure(format!("检测 OpenCLI 失败: {err}"))),
            }
        }
        ExtAction::Opencli { args } => run_opencli_bridge(args),
    }
}

/// Creator 账号资料（CLI 与 MCP 共用）。
pub(crate) async fn creator_profile_data() -> Result<Value, CtlError> {
    let mut api = load_creator_api()?;
    let result = api.get_personal_info().await.map_err(api_err)?;
    ensure_success(&result)?;
    Ok(normalize_creator_profile(result.data()))
}

/// Creator 数据总览（CLI 与 MCP 共用）。
pub(crate) async fn creator_stats_data(period: &str) -> Result<Value, CtlError> {
    let normalized_period = match period {
        "7" => "seven",
        "30" => "thirty",
        other => other,
    };
    let mut api = load_creator_api()?;
    let result = api.get_account_stats().await.map_err(api_err)?;
    ensure_success(&result)?;
    normalize_creator_stats(result.data(), normalized_period).map_err(CtlError::failure)
}

/// Creator 单篇笔记数据详情（CLI 与 MCP 共用）。
pub(crate) async fn creator_note_detail_data(note: &str) -> Result<Value, CtlError> {
    let note_id = parse_creator_note_id(note).ok_or_else(|| {
        CtlError::usage("无法解析 Creator 笔记 ID（传 note_id 或 Creator 笔记详情链接）")
    })?;
    let mut api = load_creator_api()?;
    let result = api
        .get_note_analytics_detail(&note_id)
        .await
        .map_err(api_err)?;
    ensure_success(&result)?;
    let data = result.data();
    Ok(normalize_creator_note_detail(
        &note_id,
        data.get("note_base").unwrap_or(&Value::Null),
        data.get("audience_trend").unwrap_or(&Value::Null),
        data.get("audience_source").unwrap_or(&Value::Null),
        data.get("audience_source_detail").unwrap_or(&Value::Null),
    ))
}

/// Creator 逐篇笔记指标列表（CLI 与 MCP 共用）。
pub(crate) async fn creator_notes_metrics_data(
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    let max_items = limit.unwrap_or(20).clamp(1, MAX_ITEMS_LIMIT);
    let mut api = load_creator_api()?;
    let result = api
        .get_all_note_analytics(max_items)
        .await
        .map_err(api_err)?;
    ensure_success(&result)?;
    let infos = result
        .data()
        .get("note_infos")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let rows = normalize_creator_note_analytics(&infos);
    let total = result.data().get("total").cloned().unwrap_or(Value::Null);
    let truncated = result
        .data()
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let count = rows.len();
    Ok((
        json!({"items": rows, "platform": "creator", "total": total}),
        json!({"count": count, "limit": max_items, "truncated": truncated}),
    ))
}

#[expect(
    clippy::too_many_lines,
    reason = "Creator 子命令集中分派（资料/统计/详情/发布/历史/重试）"
)]
async fn cmd_creator(action: CreatorAction) -> Result<(Value, Value), CtlError> {
    match action {
        CreatorAction::Login {
            phone,
            code,
            zone,
            qr_out,
        } => match phone.as_deref() {
            Some(phone) => {
                if qr_out.is_some() {
                    return Err(CtlError::usage("--qr-out 仅适用于扫码登录"));
                }
                cmd_creator_login_phone(phone, code.as_deref(), &zone).await
            }
            None => cmd_creator_login_qr(qr_out.as_deref()).await,
        },
        CreatorAction::Status => cmd_creator_status(),
        CreatorAction::Logout => {
            CreatorSessionStore::default_location()
                .clear()
                .map_err(store_err)?;
            write_audit(
                "creator_logout",
                "creator",
                "{}",
                "success",
                "creator session cleared",
            )?;
            Ok((json!({"cleared": true, "platform": "creator"}), json!({})))
        }
        CreatorAction::Me => {
            let mut api = load_creator_api()?;
            Ok((ensure_data(api.get_user_info().await)?, json!({})))
        }
        CreatorAction::Profile => Ok((creator_profile_data().await?, json!({}))),
        CreatorAction::Stats { period } => {
            let data = creator_stats_data(&period).await?;
            let count = data["metric_count"].as_u64().unwrap_or(0);
            Ok((data, json!({"count": count, "period": period})))
        }
        CreatorAction::NoteDetail { note } => {
            Ok((creator_note_detail_data(&note).await?, json!({})))
        }
        CreatorAction::Notes {
            tab,
            limit,
            with_metrics,
        } => {
            if with_metrics {
                if tab != 0 {
                    return Err(CtlError::usage("--with-metrics 仅支持 --tab 0（全部笔记）"));
                }
                return creator_notes_metrics_data(limit).await;
            }
            let mut api = load_creator_api()?;
            let result = api.get_all_posted_notes(tab).await.map_err(api_err)?;
            ensure_success(&result)?;
            let mut notes = result
                .data()
                .get("notes")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Some(limit) = limit {
                notes.truncate(limit);
            }
            let count = notes.len();
            Ok((
                json!({"items": notes, "platform": "creator"}),
                json!({"count": count}),
            ))
        }
        CreatorAction::Topics { keyword } => {
            let mut api = load_creator_api()?;
            let result = api.get_topic(&keyword).await.map_err(api_err)?;
            ensure_success(&result)?;
            // 与 MCP `xhs_get_creator_topics` 对齐：统一成 `items`，不再暴露上游 `topic_info_dtos`。
            let items = result
                .data()
                .get("topic_info_dtos")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let count = items.len();
            Ok((json!({"items": items}), json!({"count": count})))
        }
        CreatorAction::Publish {
            title,
            desc,
            topics,
            images,
            asset_ids,
            video,
            location,
            privacy,
            post_time,
            dry_run,
            yes,
            topic_id,
            from_topic,
        } => {
            let (title_value, desc_value, effective_topic) =
                resolve_publish_topic(title, desc, topic_id, from_topic)?;
            cmd_creator_publish(
                &title_value,
                &desc_value,
                topics.as_deref(),
                &images,
                &asset_ids,
                video.as_deref(),
                location.as_deref(),
                privacy,
                post_time.as_deref(),
                dry_run,
                yes,
                effective_topic,
            )
            .await
        }
        CreatorAction::History { limit } => publish_history_data(limit),
        CreatorAction::Retry { history_id, yes } => cmd_creator_retry(history_id, yes).await,
    }
}

fn persist_creator_session(
    client: &CreatorLoginClient,
    info: &CreatorUserInfo,
    login_source: &str,
) -> Result<(Value, Value), CtlError> {
    let profile = client.profile();
    let saved = SavedCreatorSession {
        cookies: cookie_header(&profile.cookies),
        host_cookies: client.cookie_store().host_cookies_snapshot(),
        host_cookie_order: client.cookie_store().order_state(),
        local_storage: profile.local_storage.clone(),
        session_storage: profile.session_storage.clone(),
        dsl: profile.dsl.clone(),
        ds_program: profile.ds_program.clone(),
        user_name: info
            .data
            .get("userName")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        red_id: info
            .data
            .get("redId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        login_source: login_source.to_owned(),
    };
    CreatorSessionStore::default_location()
        .save(&saved)
        .map_err(store_err)?;
    Ok((
        json!({
            "logged_in": true,
            "platform": "creator",
            "login_source": login_source,
            "user_name": saved.user_name,
            "red_id": saved.red_id,
        }),
        json!({}),
    ))
}

async fn cmd_creator_login_phone(
    phone: &str,
    code: Option<&str>,
    zone: &str,
) -> Result<(Value, Value), CtlError> {
    let mut client = CreatorLoginClient::new().map_err(creator_login_err)?;
    let vm = WebsectigaVm::new();
    log("[1/4] 正在初始化 Creator 匿名设备并完成安全引导...");
    client
        .prepare_login_session(&vm)
        .await
        .map_err(creator_login_err)?;
    client
        .complete_security(&vm)
        .await
        .map_err(creator_login_err)?;
    let code = if let Some(code) = code {
        code.to_owned()
    } else {
        log("[2/4] 正在发送手机验证码...");
        let (sent, message) = client
            .send_phone_code(phone, zone)
            .await
            .map_err(creator_login_err)?;
        if !sent {
            return Err(CtlError::failure(format!("发送验证码失败: {message}")));
        }
        read_code_from_stdin()?
    };
    log("[3/4] 正在校验验证码并换取会话...");
    let (ok, message) = client
        .login_by_phone(phone, &code, zone)
        .await
        .map_err(creator_login_err)?;
    if !ok {
        return Err(CtlError::failure(format!("手机号登录失败: {message}")));
    }
    log("[4/4] 正在验证 Creator 会话...");
    let info = client.get_user_info().await.map_err(creator_login_err)?;
    if !info.success {
        return Err(CtlError::failure(
            "Creator user/info 验收失败，不能判定为登录成功",
        ));
    }
    persist_creator_session(&client, &info, "phone")
}

async fn cmd_creator_login_qr(qr_out: Option<&Path>) -> Result<(Value, Value), CtlError> {
    let mut client = CreatorLoginClient::new().map_err(creator_login_err)?;
    let vm = WebsectigaVm::new();
    log("[1/5] 正在初始化 Creator 匿名设备并完成安全引导...");
    let cookies = client
        .qrcode_login(&vm, &mut |qr| {
            log("[3/5] 请使用小红书 App 扫描以下二维码：");
            // log_qr 内部还会打印同句提示，Creator 步骤行保留在前、其余复用同一实现；
            // 这里直接走 log_qr 的渲染/落盘部分，避免重复渲染两遍。
            if let Some(rendered) = render_qr_half_blocks(&qr.qr_url) {
                eprint!("{rendered}");
            }
            log(&qr.qr_url);
            if let Some(path) = qr_out {
                match write_qr_image(&qr.qr_url, path) {
                    Ok(()) => log(&format!("二维码图片已写入: {}", path.display())),
                    Err(err) => log(&format!(
                        "警告：二维码图片写入失败（{err}），请改用终端二维码或上方链接扫码"
                    )),
                }
            }
            log("[4/5] 等待扫码和手机确认...");
        })
        .await
        .map_err(creator_login_err)?;
    if cookies.is_none() {
        return Err(CtlError::failure(
            "Creator 登录未完成（二维码未确认或安全引导失败）",
        ));
    }
    log("[5/5] 正在验证 Creator 会话...");
    let info = client.get_user_info().await.map_err(creator_login_err)?;
    if !info.success {
        return Err(CtlError::failure(
            "Creator user/info 验收失败，不能判定为登录成功",
        ));
    }
    persist_creator_session(&client, &info, "qrcode")
}

fn cmd_creator_status() -> Result<(Value, Value), CtlError> {
    let store = CreatorSessionStore::default_location();
    let saved = store.load().map_err(store_err)?;
    match saved {
        Some(session) => Ok((
            json!({
                "logged_in": true,
                "platform": "creator",
                "user_name": session.user_name,
                "red_id": session.red_id,
                "login_source": session.login_source,
                "has_ds_program": !session.ds_program.is_empty(),
                "session_file": store.path().display().to_string(),
            }),
            json!({}),
        )),
        None => Ok((
            json!({
                "logged_in": false,
                "platform": "creator",
                "session_file": store.path().display().to_string(),
            }),
            json!({}),
        )),
    }
}

pub(crate) fn load_creator_api() -> Result<CreatorApi, CtlError> {
    let store = CreatorSessionStore::default_location();
    let Some(saved) = store.load().map_err(store_err)? else {
        return Err(
            CtlError::not_logged_in("尚未登录 Creator：本地没有 Creator 会话")
                .with_hint("运行 xhsctl creator login 扫码登录"),
        );
    };
    let risk = check_risk_guard()?;
    let mut profile =
        CreatorProfile::new(&saved.cookies).map_err(|err| CtlError::failure(err.to_string()))?;
    profile.dsl.clone_from(&saved.dsl);
    profile.ds_program.clone_from(&saved.ds_program);
    profile.local_storage.clone_from(&saved.local_storage);
    profile.session_storage.clone_from(&saved.session_storage);
    let cookie_store = HostCookieStore::from_state(&saved.host_cookies, &saved.host_cookie_order);
    let session_path = CreatorSessionStore::default_location().path().to_path_buf();
    let mut api = CreatorApi::new(profile)
        .map(|api| {
            api.with_cookie_store(cookie_store)
                .with_budget_store(BudgetStore::default_location())
                .with_session_path(session_path)
        })
        .map_err(api_err)?;
    if let Some(endpoints) = test_endpoints_override() {
        api.endpoints = endpoints;
    }
    if risk.rate_halved {
        api.rate_limiter.halve();
    }
    api.rate_limiter = mcp_share_limiter(api.rate_limiter.clone());
    Ok(api)
}

fn uploads_json(results: &[xhsctl_core::api::UploadMediaResult]) -> String {
    let items: Vec<Value> = results
        .iter()
        .map(|upload| {
            json!({
                "file_id": upload.file_id,
                "width": upload.width,
                "height": upload.height,
                "file_size": upload.file_size,
                "mime_type": upload.mime_type,
                "video_id": upload.video_id,
            })
        })
        .collect();
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_owned())
}

fn extract_note_id(json: &Value) -> String {
    const POINTERS: &[&str] = &[
        "/data/note_id",
        "/data/id",
        "/data/noteId",
        "/note_id",
        "/data/note/id",
    ];
    for pointer in POINTERS {
        if let Some(id) = json
            .pointer(pointer)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            return id.to_owned();
        }
    }
    String::new()
}

/// 可见范围是「仅自己可见」时的提醒：不会进入推荐/搜索，发布后需在 App 手动改公开。
fn privacy_warning(privacy: i64) -> Option<&'static str> {
    (privacy == 1)
        .then_some("仅自己可见：发布后不会进入推荐/搜索，需在 App 手动改为公开才会获得曝光")
}

#[expect(
    clippy::too_many_arguments,
    reason = "CLI 发布参数与上游 noteInfo 字段一一对应"
)]
#[expect(
    clippy::too_many_lines,
    reason = "发布预览/检查/历史/提交路径集中在一处"
)]
pub(crate) async fn cmd_creator_publish(
    title: &str,
    desc: &str,
    topics_csv: Option<&str>,
    images: &[String],
    asset_ids: &[i64],
    video: Option<&str>,
    location: Option<&str>,
    privacy: i64,
    post_time: Option<&str>,
    dry_run: bool,
    yes: bool,
    topic_id: Option<i64>,
) -> Result<(Value, Value), CtlError> {
    if !(0..=2).contains(&privacy) {
        return Err(CtlError::usage(
            "privacy 只能是 0（公开）/ 1（仅自己）/ 2（互关）",
        ));
    }
    if let Some(topic_id) = topic_id {
        let db = open_db()?;
        if db.get_topic(topic_id).map_err(db_err)?.is_none() {
            return Err(CtlError::not_found(format!("未找到选题 #{topic_id}")));
        }
    }
    let mut image_paths: Vec<String> = images.to_vec();
    let mut used_asset_ids: Vec<i64> = Vec::new();
    if !asset_ids.is_empty() {
        let db = open_db()?;
        for id in asset_ids {
            let Some(asset) = db.get_asset(*id).map_err(db_err)? else {
                return Err(CtlError::not_found(format!("未找到素材 #{id}")));
            };
            if asset.kind != "image" {
                return Err(CtlError::usage(format!(
                    "素材 #{id} 类型是 {}，只能作为图片复用；视频请用 --video",
                    asset.kind
                )));
            }
            image_paths.push(asset.path);
            used_asset_ids.push(*id);
        }
    }
    if video.is_none() && image_paths.is_empty() {
        return Err(CtlError::usage(
            "至少需要 --images（图文）或 --video（视频）之一",
        ));
    }
    if video.is_some() && !image_paths.is_empty() {
        return Err(CtlError::usage("--video 与 --images 不能同时使用"));
    }
    let topics: Vec<String> = topics_csv
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|topic| !topic.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let mut loaded = Vec::with_capacity(image_paths.len());
    let mut preview = Vec::with_capacity(image_paths.len());
    let mut image_infos = Vec::with_capacity(image_paths.len());
    for path in &image_paths {
        let bytes = std::fs::read(path)
            .map_err(|err| CtlError::failure(format!("读取图片失败 {path}: {err}")))?;
        let (width, height) =
            xhsctl_core::api::creator::image_dimensions(&bytes).ok_or_else(|| {
                CtlError::failure(format!(
                    "图片解析失败（支持 PNG/JPEG/GIF/WEBP/BMP/TIFF）: {path}"
                ))
            })?;
        preview.push(json!({
            "path": path,
            "bytes": bytes.len(),
            "width": width,
            "height": height,
            "mime_type": xhsctl_core::api::creator::image_mime_type(&bytes),
        }));
        image_infos.push(ImageInfo {
            bytes: bytes.len(),
            width,
            height,
        });
        loaded.push(bytes);
    }
    let mut video_bytes: Option<Vec<u8>> = None;
    let mut video_preview = Value::Null;
    let mut video_info: Option<VideoInfo> = None;
    if let Some(path) = video {
        let bytes = std::fs::read(path)
            .map_err(|err| CtlError::failure(format!("读取视频失败 {path}: {err}")))?;
        let (_cover, metadata) = xhsctl_core::api::video::extract_video_cover_and_metadata(&bytes)
            .map_err(|err| CtlError::failure(format!("视频解析失败 {path}: {err}")))?;
        let meta_video = &metadata["video"];
        video_info = Some(VideoInfo {
            bytes: bytes.len(),
            width: meta_video["width"]
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .unwrap_or(0),
            height: meta_video["height"]
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .unwrap_or(0),
            duration_ms: meta_video["duration"].as_i64().unwrap_or(0),
        });
        video_preview = json!({
            "path": path,
            "bytes": bytes.len(),
            "metadata": metadata,
        });
        video_bytes = Some(bytes);
    }
    let now = now_ms();
    let duplicate_info = match Db::open_default() {
        Ok(db) => db
            .find_publish_by_title(title)
            .map_err(db_err)?
            .map(|record| {
                format!(
                    "历史记录 #{}（状态 {}，note_id={}）",
                    record.id,
                    record.status,
                    if record.note_id.is_empty() {
                        "-"
                    } else {
                        &record.note_id
                    }
                )
            }),
        Err(err) => {
            eprintln!("警告: 无法打开本地发布历史做重复检查: {err}");
            None
        }
    };
    let report = check_publish(&PublishCheckInput {
        title,
        desc,
        topics: &topics,
        images: &image_infos,
        video: video_info,
        privacy_type: privacy,
        post_time,
        now_ms: now,
        duplicate: duplicate_info.as_deref(),
    });
    let check_json = report.to_json();
    if dry_run || !yes {
        let note = if yes {
            "dry-run：未发送任何请求，也未上传任何媒体"
        } else if report.ok {
            "预览：检查全部通过；加上 --yes 才会真正发布（写操作只执行一次）"
        } else {
            "预览：存在未通过的检查项（见 checklist）；修正后才能 --yes 发布"
        };
        return Ok((
            json!({
                "dry_run": true,
                "title": title,
                "desc": desc,
                "topics": topics,
                "images": preview,
                "asset_ids": used_asset_ids,
                "video": video_preview,
                "location": location,
                "privacy_type": privacy,
                "privacy_warning": privacy_warning(privacy),
                "post_time": post_time,
                "checklist_ok": report.ok,
                "checklist": check_json,
                "checks": check_json["checks"],
                "topic_id": topic_id,
                "note": note,
            }),
            json!({}),
        ));
    }
    let mut media_paths: Vec<String> = image_paths.clone();
    if let Some(path) = video {
        media_paths.push(path.to_owned());
    }
    let audit_args = json!({
        "title": title,
        "topics": topics,
        "images": image_paths.len(),
        "video": video.is_some(),
        "privacy_type": privacy,
        "asset_ids": used_asset_ids,
        "topic_id": topic_id,
    })
    .to_string();
    if !report.ok {
        let summary = report.failure_summary();
        let _ = write_audit(
            "creator_publish",
            title,
            &audit_args,
            "blocked",
            &format!("发布前检查未通过: {summary}"),
        );
        return Err(
            CtlError::write_blocked(format!("发布前检查未通过：{summary}"))
                .with_hint("按 checklist 修正参数后重新预览，再 --yes 发布"),
        );
    }
    // 写操作审计：先落 attempt（审计失败则不发送），再按结果落 success / failed
    write_audit("creator_publish", title, &audit_args, "attempt", "starting")?;
    let db = open_db()?;
    let topics_json = serde_json::to_string(&topics).unwrap_or_else(|_| "[]".to_owned());
    let media_paths_json = serde_json::to_string(&media_paths).unwrap_or_else(|_| "[]".to_owned());
    let options_json = json!({
        "privacy_type": privacy,
        "location": location,
        "post_time": post_time,
        "topic_id": topic_id,
    })
    .to_string();
    let history_id = db
        .insert_publish(&NewPublish {
            title,
            desc,
            topics: &topics_json,
            media_kind: if video.is_some() { "video" } else { "image" },
            media_count: i64::try_from(media_paths.len()).unwrap_or(0),
            media_paths: &media_paths_json,
            status: "attempt",
            note_id: "",
            error: "",
            uploads: "[]",
            options: &options_json,
            ts: now_ms(),
        })
        .map_err(db_err)?;
    let mut api = match load_creator_api() {
        Ok(api) => api,
        Err(err) => {
            let _ = db.update_publish(history_id, "failed", "", err.message(), "[]", now_ms());
            let _ = write_audit(
                "creator_publish",
                title,
                &audit_args,
                "blocked",
                err.message(),
            );
            return Err(err);
        }
    };
    let is_video = video_bytes.is_some();
    let input = PostNoteInput {
        title: title.to_owned(),
        desc: desc.to_owned(),
        post_time: post_time.map(ToOwned::to_owned),
        location: location.map(ToOwned::to_owned),
        privacy_type: privacy,
        topics: topics.clone(),
        images: if is_video { Vec::new() } else { loaded },
        media_type: if is_video { "video" } else { "image" }.to_owned(),
        video: video_bytes,
    };
    let result = match api.post_note(&input).await {
        Ok(result) => result,
        Err(err) => {
            let detail = err.to_string();
            let uploads = uploads_json(&api.last_upload_results);
            let _ = db.update_publish(history_id, "failed", "", &detail, &uploads, now_ms());
            let _ = write_audit("creator_publish", title, &audit_args, "failed", &detail);
            return Err(api_err(err));
        }
    };
    let uploads = uploads_json(&api.last_upload_results);
    let note_id = extract_note_id(&result.json);
    if result.success {
        db.update_publish(history_id, "success", &note_id, "", &uploads, now_ms())
            .map_err(db_err)?;
        record_publish_success_side_effects(&db, title, &note_id);
        if let Some(topic_id) = topic_id {
            mark_topic_published(&db, topic_id, title, &note_id);
        }
        for id in &used_asset_ids {
            let _ = db.mark_asset_used(*id, now_ms());
        }
    } else {
        db.update_publish(history_id, "failed", "", &result.msg, &uploads, now_ms())
            .map_err(db_err)?;
    }
    let state = if result.success { "success" } else { "failed" };
    write_audit("creator_publish", title, &audit_args, state, &result.msg)?;
    ensure_success(&result)?;
    Ok((
        json!({
            "success": result.success,
            "msg": result.msg,
            "data": result.data().clone(),
            "history_id": history_id,
            "note_id": note_id,
            "topic_id": topic_id,
            "privacy_warning": privacy_warning(privacy),
        }),
        json!({}),
    ))
}

/// 发布成功后把关联选题标记为 `published` 并记录 note_id / 标题。
fn mark_topic_published(db: &Db, topic_id: i64, title: &str, note_id: &str) {
    let note_id = (!note_id.is_empty()).then_some(note_id);
    let note_title = (!title.is_empty()).then_some(title);
    let _ = db.update_topic(
        topic_id,
        Some("published"),
        None,
        None,
        note_id,
        note_title,
        now_ms(),
    );
}

/// 发布成功后自动入指标库（后续可用 track <url> 补充 xsec_token 与数据）。
fn record_publish_success_side_effects(db: &Db, title: &str, note_id: &str) {
    if note_id.is_empty() {
        return;
    }
    let creator_name = CreatorSessionStore::default_location()
        .load()
        .ok()
        .flatten()
        .map(|session| session.user_name)
        .unwrap_or_default();
    let ts = now_ms();
    let _ = db.upsert_note(&TrackedNote {
        note_id: note_id.to_owned(),
        xsec_token: String::new(),
        title: title.to_owned(),
        user_id: String::new(),
        user_name: creator_name,
        updated_at: ts,
    });
    let _ = db.record_metrics(
        note_id,
        &MetricPoint {
            ts,
            liked: 0,
            collected: 0,
            comment: 0,
            share: 0,
        },
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "失败发布重试需要解析历史记录、校验产物、重新提交并更新审计与指标库"
)]
async fn cmd_creator_retry(history_id: i64, yes: bool) -> Result<(Value, Value), CtlError> {
    if !yes {
        return Err(CtlError::write_blocked(
            "重试发布是写操作：加上 --yes 才会用已上传的 fileIds 重新提交（单次执行并写入审计）",
        ));
    }
    let db = open_db()?;
    let Some(record) = db.get_publish(history_id).map_err(db_err)? else {
        return Err(CtlError::not_found(format!("未找到发布历史 #{history_id}")));
    };
    if record.status == "success" {
        return Err(CtlError::usage(format!(
            "发布历史 #{history_id} 已成功，无需重试"
        )));
    }
    let uploads: Vec<UploadMediaResult> = serde_json::from_str(&record.uploads)
        .map_err(|err| CtlError::failure(format!("解析上传产物失败: {err}")))?;
    if uploads.is_empty() {
        return Err(CtlError::failure(
            "该记录没有可复用的上传产物，请重新运行 creator publish --yes",
        )
        .with_hint("重新发布会重新上传媒体"));
    }
    let topics: Vec<String> = serde_json::from_str(&record.topics).unwrap_or_default();
    let media_paths: Vec<String> = serde_json::from_str(&record.media_paths).unwrap_or_default();
    let options: Value = serde_json::from_str(&record.options).unwrap_or_else(|_| json!({}));
    let privacy_type = options["privacy_type"].as_i64().unwrap_or(0);
    if !(0..=2).contains(&privacy_type) {
        return Err(CtlError::failure(format!(
            "发布历史 #{history_id} 的 privacy_type 非法: {privacy_type}（只能是 0 公开 / 1 仅自己 / 2 互关）"
        )));
    }
    let location = options["location"].as_str().map(ToOwned::to_owned);
    let post_time = options["post_time"].as_str().map(ToOwned::to_owned);
    let topic_id = options["topic_id"].as_i64();
    let is_video = record.media_kind == "video";
    let video_metadata = if is_video {
        let Some(path) = media_paths.first() else {
            return Err(CtlError::failure("视频重试缺少本地视频路径".to_owned()));
        };
        let bytes = std::fs::read(path)
            .map_err(|err| CtlError::failure(format!("读取视频失败 {path}: {err}")))?;
        let (_cover, metadata) = xhsctl_core::api::video::extract_video_cover_and_metadata(&bytes)
            .map_err(|err| CtlError::failure(format!("视频解析失败 {path}: {err}")))?;
        Some(metadata)
    } else {
        None
    };
    let audit_args = json!({
        "history_id": history_id,
        "title": record.title,
        "retry": true,
        "media_kind": record.media_kind,
        "uploads": uploads.len(),
        "privacy_type": privacy_type,
        "topic_id": topic_id,
    })
    .to_string();
    write_audit(
        "creator_publish_retry",
        &record.title,
        &audit_args,
        "attempt",
        "starting",
    )?;
    let mut api = match load_creator_api() {
        Ok(api) => api,
        Err(err) => {
            let _ = write_audit(
                "creator_publish_retry",
                &record.title,
                &audit_args,
                "blocked",
                err.message(),
            );
            return Err(err);
        }
    };
    let input = PostNoteInput {
        title: record.title.clone(),
        desc: record.desc.clone(),
        post_time,
        location,
        privacy_type,
        topics,
        images: Vec::new(),
        media_type: if is_video {
            "video".to_owned()
        } else {
            "image".to_owned()
        },
        video: None,
    };
    let result = match api
        .post_note_with_uploads(&input, &uploads, video_metadata.as_ref())
        .await
    {
        Ok(result) => result,
        Err(err) => {
            let detail = err.to_string();
            let uploads_now = uploads_json(&api.last_upload_results);
            let _ = db.update_publish(history_id, "failed", "", &detail, &uploads_now, now_ms());
            let _ = write_audit(
                "creator_publish_retry",
                &record.title,
                &audit_args,
                "failed",
                &detail,
            );
            return Err(api_err(err));
        }
    };
    let note_id = extract_note_id(&result.json);
    let uploads_now = uploads_json(&api.last_upload_results);
    if result.success {
        db.update_publish(history_id, "success", &note_id, "", &uploads_now, now_ms())
            .map_err(db_err)?;
        record_publish_success_side_effects(&db, &record.title, &note_id);
        if let Some(topic_id) = topic_id {
            mark_topic_published(&db, topic_id, &record.title, &note_id);
        }
    } else {
        db.update_publish(
            history_id,
            "failed",
            "",
            &result.msg,
            &uploads_now,
            now_ms(),
        )
        .map_err(db_err)?;
    }
    let state = if result.success { "success" } else { "failed" };
    write_audit(
        "creator_publish_retry",
        &record.title,
        &audit_args,
        state,
        &result.msg,
    )?;
    ensure_success(&result)?;
    Ok((
        json!({
            "retried": true,
            "history_id": history_id,
            "success": result.success,
            "msg": result.msg,
            "note_id": note_id,
            "topic_id": topic_id,
            "privacy_warning": privacy_warning(privacy_type),
            "data": result.data().clone(),
        }),
        json!({}),
    ))
}

fn inspect_asset_file(db: &Db, path: &str, tags: &str, ts: i64) -> Result<Value, CtlError> {
    let bytes = std::fs::read(path)
        .map_err(|err| CtlError::failure(format!("读取素材失败 {path}: {err}")))?;
    let cover_dir = xhsctl_core::store::app_dir().join("covers");
    let (kind, width, height, cover_path) =
        if let Some((w, h)) = xhsctl_core::api::creator::image_dimensions(&bytes) {
            ("image", u64::from(w), u64::from(h), String::new())
        } else if let Ok((cover, metadata)) =
            xhsctl_core::api::video::extract_video_cover_and_metadata(&bytes)
        {
            std::fs::create_dir_all(&cover_dir)
                .map_err(|err| CtlError::failure(format!("创建封面缓存目录失败: {err}")))?;
            let stem = Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("video");
            let cover_file = cover_dir.join(format!(
                "{}-{}.jpg",
                sanitize_segment(stem, "video", 40),
                ts
            ));
            write_text_file(&cover_file, &cover, "写入封面缓存")?;
            let meta_video = &metadata["video"];
            (
                "video",
                meta_video["width"].as_u64().unwrap_or(0),
                meta_video["height"].as_u64().unwrap_or(0),
                cover_file.display().to_string(),
            )
        } else {
            return Err(CtlError::failure(format!(
                "无法识别素材格式（支持图片 PNG/JPEG/GIF/WEBP/BMP/TIFF 与 MP4 视频）: {path}"
            )));
        };
    let absolute =
        std::fs::canonicalize(path).map_or_else(|_| path.to_owned(), |p| p.display().to_string());
    let id = db
        .upsert_asset(
            &absolute,
            kind,
            i64::try_from(width).unwrap_or(0),
            i64::try_from(height).unwrap_or(0),
            i64::try_from(bytes.len()).unwrap_or(0),
            tags,
            &cover_path,
            ts,
        )
        .map_err(db_err)?;
    Ok(json!({
        "id": id,
        "path": absolute,
        "kind": kind,
        "width": width,
        "height": height,
        "bytes": bytes.len(),
        "tags": tags,
        "cover_path": cover_path,
    }))
}

fn collect_asset_files(dir: &Path, recursive: bool, out: &mut Vec<String>) -> Result<(), CtlError> {
    const EXTENSIONS: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "webp", "bmp", "tif", "tiff", "mp4",
    ];
    let entries = std::fs::read_dir(dir)
        .map_err(|err| CtlError::failure(format!("读取目录失败 {}: {err}", dir.display())))?;
    for entry in entries {
        let entry = entry.map_err(|err| CtlError::failure(format!("读取目录项失败: {err}")))?;
        let path = entry.path();
        if path.is_dir() {
            if recursive {
                collect_asset_files(&path, recursive, out)?;
            }
            continue;
        }
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if EXTENSIONS.contains(&ext.as_str()) {
            out.push(path.display().to_string());
        }
    }
    Ok(())
}

fn cmd_asset(action: &AssetAction) -> Result<(Value, Value), CtlError> {
    let db = open_db()?;
    let ts = now_ms();
    match action {
        AssetAction::Add { paths, tags } => {
            let mut items = Vec::new();
            for path in paths {
                items.push(inspect_asset_file(&db, path, tags, ts)?);
            }
            let count = items.len();
            Ok((json!({"items": items}), json!({"count": count})))
        }
        AssetAction::Scan {
            dir,
            tags,
            recursive,
        } => {
            let root = Path::new(dir);
            if !root.is_dir() {
                return Err(CtlError::usage(format!("不是目录: {dir}")));
            }
            let mut files = Vec::new();
            collect_asset_files(root, *recursive, &mut files)?;
            files.sort();
            let mut items = Vec::new();
            let mut skipped = Vec::new();
            for path in &files {
                match inspect_asset_file(&db, path, tags, ts) {
                    Ok(item) => items.push(item),
                    Err(err) => skipped.push(json!({"path": path, "error": err.message()})),
                }
            }
            let count = items.len();
            let skipped_count = skipped.len();
            Ok((
                json!({"items": items, "skipped": skipped}),
                json!({"count": count, "skipped": skipped_count}),
            ))
        }
        AssetAction::List { kind, tag, limit } => {
            asset_list_data(kind.as_deref(), tag.as_deref(), *limit)
        }
        AssetAction::Remove { id } => {
            let deleted = db.delete_asset(*id).map_err(db_err)?;
            if !deleted {
                return Err(CtlError::not_found(format!("未找到素材 #{id}")));
            }
            Ok((json!({"removed": true, "id": id}), json!({})))
        }
    }
}

async fn cmd_live(action: LiveAction) -> Result<(Value, Value), CtlError> {
    if let LiveAction::Listen {
        room_id,
        seconds,
        max_events,
    } = action
    {
        return cmd_live_listen(&room_id, seconds, max_events).await;
    }
    let mut live = LiveApi { pc: load_api()? };
    let data = match action {
        LiveAction::Categories => live.list_categories().await,
        LiveAction::Square {
            source,
            category,
            pre_source,
            size,
        } => {
            live.square_feed(
                source,
                &category,
                &pre_source,
                size,
                &["jpg", "webp", "avif"],
            )
            .await
        }
        LiveAction::Room { room_id } => live.current_room_info(&room_id, None, "web_live", 1).await,
        LiveAction::Listen { .. } => unreachable!("listen 已在前面处理"),
    }
    .map_err(api_err)?;
    Ok((data, json!({})))
}

fn push_event_kind(event: &Value) -> String {
    if let Some(room) = event
        .get("decoded")
        .and_then(|d| d.get("room"))
        .and_then(Value::as_array)
        && !room.is_empty()
    {
        let kinds: Vec<&str> = room
            .iter()
            .filter_map(|item| item.get("event_type").and_then(Value::as_str))
            .collect();
        if !kinds.is_empty() {
            return kinds.join("+");
        }
        return "room".to_owned();
    }
    if event.get("decoded").and_then(|d| d.get("im")).is_some() {
        return "im".to_owned();
    }
    event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("other")
        .to_owned()
}

async fn cmd_live_listen(
    room_id: &str,
    seconds: u64,
    max_events: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    if room_id.trim().is_empty() {
        return Err(CtlError::usage("room_id 不能为空"));
    }
    let seconds = seconds.clamp(1, 300);
    let max_events = max_events.unwrap_or(200).clamp(1, 500);
    let PcApi { auth, .. } = load_api()?;
    let mut push = PushClient::from_auth_storage(auth, None).map_err(|err| {
        CtlError::failure(format!("直播监听初始化失败: {err}"))
            .with_hint("需要 RWP 登录令牌：重新运行 xhsctl login 扫码登录后再试")
    })?;
    push.connect(Some(room_id))
        .await
        .map_err(|err| CtlError::failure(format!("直播监听连接失败: {err}")))?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut events = Vec::new();
    let mut counts = serde_json::Map::new();
    let mut total_events = 0usize;
    while events.len() < max_events {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        match tokio::time::timeout(remaining, push.next_event()).await {
            Err(_) | Ok(Ok(None)) => break,
            Ok(Ok(Some(event))) => {
                total_events += 1;
                let kind = push_event_kind(&event);
                let next = counts.get(&kind).and_then(Value::as_u64).unwrap_or(0) + 1;
                counts.insert(kind.clone(), json!(next));
                if events.len() < max_events {
                    events.push(json!({
                        "received_at": now_ms(),
                        "kind": kind,
                        "event": event,
                    }));
                }
            }
            Ok(Err(err)) => {
                push.close().await;
                return Err(CtlError::failure(format!("直播监听中断: {err}")));
            }
        }
    }
    push.close().await;
    let count = events.len();
    Ok((
        json!({
            "room_id": room_id,
            "seconds": seconds,
            "read_only": true,
            "total_events": total_events,
            "counts": Value::Object(counts),
            "events": events,
        }),
        json!({"count": count}),
    ))
}

pub(crate) async fn comments_analysis_data(
    note_id: &str,
    xsec_token: &str,
    xsec_source: &str,
    limit: Option<usize>,
    include_items: bool,
) -> Result<(Value, Value), CtlError> {
    if note_id.is_empty() {
        return Err(CtlError::usage("无法从链接解析 note_id"));
    }
    let mut token = if xsec_token.is_empty() {
        cached_xsec_token(note_id).unwrap_or_default()
    } else {
        xsec_token.to_owned()
    };
    let mut source = xsec_source.to_owned();
    let mut api = load_api()?;
    if token.is_empty() {
        (token, source) = ensure_note_token(&mut api, note_id, token, source).await?;
    }
    let xsec_token = token.as_str();
    let xsec_source = source.as_str();
    let detail = api
        .get_note_info(note_id, xsec_token, xsec_source)
        .await
        .map_err(api_err)?;
    ensure_success(&detail)?;
    let author_id = extract_note_summary(detail.data())
        .map(|summary| summary.user_id)
        .unwrap_or_default();
    let max_items = limit.unwrap_or(100).clamp(1, MAX_ITEMS_LIMIT);
    api.aggregate_limits.max_items = max_items;
    let collected = api
        .get_note_all_comment(note_id, xsec_token)
        .await
        .map_err(api_err)?;
    ensure_collected(&collected)?;
    let analysis = analyze_comments(&collected.items, &author_id);
    let count = collected.items.len();
    let rows = include_items.then(|| normalize_comment_rows(&collected.items));
    let mut data = json!({
        "note_id": note_id,
        "author_id": author_id,
        "analysis": analysis,
    });
    if let Some(rows) = rows
        && let Some(map) = data.as_object_mut()
    {
        map.insert("rows".to_owned(), json!(rows));
        map.insert("items".to_owned(), json!(collected.items));
    }
    Ok((
        data,
        json!({"count": count, "limit": max_items, "truncated": collected.truncated}),
    ))
}

fn render_comments_markdown(data: &Value) -> String {
    let note_id = data["note_id"].as_str().unwrap_or("-");
    let author_id = data["author_id"].as_str().unwrap_or("-");
    let analysis = &data["analysis"];
    let mut out = String::new();
    let _ = writeln!(out, "# 评论分析：{note_id}\n");
    let _ = writeln!(out, "- 生成时间: {}", datetime_from_ms(now_ms()));
    let _ = writeln!(out, "- 作者 ID: {author_id}");
    let _ = writeln!(
        out,
        "- 一级评论: {} · 二级回复: {} · 参与用户: {}",
        analysis["top_comments"].as_u64().unwrap_or(0),
        analysis["sub_comments"].as_u64().unwrap_or(0),
        analysis["authors"].as_u64().unwrap_or(0)
    );
    let reply_rate = analysis["author_reply_rate"]
        .as_f64()
        .map_or_else(|| "-".to_owned(), |rate| format!("{:.1}%", rate * 100.0));
    let _ = writeln!(
        out,
        "- 作者回复: {} 条（回复率 {reply_rate}）\n",
        analysis["author_replied"].as_u64().unwrap_or(0)
    );
    let _ = writeln!(out, "## 高频词\n");
    if let Some(words) = analysis["top_words"].as_array() {
        if words.is_empty() {
            let _ = writeln!(out, "（无）");
        } else {
            let list: Vec<String> = words
                .iter()
                .filter_map(|word| {
                    Some(format!(
                        "{}（{}）",
                        word["word"].as_str()?,
                        word["count"].as_u64()?
                    ))
                })
                .collect();
            let _ = writeln!(out, "{}", list.join("、"));
        }
    }
    out.push('\n');
    let pending = analysis["pending_replies"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let _ = writeln!(out, "## 待回复（{}）\n", pending.len());
    if pending.is_empty() {
        let _ = writeln!(out, "（无）");
    } else {
        let _ = writeln!(out, "| 点赞 | 用户 | 内容 | 评论ID |");
        let _ = writeln!(out, "|---|---|---|---|");
        for item in &pending {
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} |",
                item["like_count"],
                md_cell(item["user_name"].as_str().unwrap_or("-")),
                md_cell(item["content"].as_str().unwrap_or_default()),
                item["comment_id"].as_str().unwrap_or("-")
            );
        }
    }
    out
}

async fn cmd_comments(
    url: &str,
    limit: Option<usize>,
    md_out: Option<&str>,
    explicit_token: Option<&str>,
    explicit_source: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    let (note_id, xsec_token, xsec_source) =
        resolve_note_ref(url, explicit_token, explicit_source).await?;
    let (mut data, meta) =
        comments_analysis_data(&note_id, &xsec_token, &xsec_source, limit, true).await?;
    if let Some(path) = md_out {
        let markdown = render_comments_markdown(&data);
        write_text_file(path, markdown, "写评论简报")?;
        if let Some(map) = data.as_object_mut() {
            map.insert("md_out".to_owned(), json!(path));
        }
    }
    Ok((data, meta))
}

async fn cmd_sub_comments(
    note: &str,
    comment_id: &str,
    limit: Option<usize>,
    xsec_token: Option<&str>,
    xsec_source: Option<&str>,
) -> Result<(Value, Value), CtlError> {
    if comment_id.trim().is_empty() {
        return Err(CtlError::usage("comment_id 不能为空"));
    }
    let (note_id, xsec_token, _source) = resolve_note_ref(note, xsec_token, xsec_source).await?;
    let max_items = limit.unwrap_or(100).clamp(1, MAX_ITEMS_LIMIT);
    let mut api = load_api()?;
    let mut cursor = String::new();
    let mut items: Vec<Value> = Vec::new();
    let mut truncated = false;
    let mut pages = 0usize;
    let max_pages = 20usize;
    loop {
        if pages >= max_pages {
            truncated = true;
            break;
        }
        let result = api
            .get_note_inner_comment(&note_id, comment_id, &cursor, &xsec_token)
            .await
            .map_err(api_err)?;
        ensure_success(&result)?;
        pages += 1;
        let Some(data) = result.json.get("data") else {
            break;
        };
        let batch = data
            .get("comments")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        items.extend(batch);
        let has_more = data["has_more"].as_bool().unwrap_or(false);
        if items.len() >= max_items {
            if items.len() > max_items || has_more {
                truncated = true;
            }
            items.truncate(max_items);
            break;
        }
        if !has_more {
            break;
        }
        let next = match data.get("cursor") {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        };
        if next.is_empty() {
            break;
        }
        cursor = next;
    }
    let count = items.len();
    Ok((
        json!({"note_id": note_id, "comment_id": comment_id, "items": items}),
        json!({"count": count, "limit": max_items, "truncated": truncated}),
    ))
}

pub(crate) async fn cmd_notify_list(
    kind: &str,
    limit: Option<usize>,
) -> Result<(Value, Value), CtlError> {
    let max_items = limit.unwrap_or(50).clamp(1, MAX_ITEMS_LIMIT);
    let mut api = load_api()?;
    api.aggregate_limits.max_items = max_items;
    let collected = match kind {
        "mentions" => api.get_all_metions().await,
        "likes" => api.get_all_likes_and_collects().await,
        _ => api.get_all_new_connections().await,
    }
    .map_err(api_err)?;
    ensure_collected(&collected)?;
    let count = collected.items.len();
    Ok((
        json!({"kind": kind, "items": collected.items}),
        json!({"count": count, "limit": max_items, "truncated": collected.truncated}),
    ))
}

fn extract_value_list(value: &Value, keys: &[&str]) -> Vec<Value> {
    if let Some(map) = value.as_object() {
        for key in keys {
            if let Some(list) = map.get(*key).and_then(Value::as_array) {
                return list.clone();
            }
        }
        if let Some(inner) = map.get("data") {
            if let Some(list) = inner.as_array() {
                return list.clone();
            }
            if let Some(inner_map) = inner.as_object() {
                for key in keys {
                    if let Some(list) = inner_map.get(*key).and_then(Value::as_array) {
                        return list.clone();
                    }
                }
            }
        }
    }
    if let Some(list) = value.as_array() {
        return list.clone();
    }
    Vec::new()
}

fn chat_unread_count(item: &Value) -> i64 {
    for key in [
        "unread",
        "unread_count",
        "unreadCount",
        "unread_num",
        "red_dot",
    ] {
        if let Some(count) = item.get(key).and_then(Value::as_i64) {
            return count;
        }
    }
    0
}

pub(crate) async fn cmd_notify_inbox(limit: Option<usize>) -> Result<(Value, Value), CtlError> {
    let max_items = limit.unwrap_or(20).clamp(1, MAX_ITEMS_LIMIT);
    let mut api = load_api()?;
    let unread = api.get_unread_message().await.map_err(api_err)?;
    ensure_success(&unread)?;
    api.aggregate_limits.max_items = max_items;
    let mentions = api.get_all_metions().await.map_err(api_err)?;
    let likes = api.get_all_likes_and_collects().await.map_err(api_err)?;
    let connections = api.get_all_new_connections().await.map_err(api_err)?;
    let mut pending = Vec::new();
    for item in mentions.items.iter().take(max_items) {
        pending.push(json!({"source": "mention", "item": item}));
    }
    let mut live = LiveApi { pc: load_api()? };
    let im_unread = live.get_unread().await.map_err(api_err)?;
    let im_chats = live.get_chats(100, true, 0, "pc").await.map_err(api_err)?;
    let chat_items = extract_value_list(&im_chats, &["items", "chats", "data"]);
    let unread_chats: Vec<Value> = chat_items
        .into_iter()
        .filter(|item| chat_unread_count(item) > 0)
        .take(max_items)
        .collect();
    for item in &unread_chats {
        pending.push(json!({"source": "im", "item": item}));
    }
    let pending_count = pending.len();
    Ok((
        json!({
            "unread_count": unread.data(),
            "notifications": {
                "mentions": {
                    "count": mentions.items.len(),
                    "truncated": mentions.truncated,
                    "ok": mentions.success,
                    "msg": mentions.msg,
                    "items": mentions.items,
                },
                "likes": {
                    "count": likes.items.len(),
                    "truncated": likes.truncated,
                    "ok": likes.success,
                    "msg": likes.msg,
                    "items": likes.items,
                },
                "connections": {
                    "count": connections.items.len(),
                    "truncated": connections.truncated,
                    "ok": connections.success,
                    "msg": connections.msg,
                    "items": connections.items,
                },
            },
            "im": {
                "unread": im_unread,
                "unread_chats": unread_chats.len(),
                "pending_chats": unread_chats,
            },
            "pending": pending,
            "pending_count": pending_count,
        }),
        json!({"count": pending_count}),
    ))
}

async fn cmd_notify(action: NotifyAction) -> Result<(Value, Value), CtlError> {
    match action {
        NotifyAction::Unread => {
            let mut api = load_api()?;
            Ok((ensure_data(api.get_unread_message().await)?, json!({})))
        }
        NotifyAction::Mentions { limit } => cmd_notify_list("mentions", limit).await,
        NotifyAction::Likes { limit } => cmd_notify_list("likes", limit).await,
        NotifyAction::Connections { limit } => cmd_notify_list("connections", limit).await,
        NotifyAction::Inbox { limit } => cmd_notify_inbox(limit).await,
    }
}

pub(crate) fn normalize_im_items(data: Value, keys: &[&str]) -> Value {
    let mut data = data;
    let rename = |map: &mut serde_json::Map<String, Value>| {
        if map.contains_key("items") {
            return;
        }
        for key in keys {
            if map.contains_key(*key) {
                if let Some(value) = map.shift_remove(*key) {
                    map.insert("items".to_owned(), value);
                }
                break;
            }
        }
    };
    if let Some(map) = data.as_object_mut() {
        rename(map);
        if let Some(inner) = map.get_mut("data").and_then(Value::as_object_mut) {
            rename(inner);
        }
    }
    data
}

async fn cmd_im_inbox(limit: Option<usize>) -> Result<(Value, Value), CtlError> {
    let max_items = limit.unwrap_or(20).clamp(1, MAX_ITEMS_LIMIT);
    let mut live = LiveApi { pc: load_api()? };
    let unread = live.get_unread().await.map_err(api_err)?;
    let chats = live.get_chats(100, true, 0, "pc").await.map_err(api_err)?;
    let chat_items = extract_value_list(&chats, &["items", "chats", "data"]);
    let mut pending: Vec<Value> = chat_items
        .into_iter()
        .filter(|item| chat_unread_count(item) > 0)
        .collect();
    pending.truncate(max_items);
    let count = pending.len();
    Ok((
        json!({
            "unread": normalize_im_items(unread, &["chats", "messages", "list", "items"]),
            "pending": pending,
            "pending_count": count,
        }),
        json!({"count": count}),
    ))
}

async fn cmd_im(action: ImAction) -> Result<(Value, Value), CtlError> {
    if let ImAction::Send {
        receiver,
        content,
        yes,
    } = action
    {
        if !yes {
            return Err(CtlError::write_blocked(
                "发送私信是写操作：加上 --yes 才会发送（单次执行并写入审计）",
            ));
        }
        let audit_args =
            json!({"receiver": receiver, "content_len": content.chars().count()}).to_string();
        write_audit("im_send", &receiver, &audit_args, "attempt", "short_link")?;
        let mut live = match load_api() {
            Ok(api) => LiveApi { pc: api },
            Err(err) => {
                let _ = write_audit("im_send", &receiver, &audit_args, "blocked", err.message());
                return Err(err);
            }
        };
        let result = match live
            .send_short_link_message(&receiver, Some(&content), 1)
            .await
        {
            Ok(result) => result,
            Err(err) => {
                let detail = err.to_string();
                let _ = write_audit("im_send", &receiver, &audit_args, "failed", &detail);
                return Err(api_err(err));
            }
        };
        let ok = response_ok(&result);
        let detail = result
            .get("msg")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or(if ok {
                "short_link"
            } else {
                "short_link failed"
            });
        write_audit(
            "im_send",
            &receiver,
            &audit_args,
            if ok { "success" } else { "failed" },
            detail,
        )?;
        if !ok {
            return Err(CtlError::failure(format!("私信发送返回失败: {result}")));
        }
        return Ok((result, json!({})));
    }
    if let ImAction::Inbox { limit } = action {
        return cmd_im_inbox(limit).await;
    }
    let mut live = LiveApi { pc: load_api()? };
    let data = match action {
        ImAction::Chats { limit, page } => live
            .get_chats(limit, true, page, "pc")
            .await
            .map(|data| normalize_im_items(data, &["chats", "items"])),
        ImAction::History { user_id, limit } => live
            .get_message_history(&user_id, 0, 0, limit)
            .await
            .map(|data| normalize_im_items(data, &["messages", "items"])),
        ImAction::Unread => live
            .get_unread()
            .await
            .map(|data| normalize_im_items(data, &["chats", "messages", "list", "items"])),
        ImAction::Following { page, size } => live
            .get_following(page, size)
            .await
            .map(|data| normalize_im_items(data, &["users", "list", "items"])),
        ImAction::Inbox { .. } | ImAction::Send { .. } => unreachable!("已在前面处理"),
    }
    .map_err(api_err)?;
    let count = data
        .get("items")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    Ok((data, json!({"count": count})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_svg_string_is_scaled_svg_document() {
        let svg = qr_svg_string("https://www.xiaohongshu.com/mobile/login?qrId=1&ruleId=4")
            .expect("登录链接应能生成二维码 SVG");
        assert!(svg.contains("<svg"), "应为 SVG 文档: {svg}");
        let width: u32 = svg
            .split("width=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .and_then(|text| text.parse().ok())
            .expect("SVG 应带 width 属性");
        assert!(width >= 480, "应按 min_dimensions 放大，实际 width={width}");
        assert!(svg.contains("</svg>"), "SVG 应闭合: {svg}");
    }

    #[test]
    fn write_qr_image_creates_parent_dirs_and_file() {
        let base = std::env::temp_dir().join(format!("xhsctl-qr-out-test-{}", std::process::id()));
        let path = base.join("nested").join("login.svg");
        let _ = std::fs::remove_dir_all(&base);
        write_qr_image("https://example.com/login?qrId=2", &path)
            .expect("应能创建父目录并写入 SVG");
        let content = std::fs::read_to_string(&path).expect("写入后应可读");
        assert!(content.contains("<svg"));
        std::fs::remove_dir_all(&base).expect("清理测试目录");
    }

    #[test]
    fn csv_field_escapes_quotes_and_formulas() {
        assert_eq!(csv_field("正常标题"), "\"正常标题\"");
        assert_eq!(csv_field("a\"b"), "\"a\"\"b\"");
        assert_eq!(csv_field("=1+1"), "\"'=1+1\"");
        assert_eq!(csv_field("+SUM(A1)"), "\"'+SUM(A1)\"");
        assert_eq!(csv_field("@cmd"), "\"'@cmd\"");
    }

    #[test]
    fn ensure_success_maps_login_expired_to_not_logged_in() {
        let expired = ApiResult {
            success: false,
            msg: "登录已过期".to_owned(),
            json: serde_json::json!({"success": false, "code": -100, "msg": "登录已过期"}),
        };
        let err = ensure_success(&expired).expect_err("过期");
        assert_eq!(err.exit_code().code(), 3);
        assert!(err.hint_text().contains("xhsctl login"));

        let code_only = ApiResult {
            success: false,
            msg: "unknown".to_owned(),
            json: serde_json::json!({"success": false, "code": -100}),
        };
        assert_eq!(
            ensure_success(&code_only)
                .expect_err("code -100")
                .exit_code()
                .code(),
            3
        );

        let generic = ApiResult {
            success: false,
            msg: "参数错误".to_owned(),
            json: serde_json::json!({"success": false, "code": -1, "msg": "参数错误"}),
        };
        assert_eq!(
            ensure_success(&generic)
                .expect_err("generic")
                .exit_code()
                .code(),
            1
        );

        let ok = ApiResult {
            success: true,
            msg: String::new(),
            json: serde_json::json!({"success": true}),
        };
        assert!(ensure_success(&ok).is_ok());
    }

    #[test]
    fn token_cache_prefers_db_then_index_and_reports_source() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("xhsctl-token-cache-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建目录");
        let db = Db::open(&dir.join("xhsctl.db")).expect("打开测试库");
        db.upsert_note(&TrackedNote {
            note_id: "n1".to_owned(),
            xsec_token: "db-token".to_owned(),
            title: "已追踪".to_owned(),
            user_id: "u1".to_owned(),
            user_name: "作者".to_owned(),
            updated_at: 1,
        })
        .expect("写入已追踪笔记");
        let mut cache = XsecTokenCache {
            db: Some(db),
            db_loaded: true,
            index: Some(vec![
                IndexEntry {
                    note_id: "n1".to_owned(),
                    xsec_token: "index-token-should-lose".to_owned(),
                    xsec_source: "pc_search".to_owned(),
                    ..IndexEntry::default()
                },
                IndexEntry {
                    note_id: "n2".to_owned(),
                    xsec_token: "index-token".to_owned(),
                    xsec_source: "pc_feed".to_owned(),
                    ..IndexEntry::default()
                },
                IndexEntry {
                    note_id: "n3".to_owned(),
                    xsec_token: String::new(),
                    ..IndexEntry::default()
                },
            ]),
            index_loaded: true,
        };
        assert_eq!(cache.token("n1").as_deref(), Some("db-token"));
        assert_eq!(cache.token("n2").as_deref(), Some("index-token"));
        assert_eq!(cache.token("n3"), None, "空 token 视为未命中");
        assert_eq!(cache.token("missing"), None);
        assert_eq!(
            cache.token_with_source("n1"),
            Some(("db-token".to_owned(), "pc_search".to_owned())),
            "数据库命中时仍从索引补 xsec_source"
        );
        assert_eq!(
            cache.token_with_source("n2"),
            Some(("index-token".to_owned(), "pc_feed".to_owned()))
        );
        assert_eq!(cache.token_with_source("missing"), None);
    }

    #[test]
    fn envelope_struct_serializes_byte_identically_to_json_macro() {
        let data = json!({
            "b": 1,
            "a": [{"x": "中文"}, {"nested": {"z": null, "y": true}}],
            "empty": [],
        });
        let meta = json!({"count": 2, "limit": 10});
        let error = json!({"kind": "usage", "message": "参数错误", "hint": "试运行 xhsctl --help"});
        for (ok, error_ref) in [(true, None), (false, Some(&error))] {
            let borrowed = serde_json::to_string_pretty(&Envelope {
                ok,
                schema_version: SCHEMA_VERSION,
                data: &data,
                error: error_ref,
                meta: &meta,
            })
            .expect("序列化借用信封");
            let legacy = serde_json::to_string_pretty(&json!({
                "ok": ok,
                "schema_version": SCHEMA_VERSION,
                "data": &data,
                "error": error_ref,
                "meta": &meta,
            }))
            .expect("序列化旧信封");
            assert_eq!(borrowed, legacy, "信封输出必须逐字节一致");
        }
    }

    #[test]
    fn api_err_maps_wire_drift_to_exit_7_and_rate_limit_to_exit_4() {
        let drift = ApiError::WireHeader(xhsctl_core::http::WireHeaderError::Drift {
            missing: vec!["x-s".to_owned()],
            unexpected: vec![],
        });
        let err = api_err(drift);
        assert_eq!(err.kind(), ErrorKind::ProtocolDrift);
        assert_eq!(err.exit_code().code(), 7, "协议漂移 → 退出码 7");

        let limited = ApiError::RateLimited("每日请求预算已用完（800/800）".to_owned());
        let err = api_err(limited);
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.exit_code().code(), 4, "限流/预算耗尽 → 退出码 4");
    }

    #[test]
    fn feed_category_aliases_map_to_channel_names() {
        assert_eq!(normalize_feed_category("food"), "homefeed.food_v3");
        assert_eq!(normalize_feed_category("movie"), "homefeed.movie_and_tv_v3");
        assert_eq!(
            normalize_feed_category("home"),
            "homefeed.household_product_v3"
        );
        assert_eq!(
            normalize_feed_category("homefeed_recommend"),
            "homefeed_recommend"
        );
        assert_eq!(
            normalize_feed_category("homefeed.custom_v1"),
            "homefeed.custom_v1"
        );
    }
}
