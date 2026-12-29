# 代码审查记录（2026-12-24 更新）

> 范围：`crates/xhsctl-core` 与 `crates/xhsctl`。
> 方法：人工通读关键路径 + `clippy -D warnings`（pedantic）+ 微基准 + grep 扫描 + 三份参考仓库对照审计。

## 1. 已修复（性能 / 简洁性 / 合规）

| 发现 | 处理 | 效果 |
|---|---|---|
| `Keystreams::embedded()` 每次签名都 `clone()` 两份密钥流（约 2KB 堆分配 ×2） | 改为返回 `&'static Keystreams`（`LazyLock` 共享） | 每请求少 2 次分配 + 2 次拷贝 |
| `download::download_media_to_dir` 每张图都 `WireClient::new` | 抽出 `fetch_media_with(&WireClient, url)`，一批下载复用一个客户端 | 100 张图从 100 次客户端构造降到 1 次 |
| 新账号/新会话访问 `search`、`user_posted` 返回 461（verifytype=124），且 App 通知中心无消息；参考 CLI 已切到新版协议但 xhsctl 仍用旧接口/旧参数，登录也未保存 `web_session_sec` | 按最新线上行为更新 PC 协议：搜索改 `/api/sns/web/v1/search/notes`（edith，默认 filters，无 session_id；`SearchSessionStore` 10 分钟复用 search_id + onebox/filter 预热 + recommend）、`user_posted` 改 `image_scenes=FD_WM_WEBP`、like/collect 精简 query、搜索用户改 `/web_api/sns/v1/search/user_info`、首页 `image_scenes`、子评论精简 query；PC 主接口不再发送旧 `x-rap-param`/`xy-direction`；登录保存 `web_session_sec`；新增 `risk verify --qr` 官方 redcaptcha 二维码人工验证（成功自动解除暂停并限流减半，不自动重试/不绕过）；mock 测试覆盖 | 真实账号验证通过：验证后 `me`、`user me --notes`、`search --limit 5` 全部成功 |
| Creator / 直播 / 蒲公英 / 千帆域缺少统一限流与 461/471 识别（M10-A 审计） | Creator 走 `RateLimiter`/`RetryPolicy`/`classify_status`/`RiskVerify`（上传 PUT 同规则）；直播 GET 可退避、POST 不重试；pgy/qf 识别 461/471 | 风控承诺与实现一致；写 POST 不会自动重试 |
| 日预算只存在于进程内存（重启归零） | `BudgetStore`（`budget.json` 0600），启动恢复、每次扣令牌写回 | 跨 CLI/MCP 进程共享 800/日预算 |
| 聚合翻页无上限（爆款笔记/大账号可产生数百请求） | `AggregateLimits { max_pages, max_items }`；`Collected.truncated`；`--limit` 前置 + 硬上限 500；`--comments` 默认 100 | 防止一次命令耗尽预算 |
| 审计只写不可读、写失败静默、`im send` 硬编码 ok | `audit_log.state` 四态 + `audit_query` + `audit list`；写操作 `attempt/blocked/success/failed`；审计失败 stderr 告警 + 非零退出；`im send` 按响应判定 | 失败可见、可审计 |
| MCP HTTP 可绑任意地址且无鉴权 | 非回环地址必须 `--token`；`Authorization: Bearer` 或 `x-xhsctl-token` 校验 | 防未授权访问 |
| 库层写方法可被外部直接调用 | `pgy::send_invite`、`live::send_comment`、`pc::report_*`/`sync_search_history*`、`push::send_*`（多数）降级 `pub(crate)` + 写门说明；协议测试用方法 `#[doc(hidden)]` | CLI/MCP 不暴露写面 |
| 媒体下载不受限流/预算/张数约束 | `download_media_to_dir_with`：逐 URL 令牌 + 预算落盘 + 张数 60 / 体积 300 MiB 上限；`cmd_download` 复用 API 限流状态（含减半） | CDN 下载纳入同一护栏 |
| 蒲公英 / 千帆基址硬编码，无法本地 mock 端到端验证 | `PgyClient`/`QfClient` 增加 `with_base_url`，CLI 与 MCP 接线 `XHSCTL_TEST_ENDPOINTS.pgy`；mock 服务端补齐蒲公英/千帆各接口响应；CLI 端到端覆盖 7 个蒲公英与 7 个千帆只读子命令 | 全接口域均有 mock 契约回归 |
| `creator publish` 自动入库的笔记 `xsec_token` 为空，`track --all` 对它必然失败 | `refresh_tracked_notes` 遇到空 token 先调 `resolve_note_token_from_html`（计入限流/预算、461/471 停机）解析后再拉取并把 token 回写库内；mock 端到端覆盖发布→`track --all` | 发布→追踪闭环 | 
| `track --all` 每次全量刷新，刚采样过的笔记也会重复请求浪费预算；`collect` 归档缺人类可读文档 | `track --all --stale-hours N` 按最新样本时间过滤并返回 `skipped_fresh`；`collect` 每篇额外输出 `note.md`（标题/作者/链接/互动/话题/正文/媒体，便于入 Obsidian）；CLI 端到端覆盖 | 省预算 + 归档可读 |
| `scripts/install.sh` 解压后按 `$tmp/xhsctl` 安装，但 release.yml 打包目录是 `xhsctl-<target>/xhsctl`，安装必然失败；且不校验 `.sha256` | 安装脚本改为定位 `xhsctl-<target>/xhsctl`（兼容旧包根目录）、下载并校验 `.sha256`（`shasum`/`sha256sum` 自动选择）、支持 `XHSCTL_DOWNLOAD_BASE` 镜像基址（本地 HTTP 镜像端到端验证）、release 构建加 `--locked` | 安装脚本可用且校验完整性 |
| 对标分析只有 JSON，且归档时间只有毫秒时间戳 | `benchmark analyze --md` 复用通用 `render_notes_brief_markdown` 输出 Markdown 对标简报；`calendar::datetime_from_ms` 提供可读 UTC 时间，collect 的 note.md/detail.txt 与 HTML 报告生成时间改用可读格式；单测与端到端断言 | 输出更易读易交付 |
| CLI 缺少 shell 补全，命令多、上手靠手敲 | 引入 `clap_complete` 并新增 `xhsctl completions bash|zsh|fish|powershell|elvish`（直接写 stdout，不包 JSON 信封，便于重定向）；端到端测试覆盖脚本特征与非法 shell 退出 2 | 终端补全可用 |
| 选题库有 plan_date 但没有日历视图，运营无法按周查看待发与逾期 | 新增 `xhsctl-core::calendar`（UTC 日期/天数互转，闰年与非法日期校验单测）；`topic calendar [--days 30] [--as-of YYYY-MM-DD] [--md file]` 输出按日期分组 + 逾期未完成 + Markdown，表格同步渲染；MCP 同步新增 `xhs_topic_calendar`；端到端测试覆盖 | 内容日历可直接用于选题会 |
| 复盘只有当前窗口增量，无法判断增长加速还是减速 | `analytics::previous_comparison` 对比上一等长窗口互动增量并给出变化；`report` 每行新增 `previous`，HTML 新增“较上期”列，XLSX Notes 新增 `previous_engagement`/`delta_change` 列；单测与端到端断言 | 复盘可看趋势变化 |
| `collect user/search` 对每条结果都拉一次笔记详情，大批量采集耗时且消耗预算 | 新增 `--no-detail` 快速模式：跳过逐条详情请求，直接用列表条目归档（info.json/detail.txt/note.md/CSV/XLSX 一致），与 `--with-media` 互斥；mock 端到端断言无 `/feed` 请求 | 批量导出更快更省预算 |
| 用户只能自己从分享文案里抠 URL 和 `xsec_token`；`xhslink.com` 短链直接报用法错误 | 新增 `extract_first_url` / `is_short_link` / `resolve_short_link`（官方 302 跟随 + 200 HTML 兜底）；`resolve_note_ref` 改为 async，支持整段分享文案、短链、直链、note_id、短序号并把 `xsec_source` 带入请求；短链请求过风控守卫、令牌桶与日预算（`XHSCTL_TEST_ENDPOINTS.short_link` 可 mock）；CLI `note/comments/track/download/collect` 与 MCP `note_ref` 全部接入；`user`/`benchmark` 支持含主页链接的分享文案；CLI/MCP 端到端覆盖 | 粘贴即用，降低上手门槛 |
| 对标账号只能登记清单，无法直接分析其近期内容表现 | `benchmark analyze <url|user_id> --limit N` 复用 `get_user_all_notes` + `analyze_notes`，输出 profile / 互动分布 / 标题高频词 / 按点赞排序的代表笔记；MCP 同步新增 `xhs_analyze_user`（共用 `analyze_user_notes`）；只读、受限流/预算/风控约束；CLI/MCP mock 端到端覆盖 | 对标分析闭环 |
| 调研结果只有 JSON/终端输出，无法直接作为选题简报交付 | `research --md <file>` 输出 Markdown 调研简报（结论、四项互动分布表、标题高频词、按点赞降序的代表笔记与链接）；端到端测试覆盖 | 调研结论可直接入知识库/选题会 |
| MCP 只能看追踪/审计，看不到选题、对标、素材与发布历史，AI Agent 无法闭环规划 | 抽出 CLI/MCP 共用本地列表 helper（`topic_list_data`/`benchmark_list_data`/`asset_list_data`/`publish_history_data`），新增 4 个本地只读工具 `xhs_list_topics`/`xhs_list_benchmarks`/`xhs_list_assets`/`xhs_list_publish_history`（支持 limit/fields/summary，不联网） | MCP 工具 40 个，运营状态全可读 |
| 追踪只能逐条命令或用库内历史刷新，无法从文件批量登记新笔记 | `track --file <file>` 每行一个引用（链接/分享文案/短序号，# 注释），同进程共享限流与预算；单条失败继续并汇总，遇风控/限流立即停止；与 url/--all/--stale-hours 互斥；端到端测试覆盖成功/失败/冲突 | 批量建库更省事 |
| `overview` 只有终端/JSON，无法作为运营周报交付 | `overview --md <file>` 输出 Markdown 运营概览（追踪表现 Top、运维状态、待发选题、账号与通知）；端到端测试覆盖 | 运营周报可直接入知识库 |
| `collect user` 未从分享文案提取链接，`collect search` 不支持搜索筛选 | `collect_user` 接入 `normalize_user_ref`（与 `user`/`benchmark` 一致）；`collect search` 增加 `--sort/--note-time/--note-type` 并回显 `filters`；端到端测试覆盖 | 采集入口一致且可控样本 |
| `doctor` 不检查 DB 完整性，且对 Codex TOML 配置误判未安装 | 新增 `Db::integrity_check` 并在 `doctor` 输出 `db_integrity_ok`；`doctor` 的 `mcp_clients` 识别 TOML `[mcp_servers.xhsctl]`；测试覆盖 | 自检更可信 |
| 评论分析只有 JSON/表格，无法直接转给团队作为回复清单 | `comments --md <file>` 输出 Markdown 评论简报（统计/高频词/待回复表），`--format table` 增加评论分析专用渲染；端到端测试覆盖 | 互动运营交付物 |
| 选题 `--plan-date` 不校验，写错格式后内容日历会静默忽略 | `topic add/update` 写入前校验 `YYYY-MM-DD` 且必须是真实日历日期（复用 `calendar::days_from_date`）；非法值返回用法错误；测试覆盖 add/update 两条路径 | 内容日历数据干净 |
| `login --cookie` 只接受 Cookie 头字符串，浏览器导出的 JSON / Netscape `cookies.txt` 无法直接导入 | `cookies::normalize_cookie_input` 支持 Cookie 头（含 `Cookie:` 前缀）、Cookie-Editor/EditThisCookie JSON（数组/`{cookies}`/简单对象）、Netscape `cookies.txt`（含 `#HttpOnly_`），按小红书域名过滤并保持顺序；`cmd_login_cookie` 接入；单测覆盖各格式与空值 | 浏览器 Cookie 导出可直接登录 |
| `research` 只能按默认综合排序采样，不能限定时间/类型 | CLI 与 MCP `xhs_research` 增加 `sort` / `note_time` / `note_type`（范围收敛到 0–4/0–3/0–2），与 `search` 筛选语义一致；返回 `filters` 便于复现；端到端断言 | 调研样本可定向 |
| MCP 安装器不支持 Codex CLI（TOML 配置） | 引入 `toml_edit`，`mcp install --client codex` / `auto` 读取并合并 `~/.codex/config.toml`，写入 `[mcp_servers.xhsctl]` 且保留原有配置、写前备份、重复安装不重复建表；端到端测试覆盖 | 覆盖主流 AI CLI 接入 |
| 选题→发布仍需手工抄标题和结论 | `creator publish --from-topic <id>` 解析选题关键词/结论作为默认标题/正文（显式 `--title`/`--desc` 优先），自动关联 `topic_id`；冲突/不存在选题/缺少标题分别校验；dry-run 端到端测试覆盖 | 内容日历到发布一键衔接 |
| 选题库与发布、复盘之间缺少闭环 | `creator publish --topic-id` / `creator retry` 成功后自动把关联选题标记 `published` 并写入 note_id/标题（options 落库，重试同样生效）；`overview` 运维块新增按计划日期排序的 `upcoming_topics`（表格同步展示）；`report --xlsx` 输出 Summary/Notes/Daily 三工作表（含速率浮点列） | 调研→选题→发布→复盘串成闭环 |
| 运营导出缺少 Excel 格式（上游也没有） | `xhsctl-core::xlsx` 极简 XLSX 写出器（Stored ZIP + 内联字符串/整数 + 首行冻结 + 自动筛选，零新依赖）；`export --xlsx` 输出 Notes 快照 + 可选 Series 时间序列双工作表；`collect note/user/search --xlsx` 与 CSV 并行写 `notes.xlsx`；标准 `zipfile`/XML 解析验证通过；CLI 端到端覆盖 | 运营表格可直接交付 Excel |
| `collect note`/短序号采集时条目只有 `id` 无卡片，`notes.csv` 与目录名的标题/作者为空 | `collect_items` 在拉取详情后用 `extract_note_summary` 回填缺失的标题/作者（目录名、CSV/XLSX、detail.txt 一致） | 归档信息完整 |
| 素材只能逐个 `asset add`，目录批量登记要手工循环 | 新增 `asset scan <dir> [--recursive] [--tags]`：按扩展名收集、逐文件复用 `inspect_asset_file`（尺寸/视频抽帧/入库），返回 items + skipped；CLI 测试覆盖非递归/递归/坏文件/重复去重 | 素材批量入库 |
| 发布无前置校验/无历史/无素材复用 | `publish_check` 7 项检查（未过阻止 `--yes`）；`publish_history`（含上传产物）；`assets`（含视频封面缓存）；发布成功自动入指标库 | 发布更稳、可追溯 |
| `image_dimensions` 仅 PNG/JPEG/GIF/WEBP 且 MIME 固定 `image/png` | 增加 BMP/TIFF 解析 + `image_mime_type` 按文件头识别 | 上传请求头正确 |
| `xhs_research` 丢弃 analysis、`fields` 仅顶层 | MCP `xhs_research` 返回 analysis + 去重；`fields` 支持点路径；`summary=true` 默认摘要；`limit` 前置 | 省上下文且信息完整 |
| 文档过期/失实（architecture/comparison/parity 多处矛盾） | 统一更新为 M0–M10 实际状态；新增 `config show` 补齐 `policy.rs` 注释中的命令 | 文档与实现一致 |
| PC 数据接口（`user_posted`/`otherinfo` 等）可能拒绝 XYS_（406） | 新增 `SignFormat::Xyw` 与 CLI 全局 `--sign-format xyw`：仅白名单路径把 `x-s` 换成 `XYW_`（GET 查询串拼入内容串），其余头与头序不变；`pc_api_mock` 覆盖 | 显式开关，默认行为不变 |
| 蒲公英 / 千帆客户端未接入令牌桶与日预算 | `PgyClient` / `QfClient` 增加 `RateLimiter` + `BudgetStore`（`with_rate_limit` / `with_budget_store`），CLI/MCP 接线并应用风控减半 | 全接口域限流/预算一致 |
| 发布提交失败后只能整篇重传 | `UploadMediaResult` 可序列化、`post_note_with_uploads` 跳过上传直接提交；`publish_history` 增加 `options` 列并迁移；`creator retry <id> --yes` 复用 fileIds（图文/视频、审计四态、更新指标库）；mock + CLI 测试 | 失败重试不再重复上传 |
| MCP 常驻进程每次工具调用都新建 `PcApi`，令牌桶突发 3 被反复重置（跨调用绕过 1 rps） | `RateLimiter` 内部改 `Arc<Mutex<…>>`，克隆共享同一桶；MCP 模式用进程级 `MCP_SHARED_LIMITER` 贯穿 PC/Creator/蒲公英/千帆；CLI 单次进程保持独立 | 跨工具调用真正共享限流/预算/减半状态 |
| 每次构造 `WireClient::new` 都新建 `wreq::Client`（BoringSSL 初始化 + 连接池） | 进程级按 TLS 档案缓存 `wreq::Client`（`CLIENT_CACHE`），同档案复用 | MCP/批量命令不再重复初始化 TLS 客户端 |
| 服务端轮换的 `Set-Cookie`（`acw_tc`/`webId` 等）只留在内存，退出即丢 | `PcApi`/`CreatorApi` 支持 `with_session_path`，`merge_response_cookies`/`absorb_response` 在收到 Cookie 时立即写回 `session.json`/`creator_session.json`（0600）；解除原会话文件中的陈旧状态 | 跨命令保持最新 Cookie，降低风控信号 |
| CLI / MCP 命令层此前只有离线路由测试（未登录/用法错误），接线与输出形状未被端到端覆盖 | 增加 `XHSCTL_TEST_ENDPOINTS` 显式测试端点开关（未设置时一律线上域名；执行时读取一次）；新增 `tests/common/mod.rs` 本地 mock 服务端；`cli.rs` 覆盖 me/search/note/comments/track/report/user/notify/research 等真实接线，并覆盖 Creator 发布全链路（检查→上传→提交→历史/审计/指标库）与失败后 `creator retry` 复用 fileIds（断言无重复 permit/upload）；`mcp.rs` 覆盖 get_me/search(投影)/comment_analysis/notifications_detail 与跨调用共享限流 | CLI + MCP 读写关键路径端到端回归保护 |

