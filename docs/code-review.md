# 代码审查记录（2026-12-23）

> 范围：`crates/xhsctl-core`（约 1.6 万行）与 `crates/xhsctl`（约 1.6 千行）。
> 方法：人工通读关键路径 + `clippy -D warnings`（pedantic）+ 微基准 + grep 扫描。

## 1. 本轮修复（性能 / 简洁性）

| 发现 | 处理 | 效果 |
|---|---|---|
| `Keystreams::embedded()` 每次签名都 `clone()` 两份密钥流（约 2KB 堆分配 ×2） | 改为返回 `&'static Keystreams`（`LazyLock` 共享） | 每请求少 2 次分配 + 2 次拷贝 |
| `download::download_media_to_dir` 每张图都 `WireClient::new`（重建 TLS 指纹客户端） | 抽出 `fetch_media_with(&WireClient, url)`，一批下载复用一个客户端 | 100 张图从 100 次客户端构造降到 1 次 |
| 空结果/无操作: 无

## 2. 微基准（本机 macOS arm64）

| 项 | debug | release |
|---|---|---|
| `sign_full` + 头模板（业务 POST，含 webSsk x6/x7） | ~95 µs/次 | **~10.4 µs/次** |
| `next_sign_context`（tier 决策 + 材料选择 + seq） | ~0.9 µs/次 | **~0.6 µs/次** |

对照：上游每个签名 spawn 一个 Node 子进程（约 200ms 量级）。纯 Rust 签名是它的
约 2 万分之一开销；**吞吐被内置限流（默认 1 rps）有意封顶**，不是瓶颈。

复现：`cargo test -q -p xhsctl-core --test bench_sign -- --ignored --nocapture`
（加 `--release` 看稳态）。

## 3. 已守住的约定（审查确认）

- `unsafe_code = "deny"`（全仓 0 处 unsafe）；
- production 代码没有 `TODO` / `FIXME` / `unimplemented!` / `todo!`；
- 裸 `unwrap()` 只出现在 `#[cfg(test)]` 测试里（生产代码用 `?` / `expect("不变量")`）；
- 签名层纯函数、无 I/O；状态机（`session/`）不触网；I/O 只在 `http/client.rs`、
  `api/*`、`download.rs`；
- 错误分类统一走 `error::ErrorKind` → 退出码 0–8，风控错误带 `verifyuuid`/`verifytype` 诊断。

## 4. 已知技术债 / 后续可做

| 项 | 说明 |
|---|---|
| `api/pc.rs` 偏长（~2 千行） | 40+ 方法 + 聚合循环；如需拆分可按域分文件，纯重排、不影响行为 |
| `PcSignContext` 每次签名克隆 6 个版本串 | 微基准里占比极小（~10µs 总耗时），暂不优化，避免引入生命周期噪声 |
| `main.rs` / `mcp.rs` 命令分发重复的「加载 API → 调方法 → ensure_success」 | 可抽小宏/helper 收敛，等 M5 加入 Creator 命令时一并整理 |
| release.yml 的 musl 交叉构建 | 尚未在真实 tag 上验证（需 `musl-gcc` + BoringSSL cmake） |
