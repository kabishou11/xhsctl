//! CLI 参数与子命令定义（clap 派生）。

use std::path::PathBuf;

use clap::{CommandFactory, Parser, Subcommand};
use xhsctl_core::error::CtlError;

#[derive(Parser)]
#[command(
    name = "xhsctl",
    version,
    about = "小红书的控制面：CLI + MCP（学习用途，禁止商用）"
)]
pub(crate) struct Cli {
    /// 输出格式：auto | json | table
    #[arg(long, global = true, default_value = "auto")]
    pub(crate) format: String,
    /// 签名格式：xys（默认）| xyw（仅对 user_posted/otherinfo/like/collect 数据接口生效）
    #[arg(long, global = true, default_value = "xys", value_parser = ["xys", "xyw"])]
    pub(crate) sign_format: String,
    #[command(subcommand)]
    pub(crate) command: Command,
}

/// MCP 子命令（缺省时启动服务）。
#[derive(Subcommand)]
pub(crate) enum McpAction {
    /// 把 xhsctl mcp 写入各 Agent 的 MCP 配置（先备份原文件）
    Install {
        /// 目标客户端：auto | claude-code | claude-desktop | cursor | gemini | codex
        #[arg(long, default_value = "auto")]
        client: String,
    },
}

/// 技能子命令。
#[derive(Subcommand)]
pub(crate) enum SkillAction {
    /// 安装全部内置技能到 ~/.agents/skills/，并创建空白本机账号资料模板
    Install {
        /// 技能根目录（缺省 ~/.agents/skills/；技能按名称安装到子目录）
        #[arg(long)]
        dir: Option<String>,
    },
}

/// 创作者平台（Creator）子命令。
#[derive(Subcommand)]
pub(crate) enum CreatorAction {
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
pub(crate) enum AssetAction {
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
pub(crate) enum LiveAction {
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
pub(crate) enum NotifyAction {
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
pub(crate) enum ImAction {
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
pub(crate) enum ExtAction {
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
pub(crate) enum RiskAction {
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
pub(crate) enum AuditAction {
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
pub(crate) enum TopicAction {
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
pub(crate) enum BenchmarkAction {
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
pub(crate) enum DiscoverAction {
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
pub(crate) enum PgyAction {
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
pub(crate) enum QfAction {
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
pub(crate) enum CollectAction {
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
pub(crate) enum ConfigAction {
    /// 显示默认限流 / 重试参数与本地文件路径
    Show,
}

/// 指标库维护子命令。
#[derive(Subcommand)]
pub(crate) enum DbAction {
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
pub(crate) enum Command {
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

pub(crate) fn generate_completions(shell_name: &str) -> Result<String, CtlError> {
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
