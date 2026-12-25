# 上游功能对照表

> 状态只有四种：**已实现**（代码在，尚无专门测试）、**测试通过**（有自动化测试覆盖）、
> **暂缓**（未到对应里程碑）、**不做**（合规边界排除）。
> 当前进度：M0–M10 完成（2026-12-24）——协议核心、PC 读接口、CLI、MCP、Creator 登录/发布（图文+视频）、
> IM/直播、蒲公英/千帆、风控与合规防护、运营化功能集（复盘/选题/发布/互动/MCP）。

## 1. 协议核心层（M1）

| 能力组 | 上游对应 | 状态 | 说明 |
|---|---|---|---|
| 签名：MNS 三档 | `mns.js` / `xhs_core/js` | 测试通过 | KAT 194 项逐字节一致 |
| 签名：`x-s` 信封（含 webSsk x5/x6/x7） | `sign.js` | 测试通过 | 同上 |
| 签名：`x-s-common`（含 x12） | `xs_common.js` | 测试通过 | 同上 |
| 签名：`b1` 采集器 | `b1.js` | 测试通过 | KAT + 模板全链对拍 |
| 标识：`a1` / `webId` / traceid / `search_id` / `xy-direction` | `params.py` | 测试通过 | KAT |
| 握手：SSK（X25519 + AES-256-GCM） | `ssk.py` | 测试通过 | KAT + 冷链 mock 握手 |
| 签名：`profileData`（DES-ECB） | `profile.js` | 测试通过 | KAT |
| 签名：`x-rap-param` | xhshow（MIT） | 测试通过 | KAT 29 项（双源）+ Creator 436B 指纹模板 |
| 线上形态：28 张头顺序表 | `params.py` | 测试通过 | 契约校验 + 本地回显服务端断言 |
| 线上形态：有序 Cookie 存储（host 隔离） | `xhs_core/cookies.py` | 测试通过 | 穿插/登记序/host 只发 `acw_tc` |
| 传输层：Chrome 模拟 + 有序头发送 + WebSocket | `BrowserHttpClient` | 测试通过 | wreq；HTTP/1.1 回显与本地 WS 测试 |
| 会话状态机：材料表 / tier 决策树 / 状态机 / b1 运行时 / `next_sign_context` | `xhs_pc/state.py` | 测试通过 | PC + Creator 两档；B1 全链对拍 |
| 鉴权层：`PcAuth`（构造校验 / `acw_tc` 抽离 / 快照） | `xhs_pc/auth.py` | 测试通过 | 含 bootstrap 与业务层接线 |
| 参数装配：`generate_request_params` | `params.py` | 测试通过 | 校验/签名/头模板 |
| 设备档案：`PcDeviceProfile` | `state.py` | 测试通过 | 构造 / 回写 / 命名 b1 缓存 |
| 登录：PC 冷启动链（9 步）、webprofile、二维码、手机号 | `generate_init_cookies` 等 | 测试通过 | 端到端 mock 服务端；CLI 支持扫码/手机号/Cookie 导入（Cookie 头 / JSON 导出 / Netscape cookies.txt 自动规范化与域名过滤）+ 终端二维码 |
| JS 引擎：`websectiga` 与 Creator `_dsf` | `websectiga_cli.js` | 测试通过 | 内嵌 QuickJS（rquickjs）；合成程序/宿主自查/超时中断测试通过 |
| 限流 / 重试 / 错误退出码 | —（上游缺失） | 测试通过 | 令牌桶 1rps/突发3/日预算800（跨进程 `budget.json`）、429/5xx 退避 3 次、461/471 交人工、退出码 0–8；搜索走新版 v1 edith 接口 + 搜索会话缓存/预热（兼容参考实现最新协议） |
| 风控暂停 / 人工验证交接（`risk status/verify/clear`） | 计划 §5.4 | 测试通过 | `RiskStore`（`risk.json` 0600）；461/471 自动记录并本地拦截（exit 6）；`risk verify --qr` 走官方 redcaptcha 二维码人工确认（不自动重试/不绕过，成功后自动解除并限流减半）；PC/Creator/直播/蒲公英/千帆统一识别 |

## 2. 接口域

