# 真实账号实测记录

> 仅记录测试日期、流程与结果，**不记录**账号标识、Cookie、会话文件内容等个人信息。

## 2026-12-23 · 首次真实账号扫码登录

| 项 | 结果 |
|---|---|
| 构建 | macOS arm64，debug |
| 流程 | `xhsctl login`：匿名冷启动链 9 步（含 `websectiga` 的 QuickJS 执行）→ 二维码创建 → 预检查 → webprofile 指纹上报 → 扫码 → 轮询 `codeStatus=2` → `login/qrcode/status` → `user/me` 验收 → bootstrap → 会话写入 `~/.xhsctl/session.json`（0600） |
| 登录 | **成功**（`user/me` 返回 `guest:false`，会话文件落盘） |
| 只读校验 | `xhsctl status`（本地）、`xhsctl me`（1 次请求）成功 |
| 搜索 | `xhsctl search "<关键词>" --limit 5`（1 次请求）返回 **HTTP 461（antiSpider 风控验证）** |
| 风控处理 | 按合规边界**立即停止**（退出码 6，提示 `xhsctl risk verify` 交人工）：不重试、不绕过、不再继续发请求 |

结论：

- M1 放行条件中的「KAT 全过」「真实账号登录成功」达成；「一次搜索」首次触发 461 风控验证——属于新设备冷启动登录后立即搜索的常见风控信号，客户端按设计停在原地。
- 后续：暂停自动化请求、以官方 App 正常使用为主；如需让搜索恢复，应人工完成 App 内安全验证后再低频重试，不做自动绕过。
- `ApiError::RiskVerify` 已补充 `verifyuuid`/`verifytype` 响应头与响应体摘要，便于人工验证时使用。

## M9 试运营手册（待用户参与）

### 风控暂停 / 恢复状态

- 触发 `461/471` 时 CLI 自动把事件写入 `~/.xhsctl/risk.json`（0600）；之后的业务命令在本地即被拦截（退出码 6），不会继续发请求。
- `xhsctl risk status`：查看暂停/恢复状态与记录到的 `verifyuuid`/`verifytype`。
- `xhsctl risk verify`：显示人工验证步骤（不发任何请求；Web 端 antiSpider 验证可能不会在 App 通知中心出现消息，可在浏览器打开 xiaohongshu.com 触发安全验证并用官方 App 扫码）。
- `xhsctl risk clear`：人工验证完成后解除暂停，并让本机后续 PC/Creator 请求按默认限流的一半（0.5 rps）执行；再次触发风控会重新进入暂停。

### 只读冒烟（默认忽略）

```bash
XHSCTL_LIVE=1 cargo test -p xhsctl --test live_smoke -- --ignored --nocapture
```

流程：`user/me` → 搜索 1 页 → 笔记详情 → 一级评论 1 页 → 用户信息 → 下载 1 张图；使用默认限流，遇 461/471 立即停止并写入 `risk.json`。

### 步骤

1. 账号风控冷却后按 `xhsctl risk status` 确认状态；如仍暂停，先在官方 App 完成安全验证，再 `xhsctl risk clear`。
2. 低频只读验证：`xhsctl me` → `xhsctl search "关键词" --limit 5`（如遇 461 立刻停止，回到上一步）。
3. 若需试点发布：先 `xhsctl creator login`，再 `xhsctl creator publish --dry-run` 核对标题/正文/话题/图片或视频元数据与检查清单，人工确认后才能加 `--yes` 单次发布 1 篇（仅自己可见 `--privacy 1`），观察 48 小时无异常再考虑公开。

## 2026-12-23（稍晚）· M9 低频只读重试

| 项 | 结果 |
|---|---|
| 前置检查 | `xhsctl risk status` 无暂停记录；`xhsctl doctor` 会话文件存在（不含 `acw_tc`，`a1`/`web_session` 齐备） |
| 只读 1 | `xhsctl me`（1 次请求）：成功（`guest:false`，退出码 0） |
| 只读 2 | 间隔 3 秒后 `xhsctl search "咖啡" --limit 5`（1 次请求）：再次返回 **HTTP 461（antiSpider）** |
| 风控处理 | 客户端退出码 6；自动把事件写入 `~/.xhsctl/risk.json`（`active=true`、`status=461`，含响应头 `verifyuuid`/`verifytype` 供人工验证定位）；**未重试、未绕过** |
| 守卫验证 | 再次运行 `xhsctl me` 时被本地守卫直接拦截（退出码 6，未发出任何网络请求） |
| 结论 | 当前账号会话的搜索接口仍处于 461 风控；`me` 可通说明会话有效。暂停自动化请求，需用户在官方 App 内人工完成安全验证后运行 `xhsctl risk clear`（恢复后限流减半为 0.5 rps）再低频观察 |

## 2026-12-24 · M10 合规护栏（未新增真实账号请求）

