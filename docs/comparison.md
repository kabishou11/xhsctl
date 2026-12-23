# 竞品对比

> 数据为 2026-12 的调研快照（Star 数为约数，按当时 GitHub 页面记录）。
> 「xhsctl（目标）」一行为产品设计目标，当前仍处于 M1 开发阶段，尚未交付 CLI / MCP。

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
| **xhsctl（目标）** | Rust | CLI + stdio MCP + HTTP MCP | — | 零依赖单二进制、内置限流、上下文裁剪、会话持久化、指标追踪 |

## 2. xhsctl 的差异点

1. **单二进制，零运行时依赖。** 签名全部纯 Rust 实现（MNS 三档、`x-s` 信封、
   `x-s-common`、`b1`、`profileData`、`x-rap-param`、SSK 握手），不再需要
   Python / Node 环境；194 项已知答案测试逐字节对齐参考实现。
2. **CLI 与 MCP 合一。** 同一二进制既是命令行工具，也是 stdio MCP 与 HTTP MCP 服务，
   一次 `xhsctl mcp install --client auto` 即可接入各 Agent。
3. **为 Agent 设计的上下文控制。** 每个工具带 `limit` / `cursor` / `fields`，
   长文本默认截断——这是竞品普遍缺失的。
4. **内置保守限流与合规边界。** 默认每秒 1 请求、突发 3、每日预算 800；
   不做无人值守循环、自动回复、模拟互动、多账号矩阵；写操作单次 + 人工确认 + 审计日志。
5. **会话持久化。** `ClientProfile` + 会话状态可落盘（权限 0600，密钥走系统钥匙串），
   MCP 进程重启不用重新扫码。

## 3. 两个诚实的提醒

- **「更快」指的是开销，不是绕过限流。** 签名从上游每请求约 200ms 的进程启动
  降到毫秒以内，冷启动降到 50ms 以内，下载有并发；但稳态吞吐被内置限流封顶，
  这是有意为之。
- **「单二进制」本身不是空白**，xpzouying 已经有三平台预编译包。差异在于
  不下载浏览器，以及 CLI 和 MCP 合一。

## 4. 基准方法（待 M8 完成）

同一台机器、同一账号、同一请求序列，两边限流设成一样。量五项：冷启动、
每请求签名开销、100 张图下载耗时、MCP 工具延迟、二进制大小。结果连同脚本
放进 `docs/benchmark.md`。
