<div align="center">
  <img src="./docs/assets/banner.svg" alt="xhsctl banner" width="100%">

  <h1>xhsctl</h1>

  <p><strong>小红书纯 Rust 单二进制 CLI &amp; MCP Server</strong><br>
  零 Python / Node / 浏览器依赖 · 微秒级协议签名 · 49 个只读 MCP 工具 · 本地 SQLite 运营闭环</p>

  <p><strong>简体中文</strong> · <a href="README.en.md">English</a></p>

  <p>
    <a href="https://github.com/kabishou11/xhsctl/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/kabishou11/xhsctl/ci.yml?branch=main&style=flat-square&label=CI" alt="CI"></a>
    <img src="https://img.shields.io/badge/Rust-single%20binary-ea580c?style=flat-square&logo=rust&logoColor=white" alt="Rust">
    <img src="https://img.shields.io/badge/MCP-49%20read--only%20tools-6366f1?style=flat-square" alt="MCP">
    <img src="https://img.shields.io/badge/Skills-8%20modular-eab308?style=flat-square" alt="Skills">
    <img src="https://img.shields.io/badge/Signing-~8.6%20%C2%B5s%20%7C%20194%20KAT-10b981?style=flat-square" alt="Signing">
    <img src="https://img.shields.io/badge/License-Non--Commercial-ef4444?style=flat-square" alt="License">
  </p>

  <p>
    <a href="#quickstart">快速开始</a> ·
    <a href="#agents">Agent 接入</a> ·
    <a href="#comparison">竞品对比</a> ·
    <a href="#features">核心能力</a> ·
    <a href="#mcp">MCP &amp; Skills</a> ·
    <a href="#safety">安全边界</a> ·
    <a href="#community">交流群</a> ·
    <a href="#sponsor">支持项目</a>
  </p>
</div>

---

<table>
  <tr>
    <td width="25%" valign="top">
      <strong>⚡ 纯 Rust · 零外部依赖</strong><br>
      <sub>单文件 ~16 MB，内嵌 QuickJS 与 Chrome TLS 指纹；无需 Python / Node / Docker / 浏览器。单次签名 <strong>~8.6 µs</strong>，194 项 KAT 逐字节对齐。</sub>
    </td>
    <td width="25%" valign="top">
      <strong>🤖 AI Agent 原生接入</strong><br>
      <sub>同时提供 CLI、stdio MCP 与 Streamable HTTP MCP。49 个只读工具 + 4 Prompts + 10 Resources + 8 模块化 Skills，支持 <code>limit</code> / <code>fields</code> / <code>summary</code> 省上下文。</sub>
    </td>
    <td width="25%" valign="top">
      <strong>📊 本地优先运营闭环</strong><br>
      <sub>无浏览器直连创作者中心官方指标（曝光 / CTR / 来源 / 画像），SQLite 沉淀追踪、选题日历、对标、素材与发布历史，导出 HTML / XLSX / Markdown。</sub>
    </td>
    <td width="25%" valign="top">
      <strong>🛡️ 合规护栏写进代码</strong><br>
      <sub>跨进程限流与日预算；461/471 即刻停机交官方扫码；写操作仅支持单次 <code>dry-run → --yes → 审计</code>；私有目录 <code>0700</code> / 凭证 <code>0600</code> 原子落盘。</sub>
    </td>
  </tr>
</table>

> **定位一句话：** 不是“自动点赞 / 批量注册 / 多号矩阵”营销工具，而是给开发者、运营者和 AI Agent 使用的**本地优先小红书工作台**（仅限学习交流与个人非商用，禁止任何商业化行为）。

---

<a id="quickstart"></a>
## 30 秒快速开始

### 1. 安装

```bash
# 方式 A：预编译单二进制（自动校验 SHA-256；可用 XHSCTL_DOWNLOAD_BASE 指定镜像）
curl -fsSL https://raw.githubusercontent.com/kabishou11/xhsctl/main/scripts/install.sh | bash

# 方式 B：从源码构建（BoringSSL 需要 cmake）
cargo build --release --locked -p xhsctl

# 方式 C：Docker（数据卷挂载 /data）
docker build -f packaging/Dockerfile -t xhsctl .
docker run --rm -it -v xhsctl-data:/data xhsctl --help
```

