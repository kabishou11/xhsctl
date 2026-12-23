# xhsctl

> 小红书的控制面：一个 Rust 单二进制，同时是 CLI、stdio MCP 和 HTTP MCP，给人和 AI Agent 用。

**状态：开发中，尚未发布。**

## 这是什么

`xhsctl`（读作 x-h-s-c-t-l）让你从终端或任何支持 MCP 的 AI Agent 里搜索笔记、读评论、看博主、下载素材、追踪自己和对标笔记的数据。

## 许可与用途

**本项目仅供学习交流、技术研究与个人非商业用途，禁止任何商业化行为**（与上游 cv-cat/Spider_XHS 同一立场）。完整条款见 [LICENSE](LICENSE)。

## 合规声明

- 本项目是非官方工具，与小红书公司没有任何关联。
- 使用前请阅读并遵守小红书的用户协议与社区规范。小红书明确禁止用技术手段自动发布内容、在评论和私信中模拟真人互动、以及由 AI 托管运营账号。
- 因此 `xhsctl` 不提供任何无人值守的自动化：写操作一律是单次、需要人工确认、会留下审计记录的动作。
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
