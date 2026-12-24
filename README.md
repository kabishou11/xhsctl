# xhsctl

> 小红书的控制面：一个 Rust 单二进制，同时是 CLI、stdio MCP 和 HTTP MCP，给人和 AI Agent 用。
> The control plane for Xiaohongshu: a single Rust binary that is a CLI, a stdio MCP server and a Streamable HTTP MCP server, built for humans and AI agents.

**状态 / Status：** M0–M10 完成——协议核心、PC 读接口、CLI、MCP、Creator 登录与图文/视频发布、IM/直播、蒲公英/千帆只读、风控护栏，以及运营化能力（复盘/选题与对标/发布与素材/互动只读/MCP 只读扩展）。见 [docs/parity.md](docs/parity.md) 与 [docs/architecture.md](docs/architecture.md)。

## 这是什么 / What is this

`xhsctl` 让你从终端或任何支持 MCP 的 AI Agent 里完成小红书运营的只读调研与本地复盘，并在人工确认下单次发布：

- **纯 Rust 签名**：MNS 三档、`x-s` 信封（含 webSsk x5/x6/x7）、`x-s-common`、`b1`、`profileData`、`x-rap-param`、SSK 握手、Creator 上传签名与 `XYW_`——无需 Python/Node 运行时（`websectiga` 与 Creator `_dsf` 用内嵌 QuickJS 执行）；194 项已知答案测试与参考实现逐字节一致。
- **CLI + MCP 合一**：同一二进制，`xhsctl` 做命令行，`xhsctl mcp` 做 MCP 服务（stdio 或 `--http` Streamable HTTP），`xhsctl mcp install` 一条命令写入各 Agent 配置。
- **为 Agent 设计的上下文控制**：41 个只读 MCP 工具统一支持 `limit`（前置到抓取阶段，超出标 `truncated`）、`fields`（支持 `note_card.display_title` 点路径投影）与 `summary=true` 默认摘要字段集；CLI 输出信封 `{ok, schema_version, data, error, meta}` 与稳定退出码。
- **保守限流与合规边界**：默认 1 请求/秒、突发 3、日预算 800（跨进程 `budget.json`）；Creator/直播/蒲公英/千帆同样识别 461/471 并停止交人工；不做无人值守循环、自动互动、多账号矩阵、验证码绕过；写操作仅 `creator publish` 与 `im send`，均单次 + `--yes` + 审计四态。

## 快速开始 / Quick start