| Creator 新版登录域/JSVMP 兼容 | 实测 `creator login` 失败：`_dsf` 返回 `Uint8Array`、`gid` 长度 79、`Endpoints.login` 误用 www CAS 路径；`qrcode_login` 还吞掉二维码生成错误 | `vm::run_dsf_program` 兼容 `Array.from`；`security_cookie_length_ok` 允许 gid 72..=96；`Endpoints.login` 默认 `https://customer.xiaohongshu.com`；二维码生成错误向上返回 | 真实账号 Creator 扫码登录、`user/info` 验收和单次图文发布通过 |

| MCP 与 CLI 只读能力存在 4 个缺口（onebox / 频道 / 用户 board / 直播分类） | 对齐参考仓库与 CLI 已有能力，新增只读工具 `xhs_search_onebox`、`xhs_get_feed_channels`、`xhs_get_user_board`、`xhs_live_categories`（MCP 41→45，均带 `readOnlyHint`），并更新 CLI/README/文档计数与测试 | MCP 端到端 mock 覆盖新增 4 个工具的真实端点命中 |


## 1.1 第二轮审查：性能 / 安全 / 精简（2026-12-24）

| 发现 | 处理 | 效果 |
|---|---|---|
| `store.rs` 6 处「`fs::write` 后 chmod 0600」非原子：新文件存在短暂权限窗口，进程中断可能留下半截 JSON | 抽出 `write_private`：同目录临时文件 `create_new + 0600` 写入后 rename 覆盖；6 处重复收敛为 1 个 helper；新增权限/无残留测试 | 更安全（消除权限窗口/半截文件）+ 代码更精简 |
| MCP HTTP token 用 `==` 比较存在时序侧信道；非回环允许弱短 token；`Bearer` 只认两种大小写 | `constant_time_eq` 常量时间比较；`Bearer` 大小写不敏感解析；非回环 token 至少 16 字符；补单测与 CLI 端到端测试 | 降低 token 侧信道与弱口令风险 |
| `apply_controls` 字段投影对每条 JSON 整条 `clone()` 后再重建 | `std::mem::take` 原地取出后投影，未命中条目原样放回 | 大列表投影减少一遍 JSON 深拷贝 |
| `export`/`collect` 两处重复 CSV escape；标题/作者等外部字段未防 Excel 公式注入 | 抽出 `csv_field`（引号/双引号转义 + `= + - @ tab CR` 前缀 `'`）；补单测 | 输出更安全 + 去除重复逻辑 |
| `extract_note_summary`/`analyze_notes`/`analyze_comments` 克隆整块 `user`/`interact_info`/`sub_comments`；`extract_xhscdn_urls` 用 `Vec::contains` O(n²) 去重 | 改为借用字段读取；URL 去重改 `HashSet<&str>` 线性化 | 减少堆分配与大响应去重开销 |
| `WireClientError::Transport` 已带「传输失败」，外层再包一次出现「传输失败: 传输失败:」 | 内层 Display 去前缀，`download` 直用点补一次前缀；加单测 | 错误文案统一、少一层噪音 |
| SQLite 备份/恢复文件未收紧权限；无 `busy_timeout`；按时间查询缺少索引 | `Db::open`/`backup_to`/`restore_from` 统一 0600；设置 5s `busy_timeout`；新增 audit/topics/publish_history/assets 索引 | 备份不泄露 + CLI/MCP 并发少 lock 报错 + 查询更快 |