### 2. 四步跑通闭环

```bash
# ① 扫码登录（也支持 --phone / --cookie / 无头 --qr-out login.svg）并自检
xhsctl login && xhsctl doctor

# ② 只读调研：搜索 + 互动分布 + 词频 + 选题入库 + Markdown 简报
xhsctl research "AI 工具" --limit 20 --sort 2 --note-time 2 --save --md brief.md

# ③ 创作者中心官方数据复盘（纯签名直连，无需开浏览器）
xhsctl creator login
xhsctl creator stats --period thirty
xhsctl creator notes --with-metrics --limit 20

# ④ 一键接入 Claude Code / Cursor / Codex / Gemini CLI 等 AI Agent
xhsctl mcp install --client auto
xhsctl skill install
```

<p align="center">
  <img src="./docs/assets/demo.svg" alt="xhsctl terminal demo" width="100%">
</p>

> **真实账号实测状态**：M0–M10 已完成；PC 扫码登录、官方 redcaptcha 二维码风控恢复、`me` / `user` / `search`、Creator 扫码登录、官方数据总览/逐篇指标/单篇详情、单次图文发布均已在真实账号验证通过。详见 [docs/live-test.md](docs/live-test.md)。

---

<a id="agents"></a>
## 开箱接入主流 AI Agent

`xhsctl` 同时提供 **stdio MCP** 与 **Streamable HTTP MCP**，运行 `xhsctl mcp install --client auto` 即可自动检测并备份写入本地配置：

| Claude Code | Claude Desktop | OpenAI Codex | Cursor |
|:---:|:---:|:---:|:---:|
| <img src="./docs/assets/agents/claude.svg" width="40" alt="Claude Code"><br>**Claude Code**<br><sub>`mcp install` 一键写入</sub> | <img src="./docs/assets/agents/claude.svg" width="40" alt="Claude Desktop"><br>**Claude Desktop**<br><sub>`mcp install` 一键写入</sub> | <img src="./docs/assets/agents/openai.svg" width="40" alt="OpenAI Codex"><br>**OpenAI Codex**<br><sub>`mcp install` 一键写入</sub> | <img src="./docs/assets/agents/cursor.svg" width="40" alt="Cursor"><br>**Cursor**<br><sub>`mcp install` 一键写入</sub> |
| <img src="./docs/assets/agents/gemini.svg" width="40" alt="Gemini CLI"><br>**Gemini CLI**<br><sub>`mcp install` 一键写入</sub> | <img src="./docs/assets/agents/zcode.png" width="40" alt="ZCode"><br>**ZCode**<br><sub>stdio MCP 接入</sub> | <img src="./docs/assets/agents/opencode.svg" width="40" alt="OpenCode"><br>**OpenCode**<br><sub>stdio MCP 接入</sub> | <img src="./docs/assets/agents/mcp.svg" width="40" alt="Any MCP Client"><br>**Any MCP Client**<br><sub>stdio / HTTP MCP</sub> |

---

<a id="comparison"></a>
## 为什么选 xhsctl？

> 对比直接同类工具（完整竞品调研见 [docs/comparison.md](docs/comparison.md)）。图例：✅ 原生支持 · ◐ 部分支持 · — 不提供