M10 系列全部用 mock 契约测试与本地测试验证（`governance_mock`、CLI 黑盒、MCP 协议测试、KAT），
**没有在账号风控暂停期间发出任何真实账号请求**（本机 `~/.xhsctl/risk.json` 仍为 active）。

M10 新增护栏（待风控恢复后再做真实账号低频验证）：

- Creator 域（发布链 + 读接口 + 上传 PUT）与直播域（GET 退避 / POST 不重试）、蒲公英/千帆均接入 461/471 识别，触发即退出码 6 并写 `risk.json`；
- 日预算 800 写入 `~/.xhsctl/budget.json`，跨进程生效；风控恢复后减半（0.5 rps）对 Creator 同样生效；
- 翻页聚合有页数/条数上限（`truncated` 标记），评论与下载有默认上限；下载逐 URL 计入限流与预算；
- 写操作继续只有 `creator publish`（发布前 7 项检查未过会阻止 `--yes`）与 `im send`，均单次 + `--yes` + 审计四态；其他库层写方法收口为 `pub(crate)` 写门，MCP 不暴露写工具；
- 真实账号恢复步骤不变：用户在官方 App 完成验证 → `xhsctl risk clear` → `xhsctl me` 单条确认 → 再低频只读；Creator 登录/发布验证仍待用户参与。

## 2026-12-24 · 重新扫码登录后的单次只读验证

| 项 | 结果 |
|---|---|
| 登录 | `xhsctl login` 重新扫码成功，会话写入 `~/.xhsctl/session.json`（qrcode） |
| 解除旧暂停 | `xhsctl risk clear`（恢复后限流减半 0.5 rps） |
| 只读 1 | `xhsctl me`（1 次请求）成功，会话有效 |
| 只读 2 | 间隔 3 秒 `xhsctl search "咖啡" --limit 5`（1 次请求）仍返回 **HTTP 461（verifytype=124，响应体 `{"code":0,"success":true,"data":{}}`）** |
| 处置 | 退出码 6，自动重新写入 `risk.json`（active，含新的 verifyuuid）；未重试、未绕过 |
| 说明 | 461 是 Web 接口 antiSpider 验证，不是账号封禁；App 通知中心没有消息属正常现象，验证入口通常在网页端安全验证二维码；工具本地命令（report/overview --offline/topic/asset/export/db/audit 等）不受影响，联网命令按守卫暂停 |

## 2026-12-24 · 官方 redcaptcha 二维码验证实测

| 项 | 结果 |
|---|---|
| 背景 | 新会话下 `search` / `user_posted` 持续返回 HTTP 461（verifytype=124），App 通知中心无消息 |
| 协议升级 | 搜索改 v1 edith 端点 + 搜索会话缓存/预热；`user_posted` 改 `image_scenes`；登录保存 `web_session_sec`；主接口不发送旧 RAP/xy 头 |
| 风控验证 | `xhsctl risk verify --qr` 成功生成官方 redcaptcha 二维码；用官方 App 扫码并手机确认，服务端返回 status=2 → 4；自动解除暂停（`risk.json` recovered，限流减半 0.5 rps） |
| 验证后只读 1 | `xhsctl user me` 成功 |
| 验证后只读 2 | `xhsctl user me --notes --limit 2` 成功（新版响应：`basic_info` + 扁平 note 条目） |
| 验证后只读 3 | `xhsctl search "咖啡" --limit 5` 成功返回 5 条结果（v1 搜索 + 预热链路） |
| 结论 | 461 属于可恢复的 Web antiSpider 验证；官方二维码人工验证后可恢复正常低频使用，工具继续保持 0.5 rps 降速与本地暂停守卫 |

## 2026-12-24 · Creator 首次扫码登录与单次发布实测

| 项 | 结果 |
|---|---|
| 登录排障 | 修复新版 Creator `_dsf` 返回 `Uint8Array`（QuickJS 转 `Array.from`）；安全 Cookie 门禁兼容新 `gid`（79 字符）；`qrcode_login` 不再吞掉二维码生成错误；`Endpoints.login` 默认修正为 `https://customer.xiaohongshu.com`（Creator CAS 域，避免误打 www 导致异常响应） |
| Creator 登录 | `xhsctl creator login` 展示二维码并等待人工扫码；App 扫码确认后 `[5/5] user/info` 验收通过，保存 `~/.xhsctl/creator_session.json`（含 DS 程序与会话 Cookie） |
| 发布前检查 | 发布包（标题 20 字 / 正文 383 字 / 5 张 1080×1440 PNG / 5 个话题 / `--privacy 1`）`--dry-run` 7 项检查全部通过 |
| 单次发布 | `xhsctl creator publish --yes --privacy 1` 单次执行成功（图文 5 图），返回 `success=true` 与 `note_id`；审计四态出现 `creator_publish attempt → success`，本地 `publish_history` 已登记；未重复提交 |
| 结论 | Creator 登录与图文发布链路已通过真实账号验证（仅自己可见）；后续继续遵守单次、人工确认、审计与限流 0.5 rps 约定 |

