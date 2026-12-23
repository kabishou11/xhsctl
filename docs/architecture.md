# 架构

> 本文件随里程碑更新。当前状态：M1 地基进行中（协议核心层已落地，CLI / MCP 尚未接入）。

## 1. 仓库形态

一个 Cargo workspace：

```
xhsctl/
├── crates/
│   ├── xhsctl-core/   库：协议、签名、会话状态机、接口域（后续：存储、限流、错误）
│   └── xhsctl/        二进制：CLI 与 MCP 服务（后续里程碑接入）
├── docs/spec/         上游行为规格（重写的唯一依据）
├── docs/m0/           M0 技术验证与许可报告
├── spikes/            一次性验证程序（不入 workspace）
└── .github/workflows/ CI
```

`xhsctl-core` 的默认 feature `transport` 启用 wreq 传输层（依赖 BoringSSL，需 cmake）；
只使用签名 / 线上形态层的调用方可以关掉它，免去原生依赖。

## 2. 分层

```
┌─────────────────────────────────────────────────────────────┐
│ api/         接口域客户端（当前：pc_login 冷启动链）           │
├─────────────────────────────────────────────────────────────┤
│ params.rs    签名请求参数装配（对应上游 generate_request_params）│
├──────────────────────────────┬──────────────────────────────┤
│ session/  会话状态机          │ http/   HTTP 线上形态         │
│  材料表 / tier 决策树 / 状态机 │  28 张头顺序表 / 有序 Cookie  │
│  b1 运行时 / 签名上下文 / 档案 │  契约校验 / wreq 传输层       │
├──────────────────────────────┴──────────────────────────────┤
│ sign/        纯 Rust 签名（MNS / x-s / x-s-common / b1 /      │
│              ids / ssk / profileData / x-rap-param）          │
├─────────────────────────────────────────────────────────────┤
│ profile.rs   版本常量（webBuild / signVersion / UA / 站点基址） │
└─────────────────────────────────────────────────────────────┘
```

| 模块 | 职责 | 对应上游 |
|---|---|---|
| `profile.rs` | PC/Creator 版本组与站点基址，`webBuild` 联动 | `state.py` 的 `release` 模板 |
| `sign/` | 全部签名算法，纯函数、无 I/O | `xhs_core/js/*.js`、`xhs_pc/js/profile.js`、xhshow |
| `http/tables.rs` | 28 张请求头顺序表 | `params.py` 的 `*_HEADER_ORDER` |
| `http/cookies.rs` | `HostCookieStore`：按 host 隔离、登记序穿插、双视图 | `xhs_core/cookies.py` |
| `http/mod.rs` | `ordered_wire_headers` 契约校验、选表逻辑 | `xhs_core/http.py` |
| `http/client.rs` | `WireClient`：wreq Chrome 模拟、有序头发送、Set-Cookie 提取 | `BrowserHttpClient` |
| `session/material.rs` | MNS 档位材料与 tier 决策树 | `state.py` 的 `mnsStages` / `resolve_mns_tier` |
| `session/state.rs` | `PcSessionState` / `CreatorSessionState` | `state.py` 的 `*SessionState` |
| `session/b1_runtime.rs` | b1 模板常量与 `to_b1_options` | `B1RuntimeState` / `CreatorB1RuntimeState` |
| `session/context.rs` | `next_sign_context` 装配 | `state.py` 的 `next_sign_context` |
| `session/device.rs` | `PcDeviceProfile` 编排（纯状态） | `PcDeviceProfile` |
| `session/dsl.rs` | DS 锚点解析与格式化 | `dsl.py` / `state.py` |
| `params.rs` | 校验 + 签名 + 头模板 → 可发送请求 | `generate_request_params` |
| `api/pc_login.rs` | PC 冷启动链、webprofile、二维码/手机号登录、签名请求编排 | `XHSLoginApi` |
| `api/pc_auth.rs` | `PcAuth`：Cookie 校验、`acw_tc` 抽离、用户 ID 与快照 | `XHSPcAuth` |
| `api/creator.rs` | `CreatorProfile` / `CreatorApi`：Creator 签名装配与读接口（user_info、topic、location、posted notes） | `XHS_Creator_Apis`（子集） |
| `api/pgy.rs` | 蒲公英客户端（轻签名 `x-s`/`x-t` + ensure_ascii JSON） | `PuGongYingAPI` |
| `api/qf.rs` | 千帆客户端（无签名） | `QianFanAPI` |
| `api/pc.rs` | `PcApi`：通用签名请求装配（`_request_params` 12 步）、限流重试、`bootstrap` / `get_user_me` / `search_note` | `XHS_Apis` |
| `store.rs` | 会话持久化（`~/.xhsctl/session.json`，0600） | — |
| `db.rs` | SQLite 指标库（`~/.xhsctl/xhsctl.db`：notes / note_metrics / audit_log） | — |
| `model.rs` | 笔记摘要提取、计数解析、选题聚合（中位数/分位数/词频） | — |
| `download.rs` | 去水印媒体下载（UA + referer 的浏览器式请求） | `download_util.py` |
| `vm/` | 内嵌 QuickJS（rquickjs）执行 `websectiga` 程序；宿主环境 `harness.js` | `websectiga_cli.js` + `websectiga_env.js` |
| `crates/xhsctl/` | 二进制：clap CLI（login/status/me/search/note/user/feed/doctor）+ MCP stdio 服务（13 工具）、输出信封与退出码 | `main.py` + 各 demo |
| `policy.rs` | 令牌桶限流 + 日预算、状态分类、指数退避与 461/471 停机 | —（上游缺失） |
| `error.rs` | 退出码约定（0–8）、错误类别与下一步提示 | —（上游缺失） |

