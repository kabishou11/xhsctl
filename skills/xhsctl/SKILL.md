---
name: xhsctl
description: 小红书 CLI 与 MCP 工具（xhsctl）使用指南。当用户需要搜索小红书笔记或用户、查看笔记详情与评论、浏览用户主页、获取首页推荐、做选题与对标调研、追踪与复盘笔记数据、管理发布素材与预览发布、查看通知与私信待处理清单、或下载去水印素材时使用。
---

# xhsctl — 小红书控制面

`xhsctl` 是小红书的 CLI + MCP 工具（**学习用途，禁止商用**）。默认只读；
遇到写操作先向用户确认。**不做**无人值守循环、自动互动、多账号矩阵、验证码绕过。

## 操作分级（务必遵守）

| 级别 | 含义 | 例子 |
|---|---|---|
| **只读联网** | 读取平台数据，受默认限流/日预算约束 | `search`、`note`、`comments`、`user`、`research`、`benchmark analyze`、`notify`、`im chats`、`live room`、`pgy/qf` 只读、`discover`、`collect`、`live listen` |
| **本地写** | 只改本机文件/数据库，不触网 | `track`、`topic`、`benchmark add|list|remove`、`asset`、`export`、`db backup`、`db restore --yes`、`risk clear`、`audit list` |
| **远端写** | 改平台状态，**必须用户明确同意**，单次、需 `--yes`、写审计 | `creator publish --yes`、`im send --yes` |

写操作未确认时 CLI 以退出码 8（write-blocked）拒绝执行；MCP 不暴露任何远端写工具。

## 运营工作流（调研 → 选题 → 发布 → 追踪 → 复盘 → 互动）

```bash
# 1) 调研与对标
xhsctl research "露营装备" --limit 30 --sort 2 --note-time 2 --save --md brief.md  # 调研支持排序/时间/类型筛选
xhsctl discover trending                            # 热搜词
xhsctl user <user_url> --likes --limit 50           # 拆解对标（--notes/--likes/--collects 互斥）
xhsctl benchmark add <user_url> --name "对标A" --tags 户外
xhsctl benchmark analyze <user_url> --limit 30 --md bench.md  # 抓取对标近期笔记分析（只读）+ Markdown 简报
xhsctl pgy users --limit 20                         # 蒲公英博主；qf users 千帆分销

# 2) 选题库 / 内容日历（本地 SQLite）
xhsctl topic list --status planned
xhsctl topic add "露营装备" --conclusion "中位点赞 300，封面用清单图" --plan-date 2026-12-31
xhsctl topic update <id> --status drafted
xhsctl topic calendar --days 30 --md calendar.md     # 内容日历（按日期分组 + 逾期标记，支持 --as-of YYYY-MM-DD）

# 3) 发布（Creator，先预览检查，再人工确认）
xhsctl asset add cover.png --tags 封面
xhsctl asset scan ./素材 --recursive --tags 封面     # 批量登记（JSON/表格返回 skipped 列表）
xhsctl creator publish --from-topic <id> --images cover.png   # 从选题带入标题/结论并关联选题
xhsctl creator publish --title "标题" --desc "正文" --topics "露营,装备" --images cover.png
#   → 输出 checklist（title/desc/media/topics/privacy/post_time/duplicate）与 checklist_ok
xhsctl creator publish --title "标题" --desc "正文" --images cover.png --yes   # 检查全过才放行
#   可加 --topic-id <id>：发布成功后自动把选题库该条标记 published 并回写 note_id/标题

# 4) 追踪（只读联网 + 本地写）
xhsctl track "<note_url_with_xsec_token>"           # 需要分享链接里的 xsec_token
xhsctl track --all --limit 50                       # 批量刷新（token 失效会给重新登记提示）
xhsctl track --all --stale-hours 24                 # 只刷新过期样本（跳过刚采样的笔记）
xhsctl track --file notes.txt                       # 批量追踪文件（每行一个引用）

# 5) 复盘（纯本地 + Creator 官方口径）
xhsctl report --days 7                              # 速率/每日分桶/拐点/同账号排名/互动构成
xhsctl report --days 7 --html report.html           # 额外导出自包含 HTML 复盘报告
xhsctl overview --days 7 --offline                  # 近 7 天表现（--offline 不查通知）
xhsctl creator stats --period seven                 # 官方创作者数据中心：15 项指标 + 每日趋势
xhsctl creator notes --with-metrics --limit 20      # 单篇笔记浏览/互动/封面点击率（找爆款与拖后腿）
xhsctl export --out report.csv --series             # 时间序列 CSV；--json 写 JSON；--xlsx 写 Excel（Notes/Series 工作表）

# 6) 互动与私域（只读）
xhsctl notify inbox --limit 20                      # 未读计数 + @ + 私信未读聚合，给待处理清单
xhsctl comments "<note_url>" --limit 100 --md comments.md  # 高频词 / 作者回复率 / 待回复评论 + Markdown 简报
xhsctl im inbox --limit 20                          # 私信未读会话 + 待处理
```