验证：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、KAT 194、b1 链对拍全部通过；release 签名微基准本次测得 ~5.7 µs/次（`next_sign_context` ~0.4 µs）。


## 1.2 第三轮热路径优化（2026-12-24）

| 发现 | 处理 | 效果 |
|---|---|---|
| 翻页聚合（首页推荐 / 用户笔记 / 搜索用户 / 搜索笔记 / 一级评论 / 子评论 / 通知列表）每页都把整个响应数组 `clone()` 后再追加 | 新增 `take_array`：用 `Value::take` 移动响应中的数组字段直接 extend，避免整页 JSON 深拷贝 | 大响应/多页聚合少一遍完整内存拷贝 |
| MCP `list_tools` 每次调用都重新构造 45 个工具的 JSON schema 与描述 | 用 `OnceLock<Vec<Tool>>` 缓存 `build_tools()` 结果，调用时只 clone 轻量的 `Arc` schema 句柄 | MCP 初始化/list_tools 更快 |
| 传输层错误 + 外层 Transport 包装产生重复前缀（已在第二轮修）；本轮继续保持零克隆投影/移动聚合路径 | 回归测试覆盖 | 无回退 |

验证：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿。

## 1.3 第四轮审查：回归护栏 + 热路径 + 样板收敛（2026-12-25）