## 3. 一次签名请求的数据流

```
调用方（后续：pc/ 业务接口）
  │  api 路径 + body + method
  ▼
PcDeviceProfile::next_sign_context()
  │  tier 决策（fingerprint_ready → 0301；安全域 → 0201；其余 → 0101）
  │  材料选择（具名档案或三档默认）
  │  mns_seq += 1，version 随机
  ▼
PcDeviceProfile::current_b1()          b1 运行时 → generate_b1
  │
  ▼
params::generate_request_params()
  │  sign_full：MNS 三档 → x-s 信封 → x-s-common
  │  追踪头（x-b3-traceid / x-xray-traceid）
  │  头模板（含 client hints / content-type / xy-direction）
  ▼
http::ordered_wire_headers()           按顺序表校验并重排，违反契约报 Drift
  │  Cookie 由 HostCookieStore::cookies_for_url 按 host 组装
  ▼
http::client::WireClient::execute()    wreq（Chrome 模拟、默认头关闭）发出
  │
  ▼
响应：Set-Cookie → HostCookieStore + PcDeviceProfile::update_cookies
```

## 4. 设计原则

- **常量外置。** `webBuild`、`signVersion`、UA、TLS 模拟档案互相绑定，全部放进
  `ClientProfile` / `ReleaseProfile`，平台更新时改配置不改编译。
- **状态与 I/O 分离。** 会话状态机、设备档案、b1 运行时是纯状态对象，
  不做网络请求，可脱离 HTTP 单测（`session/` 下 30+ 项测试）。
- **契约显式化。** 头顺序表是最核心的风控契约：缺头或多头直接报 `Drift`，
  不做静默兜底。
- **无 unsafe。** workspace 级 `unsafe_code = "deny"`。
- **默认限流是产品的一部分。** 令牌桶（默认 1 rps / 突发 3 / 日预算 800 / 抖动）
  与 429、5xx 的指数退避（最多 3 次）、461/471 立即停机交人工；
  错误按退出码 0–8 分类并带「下一步命令」提示。
- **边界用 trait。** 服务端下发的程序（`websectiga`）通过 `WebsectigaRuntime`
  trait 注入，纯算法层不感知 JS 引擎实现。
- **正确性以向量锁定。** 签名层有 194 项已知答案测试（与参考实现逐字节一致）；
  b1 有「模板 → 选项 → 加密」全链对拍；HTTP 线形态有本地回显服务端断言头序；
  冷启动链有端到端 mock 服务端测试（真实的 X25519 + AES-256-GCM 握手）。

## 5. 路线图

| 里程碑 | 内容 | 状态 |
|---|---|---|
| M0 | 技术验证、行为规格、许可审计 | 完成 |
| M1 | 地基：签名、HTTP、会话、冷启动链、JS 引擎、限流/错误 | 进行中 |
| M2 | 核心读接口 `pc/` + mock 契约测试 | 未开始 |
| M3 | CLI 成型：读命令、输出信封、下载、SQLite、track/report/export | 未开始 |
| M4 | MCP 与 Agent 适配 | 未开始 |
| M5–M9 | Creator、IM/直播、长尾、发布工程、自有账号试运营 | 未开始 |
