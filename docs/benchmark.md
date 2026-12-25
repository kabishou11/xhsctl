# 基准方法

> 目的：量化「签名从每请求 ~200ms 的 Node 进程启动降到微秒级」等开销差异。
> 约束：同一台机器、同一账号、同一请求序列，两边限流设成一样（或都关掉后取中位数）。

## 指标

| 指标 | 方法 | xhsctl | 上游 Spider_XHS |
|---|---|---|---|
| 冷启动 | `xhsctl --version` 20 次取中位数 | **3.3 ms**（min 2.9；首轮含系统校验 465 ms） | 未测（需 Python + Node 环境） |
| 每请求签名开销 | 同一 `api` + body 调 2000 次 `generate_request_params` 的均值 | **~9.9 µs/次（release）** | Node 子进程（每请求 2–3 个，~200ms 量级） |
| 100 张图下载耗时 | 固定 100 个图片 URL 顺序/并发下载 | 未测（下载受默认 1 rps 限流约束，且需真实媒体 URL） | 未测 |
| MCP 工具延迟 | stdio：initialize 后 20 次 `tools/call xhs_status` 往返中位数（不含联网） | **init 2.9 ms；调用 0.05 ms** | — |
| 二进制大小 | `ls -lh target/release/xhsctl` | **16.2 MB**（thin LTO + `strip = "symbols"`，含 OpenH264；4a3f5be 重建实测） | — |

「未测」项需真实账号会话与媒体 URL 后补测；**不要**用基准脚本压测线上
（默认限流本身即目标）。

## 复现

```bash
# 纯签名 / 头装配 / Cookie 视图 / b1 开销（离线）
cargo test -q -p xhsctl-core --release --test bench_sign -- --ignored --nocapture
```

- 基准使用计数 `GlobalAlloc` 同时打印每次调用的堆分配次数与字节数；
- 回归判据在同目录 `crates/xhsctl-core/tests/bench_baseline.json`：每项不得超过基线
  **4.0 倍**（机器噪声窗口），同时保留 `sign_full < 5000 µs` 的极端兜底；
- 换机器/跨平台跑时可按本机重测后更新基线文件（数值仅作本机回归参考，不是跨平台承诺）。

## 已测（本机 macOS arm64 / Apple M5，release，2026-12-25）

| 基准项 | 平均耗时 | 堆分配 |
|---|---|---|
| `sign_full` + 头模板（业务 POST，无 webSsk） | **9.90 µs/次** | 89 次 / 8914 B |
| `next_sign_context`（tier + 材料 + seq） | **0.42 µs/次** | 2 次 / 68 B |
| MNS `0301` | 1.23 µs/次 | 10 次 / 821 B |
| MNS `0201`（XXTEA） | 2.18 µs/次 | 11 次 / 989 B |
| MNS `0101`（Base58 密钥流） | 53.17 µs/次 | 17 次 / 1479 B |
| `x-s-common` | 2.15 µs/次 | 30 次 / 3089 B |
| `b1`（`generate_b1`） | 18.81 µs/次 | 177 次 / 26185 B |
| `current_b1`（默认分支，含状态取样） | 18.61 µs/次 | 198 次 / 26910 B |
| `profileData`（build + encode） | 1224.37 µs/次 | 3630 次 / 862564 B |
| `x-rap-param`（含 gzip） | 25.24 µs/次 | 30 次 / 306310 B |
| `ids`（trace + xray + search_id + xy） | 0.40 µs/次 | 7 次 / 141 B |
| `ordered_wire_headers`（业务 POST 15 头 + cookie） | 4.87 µs/次 | 138 次 / 5913 B |
| `cookies_for_url`（共享 + host 桶穿插） | 1.59 µs/次 | 28 次 / 1510 B |
| `url_host` | 0.09 µs/次 | 1 次 / 21 B |

说明：

- 对照：上游每次签名至少 spawn 一个 `node` 进程（约 200ms 量级）；纯 Rust 主路径
  （`sign_full` + 头模板）约为其 **2 万分之一**；
- `mns 0101` 的 Base58 编码和 `profileData`（只在登录链构建，热路径不调用）是已知
  可继续优化的长尾，暂不影响每请求主路径；
- KAT 194 项 + b1 链路对拍在单测套件 0.2s 内跑完（纯 Rust，无子进程）；
- 吞吐被内置限流（默认 1 请求/秒、突发 3、日预算 800）有意封顶——「更快」指开销，
  不是绕过限流。
