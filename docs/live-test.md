# 真实账号实测记录

> 仅记录测试日期、流程与结果，**不记录**账号标识、Cookie、会话文件内容等个人信息。

## 2026-12-23 · 首次真实账号扫码登录

| 项 | 结果 |
|---|---|
| 构建 | macOS arm64，debug |
| 流程 | `xhsctl login`：匿名冷启动链 9 步（含 `websectiga` 的 QuickJS 执行）→ 二维码创建 → 预检查 → webprofile 指纹上报 → 扫码 → 轮询 `codeStatus=2` → `login/qrcode/status` → `user/me` 验收 → bootstrap → 会话写入 `~/.xhsctl/session.json`（0600） |
| 登录 | **成功**（`user/me` 返回 `guest:false`，会话文件落盘） |
| 只读校验 | `xhsctl status`（本地）、`xhsctl me`（1 次请求）成功 |
| 搜索 | `xhsctl search "<关键词>" --limit 5`（1 次请求）返回 **HTTP 461（antiSpider 风控验证）** |
| 风控处理 | 按合规边界**立即停止**（退出码 6，提示 `xhsctl risk verify` 交人工）：不重试、不绕过、不再继续发请求 |

结论：

- M1 放行条件中的「KAT 全过」「真实账号登录成功」达成；「一次搜索」首次触发 461 风控验证——属于新设备冷启动登录后立即搜索的常见风控信号，客户端按设计停在原地。
- 后续：暂停自动化请求、以官方 App 正常使用为主；如需让搜索恢复，应人工完成 App 内安全验证后再低频重试，不做自动绕过。
- `ApiError::RiskVerify` 已补充 `verifyuuid`/`verifytype` 响应头与响应体摘要，便于人工验证时使用。
