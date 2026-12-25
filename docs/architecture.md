# 架构

> 本文件随里程碑更新。当前状态：**M0–M10 完成**（协议核心、PC 读接口、CLI、MCP、Creator 登录/发布、IM/直播、蒲公英/千帆、风控与合规防护、运营化功能集）。

## 1. 仓库形态

一个 Cargo workspace：

```
xhsctl/
├── crates/
│   ├── xhsctl-core/   库：协议、签名、会话状态机、接口域、存储、限流、错误、运营分析
│   └── xhsctl/        二进制：clap CLI 与 MCP 服务（stdio / Streamable HTTP）
├── docs/spec/         上游行为规格（重写的唯一依据）
├── docs/m0/           M0 技术验证与许可报告
├── spikes/            一次性验证程序（不入 workspace）
└── .github/workflows/ CI
```

`xhsctl-core` 的默认 feature `transport` 启用 wreq 传输层（依赖 BoringSSL，需 cmake）；
只使用签名 / 线上形态层的调用方可以关掉它，免去原生依赖。

## 2. 分层

```
┌───────────────────────────────────────────────────────────────┐
│ crates/xhsctl：CLI（40+ 命令）+ MCP（49 只读工具 + 4 Prompts + 4 Resources）│
├───────────────────────────────────────────────────────────────┤
│ 运营层：analytics（复盘）/ publish_check（发布前检查）           │
│         db（SQLite：notes/metrics/audit/topics/benchmarks/     │
│             assets/publish_history）/ model（摘要/聚合/词频）   │
├───────────────────────────────────────────────────────────────┤
│ api/    业务域客户端：pc / pc_auth / pc_login / creator /       │
│         creator_login / live / im / push / pgy / qf / video     │
├───────────────────────────────────────────────────────────────┤
│ params.rs   签名请求参数装配（generate_request_params）          │
├──────────────────────────────┬────────────────────────────────┤
│ session/  会话状态机          │ http/  HTTP 线上形态            │
│  材料表 / tier 决策树 / 状态机 │  28 张头顺序表 / 有序 Cookie    │
│  b1 运行时 / 签名上下文 / 档案 │  契约校验 / wreq 传输层 + WS    │
├──────────────────────────────┴────────────────────────────────┤
│ sign/   纯 Rust 签名（MNS / x-s / x-s-common / b1 / ids / ssk / │
│         profileData / x-rap-param / Creator 上传签名 / XYW）     │
├───────────────────────────────────────────────────────────────┤
│ policy.rs  限流/预算/退避/状态分类   error.rs  退出码 0–8        │
│ store.rs   会话/风控/预算持久化（0600）  vm/ 内嵌 QuickJS        │
├───────────────────────────────────────────────────────────────┤
│ profile.rs  版本常量（webBuild / signVersion / UA / 站点基址）   │
└───────────────────────────────────────────────────────────────┘
```

| 模块 | 职责 | 对应上游 |
|---|---|---|
| `profile.rs` | PC/Creator 版本组与站点基址，`webBuild` 联动 | `state.py` 的 `release` 模板 |
| `sign/` | 全部签名算法，纯函数、无 I/O | `xhs_core/js/*.js`、`xhs_pc/js/profile.js`、xhshow |
| `http/tables.rs` | 28 张请求头顺序表 | `params.py` 的 `*_HEADER_ORDER` |
| `http/cookies.rs` | `HostCookieStore`：按 host 隔离、登记序穿插、双视图 | `xhs_core/cookies.py` |
| `http/mod.rs` | `ordered_wire_headers` 契约校验、选表逻辑 | `xhs_core/http.py` |
| `http/client.rs` | `WireClient`：wreq Chrome 模拟、有序头发送、Set-Cookie、WebSocket | `BrowserHttpClient` |
| `session/` | 材料表 / tier 决策树 / 状态机 / b1 运行时 / 签名上下文 / 设备档案 / DS 锚点 | `state.py` 等 |
| `params.rs` | 校验 + 签名 + 头模板 → 可发送请求 | `generate_request_params` |
| `api/pc.rs` | `PcApi`：40+ PC 读接口、12 步装配、RAP/xy/缓存头、翻页聚合上限 | `XHS_Apis` |
| `api/pc_login.rs` / `api/pc_auth.rs` | 冷启动 9 步、webprofile、二维码/手机号登录、`PcAuth` | `XHSLoginApi` / `XHSPcAuth` |
| `api/creator.rs` / `api/creator_login.rs` | Creator 12 步登录、`_dsf`、读接口、图文/视频发布链 | `XHS_Creator_Apis` / `XHS_Creator_Login_Apis` |
| `api/video.rs` | 自写 MP4（ISO BMFF）解析 → OpenH264 首帧 → JPEG 封面与元数据 | `xhs_creator_util.py` |
| `api/live.rs` / `api/im.rs` / `api/push.rs` | 直播域与消息域 HTTP、手写 protobuf/RWP 帧、RSA 私信、WebSocket 推送客户端 | `XHSLiveAPI` |
| `api/pgy.rs` / `api/qf.rs` | 蒲公英（轻签名）与千帆（无签名）只读客户端 | `PuGongYingAPI` / `QianFanAPI` |
| `store.rs` | 会话 / Creator 会话 / 风控 `risk.json` / 预算 `budget.json`（均 0600） | — |
| `db.rs` | SQLite：notes、note_metrics、audit_log、topics、benchmarks、assets、publish_history | — |
| `analytics.rs` / `publish_check.rs` | 复盘指标（速率/分桶/拐点/排名）与发布前检查清单 | — |
| `model.rs` | 笔记摘要、计数解析、选题与评论聚合、列表去重、路径清洗 | — |
| `download.rs` | 去水印媒体下载（限流 + 日预算 + 张数/体积上限） | `xhs_utils/data_util.py` |
| `vm/` | 内嵌 QuickJS（rquickjs）执行 `websectiga` 与 Creator `_dsf` | `websectiga_cli.js` + `websectiga_env.js` |
| `policy.rs` / `error.rs` | 令牌桶限流 + 日预算、状态分类、退避、461/471 停机；退出码 0–8 | —（上游缺失） |
| `crates/xhsctl/` | clap CLI、rmcp MCP（stdio / Streamable HTTP）、输出信封与退出码 | `main.py` + 各 demo |