| 能力维度 | **xhsctl** | OpenCLI | xiaohongshu-mcp | Spider_XHS | xiaohongshu-cli |
|---|:---:|:---:|:---:|:---:|:---:|
| 纯 Rust 单二进制（零 Python / Node / Docker / 浏览器） | ✅ | — | — | — | — |
| CLI + stdio MCP + Streamable HTTP MCP | ✅ | ◐ | ◐ | — | ◐ |
| Creator 官方数据分析（总览 / 逐篇 CTR / 观众画像） | ✅（纯 API） | ✅（浏览器） | — | ◐ | ◐ |
| 本地运营数据层（SQLite 追踪 / 选题日历 / 对标 / 素材 / 审计） | ✅ | — | — | — | — |
| 跨进程限流 / 日预算 / 461 人工验证 / 写操作审计 | ✅ | ◐ | — | — | ◐ |
| Creator 图文 & 视频发布（7 项预检 + 失败复用 `fileIds` 重试） | ✅ | ✅ | ✅ | ✅ | ◐ |
| 互动类写操作（自动评论 / 关注 / 批量私信） | —（合规边界） | ✅ | ◐ | ✅ | ✅ |

**一句话选型：** 只需要通用多站点浏览器自动化 → OpenCLI；只要协议学习 → Spider_XHS / xhshow；需要**纯 Rust 单文件、无浏览器直连、创作者官方数据分析、CLI + MCP 双入口、本地运营闭环与严格合规护栏** → **xhsctl**。

---

<a id="features"></a>
## 核心架构与能力

```text
调研与发现     search / research / discover / benchmark / pgy / qf
    │
    ▼
本地数据资产   SQLite（选题日历 · 对标库 · 素材库 · 追踪时序 · 审计四态）
    │
    ▼
发布与复盘     creator publish (7项检查 → dry-run → --yes) → creator stats / note-detail → report (HTML/XLSX)
```

| 模块 | 核心能力 |
|---|---|
| **协议与签名** | MNS 三档、`x-s`（含 webSsk x5/x6/x7）、`x-s-common`、`b1`、`profileData`、`x-rap-param`、SSK 握手、Creator 上传签名与 `XYW_`；内嵌 QuickJS 执行 `websectiga` / `_dsf`；CI 自动校验 **194 项 KAT** 与 `b1` 链路 |
| **Creator 数据与发布** | `creator profile / stats / notes --with-metrics / note-detail` 直连官方指标；图文与视频发布（MP4 解析 + OpenH264 自动抽帧封面 + 7 项发布前检查 + `creator retry` 复用已上传 `fileIds`） |
| **Agent 上下文控制** | 49 个只读 MCP 工具；支持 `limit`（前置截断并标 `truncated`）、`fields`（点路径投影）、`summary=true` 摘要模式；列表接口另附扁平 `rows`，极大节省 Token |
| **本地运营与导出** | `track`（单条 / `--file` / `--all --stale-hours`）、`report`（增速/拐点/同比上期/HTML/XLSX）、`overview --md`、`topic calendar`、`collect --no-detail --xlsx`、`download` 去水印 |
| **终端体验** | `--format auto|json|table`（终端表格 / 管道 JSON 信封，优雅处理 `BrokenPipe`）；短序号 `note 1` / `comments 1`；粘贴整段分享文案或 `xhslink.com` 短链自动解析；`completions` 支持 5 种 Shell |

<details>
<summary><b>展开：完整 CLI 命令速查与退出码</b></summary>

| 场景 | 命令 |
|---|---|
| 登录 / 自检 | `login` · `logout` · `status [--verify]` · `doctor` · `config show` · `completions` |
| 调研 / 采集 | `search` · `note` · `comments` · `sub-comments` · `user` · `feed` · `research` · `discover` · `benchmark` · `collect` · `download` |
| 运营 / 复盘 | `track` · `report` · `export` · `overview` · `topic` · `db` · `audit` |
| 创作 / 素材 | `creator`（`login/status/me/profile/stats/note-detail/notes/topics/publish/history/retry`）· `asset` |
| 私域 / 竞品 | `notify` · `im` · `live` · `pgy` · `qf` |
| 风控 / 集成 | `risk`（`status/verify/clear`）· `mcp` · `skill` · `ask` · `ext` |