| 能力组 | 上游对应 | 状态 | 说明 |
|---|---|---|---|
| 业务：PC 读接口（40+） | `apis/xhs_pc_apis.py` | 测试通过 | 新版协议：搜索 `/api/sns/web/v1/search/notes`（edith，默认 filters + 会话缓存/预热）、`user_posted` 用 `image_scenes`、like/collect 精简 query、首页 image_scenes、搜索用户 `/web_api/sns/v1/search/user_info`；PC 主接口不发送 `x-rap-param`/`xy-direction`； 12 步装配、RAP/xy/`c_device_id`/缓存头、翻页聚合（`aggregate_limits` 页数/条数上限 + `truncated`）、无痕图链接、`og:video` 提取；`risk_qr_verify` 不做（合规） |
| 业务：PC 写接口（点赞/收藏/评论/关注/上报） | 同域 | 不做（上报类收口） | 按合规边界不提供 PC 写接口；`report_note_metrics`/`report_history_web`/`sync_search_history` 降级为 `pub(crate)` 写门 |
| 业务：发现类读接口（热搜/频道/onebox/filter/board/dqa/suggest/用户点赞收藏） | `apis/xhs_pc_apis.py` | 测试通过 | CLI `discover trending/channels/onebox/filter/board/dqa/suggest` 与 `user --likes/--collects`；MCP 对应只读工具；mock 覆盖 board 等 |
| 通知明细（@ / 赞藏 / 新关注 / 未读计数） | `apis/xhs_pc_apis.py` | 测试通过 | CLI `notify mentions/likes/connections/unread/inbox`；MCP 只读工具 |
| 评论聚合（高频词 / 作者回复率 / 待回复清单） | —（上游缺失） | 测试通过 | `model::analyze_comments` + CLI `comments`（`--md` 输出 Markdown 评论简报，表格同步渲染高频词与待回复）；只读，不发回复 |
| Creator 读接口 + `_dsf` | `apis/xhs_creator_apis.py` | 测试通过 | CreatorProfile/CreatorApi；`vm::run_dsf_program`（24B→16B，10s 超时）；Creator Center 数据分析：`get_personal_info` / `get_account_stats` / `get_all_note_analytics` / `get_note_analytics_detail`（`creator profile|stats|note-detail|notes --with-metrics` + 4 个 MCP 工具，mock + 真实账号验证） |
| Creator 登录链（12 步 / 二维码 / 手机号 / user/info） | `apis/xhs_creator_login_apis.py` | 测试通过 + 真实账号验证 | `CreatorLoginClient`；`0201→0101`、406 门禁重试不重签、websectiga 转小写、Creator profileData；CLI 支持扫码与 `--phone`；2026-12-24 修复新版 `_dsf` Uint8Array 输出、gid 79 字符门禁、CAS 登录域 `customer.xiaohongshu.com`，实测扫码登录 + 单次图文发布成功 |
| Creator 发布链（许可/上传/转码/话题/地点/`post_note` 图文 + 视频） | `apis/xhs_creator_apis.py`、`xhs_creator_util.py` | 测试通过 | `upload_media` 签名与 13 项上传头、`getSignature` HMAC-SHA1、436B RAP 模板、发布 Cookie 顺序；图文/视频 body 逐字模板；视频 MP4 解析 + OpenH264 首帧封面 + 转码轮询；写操作单次不重发 |
| `XYW_` 签名（Creator 向量 + PC 数据接口开关） | `xhshow/core/xyw_crypto.py` | 测试通过 | AES-128-CBC/PKCS#7，GET/POST 向量逐字节一致；CLI 全局 `--sign-format xyw` 仅对 `user_posted`/`user/otherinfo`/`note/like/page`/`note/collect/page` 把 `x-s` 换成 `XYW_`（其余头不变，mock 测试覆盖）；默认仍 XYS_，真实账号验证待风控恢复 |
| IM/直播 纯协议层（protobuf/RWP 帧/RSA 私信） | `apis/xhs_live.py` §3.1–§3.5、§3.9 | 测试通过 | `api/im.rs`；信封与帧、事件解码、抓包帧校验、RSAES-PKCS1-v1_5 |
| 直播域 / 消息域 HTTP（`LiveApi`） | `apis/xhs_live.py` §3.6–§3.8、§3.10 | 测试通过 | 直播域自管签名（无 trace、`xy-common-params`、严格头表、限流 + 461/471 + 只读 GET 重试）；消息域复用 `PcApi`；12 个捕获参数型接口具名封装 + 路径常量（写类 `pub(crate)` 写门） |
| RWP WebSocket 推送客户端（`PushClient`） | `apis/xhs_live.py` §3.5 | 测试通过 | 握手/注册/进房/事件流；CLI `live listen` 为有界只读（不调用任何 `send_*`）；`send_*` 写门（仅协议测试保留） |
| IM/直播 CLI | — | 已实现 | `live categories/square/room/listen`、`im chats/history/unread/following/inbox/send`；`im send` 需 `--yes` 单次 + 审计；`chats/history` 输出归一为 `items` |
| 蒲公英（pgy） | `xhs_pugongying_apis.py` | 测试通过 | 签名头（轻量 `x-s`/`x-t`）、ensure_ascii JSON、类目/博主/详情/粉丝/笔记/self_info；令牌桶 + 日预算 + 461/471 识别 + 风控减半；`send_invite` 降级 `pub(crate)` 写门；CLI `pgy` 只读 + MCP 只读工具；`with_base_url` + `XHSCTL_TEST_ENDPOINTS.pgy` 支持本地 mock 端到端（CLI 测试覆盖全部只读子命令） |
| 千帆（qf） | `xhs_qianfan_apis.py` | 测试通过 | 无签名头模板、类目/分页/详情/合作/店铺/商品/粉丝；令牌桶 + 日预算 + 461/471 识别 + 风控减半；CLI `qf` 只读 + MCP 只读工具；`with_base_url` + `XHSCTL_TEST_ENDPOINTS.pgy` 支持本地 mock 端到端（CLI 测试覆盖全部只读子命令） |
| 数据下载（去水印） | `xhs_utils/data_util.py` | 测试通过 | `download.rs`：批量复用客户端、逐 URL 限流 + 日预算、张数/体积上限、视频 `og:video` 兜底 |

