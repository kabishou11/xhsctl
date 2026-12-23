# xhsctl

> 小红书的控制面：一个 Rust 单二进制，同时是 CLI、stdio MCP 和 HTTP MCP，给人和 AI Agent 用。
> The control plane for Xiaohongshu: a single Rust binary that is a CLI, a stdio MCP server and a Streamable HTTP MCP server, built for humans and AI agents.

**状态 / Status：** M0–M4、M7 完成（协议核心、PC 读接口、CLI、MCP、蒲公英/千帆）；M5（Creator 发布）与 M6（私信/直播）规划中。见 [docs/parity.md](docs/parity.md)。

## 这是什么 / What is this

`xhsctl`（读作 x-h-s-c-t-l）让你从终端或任何支持 MCP 的 AI Agent 里搜索笔记、读评论、看博主、做选题调研、追踪笔记数据、下载去水印素材。

- **纯 Rust 签名**：MNS 三档、`x-s` 信封（含 webSsk x5/x6/x7）、`x-s-common`、`b1`、`profileData`、`x-rap-param`、SSK 握手——无需 Python/Node 运行时（`websectiga` 用内嵌 QuickJS 执行）；194 项已知答案测试与参考实现逐字节一致。
- **CLI + MCP 合一**：同一二进制，`xhsctl` 做命令行，`xhsctl mcp` 做 MCP 服务（stdio 或 `--http` Streamable HTTP），`xhsctl mcp install` 一条命令写入各 Agent 配置。
- **为 Agent 设计的上下文控制**：MCP 工具带 `limit` / `fields`，统一输出信封 `{ok, schema_version, data, error, meta}` 与稳定退出码。
- **保守限流与合规边界**：默认 1 请求/秒、突发 3、日预算 800；遇 461/471 风控验证立即停止交人工；不做无人值守循环、自动互动、多账号矩阵、验证码绕过。

## 快速开始 / Quick start

```bash
# 构建（BoringSSL 需要 cmake）
cargo build --release -p xhsctl
./target/release/xhsctl --version

# 登录（扫码）
xhsctl login

# 只读查询
xhsctl me
xhsctl search "AI 编程" --limit 10
xhsctl note "https://www.xiaohongshu.com/explore/<note_id>?xsec_token=..." --comments
xhsctl user "https://www.xiaohongshu.com/user/profile/<user_id>"
xhsctl research "露营装备" --limit 20

# 指标库
xhsctl track "https://www.xiaohongshu.com/explore/<note_id>?xsec_token=..."
xhsctl report --days 7
xhsctl export --out notes.csv

# 下载去水印图片/视频
xhsctl download "https://www.xiaohongshu.com/explore/<note_id>?xsec_token=..." --out ./media

# 创作者平台（Creator）
xhsctl creator login                         # 扫码登录创作者平台
xhsctl creator me                            # 创作者账号信息
xhsctl creator notes --limit 20              # 已发布作品
xhsctl creator topics "露营"                 # 话题搜索
xhsctl creator publish --title "标题" --desc "正文" --topics "露营,装备" --images a.png,b.png
xhsctl creator publish --title "标题" --images a.png --yes   # 确认后单次发布（写审计）
xhsctl creator publish --title "视频" --desc "正文" --video demo.mp4        # 视频发布预览（自动抽帧封面）
xhsctl creator publish --title "视频" --desc "正文" --video demo.mp4 --yes  # 确认后单次发布

# 直播与私信（只读优先；发送类需要 --yes）
xhsctl live categories
xhsctl live square --category ""
xhsctl live room <room_id>
xhsctl im chats --limit 50
xhsctl im history <user_id> --limit 30
xhsctl im unread
xhsctl im send <user_id> --content "你好" --yes   # 写操作：单次 + 人工确认

# 风控状态（461/471 后本地暂停，人工验证后恢复并限流减半）
xhsctl risk status
xhsctl risk verify
xhsctl risk clear

# MCP
xhsctl mcp                                   # stdio
xhsctl mcp --http 127.0.0.1:8765             # Streamable HTTP
xhsctl mcp install --client auto             # 写入本机已安装 Agent 的配置（先备份）
xhsctl skill install                         # 安装 SKILL.md 到 ~/.agents/skills/xhsctl/
```

所有命令支持 `--format auto|json|table`：终端出表格摘要，管道出 JSON 信封。

### 退出码

| 码 | 含义 | 码 | 含义 |
|---|---|---|---|
| 0 | 成功 | 5 | 不存在 |
| 1 | 通用错误 | 6 | 风控验证（交人工） |
| 2 | 用法错误 | 7 | 协议漂移 |
| 3 | 未登录 | 8 | 写操作被拦截 |
| 4 | 限流 | | |

### MCP 工具（13 个只读）

`xhs_status` · `xhs_get_me` · `xhs_search_notes` · `xhs_search_users` · `xhs_search_suggest` ·
`xhs_get_note` · `xhs_get_note_comments` · `xhs_get_user` · `xhs_get_user_notes` ·
`xhs_get_feed` · `xhs_get_notifications` · `xhs_download_note` · `xhs_research`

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
- [jackwener/xiaohongshu-cli](https://github.com/jackwener/xiaohongshu-cli) —— CLI 形态与限流设计的参考（依其声明为 Apache-2.0）。

各来源的覆盖范围见 [docs/m0/aggregation-map.md](docs/m0/aggregation-map.md)。

## 文档

- [架构](docs/architecture.md)
- [竞品对比](docs/comparison.md)
- [合规说明](docs/compliance.md)
- [上游功能对照表](docs/parity.md)
- [真实账号实测记录](docs/live-test.md)
- [基准方法](docs/benchmark.md)
- [行为规格（`docs/spec/`）](docs/spec/00-overview.md)