```bash
# 安装：下载 GitHub Releases 预编译包（已发布 tag 时可用；可用 XHSCTL_DOWNLOAD_BASE 指向镜像）
curl -fsSL https://raw.githubusercontent.com/kabishou11/xhsctl/main/scripts/install.sh | bash

# 或从源码构建（BoringSSL 需要 cmake）
cargo build --release -p xhsctl
./target/release/xhsctl --version

# 登录（扫码 / 手机号 / 已导出的 Cookie）
xhsctl login                                   # 终端直接渲染二维码，也打印 URL
xhsctl login --phone 13800138000               # 发送验证码并从 stdin 读取
xhsctl login --cookie ./cookies.txt            # 支持 Cookie 头 / JSON 导出（Cookie-Editor 等）/ Netscape cookies.txt
xhsctl doctor                                  # 本地自检（不联网）
xhsctl config show                             # 默认限流/重试参数与本地文件路径
xhsctl completions zsh > ~/.zfunc/_xhsctl       # shell 补全（bash / zsh / fish / powershell / elvish）

# 选题与对标调研
xhsctl research "露营装备" --limit 20 --sort 2 --note-time 2 --save --md brief.md  # 调研：支持排序/时间/类型筛选，--save 入库，--md 导出简报
xhsctl --sign-format xyw user "<user_url>" --notes            # 可选：数据接口改用 XYW_ 签名（默认 XYS_）
xhsctl discover trending                       # 热搜词；channels / onebox / filter / board / dqa / suggest "关键词"
xhsctl search "露营装备" --sort 2 --note-time 2 --limit 40   # 6 维筛选
xhsctl note 1                                   # 短序号：最近一次列表的第 1 条
xhsctl note "<粘贴整段分享文案 / xhslink.com 短链>"  # 自动提取 URL、跟随 302、解析 xsec_token
xhsctl comments 1                               # 评论聚合（同样支持短序号 / note_id / 链接）
xhsctl sub-comments 1 <comment_id>              # 某条评论的二级回复
xhsctl user "https://www.xiaohongshu.com/user/profile/<user_id>" --likes --limit 50
xhsctl user me --notes --limit 20               # 自己的主页（me 解析为当前会话 user_id）
xhsctl pgy users --limit 20                    # 蒲公英只读（categories/users/user/fans/fans-history/notes/self-info）
xhsctl qf users --choice -1 --limit 20         # 千帆只读（categories/users/user/cooperation/shop/item/fans）
xhsctl topic add "露营装备" --conclusion "中位点赞 300" --plan-date 2026-12-31
xhsctl topic calendar --days 30 --md calendar.md  # 内容日历：未来 30 天按日期分组 + 逾期未完成
xhsctl benchmark add https://www.xiaohongshu.com/user/profile/<user_id> --name "对标A" --tags 户外
xhsctl benchmark analyze <user_url|user_id> --limit 30 --md bench.md  # 只读对标分析：互动分布/标题词频/代表笔记 + Markdown 简报
xhsctl collect search "露营装备" --limit 10 --out ./collect   # 目录 + info.json + detail.txt + note.md + CSV（--xlsx 另写 notes.xlsx）
xhsctl collect search "露营装备" --no-detail --sort 2 --note-time 2 --out ./fast  # 快速导出列表（支持排序/时间/类型筛选）
xhsctl collect note 1 --out ./archive --with-media             # 单篇笔记归档（支持短序号/链接/note_id）

# 数据追踪与复盘
xhsctl track "<分享链接 / 整段分享文案 / xhslink.com 短链>"  # 自动提取 URL 与 xsec_token
xhsctl track --all                             # 复用库内 xsec_token 批量刷新（遇 461 立即停止）
xhsctl track --all --stale-hours 24            # 仅刷新超过 24 小时未采样的笔记（省预算）
xhsctl track --file notes.txt                 # 批量追踪（每行一个链接/分享文案/短序号，# 注释）
xhsctl report --days 7                         # 速率 / 每日分桶 / 拐点 / 同账号排名
xhsctl report --days 7 --html report.html      # 额外输出自包含 HTML 复盘报告（内嵌条图，无外网依赖）
xhsctl report --days 7 --xlsx report.xlsx     # 额外输出 XLSX 复盘工作簿（Summary / Notes / Daily）
xhsctl overview --days 7 --offline --md overview.md  # 本地表现 + 运维状态（风控/预算/发布失败/选题/待发）+ 账号与通知；--md 导出 Markdown 概览
xhsctl export --out notes.csv                  # 默认快照；--series 时间序列；--json 写 JSON；--xlsx 写 Excel（Notes/Series 工作表）
xhsctl db backup --out backup.db               # db restore backup.db --yes（先自动备份当前库）

# 发布与素材（Creator：图文 / 视频）
xhsctl creator login                           # 扫码；或 creator login --phone ...
xhsctl asset add a.png --tags 封面             # 素材库（视频自动抽帧封面缓存）
xhsctl asset scan ./素材 --recursive --tags 封面 # 批量登记目录（跳过不支持/损坏文件）
xhsctl creator publish --from-topic 1 --images a.png                          # 从选题库带入标题/结论并自动关联选题
xhsctl creator publish --title "标题" --desc "正文" --topics "露营,装备" --images a.png
xhsctl creator publish --title "视频" --desc "正文" --video demo.mp4          # 预览 + 检查清单
xhsctl creator publish --title "标题" --images a.png --asset-ids 1 --yes      # 确认后单次发布（写审计）
xhsctl creator publish --title "标题" --images a.png --topic-id <id> --yes    # 发布成功自动把选题标记 published 并回写 note_id
xhsctl creator history --limit 20              # 本地发布历史（含上传产物与 options）
xhsctl creator retry <history_id> --yes        # 提交失败时复用已上传 fileIds 重试（单次写操作）

# 互动与私域（只读）
xhsctl notify mentions --limit 20              # 也支持 likes / connections / unread / inbox
xhsctl comments "<分享链接/短序号>" --md comments.md  # 高频词 / 作者回复率 / 待回复 + Markdown 简报
xhsctl im chats --limit 50                     # 也支持 history / unread / following / inbox
xhsctl live categories && xhsctl live room <room_id>
xhsctl live listen <room_id> --seconds 30      # 有界只读事件统计（不发任何消息）
xhsctl im send <user_id> --content "你好" --yes  # 写操作：单次 + 人工确认

# 下载与审计
xhsctl download "https://www.xiaohongshu.com/explore/<note_id>?xsec_token=..." --out ./media
xhsctl audit list --limit 20

# 风控状态（461/471 后本地暂停；人工验证后恢复并限流减半）
xhsctl risk verify --qr                     # 启动官方 redcaptcha 二维码验证（App 扫码确认后自动解除暂停并降速）
xhsctl risk status && xhsctl risk verify && xhsctl risk clear

# MCP
xhsctl mcp                                   # stdio
xhsctl mcp --http 127.0.0.1:8765             # Streamable HTTP（仅回环可省略 --token）
xhsctl mcp --http 0.0.0.0:8765 --token "$(openssl rand -hex 24)"   # 非回环必须带 --token
xhsctl mcp install --client auto             # 写入本机已安装 Agent 的配置（先备份；支持 claude-code/desktop/cursor/gemini/codex）
xhsctl skill install                         # 安装 SKILL.md 到 ~/.agents/skills/xhsctl/
```

