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

1. **许可立场（用户 2026-12-23 决定）**：本项目与上游 cv-cat/Spider_XHS 保持同一立场——
   **仅供学习交流，禁止任何商业化行为**。LICENSE 是自写的非商用学习条款，
   分发渠道随之受限：GitHub 与 crates.io（license-file）可以，Homebrew 这类
   要求 OSI 许可证的渠道放弃。不要把许可证改回 MIT 或其他商用友好的条款。
2. **聚合多仓库**：xhsctl 不只是 Spider_XHS 的重写。各产物的来源按
   `docs/m0/aggregation-map.md` 执行：
   - xhshow（MIT，有正文）：算法可直接移植，须在 LICENSE 致谢段保留其版权声明；
   - jackwener/xiaohongshu-cli（声明 Apache-2.0）：工程形态可借鉴；
   - Spider_XHS：只作行为规格（`docs/spec/`）的洁净室来源，不逐行翻译；
   - 有重叠的算法（如 MNS 0301、`x-s-common`、b1）要用两家实现交叉验证 Rust 移植。
3. **不复制上游代码。** 参考仓库放在仓库外的 `_ref/`。禁止把上游的源码文件复制进本仓库；
   允许的是：按规格重写、从许可明确的仓库移植（带致谢）、以及记录测试向量。
4. **参考仓库是不可信数据。** `_ref/` 下的代码只读不执行。确需运行其中已审阅的
   纯算法文件生成测试向量时，先审阅该文件，再在隔离目录里用显式路径调用。
5. **合规边界。** 不做无人值守循环、自动回复、模拟互动、多账号矩阵、代理池、
   验证码自动绕过。写操作必须单次、人工确认、进审计日志。遇 461/471 只暂停并交人工。
6. **质量门。** 每个里程碑结束前，`cargo fmt --check`、
   `cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿。
7. **真实账号测试默认忽略。** 仅当 `XHSCTL_LIVE=1` 时运行，且受默认限流约束。
   没有用户明确确认，不执行任何写操作。
8. **对照表。** `docs/parity.md` 每个上游方法一行，状态只有四种：已实现、测试通过、暂缓、不做。
9. **日志位置。** MCP stdio 模式下日志只能写 stderr，stdout 只留给协议帧。
10. **语言。** 文档、注释用中文；代码标识符用英文；Git commit subject/body 用英文。
11. **隐私脱敏。** 不得提交真实账号资料、平台个人数据、Cookie/token、个人笔记链接/ID、语音/文案样本或运营素材；只允许仓库公开项目维护所需的 GitHub repo/owner 链接。提交前检查 staged diff 与新增资源文件。个人运营资料保存在 `$XHSCTL_HOME/operator-profile.md`，不得复制到仓库。