| 发现 | 处理 | 效果 |
|---|---|---|
| KAT 194 项与 b1 链路对拍只在本地手动跑，CI 完全不执行；`release.yml` 漏传 `.sha256` 导致安装脚本静默跳过校验 | CI 加 `kat` / `b1-chain` step（密钥流用仓库内 `src/sign/data`，完全离线）；release 上传 `dist/*.tar.gz*` 并加产物冒烟（`--version` / `doctor`）与打包后 `shasum -c` 自校验；CI `test` 加 `--locked` | 签名改动有字节级 CI 保护；发布包可校验 |
| 28 张线上头序表只断言长度/部分相对位置，改表内容可静默通过 | `http/tables.rs` 新增 `table_contents_match_spec`：27 张命名表 + `pc_signed_get_mode` 逐项字面量钉死，并断言 4 张别名表与基表相等 | 头序契约不可静默漂移 |
| PC `user/me` 直接 `request_signed` 绕过状态分类，461/471 响应被当成成功继续执行 | `PcApi::get_user_me` 补 `classify_status` + `risk_verify_error`；`governance_mock` 增加 PC / 蒲公英 / 千帆 461/471 用例（`hits == 1` 不重试 + 预算落盘） | 风控停机语义覆盖全客户端 |
| 签名装配层（头集合/顺序/前缀/body/错误分支）无独立护栏；CLI/MCP 层 mock 只记 `METHOD path` | 新增 `tests/sign_assembly.rs`；mock 记录完整 headers/body；补 CLI 信封 5 键与请求形态、预算耗尽退出 4 且 0 请求、审计 `blocked`、MCP 45 工具 schema 黄金快照、limit/fields 边界与跨调用共享限流；会话/索引/风控/备份补齐 0600 权限断言 | 端到端与字节级回归护栏成体系 |
| `ordered_wire_headers` 每项头比较都 `to_lowercase()`（约每请求 500+ 次小分配），并把 order/optional 物化成 `Vec<String>` | 改 `eq_ignore_ascii_case`，仅报错路径生成 `missing`/`unexpected` 文案；补大小写混合/重复头对照测试 | 头装配比较零分配，输出顺序/报错不变 |
| `sign_full` 与 `pack_plaintext` 无条件 `format!("{api}{body}")` 后又丢弃；`x-s`/`x-s-common` Map 未预留容量、`x5` 用 `write!("{byte:02x}")` | 新增 `hash::md5_two` 两段流式哈希；`pack_plaintext` 仅在缺字段时构造 full；Map `with_capacity`、x5 十六进制查表、`XYS_` 前缀直接拼接 | 签名热路径去掉整串分配；KAT 逐字节通过 |
| 每请求 `PcSignContext` 克隆 6 个版本串（UA ~120B、sec-ch-ua ~70B）；`document_cookie()` 每请求重建整张 IndexMap；`cookies_for_url` 每个 cookie 克隆 2 次并排序；`url_host` 每次完整解析 URL | `PcDeviceProfile.release` 与 `PcSignContext` 改用 `Arc` 共享（`web_build` 同步 Arc）；`document_cookie` 缓存并在所有 Cookie 写路径（set/remove/move/update_cookies）失效；Cookie 登记序拆共享/主机两级 HashMap、结果只克隆一次；`url_host` 加 ASCII 域名快路径 | 每请求少数十次分配；Cookie 登记序语义不变 |
| `SignedRequest.body` 对未消费的 body 做白拷贝；`Db::open` 每次重跑整套 DDL/PRAGMA；指标查询每次 `prepare`；`overview` Top5 克隆全部行再排序 | `body` 改 `Cow<'a, str>`；`PRAGMA user_version` 门禁跳过已初始化库（旧库自动迁移并写版本）；`prepare_cached`；Top5 只排序索引后克隆 5 行（稳定排序保持同分原序） | DB/导出/信封路径更省 |
| `print_envelope` 用 `json!({... data: &Value ...})` 触发整树深拷贝；`cached_xsec_token` 在 `collect` 每条笔记循环里都开库 + 解析索引 | 借用 `Serialize` 信封结构体逐字节等价；`XsecTokenCache` 让 collect 循环内数据库/索引只加载一次 | collect/大列表输出省深拷贝与 IO |
| `main.rs` / `mcp.rs` 大量重复样板：`CtlError::new` 151 处、`api_err(&err)` 闭包 ~100 处、`open_db`/`ensure_*`/写文件错误映射、`WireClient::new` + 各错误包装、MCP schema 公共字段重复且每工具克隆整表、store 6 套 JSON 读写 | 给 `CtlError` 加 8 个便捷构造器；`api_err` 改按值并去掉闭包；抽 `open_db` / `ensure_collected` / `ensure_data` / `write_text_file`；`WireClient::open`；MCP `note_ref_props`/`user_ref_props` + `Arc::make_mut` 原地补公共字段；store 抽 `load_private`/`save_private`/`clear_private`；`acquire_with_budget` 统一 4 客户端 | main -243 行、mcp -76 行、store -33 行；错误文案/JSON 形状/权限语义全部保持不变 |
| release 构建无 `[profile.release]`（23.8 MB，无 LTO）；`panic = "abort"` 看似省体积但 rquickjs / rmcp 用 `catch_unwind` 把回调 panic 转错误 | 加 `thin LTO + codegen-units=1 + opt-level=3 + strip="symbols"`；不启用 `panic="abort"`（保持依赖 unwind 语义）；实测 fat LTO 对签名基准无额外收益且构建更慢 | release 二进制 23.8 → **14.6 MB**（Phase 1 实测；4a3f5be 重建后为 16.2 MB） |