所有命令支持 `--format auto|json|table`：终端出可读表格（report/overview/topic/benchmark/asset/audit/历史等按类型渲染），管道出 JSON 信封。

### 退出码

| 码 | 含义 | 码 | 含义 |
|---|---|---|---|
| 0 | 成功 | 5 | 不存在 |
| 1 | 通用错误 | 6 | 风控验证（交人工） |
| 2 | 用法错误 | 7 | 协议漂移 |
| 3 | 未登录 | 8 | 写操作被拦截 |
| 4 | 限流 | | |

### MCP 工具（41 个只读）

- 基础：`xhs_status` · `xhs_doctor` · `xhs_risk_status` · `xhs_get_me` · `xhs_download_note`
- 搜索与发现：`xhs_search_notes` · `xhs_search_users` · `xhs_search_suggest` · `xhs_search_filter` · `xhs_get_trending`
- 笔记与用户：`xhs_get_note` · `xhs_get_note_comments` · `xhs_comment_analysis` · `xhs_get_user` · `xhs_get_user_notes` · `xhs_get_user_likes` · `xhs_get_user_collects` · `xhs_get_feed`
- 调研与运营：`xhs_research` · `xhs_list_tracked` · `xhs_report` · `xhs_audit_list` · `xhs_list_topics` · `xhs_topic_calendar` · `xhs_list_benchmarks` · `xhs_list_assets` · `xhs_list_publish_history` · `xhs_analyze_user` · `xhs_publish_preview`
- 通知与创作：`xhs_get_notifications` · `xhs_get_notifications_detail` · `xhs_get_inbox` · `xhs_get_creator_me` · `xhs_get_creator_notes` · `xhs_get_creator_topics`
- 私域与竞品：`xhs_live_room` · `xhs_im_chats` · `xhs_im_history` · `xhs_pgy_users` · `xhs_pgy_user_detail` · `xhs_qf_users`

写操作（点赞/收藏/评论/关注/私信发送/发布提交/蒲公英邀请）刻意不在 MCP 暴露；`xhs_publish_preview` 是纯本地发布前检查。

### 数据落盘位置（`~/.xhsctl/`，可用 `XHSCTL_HOME` 覆盖）

| 文件 | 内容 | 权限 |
|---|---|---|
| `session.json` | PC 会话（Cookie / localStorage / dsl / user_id） | 0600 |
| `creator_session.json` | Creator 会话（含 dsl / ds_program） | 0600 |
| `risk.json` | 风控暂停/恢复状态（461/471 触发） | 0600 |
| `budget.json` | 当日已用请求数（跨进程预算） | 0600 |
| `xhsctl.db` | 追踪笔记、互动时间序列、审计、选题库、对标、素材库、发布历史 | 0600 |
| `index.json` | 最近一次列表结果索引（短序号 `note 1` / `comments 1` / `sub-comments 1 <cid>` 用） | 0600 |
| `covers/` | 素材库视频封面缓存（JPEG） | — |

