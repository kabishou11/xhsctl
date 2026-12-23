# 基准方法（待 M8 收尾时执行并填入数值）

> 目的：量化「签名从每请求 ~200ms 的 Node 进程启动降到毫秒内」等开销差异。
> 约束：同一台机器、同一账号、同一请求序列，两边限流设成一样（或都关掉后取中位数）。

## 指标

| 指标 | 方法 | xhsctl | 上游 Spider_XHS |
|---|---|---|---|
| 冷启动 | `time xhsctl --version` vs `python -c "import ..."` | | |
| 每请求签名开销 | 同一 `api` + body 调 1000 次签名的均值（`sign_full`） | | Node 子进程（每请求 2–3 个） |
| 100 张图下载耗时 | 固定 100 个图片 URL 顺序/并发下载 | | |
| MCP 工具延迟 | `tools/call xhs_get_me` 端到端（stdio） | | — |
| 二进制大小 | `ls -lh target/release/xhsctl` | | — |

## 复现

- 纯签名开销可离线测：`cargo test -p xhsctl-core --lib` 中 `sign_full` 的单元测试即可循环计时；
- 端到端需真实会话与 `XHSCTL_LIVE=1`；**不要**用基准脚本压测线上（默认限流本身即目标）。

## 已测（本地、非正式）

- KAT 194 项 + b1 链路对拍：单测套件整套 0.16s 内跑完（签名核心为纯 Rust，无子进程）。
- 对比：上游每次签名至少 spawn 一个 `node` 进程（`xhs_pc/runtime.py` 注释与上游 README 均说明）。