验证：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --locked` 全绿；KAT 194 项 + b1 链对拍通过；`bench_sign` 14 项均在基线 4.0x 内（详见 `docs/benchmark.md`）。

## 1.4 第五轮：实测缺陷修复（2026-12-25）

| 问题 | 根因 | 修复 |
|---|---|---|
| `search --note-time 1` 返回几天前的笔记（换筛选无效） | 搜索会话缓存键只有 关键词/排序/类型；平台把筛选绑定在 `search_id` 上，复用不同筛选的会话时新筛选被忽略 | `search_session_key` 把 `note_time`/`note_range`/`pos_distance`/`geo` 纳入键；单测 + mock 断言（换筛选重新预热并换 `search_id`） |
| `track` / `note` 仅凭 note_id 解析 token 时报 `note page request failed (HTTP 302)` | 客户端不跟随重定向；新版笔记页无 token 访问会 302 到 `/404?...&error_code=300031`（当前笔记暂时无法浏览） | 3xx 文案改为可操作提示（带 xsec_token 的分享链接 / 本人笔记先 `user me --notes` 缓存 token）；`ensure_note_token` 与 MCP 3 处先查 `XsecTokenCache` 再走 HTML；`track --all` 复用同一链路 |
| `creator notes` 恒返回空 `items`（接口本身有数据） | `get_all_posted_notes` 的 `aggregate()` 把 notes 放顶层，CLI/MCP 却用 `result.data()`（`json["data"]`）取，永远取不到 | `aggregate()` 统一包在 `data` 下；mock 分页测试；修复后真实返回带 `view_count` 的作品列表 |
| `creator publish` 默认 `--privacy 1`（仅自己可见）且无提醒 | clap 默认沿用上游 demo 的 1，易把"试发"当发布 | 默认改 `0` 公开；显式 `--privacy 1` 时 dry-run 与发布结果输出 `privacy_warning`；README / skill 同步 |
| 文档二进制体积 14.6 MB 与实际不一致 | Phase 1 实测后又有 Phase 2/3 改动 | 4a3f5be 重建实测 16.2 MB，`docs/benchmark.md` 已更新 |

验证：`cargo fmt --all -- --check` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace --locked` 全绿；KAT + b1 链通过；真实账号验证 `creator notes` 返回 30 条（含 `view_count`）、换筛选搜索开新会话、无 token 笔记报错为可操作文案。