## 3. 一次签名请求的数据流

```
调用方（CLI / MCP / core API）
  │  api 路径 + body + method
  ▼
next_sign_context()  →  tier 决策 + 材料选择 + seq 递增
  ▼
params::generate_request_params() → sign_full（MNS → x-s → x-s-common）+ 追踪头 + 头模板
  ▼
http::ordered_wire_headers()  按顺序表校验并重排，违反契约报 Drift
  ▼
acquire_token()              令牌桶 + 日预算（写回 budget.json）
  ▼
WireClient::execute()        wreq（Chrome 模拟、默认头关闭）发出
  ▼
状态分类：2xx 成功 / 429·5xx 退避重试（最多 3 次）/ 461·471 立即 RiskVerify 交人工
  ▼
响应：Set-Cookie → HostCookieStore + profile 回写
```

Creator、直播域、蒲公英、千帆走同一套 `RateLimiter` / `RetryPolicy` / `classify_status` / `RiskVerify`；
直播域的 POST、Creator 发布提交与蒲公英/千帆写方法不自动重试，避免重复写。
PC 请求默认使用 XYS_ 信封；全局 `--sign-format xyw` 时，仅 `user_posted`/`otherinfo`/`like`/`collect`
等白名单数据接口把 `x-s` 替换为 `XYW_` 签名（其余头与头序不变）。

## 4. 设计原则

- **常量外置。** `webBuild`、`signVersion`、UA、TLS 模拟档案全部放进 profile，平台更新改配置不改编译。
- **状态与 I/O 分离。** 会话状态机、设备档案、b1 运行时、analytics、publish_check 都是纯逻辑，可单测。
- **契约显式化。** 头顺序表缺头/多头直接报 `Drift`；写操作单次发送，不自动重发。
- **无 unsafe。** workspace 级 `unsafe_code = "deny"`。
- **默认限流与合规是产品的一部分。** 1 rps / 突发 3 / 日预算 800（跨进程落盘）、
  429/5xx 退避 3 次、461/471 停机并写 `risk.json`、恢复后限流减半。`RateLimiter`
  克隆共享同一桶状态，MCP 常驻服务跨工具调用共用进程级限流器；`WireClient` 按 TLS
  档案缓存底层 `wreq::Client`；响应轮换的 Cookie 立即回写会话文件。
- **写门。** 库层写方法（`send_invite` / `send_comment` / `mark_messages_read` /
  `report_note_metrics` 等）降级为 `pub(crate)` 或标记 `#[doc(hidden)]`，CLI/MCP 不暴露；
  仅 `creator publish` 与 `im send` 保持单次 + `--yes` + 审计。
- **正确性以向量锁定。** KAT 194 项与参考实现逐字节一致；b1 全链对拍；HTTP 线形态本地回显断言；
  冷启动、Creator 登录、发布、直播/私信、推送 WS、合规护栏均有 mock 契约测试。

## 5. 路线图

| 里程碑 | 内容 | 状态 |
|---|---|---|
| M0 | 技术验证、行为规格、许可审计 | 完成 |
| M1 | 地基：签名、HTTP、会话、冷启动链、JS 引擎、限流/错误 | 完成 |
| M2 | PC 核心读接口 + mock 契约测试 | 完成 |
| M3 | CLI、SQLite 指标库、track/report/export、下载 | 完成 |
| M4 | MCP（stdio + HTTP）与 Agent 适配 | 完成 |
| M5 | Creator 登录与图文/视频发布 | 完成 |
| M6 | IM / 直播协议层、HTTP、WebSocket 与 CLI | 完成 |
| M7 | 蒲公英 / 千帆客户端 | 完成 |
| M8 | 发布工程与文档（README、CI、Dockerfile、release） | 完成（musl 交叉构建待真实 tag 验证） |
| M9 | 风控暂停/恢复守卫、真实账号低频只读试运营 | 基础设施完成；真实账号待用户完成 App 验证后 `risk clear` |
| M10 | 运营化：合规护栏、复盘、选题/对标、发布/素材、互动只读、MCP 只读扩展 | 完成 |
