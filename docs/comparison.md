# 竞品对比

> 数据为 2026-12 的调研快照（Star 数为约数，按当时 GitHub 页面记录）。
> xhsctl 已交付 CLI、stdio MCP、Streamable HTTP MCP 与本地运营数据层（M0–M10）。

## 1. 一览

| 项目 | 语言 | 形态 | Stars（约） | 主要短板 |
|---|---|---|---|---|
| cv-cat/Spider_XHS | Python + Node | 库和脚本 | 8.8k | 每请求起多个 Node 进程；无限流、CLI、MCP；无许可证正文 |
| xpzouying/xiaohongshu-mcp | Go | 仅 HTTP MCP | 17.9k | 无 CLI、无内置限流；首次运行下载约 150MB 浏览器 |
| jackwener/xiaohongshu-cli | Python | 仅 CLI | 2.8k | 需要 Python 环境；无 MCP |
| NanmiCoder/MediaCrawler | Python | 脚本 | 71.8k | 2026-12-08 归档，源码已删 |
| Panniantong/Agent-Reach | Python | CLI | 123k | 多平台只读，不做小红书运营 |
| aki66938/XHS_RS_TOOLS | Rust + Python | API 服务 | 148 | 仍依赖 Python、Docker 和浏览器；无 CLI、MCP |
| Cloxl/xhshow | Python | 签名库 | 1.1k | 只是库，不是产品 |
| 千瓜、新红、灰豚、蝉小红 | 商业 SaaS | 数据分析 | — | 不做自动化；价格从每月 168 元到 1599 元起（第三方转述，未核实） |
| **xhsctl（当前）** | Rust | CLI + stdio MCP + HTTP MCP | 公开仓库 | 仅学习/非商用许可；不提供自动互动与 PC 写接口（合规边界） |

## 2. xhsctl 的差异点

1. **单二进制，零运行时依赖。** 签名全部纯 Rust 实现（MNS 三档、`x-s` 信封、
   `x-s-common`、`b1`、`profileData`、`x-rap-param`、SSK 握手、XYW），不再需要
   Python / Node 环境（`websectiga` 与 Creator `_dsf` 用内嵌 QuickJS 执行）；
   194 项已知答案测试逐字节对齐参考实现，`sign_full` 约 10 µs/次（release）。
2. **CLI 与 MCP 合一。** 同一二进制既是命令行工具，也是 stdio MCP 与 Streamable HTTP MCP
   （非回环监听强制 `--token`），`xhsctl mcp install --client auto` 一键接入各 Agent。
3. **为 Agent 设计的上下文控制。** 41 个只读工具统一支持 `limit`（前置到抓取阶段，
   超出标 `truncated`）、`fields`（支持 `note_card.display_title` 点路径投影）与
   `summary=true` 默认摘要字段集。
4. **内置保守限流与合规边界。** 默认每秒 1 请求、突发 3、日预算 800（跨进程 `budget.json`）；
   Creator/直播/蒲公英/千帆同样识别 461/471 并停止交人工；不做无人值守循环、自动回复、
   模拟互动、多账号矩阵；写操作单次 + `--yes` + 审计日志与四态记录；库层写方法收口为 `pub(crate)`。
5. **会话持久化与本地运营数据层。** 会话 / Creator 会话 / 风控 / 预算均为 0600 文件；
   SQLite 库含追踪笔记与互动时间序列、审计、选题库、对标账号、素材库、发布历史；
   提供 `track --all`、`report`（速率/每日分桶/拐点/同账号排名）、`export`（快照/时间序列/JSON）、
   `overview`、`comments` 聚合、`notify inbox` 待处理清单、`collect` 批量采集导出、
   `creator publish` 发布前检查清单与素材复用。
6. **发布链完整。** Creator 12 步安全引导、图文与视频发布（自写 MP4 解析 + OpenH264 抽取封面）、
   转码轮询、`XYW_`/上传签名、纯本地的发布预览（MCP 也只暴露预览）。

## 3. 两个诚实的提醒

- **「更快」指的是开销，不是绕过限流。** 签名从上游每请求约 200ms 的进程启动
  降到微秒级；但稳态吞吐被内置限流封顶，这是有意为之。
- **「单二进制」本身不是空白**，xpzouying 已经有三平台预编译包。差异在于
  不下载浏览器、CLI 与 MCP 合一，以及面向运营的本地数据与合规护栏。

## 4. 基准

实测数据与复现方法见 [benchmark.md](benchmark.md)。
