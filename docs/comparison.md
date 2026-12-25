# 竞品对比

> 数据快照：2026-12-25（GitHub 公开数据与各项目 README；Star 数为约数）。
> xhsctl 已交付 CLI、stdio MCP、Streamable HTTP MCP、本地运营数据层与真实账号验证（M0–M10）。

## 1. 一览

| 项目 | 语言 / 形态 | Stars（约） | 主要能力 | 主要短板 / 定位 |
|---|---|---|---|---|
| **xhsctl（本项目）** | **Rust** | 新项目 | **CLI + stdio/HTTP MCP + 本地运营数据层 + 合规护栏** | 仅学习/非商用许可；按合规边界不提供 PC 写接口、自动互动与验证码绕过 |
| [jackwener/OpenCLI](https://github.com/jackwener/OpenCLI) | Node + Chrome 扩展 | 33.8k | 170+ 站点通用浏览器自动化适配器（含小红书搜索/笔记/评论/用户/Creator 数据分析/发布/评论/关注等） | 依赖 Node 20 + 登录 Chrome + 扩展；小红书走页面 DOM / 页面内 store（改版需维护选择器）；无本地运营数据层与跨进程限流/审计；写能力不受本项目合规约束 |
| [cv-cat/Spider_XHS](https://github.com/cv-cat/Spider_XHS) | Python + Node | 8.9k | 小红书协议逆向与 API 库：PC/Creator/蒲公英/千帆/直播 IM/数据下载 | 每请求起多个 Node 进程；无限流、CLI、MCP、审计；无许可证正文 |
| [xpzouying/xiaohongshu-mcp](https://github.com/xpzouying/xiaohongshu-mcp) | Go（Docker / 浏览器插件） | 17.9k | MCP 接入：搜索、帖子详情/评论、图文与视频发布、评论 | 偏 MCP/浏览器方案，无 CLI 与本地运营数据层；部署依赖 Docker/浏览器；内置限流较弱 |
| [jackwener/xiaohongshu-cli](https://github.com/jackwener/xiaohongshu-cli) | Python | 2.8k | CLI：搜索/阅读/评论/用户/Feed/热榜/互动/Creator 发布/通知 | 需要 Python/uv 环境；无 MCP；无本地运营数据层 |
| [Cloxl/xhshow](https://github.com/Cloxl/xhshow) | Python | 1.1k | `x-s` / `x-s-common` / `a1` / `b1` / `x-rap-param` / XYW 等签名库 | 只是签名库，不是完整产品（MIT） |
| [aki66938/XHS_RS_TOOLS](https://github.com/aki66938/XHS_RS_TOOLS) | Rust + Python + Docker | 148 | Rust API 服务 + Python 签名 Agent + 浏览器采集访客态 | 仍依赖 Python、Docker 与 undetected-chromedriver；无 CLI/MCP，部署较重 |
| [Panniantong/Agent-Reach](https://github.com/Panniantong/Agent-Reach) | Python | 123k | 多平台只读 CLI/MCP（Twitter/Reddit/YouTube/GitHub/B站/小红书等） | 多平台广度型工具，小红书只是可选渠道；不做小红书运营与发布（MIT） |
| [NanmiCoder/MediaCrawler](https://github.com/NanmiCoder/MediaCrawler) | Python | 71.8k（历史） | 多平台爬虫 | 2026-12-08 已归档并删除源码，不再维护 |
| 千瓜、新红、灰豚、蝉小红 | 商业 SaaS | — | 数据分析大盘 | 不做自动化；价格从每月 168 元到 1599 元起（第三方转述，未核实） |

## 2. 功能矩阵（直接竞品 / 主要参考）

图例：✅ 原生支持；◐ 部分支持；— 不提供或不属于定位。

| 能力 | xhsctl | OpenCLI | Spider_XHS | xiaohongshu-mcp | xiaohongshu-cli |
|---|---|---|---|---|---|
| 纯 Rust / 无需 Python、Node、Docker、浏览器 | ✅（QuickJS 内嵌） | —（Node + Chrome 扩展） | —（Python + Node） | —（Docker / 浏览器插件） | —（Python） |
| CLI | ✅ | ✅（170+ 站点适配器） | 脚本 | — | ✅ |
| stdio MCP | ✅ | ◐（Agent 技能 + 浏览器桥） | — | —（HTTP MCP） | — |
| Streamable HTTP MCP | ✅（非回环强制 `--token`） | — | — | ✅ | — |
| PC 只读接口（搜索/笔记/评论/用户/发现/通知） | ✅ | ✅（浏览器 DOM/抓包） | ✅ | ◐（搜索/详情/评论） | ✅ |
| Creator 数据分析（账号资料/数据总览/逐篇指标/单篇详情） | ✅（纯 API，CLI + 49 工具中的 4 个） | ✅（浏览器抓包 + DOM） | ◐ | — | ◐ |
| 扁平化信息行（rank/title/author/likes/collects/comments/url） | ✅（`rows` + 原始 `items`） | ✅ | — | — | ◐ |
| 本地运营数据层（追踪/选题/对标/素材/发布历史/审计） | ✅ | — | — | — | — |
| 限流 / 日预算 / 风控暂停 / 审计 | ✅ | ◐ | — | — | ◐（限流、退避、冷却） |
| 浏览器自动化 / 任意站点 | —（可选只读桥接，见下） | ✅ | — | — | — |
| 信息查询（搜索/笔记/评论/用户/Creator 分析） | ✅（原生 API + MCP + 本地分析） | ✅（浏览器 DOM/抓包） | ✅ | ◐ | ✅ |
| 互动/操作类写能力（评论/关注/删除/草稿） | —（合规边界限制） | ✅ | ✅ | ◐ | ✅ |
| Creator 图文发布 | ✅（单次 + `--yes` + 审计） | ✅ | ✅ | ✅ | ✅ |
| Creator 视频发布 | ✅（MP4 解析 + OpenH264 封面 + 转码轮询） | ✅ | ✅ | ✅ | — |
| 蒲公英 / 千帆只读 | ✅ | — | ✅ | — | — |
| 本地发布前检查与预览 | ✅（7 项检查，未过阻止发布） | — | — | — | — |

## 3. xhsctl 的差异点

1. **单二进制，零外部运行时依赖。** 签名全部纯 Rust 实现（MNS 三档、`x-s` 信封、
   `x-s-common`、`b1`、`profileData`、`x-rap-param`、SSK 握手、XYW），不再需要
   Python / Node / Docker / 浏览器（`websectiga` 与 Creator `_dsf` 用内嵌 QuickJS 执行）；
   194 项已知答案测试逐字节对齐参考实现，`sign_full` 约 10 µs/次（release）。
2. **CLI 与 MCP 合一。** 同一二进制既是命令行工具，也是 stdio MCP 与 Streamable HTTP MCP
   （非回环监听强制 `--token`），`xhsctl mcp install --client auto` 一键接入各 Agent。
3. **为 Agent 设计的上下文控制。** 49 个只读工具中，列表/检索类工具支持 `limit`（前置到抓取阶段，
   超出标 `truncated`）、`fields`（支持 `note_card.display_title` 点路径投影）与
   `summary=true` 默认摘要字段集（非列表工具不适用）；`search`/`feed`/`user`/`comments` 另附扁平 `rows`（rank/title/author/likes/collects/comments/url…）、`note` 附 `summary` 摘要对象，Agent 无需自己解析原始嵌套结构。
4. **内置保守限流与合规边界。** 默认每秒 1 请求、突发 3、日预算 800（跨进程 `budget.json`）；
   Creator/直播/蒲公英/千帆同样识别 461/471 并停止交人工；不做无人值守循环、自动回复、
   模拟互动、多账号矩阵、代理池、指纹轮换、验证码绕过；写操作单次 + `--yes` + 审计四态；
   库层写方法收口为 `pub(crate)`。
5. **会话持久化与本地运营数据层。** 会话 / Creator 会话 / 风控 / 预算均为 0600 文件；
   SQLite 库含追踪笔记与互动时间序列、审计、选题库、对标账号、素材库、发布历史；
   提供 `track`、`report`（速率/每日分桶/拐点/同账号排名）、`export`（CSV/JSON/XLSX）、
   `overview`、`comments` 聚合、`notify inbox` 待处理清单、`collect` 批量采集导出、
   `research`/`topic`/`benchmark`、`creator publish` 发布前检查清单与素材复用。
   `creator profile/stats/note-detail/notes --with-metrics` 提供与 OpenCLI 同级的 Creator Center 数据分析（且直连签名 API、无需浏览器，CLI + MCP 均可用）。
6. **发布链完整。** Creator 12 步安全引导、图文与视频发布（自写 MP4 解析 + OpenH264 抽取封面）、
   转码轮询、`XYW_`/上传签名、纯本地发布预览（MCP 也只暴露预览）。
7. **真实账号验证记录透明。** PC 登录、风控官方二维码恢复、搜索/笔记/用户读取、Creator 扫码登录
   与单次发布均已记录在 [live-test.md](live-test.md)；未经验证的能力明确标注，不臆造数据。

## 4. 选型建议

- **想要 Python 生态里最全的协议/接口研究素材**：看 [Spider_XHS](https://github.com/cv-cat/Spider_XHS) 与 [xhshow](https://github.com/Cloxl/xhshow)（本项目的协议规格与签名对照来源）。
- **只想给 Agent 接一个小红书 MCP**：看 [xiaohongshu-mcp](https://github.com/xpzouying/xiaohongshu-mcp)，但需自行评估合规与部署成本。
- **习惯 Python 终端个人阅读/互动**：看 [xiaohongshu-cli](https://github.com/jackwener/xiaohongshu-cli)。
- **需要多平台只读信息源（不只是小红书）**：看 [Agent-Reach](https://github.com/Panniantong/Agent-Reach)。
- **需要通用网页/任意站点浏览器自动化（170+ 站点、写入交浏览器）**：看 [OpenCLI](https://github.com/jackwener/OpenCLI)。
- **需要纯 Rust 单二进制、无浏览器直连、Creator 数据分析、CLI + MCP 一体化、本地运营数据层与风控/审计护栏**：用 **xhsctl**。

## 4.1 与 OpenCLI 的组合方式

- **不强依赖，做只读桥**：`xhsctl ask` 与 `xhsctl ext opencli xiaohongshu <read-command>` 在检测到本机安装 OpenCLI 时，可把文档中浏览器专属的只读能力（如点点 `ask`、页面级 `suggest`、`live-comments`）接入 xhsctl 的统一 JSON 信封；不安装则不影响核心功能。
- **写入边界不放宽**：桥接只允许白名单内的小红书只读/问答命令；评论、关注、发布、删除等写入命令被拒绝；本地风控暂停时同样拒绝调用。
- **Agent 侧互补**：xhsctl 提供 49 个只读 MCP 工具与本地运营数据层；OpenCLI 提供 170+ 站点浏览器自动化 skill。同一个 Claude Code / Codex / Cursor 可以同时接入两者，按“确定性查询走 xhsctl、浏览器专属/其他站点走 OpenCLI”分工。
- **反向适配**：仓库 `integrations/opencli/xhsctl/` 把 xhsctl 注册为 OpenCLI 站点（`opencli xhsctl search/creator-stats/...`，7 个只读命令，错误映射 sysexits 退出码），已在 opencli 2.2.0 + 真实账号验证；见 `integrations/opencli/README.md`。

## 5. 两个诚实的提醒

- **「更快」指的是开销，不是绕过限流。** 签名从上游每请求约 200ms 的进程启动
  降到微秒级；但稳态吞吐被内置限流封顶，这是有意为之。
- **「单二进制」本身不是空白。** 差异在于零外部运行时、CLI 与 MCP 合一、本地运营数据、
  风控护栏与完整发布/复盘闭环；代价是仅学习/非商用许可，且写能力严格受限。
- **上游吸收范围有明确边界**：协议/只读接口/Creator 发布链已覆盖；PC 写接口、自动互动、
  批量私信、代理池、验证码绕过等按合规边界不做；少数低频辅助接口（`share_code`、`widgets`、
  worldcup/config 等）在 core 中保留但未做成日常 CLI，详见 [parity.md](parity.md)。

## 6. 基准

实测数据与复现方法见 [benchmark.md](benchmark.md)。
