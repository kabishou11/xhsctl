<div align="center">
  <img src="./docs/assets/banner.svg" alt="xhsctl banner" width="100%">

  # xhsctl

  **小红书运营的 AI 原生控制面**
  一个 Rust 单二进制，同时是 **CLI**、**stdio MCP** 和 **Streamable HTTP MCP**，给人和 AI Agent 用。

  **简体中文** · [English](README.en.md)

  [![CI](https://github.com/kabishou11/xhsctl/actions/workflows/ci.yml/badge.svg)](https://github.com/kabishou11/xhsctl/actions/workflows/ci.yml)
  ![Rust](https://img.shields.io/badge/Rust-stable-orange?logo=rust)
  ![MCP](https://img.shields.io/badge/MCP-stdio%20%2B%20HTTP-blue)
  ![Tools](https://img.shields.io/badge/MCP%20tools-49%20read--only-blueviolet)
  ![Prompts](https://img.shields.io/badge/MCP-4%20prompts%20%2B%2010%20resources-9cf)
  ![OpenCLI](https://img.shields.io/badge/OpenCLI-optional%20bridge%20%2B%20adapter-teal)
  ![Skills](https://img.shields.io/badge/Agent%20skills-2%20bundled-yellow)
  ![License](https://img.shields.io/badge/license-Non--Commercial-red)
  ![Version](https://img.shields.io/badge/version-0.1.0-blue)

  [关于 xhsctl](#about) · [核心能力](#features) · [竞品对比](#comparison) · [快速开始](#quickstart) · [MCP 工具](#mcp) · [数据与安全](#safety) · [路线图](#roadmap) · [交流群](#community) · [支持项目](#sponsor)
</div>

---

<a id="about"></a>
## 关于 xhsctl / About

小红书没有开放完整的内容运营 API。想做一次认真的调研、复盘或发布，通常要在浏览器、零散脚本、表格和多个 AI 工具之间来回切换。

**xhsctl 把这条链路收进一个本地优先的 Rust 控制面：**

- **一个二进制，两种入口**：开发者用 CLI 操作，AI Agent 通过 stdio / Streamable HTTP MCP 调用；同一套能力、同一份本地数据。
- **一条完整运营闭环**：调研 → 选题 → 素材 → 发布 → 追踪 → 复盘，每一步都沉淀在本地 SQLite 与工作目录里。
- **一套安全边界**：限流、日预算、字段裁剪、461/471 人工验证、写操作 dry-run / `--yes` / 审计四态；默认保守，操作可追溯。

> **产品定位：** 不是“批量注册 / 自动互动的营销工具”，而是给开发者、运营者和 AI Agent 使用的**本地优先小红书工作台**。

### 它解决什么问题？

| 常见痛点 | xhsctl 的做法 |
|---|---|
| 签名、Cookie、安全上下文难维护 | 纯 Rust 重写签名与会话状态机，内嵌 QuickJS 执行 JSVMP；无需 Python / Node |
| 脚本、表格、AI 工具各自为战 | 单二进制同时提供 CLI + MCP（49 个只读工具），共享同一套本地数据 |
| 调研完就丢，复盘没有数据 | SQLite 存追踪笔记/时间序列/选题/对标/素材/发布历史；支持 HTML/XLSX 报告 |
| Agent 返回内容太长、烧上下文 | `limit` 前置截断、`fields` 点路径投影、`summary` 摘要字段集 |
| 担心误操作和风控 | 默认限流/日预算；461/471 立即停止交人工；写操作单次 + `--yes` + 审计 |

```text
选题/调研  ──►  search / research / discover / benchmark  ──►  选题库 / 对标库
    │                                                              │
    ▼                                                              ▼
笔记/用户/评论 ◄──  note / comments / user / collect       发布包 / 素材库
    │                                                              │
    ▼                                                              ▼
本地数据层  ──►  track / report / export / overview  ◄──  creator publish（dry-run → --yes → 审计）
```

### 三种典型用法

- **开发者**：终端完成搜索、用户/评论分析、批量采集与 Creator 发布；`--format json` 接入自己的脚本。
- **AI Agent**：通过 MCP 使用 49 个只读工具做调研、竞品分析、选题与复盘；写操作仍交人工在 CLI 确认。
- **运营者**：用 `track` / `report` / `overview` 做周报、月报和选题库，用 `asset` + `creator publish` 管理素材与发布。

### 适合谁

| 适合 | 不适合 |
|---|---|
| 想用 AI Agent 做小红书调研/复盘的开发者 | 想要自动点赞、自动评论、批量私信的人 |
| 需要本地数据资产与周报/月报的运营者 | 想要多账号矩阵、代理池、指纹轮换的人 |
| 需要纯本地、纯 Rust、无 Python/Node 环境的团队 | 期望“全自动托管账号”的用户 |

> 本项目基于非官方接口，仅用于学习交流与个人非商用场景；请遵守平台规则，低频、人工确认使用。

### 60 秒看效果

<img src="./docs/assets/demo.svg" alt="xhsctl terminal demo" width="100%">

**状态 / Status（2026-12-25）**：M0–M10 已完成；PC 扫码登录、官方 redcaptcha 二维码风控恢复、`me` / `user me --notes` / `search`、Creator 扫码登录与单次图文发布、Creator 账号资料/数据总览/逐篇指标/单篇详情已通过真实账号验证。详见 [docs/live-test.md](docs/live-test.md)。

---

<a id="agents"></a>
## 支持的 Agent 客户端 / Works with

`xhsctl` 同时提供 **stdio MCP** 与 **Streamable HTTP MCP**，可直接接入主流 AI Agent：

| Claude Code | Claude Desktop | OpenAI Codex | Cursor |
|:---:|:---:|:---:|:---:|
| <img src="./docs/assets/agents/claude.svg" width="44" alt="Claude Code"><br>**Claude Code**<br><sub>`mcp install` 一键写入</sub> | <img src="./docs/assets/agents/claude.svg" width="44" alt="Claude Desktop"><br>**Claude Desktop**<br><sub>`mcp install` 一键写入</sub> | <img src="./docs/assets/agents/openai.svg" width="44" alt="OpenAI Codex"><br>**OpenAI Codex**<br><sub>`mcp install` 一键写入</sub> | <img src="./docs/assets/agents/cursor.svg" width="44" alt="Cursor"><br>**Cursor**<br><sub>`mcp install` 一键写入</sub> |
| <img src="./docs/assets/agents/zcode.png" width="44" alt="ZCode"><br>**ZCode**<br><sub>stdio MCP 接入</sub> | <img src="./docs/assets/agents/opencode.svg" width="44" alt="OpenCode"><br>**OpenCode**<br><sub>stdio MCP 接入</sub> | <img src="./docs/assets/agents/gemini.svg" width="44" alt="Gemini CLI"><br>**Gemini CLI**<br><sub>`mcp install` 一键写入</sub> | <img src="./docs/assets/agents/mcp.svg" width="44" alt="MCP"><br>**Any MCP Client**<br><sub>stdio / HTTP MCP</sub> |

> 已内置一键写入配置：`claude-code` / `claude-desktop` / `codex` / `cursor` / `gemini`，运行 `xhsctl mcp install --client auto` 会自动检测本机已安装客户端；ZCode、OpenCode、OpenClaw 及其他支持 MCP 的客户端可直接连接 `xhsctl mcp`（stdio）或 `xhsctl mcp --http ...`（Streamable HTTP）。

---

<a id="features"></a>
## 核心能力 / Features

| 模块 | 能力 |
|---|---|
| **协议与签名** | MNS 三档、`x-s` 信封（含 webSsk x5/x6/x7）、`x-s-common`、`b1`、`profileData`、`x-rap-param`、SSK 握手、Creator 上传签名与 `XYW_`；纯 Rust + 内嵌 QuickJS 执行 `websectiga` / Creator `_dsf`；194 项 KAT 逐字节对齐参考实现 |
| **双接口** | 同一个二进制：CLI（`xhsctl`）+ stdio MCP（`xhsctl mcp`）+ Streamable HTTP MCP（`--http`，非回环强制 `--token`） |
| **Agent 上下文控制** | 49 个只读 MCP 工具；列表/检索类支持 `limit`（前置到抓取阶段，超出标 `truncated`）、`fields`（点路径投影，如 `note_card.display_title`）、`summary=true` 默认摘要字段集；`search` / `feed` / `user` / `comments` 另附扁平 `rows`（rank/title/author/likes/collects/comments/url…），`note` 附 `summary` 摘要对象 |
| **运营数据层** | SQLite 存追踪笔记/互动时间序列/审计/选题库/对标账号/素材库/发布历史；`track`、`report`（HTML/XLSX）、`export`、`overview`、`research`、`topic`、`benchmark`、`collect` |
| **Creator 数据分析** | 账号资料（粉丝/关注/获赞/成长等级）、7/30 天数据总览（观看/曝光/封面点击率/完播/互动/涨粉 + 每日趋势）、逐篇指标（观看/点赞/收藏/评论/分享/曝光/涨粉/完播）、单篇详情（基础/互动/观看来源/观众画像/趋势）；`creator profile / stats / note-detail / notes --with-metrics` 与 4 个只读 MCP 工具，纯签名直连无浏览器 |
| **Creator 发布链** | 12 步安全引导、图文与视频发布（MP4 解析 + OpenH264 抽帧封面 + 转码轮询）、话题/地点、素材复用、7 项发布前检查、失败后 `creator retry` 复用已上传 fileIds |
| **风控与合规** | 默认 1 rps / 突发 3 / 日预算 800（跨进程 `budget.json`）；461/471 自动停机并写 `risk.json`；`risk verify --qr` 走官方 redcaptcha 人工扫码；写操作仅 `creator publish` / `im send`，单次 + `--yes` + 审计四态 |

### 项目结构

```text
crates/
├── xhsctl-core/   # 签名/会话/HTTP 传输/API 客户端/SQLite/分析/发布检查/XLSX/视频
└── xhsctl/        # CLI 命令编排 + MCP 服务（49 个只读工具）
docs/              # 架构、行为规格、上游对照、竞品分析、真实账号实测、合规
skills/            # Agent Skills（工具、研究、策略、本人声线、视觉、发布与复盘解耦）
packaging/         # Dockerfile
scripts/           # 安装脚本
spikes/            # 签名向量与基准
```

---

<a id="comparison"></a>
## 竞品对比：为什么是 xhsctl

> 数据快照：2026-12-24（GitHub 公开数据与各项目 README；Star 数为约数）。完整分析见 [docs/comparison.md](docs/comparison.md)。

| 项目 | 语言 / 形态 | Stars | 核心能力 | 定位与短板 |
|---|---|---|---|---|
| **xhsctl（本项目）** | **Rust 单二进制** | 新项目 | **CLI + stdio/HTTP MCP + 本地运营数据层 + 合规护栏** | 仅学习/非商用许可；按合规边界不提供 PC 写接口、自动互动与验证码绕过 |
| [jackwener/OpenCLI](https://github.com/jackwener/OpenCLI) | Node + Chrome 扩展（浏览器桥） | 33.8k | 170+ 站点通用浏览器自动化适配器（含小红书搜索/笔记/评论/用户/Creator 数据分析/发布/评论等） | 依赖 Node 20 + 登录 Chrome + 扩展；小红书为页面抓取/页面内 store（DOM 选中器随改版易碎）；无本地运营数据层与跨进程限流/审计；写操作不受本项目的合规约束 |
| [cv-cat/Spider_XHS](https://github.com/cv-cat/Spider_XHS) | Python + Node | 8.9k | 协议逆向与 API 库：PC/Creator/蒲公英/千帆/直播 IM/下载 | 每请求起多个 Node 进程；无限流、CLI、MCP、审计；无许可证正文 |
| [xpzouying/xiaohongshu-mcp](https://github.com/xpzouying/xiaohongshu-mcp) | Go（Docker / 浏览器插件） | 17.9k | MCP：搜索、帖子详情/评论、图文与视频发布、评论 | 偏 MCP/浏览器方案，无 CLI 与本地运营数据层；部署依赖 Docker/浏览器 |
| [jackwener/xiaohongshu-cli](https://github.com/jackwener/xiaohongshu-cli) | Python | 2.8k | CLI：搜索/阅读/评论/用户/Feed/热榜/互动/Creator 发布/通知 | 需要 Python/uv 环境；无 MCP；无本地运营数据层 |
| [Cloxl/xhshow](https://github.com/Cloxl/xhshow) | Python | 1.1k | `x-s` / `x-s-common` / `a1` / `b1` / `x-rap-param` / XYW 签名库 | 只是签名库，不是完整产品（MIT） |
| [aki66938/XHS_RS_TOOLS](https://github.com/aki66938/XHS_RS_TOOLS) | Rust + Python + Docker | 148 | Rust API 服务 + Python 签名 Agent + 浏览器访客态 | 仍依赖 Python、Docker 与 undetected-chromedriver；无 CLI/MCP |
| [Panniantong/Agent-Reach](https://github.com/Panniantong/Agent-Reach) | Python | 123k | 多平台只读 CLI/MCP（Twitter/Reddit/YouTube/GitHub/B站/小红书等） | 广度型多平台工具，小红书只是可选渠道；不做小红书运营与发布（MIT） |
| [NanmiCoder/MediaCrawler](https://github.com/NanmiCoder/MediaCrawler) | Python | 71.8k（历史） | 多平台爬虫 | 2026-12-08 已归档并删除源码，不再维护 |
| 千瓜、新红、灰豚、蝉小红 | 商业 SaaS | — | 数据分析大盘 | 不做自动化；价格从每月 168 元到 1599 元起（第三方转述，未核实） |

### 功能矩阵（直接竞品 / 主要参考）

图例：✅ 原生支持；◐ 部分支持；— 不提供或不属于定位。

| 能力 | xhsctl | OpenCLI | Spider_XHS | xiaohongshu-mcp | xiaohongshu-cli |
|---|---|---|---|---|---|
| 纯 Rust / 无需 Python、Node、Docker、浏览器 | ✅（QuickJS 内嵌） | —（Node + Chrome 扩展） | — | — | — |
| CLI | ✅ | ✅（170+ 站点适配器） | 脚本 | — | ✅ |
| stdio MCP | ✅ | ◐（Agent 技能 + 浏览器桥） | — | —（HTTP MCP） | — |
| Streamable HTTP MCP | ✅（非回环强制 `--token`） | — | — | ✅ | — |
| PC 只读接口（搜索/笔记/评论/用户/发现/通知） | ✅ | ✅（浏览器 DOM/抓包） | ✅ | ◐ | ✅ |
| Creator 数据分析（账号资料/数据总览/逐篇指标/单篇详情） | ✅（纯 API，CLI + MCP） | ✅（浏览器抓包 + DOM） | ◐ | — | ◐ |
| 扁平化信息行（rank/title/author/likes/collects/comments/url） | ✅（`rows`，同时保留原始 `items`） | ✅ | — | — | ◐ |
| 本地运营数据层（追踪/选题/对标/素材/发布历史/审计） | ✅ | — | — | — | — |
| 限流 / 日预算 / 风控暂停 / 审计 | ✅ | ◐ | — | — | ◐ |
| 浏览器自动化 / 任意站点 | — | ✅ | — | — | — |
| 互动/操作类写能力（评论/关注/删除/草稿） | —（合规边界限制） | ✅ | ✅ | ◐ | ✅ |
| Creator 图文发布 | ✅（单次 + `--yes` + 审计） | ✅ | ✅ | ✅ | ✅ |
| Creator 视频发布 | ✅（MP4 解析 + OpenH264 封面 + 转码轮询） | ✅ | ✅ | ✅ | — |
| 蒲公英 / 千帆只读 | ✅ | — | ✅ | — | — |
| 本地发布前检查与预览 | ✅（7 项检查，未过阻止发布） | — | — | — | — |

**我们相信的 5 件事：**

1. **单二进制，零外部运行时依赖**：不需要 Python / Node / Docker / 浏览器；`websectiga` 与 Creator `_dsf` 由内嵌 QuickJS 执行，194 项 KAT 对齐参考实现。
2. **CLI 与 MCP 共用一套能力**：人用终端，Agent 用 MCP，数据落在同一个本地工作区。
3. **效率来自上下文控制，不是无限抓取**：`limit` / `fields` / `summary` 把 token 花在有效信息上。
4. **本地优先的运营闭环**：选题、对标、素材、发布、追踪、复盘都在本机 SQLite 里留下可复用资产。
5. **合规是产品设计的一部分**：保守限流、预算、风控暂停、写操作人工确认与审计；不做自动互动与多账号矩阵。

**选型建议：** 研究协议/签名 → Spider_XHS + xhshow；只要 Agent MCP → xiaohongshu-mcp；习惯 Python CLI → xiaohongshu-cli；要通用网页/任意站点浏览器自动化 → OpenCLI；多平台只读 → Agent-Reach；要纯 Rust 单二进制 + 无浏览器直连 + Creator 数据分析 + CLI/MCP + 本地运营与合规护栏 → **xhsctl**。

<a id="opencli-bridge"></a>
## 与 OpenCLI 共存（可选浏览器桥）

[OpenCLI](https://github.com/jackwener/OpenCLI)（Node + Chrome 扩展，170+ 站点）与 xhsctl 不是替代关系，而是可以组合的“双引擎”：

- **xhsctl 原生（默认，纯 Rust / 无浏览器）**：签名直连 API、49 个只读 MCP 工具、Creator 数据分析、本地运营数据层、限流/预算/风控/审计。
- **OpenCLI（可选，仅在需要浏览器能力时）**：点点 `ask`、页面级 `suggest` / `live-comments` / 草稿，以及其他非小红书站点。

xhsctl 提供**只读桥**，不会把 Node/Chrome 变成核心依赖：

```bash
npm install -g @jackwener/opencli   # 可选；另需安装 OpenCLI Browser Bridge 扩展
xhsctl ext status                   # 检测 opencli 是否可用及白名单命令
xhsctl ask "上海露营需要注意什么？" --timeout 90 --source-limit 10
xhsctl ext opencli xiaohongshu suggest "露营"
xhsctl ext opencli xiaohongshu live-comments <room-url>
```

边界：

- 只桥接白名单内的小红书只读/问答命令；评论、关注、发布、删除等写入/互动命令**拒绝桥接**。
- 本地处于 461/471 暂停状态时拒绝调用外部小红书桥；OpenCLI 请求不计入 xhsctl 的 `budget.json`，也不产生 xhsctl 审计。
- 不安装 OpenCLI 不影响 xhsctl 任何核心功能；OpenCLI 使用你自己的 Chrome 登录态，隐私与合规由你自行判断。
- Agent 侧可以在同一客户端同时启用 **xhsctl MCP** 与 **OpenCLI 浏览器 skill**：确定性信息查询/数据分析走 xhsctl，浏览器专属能力走 OpenCLI。

### 反向：把 xhsctl 注册为 OpenCLI 站点

仓库内置反向适配器（[integrations/opencli/](integrations/opencli/README.md)），让已有 OpenCLI 工作流的 Agent 直接调用 xhsctl 的纯 API 能力（无浏览器、走 xhsctl 自己的限流/风控）：

```bash
ln -s "$(pwd)/integrations/opencli/xhsctl" ~/.opencli/clis/xhsctl
opencli adapter check xhsctl          # 7 个命令，0 错误
opencli xhsctl search "咖啡" --limit 5
opencli xhsctl creator-stats --period seven
```

提供 `search / note / comments / profile / creator-stats / creator-notes / creator-note-detail` 7 个只读命令；xhsctl 错误自动映射为 OpenCLI 错误码与 sysexits 退出码。已在 opencli 2.2.0 + 真实账号端到端验证。

### 随二进制分发的 Agent Skills

仓库 `skills/` 下的 8 个技能按职责解耦：[`xhsctl`](skills/xhsctl/SKILL.md) 工具用法、[`xhs-operations`](skills/xhs-operations/SKILL.md) 流程入口，以及 research / strategy / voice / visual / publishing / review 六个运营模块。运行 `xhsctl skill install` 一次安装全部模块；MCP 也按模块提供独立资源 URI（`xhsctl://research`、`strategy`、`voice`、`visual`、`publishing`、`review`）。

**减少 AI 腔与保护账号隐私：** 写作技能要求本人一手素材和表达样本；缺少素材时先采访或给结构稿，不编第一人称经历、口头禅和实测数据。账号资料模板只在本机 `$XHSCTL_HOME/operator-profile.template.md` 生成，填好的 profile、样本、账号指标、笔记链接与草稿不得提交到 GitHub；常见私有路径已配置 `.gitignore`，提交前可运行 `scripts/check-public-data.sh`（仍需人工复核）。

---

<a id="upstream"></a>
## 上游吸收核对（截至 2026-12-24）

| 参考仓库（HEAD） | 已吸收内容 | 落地与验证 |
|---|---|---|
| [cv-cat/Spider_XHS](https://github.com/cv-cat/Spider_XHS) `7b5a8f3` | 协议规格（28 张头序表、PC 登录 9 步、Creator 登录 12 步）、PC 读接口、Creator 发布链、蒲公英/千帆、直播/IM、下载 | 纯 Rust 重写；mock 契约 + KAT + 真实账号记录见 [docs/live-test.md](docs/live-test.md) |
| [Cloxl/xhshow](https://github.com/Cloxl/xhshow) `b242a84` | `a1`/`webId`、MNS 三档、`x-s`、`x-s-common`、`b1`、`x-rap-param`、`XYW_` | `crates/xhsctl-core/src/sign/`；KAT 194 项 + b1 链路对拍 |
| [jackwener/xiaohongshu-cli](https://github.com/jackwener/xiaohongshu-cli) `ff27766` | CLI 形态（短序号、输出信封、限流/退避、SKILL）、新版线上协议（搜索 v1 edith + 会话缓存/预热、`user_posted` `image_scenes`、`web_session_sec`、去旧 RAP/xy）、官方 redcaptcha 二维码风控恢复 | 已对齐并扩展；见 `docs/parity.md`、`docs/live-test.md` 与 `33d1d01` |
| [jackwener/OpenCLI](https://github.com/jackwener/OpenCLI)（2026-12-25 观察，Apache-2.0） | Creator Center 数据接口族（`account/base`、`note/analyze/list`、`note/base`、`audience/source*`、`personal_info`）与字段/分页语义 | 纯 Rust 签名直连（无浏览器/Node）实现 `creator profile/stats/note-detail/notes --with-metrics` + 4 个 MCP 工具；mock + 真实账号验证 |

**边界与缺口（诚实说明）：**

- 核心协议、PC/Creator 只读接口、Creator 登录与发布链、蒲公英/千帆、直播/IM、下载均已在 `xhsctl-core` 实现，并有 mock/KAT/真实账号验证记录（逐项见 [docs/parity.md](docs/parity.md)）。
- 真实账号已验证 PC 扫码登录、官方 redcaptcha 风控恢复、`me` / `user me --notes` / `search`、Creator 扫码登录与单次 `--privacy 1` 图文发布、Creator 账号资料/数据总览/逐篇指标/单篇详情（`creator profile/stats/notes --with-metrics/note-detail`）；`live listen`、PC `--sign-format xyw`、蒲公英/千帆只读、Creator 视频发布尚未在真实账号验证。
- 按合规边界刻意不做：PC 写接口、蒲公英 `send_invite`、直播弹幕发送、私信批量发送/已读、无人值守循环、代理池、指纹轮换、验证码自动绕过、多账号矩阵。
- 少数低频辅助接口（`share_code`、`get_widgets`、`worldcup_*`、`*_config`、`celestial_lt`）在 core 中保留/已测试，但未做成日常 CLI/MCP 入口；登录支持官方扫码、手机号与 Cookie 导入，不做浏览器 Cookie 自动提取。

---

<a id="quickstart"></a>
## 快速开始 / Quick start

### 1. 安装

```bash
# 方式 A：GitHub Releases 预编译包（可用 XHSCTL_DOWNLOAD_BASE 指向镜像）
curl -fsSL https://raw.githubusercontent.com/kabishou11/xhsctl/main/scripts/install.sh | bash

# 方式 B：从源码构建（BoringSSL 需要 cmake）
cargo build --release -p xhsctl
./target/release/xhsctl --version

# 方式 C：Docker（数据卷挂载 /data）
docker build -f packaging/Dockerfile -t xhsctl .
docker run --rm -it -v xhsctl-data:/data xhsctl --help
```

### 2. 三分钟上手

```bash
# ① 登录（扫码 / 手机号 / Cookie 导入）并自检
xhsctl login
# 无头/远程环境：把二维码另存为 SVG 图片，浏览器打开即可扫码
# xhsctl login --qr-out login.svg && xhsctl creator login --qr-out creator.svg
xhsctl doctor

# ② 只读调研：搜索 + 互动分布 + 标题词频 + 选题入库
xhsctl research "AI 工具" --limit 20 --sort 2 --note-time 2 --save --md brief.md

# ③ 追踪与复盘
xhsctl track "<分享链接 / 分享文案 / xhslink 短链>"
xhsctl report --days 7 --html report.html
xhsctl overview --days 7 --offline --md overview.md

# ④ 发布前检查（默认 dry-run），确认后单次发布并写审计
xhsctl creator login
xhsctl creator publish --title "标题" --desc "正文" --topics "话题" --images cover.png --dry-run
xhsctl creator publish --title "标题" --desc "正文" --topics "话题" --images cover.png --yes

# ⑤ 接入 AI Agent
xhsctl mcp install --client auto
```

<details>
<summary><b>展开完整命令示例（调研 / 复盘 / 发布 / 互动 / 风控 / MCP）</b></summary>

```bash
# ── 调研、搜索与采集 ─────────────────────────────────────────────
xhsctl discover trending                       # 热搜词；另有 channels/onebox/filter/board/dqa/suggest
xhsctl search "露营装备" --sort 2 --note-time 2 --limit 40   # 6 维筛选
xhsctl note 1                                  # 短序号：最近一次列表的第 1 条
xhsctl note "<整段分享文案 / xhslink.com 短链>"  # 自动提取 URL、跟随 302、解析 xsec_token
xhsctl note <note_id> --xsec-token <token> --xsec-source pc_search
xhsctl comments 1                              # 评论聚合（短序号 / note_id / 链接）
xhsctl sub-comments 1 <comment_id>             # 二级回复
xhsctl user "<user_url>" --likes --limit 50    # 也支持 --notes / --collects
xhsctl user me --notes --limit 20              # 自己的主页
xhsctl feed --category food --limit 20         # 频道别名 food/fashion/gaming 等
xhsctl benchmark add <user_url> --name "对标A" --tags 户外
xhsctl benchmark analyze <user_url|user_id> --limit 30 --md bench.md
xhsctl collect search "露营装备" --limit 10 --out ./collect   # 推荐 --xlsx 写 Excel
xhsctl collect search "露营装备" --no-detail --sort 2 --out ./fast
xhsctl collect note 1 --out ./archive --with-media
xhsctl download "<note_url>" --out ./media     # 图片/视频去水印下载

# ── 数据追踪与复盘 ───────────────────────────────────────────────
xhsctl track "<分享链接 / 分享文案 / xhslink 短链>"
xhsctl track --all                             # 复用库内 xsec_token 批量刷新
xhsctl track --all --stale-hours 24            # 只刷新超过 24 小时未采样的笔记
xhsctl track --file notes.txt                  # 每行一个引用；# 开头为注释
xhsctl report --days 7                         # 速率 / 每日分桶 / 拐点 / 排名
xhsctl report --days 7 --html report.html
xhsctl report --days 7 --xlsx report.xlsx
xhsctl overview --days 7 --offline --md overview.md
xhsctl export --out notes.csv                  # 快照；--series 时间序列；--json；--xlsx
xhsctl topic add "露营装备" --conclusion "中位点赞 300" --plan-date 2026-12-31
xhsctl topic calendar --days 30 --md calendar.md
xhsctl pgy users --limit 20                    # 蒲公英只读
xhsctl qf users --choice -1 --limit 20         # 千帆只读
xhsctl audit list --limit 20                   # 本地写操作审计
xhsctl db backup --out backup.db               # db restore backup.db --yes

# ── Creator 发布与素材 ───────────────────────────────────────────
xhsctl creator login                           # 扫码；或 creator login --phone ...
xhsctl creator status && xhsctl creator notes --limit 20
xhsctl creator topics "露营"                   # 话题搜索
xhsctl asset add a.png --tags 封面             # 素材库（视频自动抽帧封面）
xhsctl asset scan ./素材 --recursive --tags 封面
xhsctl creator publish --from-topic 1 --images a.png          # 从选题带入并关联
xhsctl creator publish --title "视频" --desc "正文" --video demo.mp4
xhsctl creator history --limit 20
xhsctl creator retry <history_id> --yes        # 复用已上传 fileIds 重试

# ── 互动、私信与直播（只读） ────────────────────────────────────
xhsctl notify mentions --limit 20              # mentions/likes/connections/unread/inbox
xhsctl comments "<分享链接/短序号>" --md comments.md
xhsctl im chats --limit 50                     # chats/history/unread/following/inbox
xhsctl live categories && xhsctl live room <room_id>
xhsctl live listen <room_id> --seconds 30      # 有界只读事件统计（不发消息）
xhsctl im send <user_id> --content "你好" --yes  # 写操作：单次 + 人工确认

# ── MCP ─────────────────────────────────────────────────────────
xhsctl mcp                                     # stdio
xhsctl mcp --http 127.0.0.1:8765               # Streamable HTTP（仅回环可省略 --token）
xhsctl mcp --http 0.0.0.0:8765 --token "$(openssl rand -hex 24)"
xhsctl skill install                           # 安装全部 8 个模块 + 本机私有资料空白模板
```

</details>

> 发布默认 dry-run 预览；`--privacy` 默认 `0` 公开（`1` 仅自己可见，输出会给出 `privacy_warning` 提醒不会获得曝光）。发布前 7 项检查未过会阻止 `--yes`。

---

<a id="commands"></a>
## 命令地图

| 场景 | 命令 |
|---|---|
| 登录/状态 | `login` · `logout` · `status` · `doctor` · `config show` · `completions` |
| 调研 | `search` · `note` · `comments` · `sub-comments` · `user` · `feed` · `research` · `discover` · `benchmark` · `collect` · `download` |
| 运营/复盘 | `track` · `report` · `export` · `overview` · `topic` · `db` · `audit` |
| 发布/素材 | `creator`（login/status/me/profile/stats/note-detail/notes --with-metrics/topics/publish/history/retry）· `asset` |
| 私域/竞品 | `notify` · `im` · `live` · `pgy` · `qf` |
| 风控/集成 | `risk`（status/verify/clear）· `mcp` · `skill` · `ask`（可选 OpenCLI 浏览器桥）· `ext` |

所有命令支持 `--format auto|json|table`：终端渲染可读表格，管道输出 JSON 信封 `{ok, schema_version, data, error, meta}`。

| 退出码 | 含义 | 退出码 | 含义 |
|---|---|---|---|
| 0 | 成功 | 5 | 不存在 |
| 1 | 通用错误 | 6 | 风控验证（交人工） |
| 2 | 用法错误 | 7 | 协议漂移 |
| 3 | 未登录 | 8 | 写操作被拦截 |
| 4 | 限流 | | |

---

<a id="mcp"></a>
## MCP 工具（49 个只读）

覆盖 6 类：状态/自检、搜索与发现、笔记与用户、调研与运营、通知与创作、私域与竞品。列表/检索类工具按需支持 `limit` / `fields` / `summary`；写操作（点赞、评论、关注、私信发送、发布提交、蒲公英邀请）**刻意不在 MCP 暴露**。

除工具外，服务器还提供 **4 个工作流 Prompts** 与 **10 个本地 Resources**（支持 prompts/resources 能力的客户端可用）：

- **Prompts**：`xhs-research-brief`（关键词调研简报）、`xhs-weekly-review`（N 天数据复盘）、`xhs-publish-check`（发布前检查单）、`xhs-account-audit`（账号体检）。
- **Resources**：`xhsctl://guide`、`xhsctl://operations`、`xhsctl://research`、`xhsctl://strategy`、`xhsctl://voice`、`xhsctl://visual`、`xhsctl://publishing`、`xhsctl://review`，以及 `xhsctl://status` / `xhsctl://doctor`。运营模块可独立读取，避免每个任务都加载全量 playbook。

<details>
<summary><b>查看全部 49 个只读工具</b></summary>

- 基础：`xhs_status` · `xhs_doctor` · `xhs_risk_status` · `xhs_get_me` · `xhs_download_note`
- 搜索与发现：`xhs_search_notes` · `xhs_search_users` · `xhs_search_suggest` · `xhs_search_filter` · `xhs_get_trending` · `xhs_search_onebox` · `xhs_get_feed_channels` · `xhs_get_user_board`
- 笔记与用户：`xhs_get_note` · `xhs_get_note_comments` · `xhs_comment_analysis` · `xhs_get_user` · `xhs_get_user_notes` · `xhs_get_user_likes` · `xhs_get_user_collects` · `xhs_get_feed`
- 调研与运营：`xhs_research` · `xhs_list_tracked` · `xhs_report` · `xhs_audit_list` · `xhs_list_topics` · `xhs_topic_calendar` · `xhs_list_benchmarks` · `xhs_list_assets` · `xhs_list_publish_history` · `xhs_analyze_user` · `xhs_publish_preview`
- 通知与创作：`xhs_get_notifications` · `xhs_get_notifications_detail` · `xhs_get_inbox` · `xhs_get_creator_me` · `xhs_get_creator_profile` · `xhs_get_creator_stats` · `xhs_get_creator_note_detail` · `xhs_get_creator_notes_metrics` · `xhs_get_creator_notes` · `xhs_get_creator_topics`
- 私域与竞品：`xhs_live_categories` · `xhs_live_room` · `xhs_im_chats` · `xhs_im_history` · `xhs_pgy_users` · `xhs_pgy_user_detail` · `xhs_qf_users`

</details>

---

<a id="optional-services"></a>
## 可选第三方服务 / Optional integrations

> 以下为独立第三方商业服务，不属于 xhsctl 核心依赖，也不在 xhsctl 的非商用许可范围内；作者可能从推荐链接获得佣金。xhsctl 不会自动调用这些服务，也不会在遇到 461/471 时自动切换；是否使用、数据与平台合规请自行判断。

### EveryInfra（小红书公开数据 REST / MCP）

[![EveryInfra API (optional · affiliate)](https://img.shields.io/badge/EveryInfra-Optional%20API%20%C2%B7%20Affiliate-2ea44f?style=flat-square)](https://everyinfra.com/claim/xhsctl)

- 提供小红书公开页面结构化 JSON（23 项只读接口，核心能力约 $5.56/千次起；视频文稿、蒲公英内容广场等价格不同，失败同步调用不扣费，具体以官网条款为准）。
- 使用独立 API Key 与预付费余额，不需要提供本地小红书 Cookie；MCP 端点 `https://api.everyinfra.com/mcp/all`，REST 入口 `POST https://api.everyinfra.com/api/v1/social`。
- 可选入口：[everyinfra.com/claim/xhsctl](https://everyinfra.com/claim/xhsctl)（首次充值多送 10%，最高 $10；作者可能获得推广佣金）。
- 提醒：不要把 API Key、本地 Cookie 或敏感查询发给第三方；第三方数据来源与平台条款合规性请自行核实。

---

<a id="safety"></a>
## 数据与账号安全

### 数据落盘位置（`~/.xhsctl/`，可用 `XHSCTL_HOME` 覆盖）

| 文件 | 内容 | 权限 |
|---|---|---|
| `session.json` | PC 会话（Cookie / localStorage / dsl / user_id） | 0600 |
| `creator_session.json` | Creator 会话（含 dsl / ds_program） | 0600 |
| `risk.json` | 风控暂停/恢复状态（461/471 触发） | 0600 |
| `budget.json` | 当日已用请求数（跨进程预算） | 0600 |
| `xhsctl.db` | 追踪笔记、互动时间序列、审计、选题库、对标、素材库、发布历史 | 0600 |
| `index.json` | 最近一次列表结果索引（`note 1` / `comments 1` / `sub-comments 1 <cid>`） | 0600 |
| `covers/` | 素材库视频封面缓存（JPEG） | — |

### 多账号 / 工作区隔离（手动）

`xhsctl` 按**单账号**设计，不提供多账号矩阵、自动切换、代理池、指纹轮换或自动互动。若你本人因学习/研究需要保留多个账号的本地数据，可用 `XHSCTL_HOME` 隔离（会话、风控、预算、数据库、索引、发布历史互不串用）：

```bash
XHSCTL_HOME=~/.xhsctl-new xhsctl login
XHSCTL_HOME=~/.xhsctl-new xhsctl status
XHSCTL_HOME=~/.xhsctl-new xhsctl creator login
```

- 同一工作区只放一个账号；不要把 A 账号的 Cookie 复制给 B 账号。
- 同一设备/IP 下多账号仍可能被平台关联；xhsctl **不做防关联**，也不承诺“账号绝对安全”。
- 安全建议：官方 App 扫码/本人确认；单账号低频使用；不批量关注/点赞/评论/私信；不搬运重复内容。

### 461/471 处置三步

1. 命令以退出码 **6** 停止，自动写入 `~/.xhsctl/risk.json`（含 `verifyuuid` / `verifytype`），后续本地拦截，不重试不绕过。
2. 运行 `xhsctl risk verify --qr` 生成官方 redcaptcha 二维码，用官方 App 扫码并在手机确认（成功后自动解除暂停并限流减半）。
3. 如需手动解除用 `xhsctl risk clear`；先 `xhsctl me` 单条低频确认，再逐步恢复只读操作。

> `note` / `comments` / `sub-comments` / `track` / `download` / `collect note` 与 MCP 笔记工具支持分享链接、整段分享文案、`xhslink.com` 短链与显式 `--xsec-token` / `--xsec-source`；短链请求同样计入限流/日预算并受风控守卫约束。

---

<a id="roadmap"></a>
## 产品状态与路线图 / Roadmap

**已完成（2026-12-24）**

- M0–M10：签名/会话/协议、PC 只读、Creator 登录与图文/视频发布、IM/直播、蒲公英/千帆只读、MCP 49 个只读工具、运营化数据层、限流/预算/审计/风控护栏。
- 真实账号验证：PC 扫码登录、官方 redcaptcha 二维码恢复、`me` / `user notes` / `search`、Creator 扫码登录与单次图文发布。

**下一步计划**

- 浏览器 Cookie 安全导入与工作区会话 TTL 提示；
- 缓存 `xsec_token` 失效时的安全刷新（遇 461/471 仍停机）；
- 评论原始数据导出（CSV/XLSX）；
- `research` / `collect search` / MCP 对齐 6 维筛选与频道别名一致化；
- 更多真实账号场景验证：`live listen`、`--sign-format xyw`、蒲公英/千帆只读、Creator 视频发布。

---

## 诚实限制 / Known limitations

- 基于非官方逆向接口，不保证协议长期有效；可能触发 461/471 验证或账号风险，请遵守平台规则并低频使用。
- 真实账号验证范围见 [docs/live-test.md](docs/live-test.md)；未验证能力以 mock 测试为主，文档不臆造数据。
- KAT 194 项依赖外部向量文件（`spikes/sign/vectors/`），默认 `ignored`；CI 执行 `cargo fmt` / `clippy` / `cargo test --workspace`。
- 单账号工具，不做多账号矩阵；不支持浏览器 Cookie 自动提取（可用 `login --cookie` 导入）。
- 本地 `~/.xhsctl/` 下会话、`risk.json` 与 `xhsctl.db` 含敏感信息（0600），请勿提交或分享给他人。

---

## 开发与质量 / Development

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked

# KAT 194 项签名逐字节 + b1 链路对拍（密钥流用仓库内 sign/data，可完全离线跑；CI 同样执行）
XHSCTL_KAT_VECTORS=$PWD/spikes/sign/vectors/core_vectors.json \
XHSCTL_KAT_KEYSTREAMS=$PWD/crates/xhsctl-core/src/sign/data \
XHSCTL_RAP_VECTORS=$PWD/spikes/sign/vectors/rap_vectors.json \
cargo test -p xhsctl-core --test kat -- --ignored

XHSCTL_B1_CHAIN_VECTORS=$PWD/spikes/sign/vectors/b1_chain.json \
cargo test -p xhsctl-core --lib pc_login_chain -- --ignored
```

- 测试：单元/集成/CLI/MCP mock 端到端 / KAT / b1 链路对拍（后两者已在 CI 中执行）。
- 依赖：wreq、rmcp、rquickjs、rusqlite、openh264、jpeg-encoder、qrcode、clap_complete、toml_edit 等。

---

<a id="community"></a>
## 交流群 / Community

**群名：`xhsctl · AI Agent 与小红书实战群`**

交流范围：`xhsctl` 安装/使用/MCP 接入/协议签名问题、AI Agent 与开源工具、小红书合规运营与数据复盘。
不欢迎：黑灰产、刷量/互赞、代理池/验证码绕过、广告刷屏与站外引流。

**加入方式：** 直接扫描下方群二维码加入；也欢迎先在 [Issues](https://github.com/kabishou11/xhsctl/issues) 提问或反馈。

<div align="center">
  <img src="./docs/assets/community-qr.png" width="280" alt="xhsctl · AI Agent 与小红书实战群 群二维码">
  <p><sub>群二维码有效期至 2026-12-31；如提示过期，欢迎在 <a href="https://github.com/kabishou11/xhsctl/issues">Issues</a> 留言或提醒作者更新。</sub></p>
</div>

---

<a id="sponsor"></a>
## 支持本项目 / Sponsor

如果 `xhsctl` 对你有帮助，欢迎 ⭐ **Star / Watch**、提 **Issue / PR**，或请作者喝一杯奶茶（自愿支持）：

<div align="center">
  <img src="./docs/assets/donate-alipay.jpg" width="300" alt="支付宝收款码">
  &nbsp;&nbsp;&nbsp;
  <img src="./docs/assets/donate-wechat.jpg" width="300" alt="微信收款码">
  <p><sub>支付宝 &nbsp;·&nbsp; 微信</sub></p>
</div>

> 收款码仅用于自愿支持；交流群入口见上方，支持不影响功能与许可。本项目为非商用学习许可，不提供付费服务或收益承诺。

---

<a id="star-history"></a>
## Star 趋势 / Star History

<a href="https://www.star-history.com/?type=date&repos=kabishou11%2Fxhsctl">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=kabishou11/xhsctl&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=kabishou11/xhsctl&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=kabishou11/xhsctl&type=date&legend=top-left" />
 </picture>
</a>
---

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

<a id="docs"></a>
## 文档与链接

- [架构设计](docs/architecture.md)
- [竞品对比](docs/comparison.md)
- [合规说明](docs/compliance.md)
- [上游功能对照表](docs/parity.md)
- [真实账号实测记录](docs/live-test.md)
- [基准方法](docs/benchmark.md)
- [代码审查记录](docs/code-review.md)
- [行为规格（`docs/spec/`）](docs/spec/00-overview.md)
- [Agent Skills：模块列表与隐私/声线原则](skills/README.md)
- [工具用法](skills/xhsctl/SKILL.md) · [运营流程入口](skills/xhs-operations/SKILL.md) · [本人声线写作](skills/xhs-voice/SKILL.md)
