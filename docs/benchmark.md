# 基准方法

> 目的：量化「签名从每请求 ~200ms 的 Node 进程启动降到毫秒内」等开销差异。
> 约束：同一台机器、同一账号、同一请求序列，两边限流设成一样（或都关掉后取中位数）。

## 指标

| 指标 | 方法 | xhsctl | 上游 Spider_XHS |
|---|---|---|---|
| 冷启动 | `xhsctl --version` 20 次取中位数 | **3.3 ms**（min 2.9；首轮含系统校验 465 ms） | 未测（需 Python + Node 环境） |
| 每请求签名开销 | 同一 `api` + body 调 1000 次签名的均值（`sign_full`） | **~10.4 µs/次（release）** | Node 子进程（每请求 2–3 个，~200ms 量级） |
| 100 张图下载耗时 | 固定 100 个图片 URL 顺序/并发下载 | 未测（下载受默认 1 rps 限流约束，且需真实媒体 URL） | 未测 |
| MCP 工具延迟 | stdio：initialize 后 20 次 `tools/call xhs_status` 往返中位数（不含联网） | **init 2.9 ms；调用 0.05 ms** | — |
| 二进制大小 | `ls -lh target/release/xhsctl` | **21 MB**（静态编译 OpenH264） | — |

「未测」项需真实账号会话与媒体 URL 后补测；**不要**用基准脚本压测线上
（默认限流本身即目标）。

## 复现

- 纯签名开销可离线测：`cargo test -q -p xhsctl-core --test bench_sign -- --ignored --nocapture`
  （加 `--release` 看稳态）；
- 端到端需真实会话与 `XHSCTL_LIVE=1`。

## 已测（本机 macOS arm64，2026-12-23）

| 项 | debug | release |
|---|---|---|
| `sign_full` + 头模板（业务 POST，含 webSsk x6/x7） | ~95 µs/次 | **~10.4 µs/次** |
| `next_sign_context`（tier + 材料 + seq） | ~0.9 µs/次 | **~0.6 µs/次** |

- 对照：上游每次签名至少 spawn 一个 `node` 进程（约 200ms 量级）。
- KAT 194 项 + b1 链路对拍：单测套件整套 0.16s 内跑完（签名核心为纯 Rust，无子进程）。
- 吞吐被内置限流（默认 1 请求/秒）有意封顶——「更快」指开销，不是绕过限流。