## 2026-12-25 · 实测发现并修复的 4 个缺陷

| 项 | 现象 | 根因与修复 |
|---|---|---|
| 搜索时间筛选 | `search --sort 2 --note-time 1` 返回 2–4 天前的笔记（与不带筛选的结果相同） | 根因：搜索会话缓存键只有 关键词/排序/类型，平台把筛选绑定在 `search_id` 上，复用旧会话时新筛选被忽略。修复：`search_session_key` 把 `note_time`/`note_range`/`pos_distance`/`geo` 纳入键（任一不同都开新会话）。实测：同关键词换 `--note-time 3` 后开新会话、结果不同 |
| 笔记页 302 | 仅凭 note_id 解析 `xsec_token` 时 `note page request failed (HTTP 302)` | 根因：新版笔记页无 token 访问会 302 到 `/404?...&error_code=300031`（当前笔记暂时无法浏览）。修复：3xx 文案改为可操作提示（改用带 xsec_token 的分享链接 / 本人笔记先 `user me --notes` 缓存 token）；`ensure_note_token` 与 MCP 3 处先查 `XsecTokenCache`（DB/索引）再走 HTML；`track --all` 走同一链路 |
| Creator 作品列表 | `creator notes` 一直返回 `items: []`（接口本身有数据） | 根因：`get_all_posted_notes` 的 `aggregate()` 把 notes 放在 json 顶层，CLI/MCP 却用 `result.data()`（`json["data"]`）取。修复：统一包在 `data` 下。实测：修复后返回笔记列表，并附带 `view_count`（作品浏览量）、`likes`、`collected_count` 等字段 |
| 发布可见范围 | `creator publish` 默认 `--privacy 1`（仅自己可见）且无任何提醒，容易把"试发"当发布 | 修复：默认改为 `0` 公开；显式 `--privacy 1` 时 dry-run 与发布结果输出 `privacy_warning`（仅自己可见不会进入推荐/搜索） |

同日运维记录：`risk verify --qr` 验证单号放置过久会失效（`redcaptcha qr/init` 只回「为了您的账号安全，请退出应用重新操作」）→ 需 `risk clear` 后用一次只读请求刷新 verifyuuid 再生成二维码；二维码 180 秒过期需用户在场时生成。

## 2026-12-25 · Creator 数据分析接口真实账号验证

| 项 | 结果 |
|---|---|
| 前置检查 | `xhsctl risk status` active=false（此前已官方扫码恢复，保持 0.5 rps 降速）；`xhsctl creator status` 已登录（qrcode，含 DS 程序） |
| 账号资料 | `creator profile` 成功：粉丝 218 / 关注 65 / 获赞与收藏 8507 / 成长等级 1（211/500）、bio 正常归一化 |
| 数据总览 | `creator stats --period seven` 成功：15 项指标齐全（观看 39835、曝光 174356、封面点击率 25.8%、平均观看 13.8s…），日序列 7 个点 |
| 逐篇指标 | `creator notes --with-metrics --limit 2` 成功：`total=97`、`truncated=true`，返回最近两篇的 views/likes/collects/comments/shares/cover_url/date |
| 单篇详情 | `creator note-detail <id>` 成功：返回 note_info（type=NORMAL、desc、cover、post_time）、stats（平台 `-1` 归一化为 null）、audience（`no_data` 提示）与 raw 四段响应 |
| 归一化修正 | 详情 `note_info` 无独立 title 字段，归一化回退 `desc` 首行作为标题；四个请求均计入限流/预算（每次 1 请求） |
| 结论 | Creator Center 数据总览、逐篇指标、单篇详情、账号资料均已在真实账号验证；不依赖浏览器/Node/Chrome 扩展 |

## 2026-12-25 · OpenCLI 反向适配器真实账号端到端验证

| 项 | 结果 |
|---|---|
| 环境 | opencli 2.2.0（npm 临时安装，`OPENCLI_CONFIG_DIR` 隔离目录 + 符号链接 `~/.opencli/clis/xhsctl` → 仓库 `integrations/opencli/xhsctl/`）；`XHSCTL_BIN` 指向本地 debug 二进制 |
| 适配器校验 | `opencli adapter check xhsctl`：7 个命令，0 errors / 0 warnings |
| 前置状态 | `risk status` active=false（0.5 rps 降速）；预算 487/800 |
| 搜索链路 | `opencli xhsctl search "咖啡" --limit 3` 成功：返回 3 条真实笔记行（title/author/likes/collects/url 齐全），信封解析与行映射正确 |
| Creator 链路 | `opencli xhsctl creator-stats --period seven` 成功：15 项指标 + 7 天趋势逐行返回（观看 39835、曝光 174356 等，与同日直连结果一致） |
| 消耗 | 2 个 API 请求（各计 1 次预算），未触发风控 |
| 结论 | 反向适配器（xhsctl 作为 OpenCLI 站点）真实打通；浏览器专属命令仍应走正向桥 `xhsctl ext opencli xiaohongshu ...` |