## 3. 产品化与运营层（上游普遍缺失）

| 能力组 | 状态 | 说明 |
|---|---|---|
| CLI（login/logout/status/me/search/note/comments/sub-comments/user/feed/doctor/track/report/export/overview/db/audit/config/research/topic/benchmark/discover/pgy/qf/collect/download/creator/asset/live/im/notify/risk） | 测试通过 | 输出信封 `schema_version=1`、退出码 0–8、`--format auto/json/table`；`completions` 输出 bash/zsh/fish/powershell/elvish 补全脚本；搜索支持 6 维筛选；短序号导航（`index.json` 0600，`note 1`/`comments 1`/`sub-comments 1 <cid>`，空列表清空）、裸 note_id 与 `user me`；输入支持整段分享文案与 `xhslink.com` 短链（提取 URL → 官方 302 → 解析 note_id/token/source；短链计入限流预算并受风控守卫约束）；`xsec_token` 缺省时回退索引/已追踪笔记，仍缺失则抓取笔记页 HTML 元数据解析（遇 461/471 仍停机）；`note` / `comments` / `sub-comments` / `track`（单链） / `download` / `collect note` 支持显式 `--xsec-token` / `--xsec-source` 覆盖缓存 |
| 会话/风控/预算/指标库持久化 | 测试通过 | `session.json` / `creator_session.json` / `risk.json` / `budget.json`（0600）；SQLite `xhsctl.db` 表：notes、note_metrics、audit_log、topics、benchmarks、assets、publish_history |
| 数据追踪与复盘 | 测试通过 | `track <url>`、`track --file <file>`（批量，单条失败不影响其他，风险/限流即停）、`track --all [--stale-hours N]`（复用 xsec_token、失效提示重登、跳过新鲜样本；空 token 先解析笔记页 HTML 再回写）、`report`（速率/每日分桶/拐点/陈旧度/同账号排名/互动构成占比/上期等长窗口对比，`--html` 输出自包含 HTML 报告，`--xlsx` 输出 Summary/Notes/Daily 三工作表工作簿）、`export`（快照/`--series`/`--json`/`--xlsx` 无依赖 XLSX 写出，Notes+Series 工作表）、`overview`（本地表现 + 运维状态：风控/预算/发布失败/选题与待发选题/对标 + 在线账号与通知；`--md` 输出 Markdown 概览）、`db backup/restore`（restore 需 `--yes` 并自动备份）；`doctor` 输出 DB 完整性 `db_integrity_ok`、终端 `--format table` 按命令类型渲染 |
| 选题与对标 | 测试通过 | `research`（4 项互动分布 + 词频去停用词 + 去重；`--sort/--note-time/--note-type` 搜索筛选与搜索命令一致；`--save` 入选题库 + `--md` 导出 Markdown 调研简报）、`topic add/list/update/remove/calendar`（本地检索/状态/计划日期，写入时校验 YYYY-MM-DD；内容日历按未来 N 天分组并标逾期、`--md` 输出 Markdown、`--as-of` 可指定基准日；`creator publish --from-topic` 从选题带入标题/结论并自动关联，`--topic-id` / `creator retry` 成功自动标记 published 并回写 note_id）、`benchmark add/list/remove` + `benchmark analyze`（只读抓取对标近期笔记并聚合互动分布/标题词频/代表笔记，`--md` 导出简报）、`collect note/user/search`（用户支持分享文案/链接；搜索支持 `--sort/--note-time/--note-type`；`昵称_user_id/标题_note_id` 目录 + info.json + detail.txt + note.md + CSV + 可选 `--xlsx` notes.xlsx、`--no-detail` 快速模式（不逐条请求详情）+ 可选媒体；详情标题/作者回填） |
| 发布与素材 | 测试通过 | 发布前检查清单（标题/正文/媒体/话题/隐私/定时/重复度）未通过阻止 `--yes`；素材库 `asset add/scan/list/remove`（`asset scan <dir> [--recursive]` 批量登记并回报 skipped；视频封面缓存到 `~/.xhsctl/covers/`）；`--asset-ids` 复用；`creator history` 发布历史（上传产物 + options 持久化）；`creator retry <id> --yes` 复用已上传 fileIds 跳过上传重新提交（`post_note_with_uploads`，图文/视频，单次写操作 + 审计）；发布成功自动入指标库；BMP/TIFF 解析与按文件头识别 MIME |
| 互动与私域（只读） | 已实现 | `notify inbox`（未读计数 + @ + 私信未读聚合）、`comments` 聚合、`im inbox`；只读，不发送 |
| 二次检查 / 审计 | 测试通过 | 写操作四态（attempt/blocked/success/failed）、审计失败 stderr 告警 + 非零退出；`audit list` 可读；`logout`/`creator logout`/`risk clear`/`mcp install`/`skill install`/`db restore`/`login --cookie` 均落审计 |
| MCP：49 个只读工具（stdio + Streamable HTTP） | 测试通过 | 原 13 个 + `xhs_doctor`、`xhs_risk_status`、`xhs_search_filter`、`xhs_get_trending`、`xhs_search_onebox`、`xhs_get_feed_channels`、`xhs_get_user_board`、`xhs_get_user_likes`、`xhs_get_user_collects`、`xhs_get_notifications_detail`、`xhs_get_inbox`、`xhs_comment_analysis`、`xhs_get_creator_me`、`xhs_get_creator_profile`、`xhs_get_creator_stats`、`xhs_get_creator_note_detail`、`xhs_get_creator_notes_metrics`、`xhs_get_creator_notes`、`xhs_get_creator_topics`、`xhs_list_tracked`、`xhs_report`、`xhs_audit_list`、`xhs_list_topics`、`xhs_topic_calendar`、`xhs_list_benchmarks`、`xhs_list_assets`、`xhs_list_publish_history`、`xhs_analyze_user`、`xhs_pgy_users`、`xhs_pgy_user_detail`、`xhs_qf_users`、`xhs_live_categories`、`xhs_live_room`、`xhs_im_chats`、`xhs_im_history`、`xhs_publish_preview`；带 `limit`（前置 + truncated）、`fields`（点路径）、`summary` 与 `readOnlyHint`；另提供 4 个工作流 Prompts 与 4 个本地 Resources（guide/operations/status/doctor） |
| MCP HTTP 安全 | 测试通过 | 默认示例只绑回环；非回环地址必须 `--token`，请求需 `Authorization: Bearer <token>` 或 `x-xhsctl-token` |
| MCP 安装器 / Skill 安装 | 测试通过 | `mcp install --client auto|claude-code|claude-desktop|cursor|gemini|codex`（Codex 写 TOML `[mcp_servers.xhsctl]`，保留其他配置）（写前备份 `.xhsctl.bak`）、`skill install` 到 `~/.agents/skills/xhsctl/` |
| 发布工程（README/SKILL/Dockerfile/install.sh/CI/release） | 已实现 | release.yml 的 musl 交叉构建需在真实 tag 上验证 |

## 4. 合规边界（不做）

| 能力 | 状态 | 说明 |
|---|---|---|
| 无人值守循环 / 自动回复 / 模拟互动 / 多账号矩阵 / 代理池 / 验证码自动绕过 | 不做 | 平台合规边界（见 [compliance.md](compliance.md)） |
| PC 写接口（点赞/收藏/评论/关注/取关） | 不做 | 合规边界排除 |
| 蒲公英 `send_invite`、直播弹幕发送、私信批量发送、已读标记 | 不暴露 | 库内保留但降级 `pub(crate)` 写门；仅既有 `creator publish`（单次 + `--yes` + 审计）与 `im send`（同）保留 |