## 1.5 第六轮审查：安全加固 + 热路径与编码提速 + 缺陷修复（2026-12-29）

| 发现 | 处理 | 效果 |
|---|---|---|
| `mns 0101` 的 `custom_b58` 每轮 `value.drain(..)` 触发约 200 次 O(n) 内存搬移；`pack_plaintext` / `sign_tier` 对 16B `raw_ds_sig`、24B `material`、异或副本和前缀拼接存在多余堆分配 | `custom_b58` 改游标 + `58^4` 批量短除；`mns` 改栈数组 `[u8; 16]` / `[u8; 24]`、编译期 `const XXTEA_KEY_WORDS`、就地异或与 `custom_b64_into` | `mns 0101` **27.67 → 7.87 µs**（3.5× 提速，allocs 17→7）；`mns 0301` allocs 10→4；`mns 0201` allocs 11→6；KAT 194 逐字节通过 |
| `ordered_wire_headers` 热路径先整表 `clone()` 输入头、校验缺失时重复克隆值、空 `optional` 仍全量小写分配 | 改借用 `(&str, &str)` 切片与热路径零分配校验，空 Cookie/空 `optional` 走快路径，仅输出阶段分配一次 | `ordered_wire_headers` **1.96 → 1.20 µs**，allocs **138 → 51**（-63%），字节 **5913 → 2428 B** |
| `ProfileTemplate::embedded_pc`/`embedded_creator` 每次重解析内嵌 JSON；`encode_profile_data` 为序列化深拷贝整棵 84 字段对象、再拷贝整个 Base64 补零并用 `write!("{byte:02x}")` 格式化 | 模板改 `LazyLock` 返回 `&'static ProfileTemplate`；直接 `serde_json::to_string(fields)`、`as_chunks::<8>()` 零拷贝 DES 块加密 + 十六进制查表 | `profileData` **600.3 → 498.0 µs**（-80 KB/次），登录不再重解析 JSON 模板 |
| 媒体下载 `fetch_media_with` 未校验 URL 协议，且读满整个响应体到内存后才检查 `max_total_bytes`；同名文件防覆盖在循环内改写 `name` 导致生成 `a-1-2-3.jpg` | `validate_media_url` 仅允许 `http`/`https` + 非空主机；`WireClient::execute_bounded` 先验 `Content-Length` 再做剩余字节上限拦截；抽出 `unique_output_path` 顺序生成 `a-1.jpg`/`a-2.jpg` | 防非 HTTP 协议调用、防大响应体先 OOM 再拒、修同名文件链式拼接 Bug |
| `is_short_link` / `resolve_short_link` 未校验 `http`/`https` 协议（如 `ftp://xhslink.com/...` 可通过） | 入口显式限制仅接受 `http`/`https` 且带主机名 | 收紧短链输入边界 |
| 私有目录 `~/.xhsctl` 沿用默认 umask（0755）；`Db::open` 先建库（0644）后 chmod（0600）存在短暂权限窗口 | Unix 新建私有目录改 `DirBuilder::mode(0o700)`；`Db::open` 前用 `create_new + 0o600` 原子预创建空文件 | 消除建库权限竞态与同机列举目录风险 |
| HTTP MCP `constant_time_eq` 长度不等提前返回暴露长度；未拦截浏览器跨站 `Origin`（本地回环易受跨站/DNS 重绑定调用）；无显式请求体上限 | `constant_time_eq` 合并长度异或全量遍历；新增 `guard_http_mcp_request` 拒绝非回环浏览器 `Origin`（403）并限制请求体 1 MiB（413） | 收紧本地/远端 HTTP MCP 安全边界 |