## CLI 速查

| 场景 | 命令 |
|---|---|
| 登录（扫码 / 手机 / Cookie） | `xhsctl login`（终端二维码）、`login --qr-out login.svg`（另存扫码图）、`login --phone 138...`、`login --cookie <文件或字符串>` |
| 状态 / 自检 / 配置 | `xhsctl status`、`doctor`、`config show` |
| 搜索（6 维筛选） | `xhsctl search "关键词" [--sort 0..4] [--note-type 0..2] [--note-time 0..3] [--note-range 0..3] [--distance 0..2] [--geo JSON] [--limit N]` |
| 搜索用户 / 联想 / onebox / 筛选 | `search "词" --users`、`discover onebox "词"`、`discover filter "词" --search-id <id>` |
| 笔记与评论 | `note <url|note_id|短序号>`、`note ... --comments --limit 100`、`comments <url|note_id|短序号>`、`sub-comments <引用> <comment_id>` |
| 用户 | `user <url|user_id|me>`（也接受含主页链接的分享文案；`--notes` / `--likes` / `--collects`，`--limit`）；数据接口 406 时可加全局 `--sign-format xyw` |
| 发现 | `discover trending` / `channels` / `board <user_id>` / `dqa <source>` / `suggest "关键词"`；`feed --category food|fashion|cosmetics|movie|career|love|home|gaming|travel|fitness` 热榜频道别名 |
| 选题与对标 | `research "词" [--sort N] [--note-time N] [--note-type N] [--save] [--md file]`、`topic add|list|update|remove|calendar`（`--plan-date` 校验 YYYY-MM-DD）、`benchmark add|list|remove`、`benchmark analyze <user> [--limit N] [--md file]`（只读互动分布/词频/代表笔记 + Markdown 简报）；`overview` 展示待发选题；`creator publish --from-topic` 带入标题/结论并自动关联，`--topic-id` 成功后回写选题为已发布 |
| 蒲公英 / 千帆（只读） | `pgy categories|users|user|fans|fans-history|notes|self-info`、`qf categories|users|user|cooperation|shop|item|fans` |
| Creator 数据分析 | `creator profile`（粉丝/赞藏/等级）、`creator stats --period seven|thirty`（15 项指标 + 每日趋势）、`creator notes --with-metrics --limit N`（单篇浏览/互动/封面点击率）、`creator note-detail <note_id|URL>`（基础/流量来源/人群画像/趋势四段） |
| 批量采集 | `collect note <引用>`（单篇归档，含 note.md）、`collect user <url>`、`collect search "词"`（`--out`、`--limit`、`--with-media`、`--xlsx` 另写 `notes.xlsx`、`--no-detail` 跳过逐条详情快速导出、`--sort/--note-time/--note-type` 筛选） |
| 追踪 / 复盘 | `track <url>`、`track --file <file>`、`track --all [--stale-hours N]`、`report --days 7 [--html file] [--xlsx file]`、`overview [--offline] [--md file]`（本地表现 + 运维状态 + 在线账号/通知，Markdown 概览）、`export`（CSV/JSON/XLSX） |
| 数据库维护 | `db backup --out file`、`db restore file --yes` |
| 素材 / 发布历史 | `asset add|scan|list|remove`、`creator history`、`creator publish ... [--asset-ids 1,2]`、`creator retry <id> --yes`（复用已上传 fileIds 重试提交） |
| 通知 / 私信 / 直播 | `notify unread|mentions|likes|connections|inbox`、`im chats|history|unread|following|inbox`、`live categories|square|room|listen` |
| 下载去水印 | `xhsctl download <url> --out dir` |
| 审计 / 风控 | `xhsctl audit list`、`risk status|verify|clear`（`risk verify --qr` 官方 redcaptcha 扫码验证；`risk verify --qr-out verify.svg` 同时保存 SVG） |
| OpenCLI 桥（可选） | `xhsctl ext status`、`xhsctl ext opencli xiaohongshu <只读命令>`（白名单只读桥接）、`xhsctl ask "问题"`（点点问答，聚合小红书真实帖）；需另装 `npm install -g @jackwener/opencli`，未安装不影响 xhsctl 本体 |
| 终端体验 | `xhsctl completions bash|zsh|fish|powershell|elvish` 输出补全脚本（直接写 stdout） |
| MCP | `xhsctl mcp`（stdio）、`xhsctl mcp --http 127.0.0.1:8765`（非回环需 `--token`） |