`note` / `comments` / `sub-comments` / `track` / `download` / `collect note` 与 MCP 笔记工具都接受分享链接、整段分享文案或 `xhslink.com` 短链（自动提取 URL、跟随官方 302 并解析 `xsec_token`/`xsec_source`；短链请求计入限流/日预算并受风控守卫约束）；缺少 `xsec_token` 时回退索引/已追踪笔记或抓取笔记页 HTML。`track` 的单一链接输入也支持这些形式；`track --all` 复用库内保存的 `xsec_token`，失效时会给出重新登记提示；发布成功自动入库的笔记没有 token，`track --all` 会先抓笔记页 HTML 解析 `xsec_token` 再拉取数据并回写库内。`note` / `comments` / `download` / `track` 与 MCP 笔记工具在 URL 缺少 `xsec_token` 时会自动回退使用最近列表索引或已追踪笔记保存的 token；本地也没有时会抓取笔记页 HTML 从元数据解析 `xsec_token`（该 HTML 请求遇到 461/471 仍立即停止，不做绕过）。

全局参数 `--sign-format xys|xyw`：默认 `xys`（XYS_ 信封）。`xyw` 仅对 PC 数据接口白名单（`user_posted` / `user/otherinfo` / `note/like/page` / `note/collect/page`）把 `x-s` 换成 `XYW_` 签名，其余请求仍走 XYS_；真实账号上的效果待风控恢复后验证。

### 461/471 处置三步

1. 命令会以退出码 6 停止，自动写入 `~/.xhsctl/risk.json`（含 `verifyuuid` / `verifytype`）；之后所有业务命令在本地被拦截，不会继续发请求。
2. 打开官方 App，在通知/安全中心人工完成验证（`xhsctl risk verify` 查看步骤）；不使用任何绕过手段。
3. 运行 `xhsctl risk clear` 解除暂停，后续请求按默认限流的一半（0.5 rps）执行；先 `xhsctl me` 单条低频确认，再逐步恢复只读操作。

## 许可与用途 / License

**本项目仅供学习交流、技术研究与个人非商业用途，禁止任何商业化行为**（与上游 cv-cat/Spider_XHS 同一立场）。完整条款见 [LICENSE](LICENSE)。

## 合规声明

- 本项目是非官方工具，与小红书公司没有任何关联。
- 使用前请阅读并遵守小红书的用户协议与社区规范。小红书明确禁止用技术手段自动发布内容、在评论和私信中模拟真人互动、以及由 AI 托管运营账号。
- 因此 `xhsctl` 不提供任何无人值守的自动化：写操作一律是单次、需要人工确认、会留下审计记录的动作。
- 遇 461/471 风控验证只暂停交人工，不自动绕过。
- 因使用本项目导致账号被限流或封禁，责任由使用者自行承担。

## 致谢

本项目在协议行为研究与工程形态上聚合了多个开源项目，谨此致谢：

- [cv-cat/Spider_XHS](https://github.com/cv-cat/Spider_XHS) —— 协议行为的规格来源（学习用途声明）；
- [Cloxl/xhshow](https://github.com/cloxl/xhshow) —— 部分签名算法的参考实现（MIT License, © 2024 Cloxl）；
- [jackwener/xiaohongshu-cli](https://github.com/jackwener/xiaohongshu-cli) —— CLI 形态与限流设计的参考（依其声明为 Apache-2.0）；
- OpenH264（BSD-2-Clause）与 jpeg-encoder（MIT）—— 视频首帧解码与封面编码。

各来源的覆盖范围见 [docs/m0/aggregation-map.md](docs/m0/aggregation-map.md)。

## 文档

- [架构](docs/architecture.md)
- [竞品对比](docs/comparison.md)
- [合规说明](docs/compliance.md)
- [上游功能对照表](docs/parity.md)
- [真实账号实测记录](docs/live-test.md)
- [基准方法](docs/benchmark.md)
- [代码审查记录](docs/code-review.md)
- [行为规格（`docs/spec/`）](docs/spec/00-overview.md)