验证：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --locked`、KAT 194 项与 `b1-chain` 对拍、`bench_sign` 14 项全部通过。

## 2. 微基准（本机 macOS arm64 / Apple M5，release，2026-12-25）

| 项 | 平均耗时 | 堆分配 |
|---|---|---|
| `sign_full` + 头模板（业务 POST） | **9.90 µs/次** | 89 次 / 8914 B |
| `next_sign_context`（tier + 材料 + seq） | **0.42 µs/次** | 2 次 / 68 B |
| `mns 0301` / `0201` / `0101` | 1.23 / 2.18 / 53.17 µs/次 | — |
| `x-s-common` | 2.15 µs/次 | 30 次 / 3089 B |
| `b1` / `current_b1` | 18.81 / 18.61 µs/次 | — |
| `profileData`（仅登录链构建） | 1224.37 µs/次 | 3630 次 / 862564 B |
| `x-rap-param`（含 gzip） | 25.24 µs/次 | 30 次 / 306310 B |
| `ordered_wire_headers` / `cookies_for_url` / `url_host` | 4.87 / 1.59 / 0.09 µs/次 | — |

对照：上游每个签名 spawn 一个 Node 子进程（约 200ms 量级）。纯 Rust 签名是它的
约 2 万分之一开销；**吞吐被内置限流（默认 1 rps）有意封顶**，不是瓶颈。

复现：`cargo test -q -p xhsctl-core --release --test bench_sign -- --ignored --nocapture`
（基线：`crates/xhsctl-core/tests/bench_baseline.json`，超过 4 倍即失败）。

## 3. 已守住的约定（审查确认）

- `unsafe_code = "deny"`（全仓 0 处 unsafe）；
- production 代码没有 `TODO` / `FIXME` / `unimplemented!` / `todo!`；
- 裸 `unwrap()` 只出现在 `#[cfg(test)]` 测试里（生产代码用 `?` / `expect("不变量")`）；
- 签名层纯函数、无 I/O；状态机（`session/`）不触网；analytics / publish_check 纯逻辑；
- 错误分类统一走 `error::ErrorKind` → 退出码 0–8，风控错误带 `verifyuuid`/`verifytype` 诊断；
- 所有真实账号测试默认 `#[ignore]`，需 `XHSCTL_LIVE=1` 且风控未暂停。