所有命令支持 `--format auto|json|table`（`auto`：终端表格、管道 JSON 信封
`{ok, schema_version, data, error, meta}`）。列表命令的 `meta` 常带 `truncated`（触达上限）。
`search` / `user` / `feed` 的 JSON 额外附扁平 `rows`；`note` 附 `summary`——给 Agent 直接消费，不必解析嵌套 `note_card`。

## 退出码

`0` 成功 · `1` 通用 · `2` 用法 · `3` 未登录 · `4` 限流 · `5` 不存在 ·
`6` 风控验证（交人工）· `7` 协议漂移 · `8` 写操作被拦截

## MCP 工具（49 个只读）

- 基础：`xhs_status` · `xhs_doctor` · `xhs_risk_status` · `xhs_get_me` · `xhs_download_note`
- 搜索与发现：`xhs_search_notes` · `xhs_search_users` · `xhs_search_suggest` · `xhs_search_filter` · `xhs_get_trending` · `xhs_search_onebox` · `xhs_get_feed_channels` · `xhs_get_user_board`
- 笔记引用输入：`note` / `comments` / `sub-comments` / `track` / `download` / `collect note` 与 MCP 笔记工具都接受整段分享文案与 `xhslink.com` 短链（自动提取 URL、跟随官方 302、解析 `xsec_token`/`xsec_source`；短链请求计入限流/日预算并受风控守卫约束）。
- 笔记与用户：`xhs_get_note` · `xhs_get_note_comments` · `xhs_comment_analysis` · `xhs_get_user` · `xhs_get_user_notes` · `xhs_get_user_likes` · `xhs_get_user_collects` · `xhs_get_feed`
- 调研与运营：`xhs_research` · `xhs_list_tracked` · `xhs_report` · `xhs_audit_list` · `xhs_list_topics` · `xhs_topic_calendar` · `xhs_list_benchmarks` · `xhs_list_assets` · `xhs_list_publish_history` · `xhs_analyze_user` · `xhs_publish_preview`
- 通知与创作：`xhs_get_notifications` · `xhs_get_notifications_detail` · `xhs_get_inbox` · `xhs_get_creator_me` · `xhs_get_creator_notes` · `xhs_get_creator_topics`
- Creator 数据分析：`xhs_get_creator_profile` · `xhs_get_creator_stats`（period: seven/thirty）· `xhs_get_creator_note_detail`（note_id 或 Creator 详情 URL）· `xhs_get_creator_notes_metrics`
- 私域与竞品：`xhs_live_categories` · `xhs_live_room` · `xhs_im_chats` · `xhs_im_history` · `xhs_pgy_users` · `xhs_pgy_user_detail` · `xhs_qf_users`

写操作（点赞/收藏/评论/关注/私信发送/发布提交/蒲公英邀请）不在 MCP 暴露；`xhs_publish_preview` 是纯本地预览。

## MCP Prompts 与 Resources

除工具外，MCP 服务器还提供 4 个工作流提示词与 4 个本地资源（支持 prompts/resources 的客户端可用）：