```bash
# 常用示例
xhsctl search "露营装备" --sort 2 --note-time 2 --limit 40   # 6 维筛选
xhsctl note "<整段分享文案 / xhslink.com 短链 / 短序号 1>"     # 自动解析 xsec_token
xhsctl benchmark analyze <user_url> --limit 30 --md bench.md
xhsctl track --all --stale-hours 24 && xhsctl report --days 7 --html report.html --xlsx report.xlsx
xhsctl topic calendar --days 30 --md calendar.md
xhsctl collect search "AI 编程" --no-detail --xlsx --out ./collect
xhsctl creator publish --from-topic 1 --images cover.png --dry-run
xhsctl creator publish --from-topic 1 --images cover.png --yes
xhsctl creator retry <history_id> --yes
xhsctl mcp                                     # stdio
xhsctl mcp --http 127.0.0.1:8765               # Streamable HTTP（仅回环可省 --token）
xhsctl mcp --http 0.0.0.0:8765 --token "$(openssl rand -hex 24)"
```

**退出码**：`0` 成功 · `1` 通用错误 · `2` 用法错误 · `3` 未登录 · `4` 限流 · `5` 不存在 · `6` 风控验证（交人工） · `7` 协议漂移 · `8` 写操作被拦截。

</details>

<details>
<summary><b>展开：与 OpenCLI 双向共存（可选浏览器桥 + 反向适配器）</b></summary>