## 4. 已知技术债 / 后续可做

| 项 | 说明 |
|---|---|
| `api/pc.rs`（3,178 行）、`api/creator.rs`（2,718 行）、`src/mcp.rs`（2,165 行）偏长 | `src/main.rs` 已拆分为 `src/cli/{args,output,auth,browse,analytics,collect,creator,engage,install}.rs`（主入口 8,519 → 616 行）；后续可按同样方式拆分 `api/pc.rs` 与 `mcp.rs` |
| `profileData` 的 `build_profile_fields` 仍深拷贝 84 字段模板 `Map` | 仅登录链低频调用；已缓存模板并消除 `encode_profile_data` 克隆，剩余拷贝属低优先级 |
| `WireClient::execute_bounded` 受 `--locked` 约束未开启 `wreq/stream` | 已先校验 `Content-Length` + 后验体积上限；若未来更新依赖可启用 `wreq/stream` 做真流式分块中止 |
| `live listen` 依赖会话里的 `RWP_LOGIN_TOKEN` | 无令牌时给出重新扫码登录提示；真实直播间事件尚未实测（等待账号风控恢复） |
| 账号粉丝变化 / Creator 后台统计 | 尚未验证接口可得性，未纳入 `overview`（避免臆造数据） |
| release.yml 的 musl 交叉构建 | 尚未在真实 tag 上验证（需 `musl-gcc` + BoringSSL cmake） |
