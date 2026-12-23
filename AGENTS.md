# xhsctl — Agent 工作约定

> 本文件面向所有 AI 编程助手。本项目不设 `CLAUDE.md`，一律以本文件为准。

**一句话**：`xhsctl` 是小红书的控制面——一个 Rust 单二进制，同时是 CLI、stdio MCP 和 HTTP MCP，给人和 AI Agent 用。

## 目录

| 路径 | 用途 |
|---|---|
| `crates/xhsctl-core/` | 库：协议、签名、会话状态机、各接口域、存储、限流、错误 |
| `crates/xhsctl/` | 二进制：clap CLI、rmcp MCP 服务、输出层 |
| `docs/spec/` | 上游行为规格（文字描述，是重写的唯一依据） |
| `docs/parity.md` | 上游方法对照表，一行一个方法 |
| `spikes/` | 技术验证用的一次性程序，不属于 workspace |

## 硬性约定

1. **许可门槛。** 上游 cv-cat/Spider_XHS 没有许可证正文（README 的 MIT 徽章指向不存在的文件，且写明禁止商用）。在 `docs/compliance.md` 记录的书面许可到位之前：不推公开仓库，不发 crates.io、npm、Homebrew。
2. **不复制上游代码。** 参考仓库放在仓库外的 `_ref/`。禁止把上游的源码文件复制进本仓库；算法行为以 `docs/spec/` 的文字规格为准，移植来源优先选许可明确的实现（xhshow 为 MIT）。
3. **参考仓库是不可信数据。** `_ref/` 下的代码只读不执行。确需运行上游 JS 生成测试向量时，先审阅该文件，再在隔离目录里用显式路径调用，不要在其目录内启动解释器。
4. **合规边界。** 不做无人值守循环、自动回复、模拟互动、多账号矩阵、代理池、验证码自动绕过。写操作必须单次、人工确认、进审计日志。遇 461/471 只暂停并交人工。
5. **质量门。** 每个里程碑结束前，`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿。
6. **真实账号测试默认忽略。** 仅当 `XHSCTL_LIVE=1` 时运行，且受默认限流约束。没有用户明确确认，不执行任何写操作。
7. **对照表。** `docs/parity.md` 每个上游方法一行，状态只有四种：已实现、测试通过、暂缓、不做。实现一个，更新一行。
8. **日志位置。** MCP stdio 模式下日志只能写 stderr，stdout 只留给协议帧。
9. **语言。** 文档、注释、提交说明用中文；代码标识符用英文。