[OpenCLI](https://github.com/jackwener/OpenCLI)（Node + Chrome 扩展）与 `xhsctl` 可组合使用，但不把 Node/Chrome 变为核心依赖：

```bash
# 方向 A：在 xhsctl 里只读桥接 OpenCLI（白名单只读命令，拒绝评论/关注/发布/删除）
xhsctl ext status
xhsctl ask "上海露营需要注意什么？" --timeout 90 --source-limit 10

# 方向 B：把 xhsctl 注册为 OpenCLI 站点（7 个纯 API 只读命令，无浏览器）
ln -s "$(pwd)/integrations/opencli/xhsctl" ~/.opencli/clis/xhsctl
opencli adapter check xhsctl
opencli xhsctl creator-stats --period seven
```

详见 [integrations/opencli/README.md](integrations/opencli/README.md)。

</details>

---

<a id="mcp"></a>
## MCP 服务与模块化 Skills

- **49 个只读 MCP 工具**：写操作（点赞、评论、关注、私信发送、发布提交、蒲公英邀请）**刻意不在 MCP 暴露**，彻底隔离 Agent 误写风险。
- **4 个工作流 Prompts**：`xhs-research-brief` · `xhs-weekly-review` · `xhs-publish-check` · `xhs-account-audit`。
- **10 个本地 Resources**：`xhsctl://guide`、`operations`、`research`、`strategy`、`voice`、`visual`、`publishing`、`review`、`status`、`doctor`。
- **8 个解耦 Agent Skills**（`xhsctl skill install`）：工具用法与调研/策略/人声/视觉/发布/复盘拆开，并仅在本机生成 `$XHSCTL_HOME/operator-profile.template.md`，严禁把个人账号资料提交到仓库。

<details>
<summary><b>展开：查看全部 49 个只读 MCP 工具</b></summary>

- **基础**：`xhs_status` · `xhs_doctor` · `xhs_risk_status` · `xhs_get_me` · `xhs_download_note`
- **搜索与发现**：`xhs_search_notes` · `xhs_search_users` · `xhs_search_suggest` · `xhs_search_filter` · `xhs_get_trending` · `xhs_search_onebox` · `xhs_get_feed_channels` · `xhs_get_user_board`
- **笔记与用户**：`xhs_get_note` · `xhs_get_note_comments` · `xhs_comment_analysis` · `xhs_get_user` · `xhs_get_user_notes` · `xhs_get_user_likes` · `xhs_get_user_collects` · `xhs_get_feed`
- **调研与运营**：`xhs_research` · `xhs_list_tracked` · `xhs_report` · `xhs_audit_list` · `xhs_list_topics` · `xhs_topic_calendar` · `xhs_list_benchmarks` · `xhs_list_assets` · `xhs_list_publish_history` · `xhs_analyze_user` · `xhs_publish_preview`
- **通知与创作**：`xhs_get_notifications` · `xhs_get_notifications_detail` · `xhs_get_inbox` · `xhs_get_creator_me` · `xhs_get_creator_profile` · `xhs_get_creator_stats` · `xhs_get_creator_note_detail` · `xhs_get_creator_notes_metrics` · `xhs_get_creator_notes` · `xhs_get_creator_topics`
- **私域与竞品**：`xhs_live_categories` · `xhs_live_room` · `xhs_im_chats` · `xhs_im_history` · `xhs_pgy_users` · `xhs_pgy_user_detail` · `xhs_qf_users`

</details>

---

<a id="safety"></a>
## 数据、安全与合规边界

### 1. 本机数据隔离（`~/.xhsctl/`，Unix 目录 `0700` · 敏感文件 `0600` 原子写入）

| 文件 | 用途 | 权限 |
|---|---|---|
| `session.json` / `creator_session.json` | PC 与 Creator 会话状态 | `0600` |
| `risk.json` / `budget.json` | 风控事件历史（含 461/471 状态）与跨进程日预算 | `0600` |
| `xhsctl.db` | 追踪、时间序列、选题、对标、素材、发布历史、审计四态 | `0600` |
| `index.json` / `search_sessions.json` | 短序号索引与搜索会话缓存 | `0600` |

> `xhsctl` 按**单账号**设计，不做多账号矩阵、代理池或防关联；如需隔离测试目录可用 `XHSCTL_HOME=~/.xhsctl-alt`。HTTP MCP 默认仅绑回环地址，自动拦截非回环浏览器 `Origin`（防跨站/DNS 重绑定）并限制 1 MiB 请求体；非回环监听强制 ≥16 字符 `--token`（常量时间校验）。

### 2. 461 / 471 风控处置三步

1. 触发后立即以退出码 **6** 停机并写入 `risk.json`，后续命令本地拦截，**不重试、不绕过**。
2. 运行 `xhsctl risk verify --qr`（无头环境加 `--qr-out verify.svg`），用小红书官方 App 扫码确认——成功后自动解除暂停并将速率减半（0.5 rps）。
3. 如已手动验证，执行 `xhsctl risk clear` 并用单次 `xhsctl me` 确认恢复。

### 3. 诚实限制与开发质量

- **适用边界**：基于非官方接口，不承诺协议长期有效；`live listen`、`--sign-format xyw`、蒲公英/千帆、Creator 视频发布目前以 mock 契约验证为主，其余核心链路已实测（见 [docs/live-test.md](docs/live-test.md)）。
- **代码质量门**：`unsafe_code = "deny"`（0 处 unsafe）、`clippy::pedantic -D warnings`、CI 自动执行全量单测 + 194 项 KAT + `b1` 链路对拍；详见 [docs/code-review.md](docs/code-review.md) 与 [docs/benchmark.md](docs/benchmark.md)。

<details>
<summary><b>展开：本地构建、质量门与项目结构</b></summary>

```text
crates/
├── xhsctl-core/   # 签名 / 会话 / HTTP 传输 / API 客户端 / SQLite / 复盘 / 预检 / XLSX / 视频
└── xhsctl/        # CLI 命令编排（src/cli/ 按域模块化）+ MCP 服务（49 个只读工具）
docs/              # 架构、行为规格、上游对照、竞品对比、实测、基准、代码审查、合规
skills/            # 8 个解耦 Agent Skills
integrations/      # OpenCLI 反向适配器
scripts/           # 安装脚本 + 提交前隐私检查（check-public-data.sh）
```

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked

# 离线逐字节验证：194 项 KAT + b1 登录链对拍
XHSCTL_KAT_VECTORS=$PWD/spikes/sign/vectors/core_vectors.json \
XHSCTL_KAT_KEYSTREAMS=$PWD/crates/xhsctl-core/src/sign/data \
XHSCTL_RAP_VECTORS=$PWD/spikes/sign/vectors/rap_vectors.json \
cargo test -p xhsctl-core --test kat -- --ignored

XHSCTL_B1_CHAIN_VECTORS=$PWD/spikes/sign/vectors/b1_chain.json \
cargo test -p xhsctl-core --lib pc_login_chain -- --ignored
```

</details>

---

<a id="optional-services"></a>
## 可选第三方集成

> 以下为独立第三方商业服务，非 xhsctl 依赖，也不属于本项目的非商用许可范围；作者可能从推荐链接获得佣金。xhsctl 不会自动调用，也不会在 461/471 时自动切换，请自行评估数据与合规性。

- **EveryInfra（小红书公开数据 REST / MCP）** [![EveryInfra](https://img.shields.io/badge/EveryInfra-Optional%20API%20%C2%B7%20Affiliate-2ea44f?style=flat-square)](https://everyinfra.com/claim/xhsctl) — 23 项小红书公开页只读接口，独立 API Key 无需本地 Cookie；可选入口 [everyinfra.com/claim/xhsctl](https://everyinfra.com/claim/xhsctl)（首充多送 10%，上限 $10；勿向第三方发送本地 Cookie 或敏感信息）。

---

<a id="community"></a>
## 交流群

**群名：`xhsctl · AI Agent 与小红书实战群`** — 交流安装接入、MCP/Skill 实践、协议签名与合规数据复盘（谢绝黑灰产、刷量、代理池、验证码绕过与广告）。

<div align="center">
  <img src="./docs/assets/community-qr.png" width="260" alt="xhsctl 交流群二维码">
  <p><sub>二维码有效期至 2026-12-31；过期欢迎在 <a href="https://github.com/kabishou11/xhsctl/issues">Issues</a> 提醒更新。</sub></p>
</div>

---

<a id="sponsor"></a>
## 支持本项目

如果 `xhsctl` 帮到了你，欢迎点一颗 ⭐ **Star**、提 **Issue / PR**，或自愿请作者喝杯奶茶：

<div align="center">
  <img src="./docs/assets/donate-alipay.jpg" width="260" alt="支付宝收款码">
  &nbsp;&nbsp;&nbsp;
  <img src="./docs/assets/donate-wechat.jpg" width="260" alt="微信收款码">
  <p><sub>支付宝 &nbsp;·&nbsp; 微信（纯自愿支持，不影响功能与许可，不提供付费服务）</sub></p>
</div>

---

<a id="star-history"></a>
## Star History

<a href="https://www.star-history.com/?type=date&repos=kabishou11%2Fxhsctl">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=kabishou11/xhsctl&type=date&theme=dark&legend=top-left" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=kabishou11/xhsctl&type=date&legend=top-left" />
    <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=kabishou11/xhsctl&type=date&legend=top-left" />
  </picture>
</a>

---

## 许可、合规声明与致谢

- **非商用许可**：**本项目仅供学习交流、技术研究与个人非商业用途，禁止任何商业化行为**（详见 [LICENSE](LICENSE)）。
- **合规声明**：本项目与小红书公司无任何关联；不提供无人值守自动化、模拟互动、多账号矩阵或验证码绕过。所有写操作均为单次人工确认并记录审计，使用前请遵守平台规则并自行承担账号风险。
- **致谢**：行为规格与工程形态参考自 [cv-cat/Spider_XHS](https://github.com/cv-cat/Spider_XHS)、[Cloxl/xhshow](https://github.com/cloxl/xhshow)（MIT）、[jackwener/xiaohongshu-cli](https://github.com/jackwener/xiaohongshu-cli)（Apache-2.0）、[jackwener/OpenCLI](https://github.com/jackwener/OpenCLI)（Apache-2.0），以及 OpenH264（BSD-2-Clause）与 jpeg-encoder（MIT）。上游映射见 [docs/m0/aggregation-map.md](docs/m0/aggregation-map.md)。
- **更多文档**：[架构设计](docs/architecture.md) · [竞品对比](docs/comparison.md) · [合规说明](docs/compliance.md) · [功能对照](docs/parity.md) · [真实账号实测](docs/live-test.md) · [性能基准](docs/benchmark.md) · [代码审查](docs/code-review.md) · [Agent Skills](skills/README.md)