- Prompts：`xhs-research-brief`（关键词调研简报）、`xhs-weekly-review`（N 天数据复盘）、`xhs-publish-check`（发布前检查单）、`xhs-account-audit`（账号体检）。
- Resources：`xhsctl://guide`（本指南全文）、`xhsctl://operations`（运营 playbook）、`xhsctl://status`（实时本地状态 JSON）、`xhsctl://doctor`（自检结果）。

## 与 OpenCLI 双向互通（可选）

- **正向桥**：`xhsctl ext opencli xiaohongshu <只读命令>` / `xhsctl ask "问题"`，借用 OpenCLI 的浏览器引擎跑浏览器专属命令（写入/互动命令不在白名单）。
- **反向适配**：仓库 `integrations/opencli/xhsctl/` 把 xhsctl 注册为 OpenCLI 站点（`opencli xhsctl search ...` 等 7 个只读命令），见 `integrations/opencli/README.md`。

## 省上下文示例

```json
{
  "name": "xhs_search_notes",
  "arguments": {
    "query": "露营装备",
    "limit": 20,
    "fields": ["id", "note_card.display_title", "note_card.user.nickname", "note_card.interact_info.liked_count", "xsec_token"]
  }
}
```

- `limit` 会前置到抓取阶段（最多 500）；`fields` 支持点路径；`summary: true` 对笔记条目套用默认摘要字段集。
- 只要标题/互动数时用 `summary: true`；传 `fields` 时以 `fields` 为准。
- `xhs_get_note_comments` / `xhs_get_user_notes` / `xhs_get_user_likes` / `xhs_get_user_collects` 的 `limit` 会限制拉取页数，避免爆款笔记/大账号耗尽日预算。

## 461/471 处置

1. 停止调用（命令已退出码 6，自动写 `~/.xhsctl/risk.json`，后续命令本地拦截，不重试不绕过）。
2. 461/471 是 Web antiSpider 验证，App 通知中心可能无消息；运行 `xhsctl risk verify --qr` 生成官方 redcaptcha 二维码，用官方 App 扫码并在手机确认（人工验证，成功自动解除暂停并限流减半）；或浏览器打开 xiaohongshu.com 完成安全验证。
3. 验证完成后 `xhsctl risk clear`（限流减半 0.5 rps），再用 `xhsctl me` 单条低频确认恢复。
4. **新注册账号注意**：浏览器正常、`me` 正常但数据接口（`user --notes`/`search`）461，且 `risk verify --qr` 提示"平台拒绝为本会话签发验证码"时，多为新号信任分不足被拒自助验证——不是工具坏了。先在官方 App 正常使用数天（完善资料、浏览、发布）再试，期间不要反复触发请求。

## 最佳实践

- 搜索/翻页尽量带 `limit`（默认硬上限 500）；读长评论用 `fields` 裁剪。
- 列表命令（`search` / `feed` / `user --notes|--likes|--collects` / `research`）会把结果写入短序号索引（`~/.xhsctl/index.json`，0600），随后可用 `note 1`、`comments 1`、`sub-comments 1 <comment_id>`；空结果会清空旧索引。
- 只有 `note_id` 且本地无 token 缓存时，会抓取笔记页 HTML 从元数据解析 `xsec_token` 再走正常 API（HTML 请求同样受限流/预算与 461/471 停机约束）。
- 若 `user`/`user --notes` 返回 406（XYS_ 被拒），可显式加 `--sign-format xyw`（只对 `user_posted`/`otherinfo`/`like`/`collect` 生效）；不确定时保持默认。
- 只读查询为主；`creator publish` / `im send` 必须先得到用户明确同意再加 `--yes`（单次执行、留审计）。
- 定时刷新不要做后台循环：需要时手动运行 `xhsctl track --all`（单次幂等）。
- 数据在 `~/.xhsctl/`（`session.json`、`creator_session.json`、`risk.json`、`budget.json`、`xhsctl.db`、`covers/`），勿外传。个人运营资料、声线样本和指标也只留本机 `$XHSCTL_HOME/operator-profile.md` 与私有目录，不得复制到项目仓库、Issue、PR 或公共报告。
- `xhsctl skill install` 安装全部内置模块到 `~/.agents/skills/`，并仅在不存在时生成空白 `$XHSCTL_HOME/operator-profile.template.md`；模板不含任何账号预填信息。
- 项目主页：https://github.com/kabishou11/xhsctl
