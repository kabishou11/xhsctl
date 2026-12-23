# 上游功能对照表

> 状态只有四种：**已实现**（代码在，尚无专门测试）、**测试通过**（有自动化测试覆盖）、
> **暂缓**（未到对应里程碑）、**不做**（合规边界排除）。
> 当前进度：M1 地基（协议核心层）。逐方法的细表随 M2–M7 展开，本文件先按能力组追踪。

## 1. 协议核心层（M1）

| 能力组 | 上游对应 | 状态 | 说明 |
|---|---|---|---|
| 签名：MNS 三档 | `mns.js` / `xhs_core/js` | 测试通过 | KAT 194 项逐字节一致 |
| 签名：`x-s` 信封（含 webSsk x5/x6/x7） | `sign.js` | 测试通过 | 同上 |
| 签名：`x-s-common`（含 x12） | `xs_common.js` | 测试通过 | 同上 |
| 签名：`b1` 采集器 | `b1.js` | 测试通过 | KAT + 模板全链对拍 |
| 标识：`a1` / `webId` / traceid / `search_id` / `xy-direction` | `params.py` | 测试通过 | KAT |
| 握手：SSK（X25519 + AES-256-GCM） | `ssk.py` | 测试通过 | KAT + 冷链 mock 握手 |
| 签名：`profileData`（DES-ECB） | `profile.js` | 测试通过 | KAT |
| 签名：`x-rap-param` | xhshow（MIT） | 测试通过 | KAT 29 项（双源） |
| 线上形态：28 张头顺序表 | `params.py` | 测试通过 | 契约校验 + 本地回显服务端断言 |
| 线上形态：有序 Cookie 存储（host 隔离） | `xhs_core/cookies.py` | 测试通过 | 穿插/登记序/host 只发 `acw_tc` |
| 传输层：Chrome 模拟 + 有序头发送 | `BrowserHttpClient` | 测试通过 | wreq；HTTP/1.1 回显集成测试 |
| 会话状态机：材料表 / tier 决策树 / 状态机 | `xhs_pc/state.py` | 测试通过 | 含 Creator 两档与路由 |
| 会话状态机：b1 运行时模板 | `state.py` `B1RuntimeState` | 测试通过 | PC + Creator |
| 会话状态机：`next_sign_context` | `state.py` | 测试通过 | PC + Creator |
| 鉴权层：`PcAuth`（构造校验 / `acw_tc` 抽离 / 快照） | `xhs_pc/auth.py` `XHSPcAuth` | 测试通过 | 待接 `bootstrap`（user/me）与业务层 |
| 参数装配：`generate_request_params` | `params.py` | 测试通过 | 校验/签名/头模板 |
| 设备档案：`PcDeviceProfile` | `state.py` | 测试通过 | 构造 / 回写 / 命名 b1 缓存 |
| 登录：PC 冷启动链（9 步） | `generate_init_cookies` | 测试通过 | 端到端 mock 服务端 |
| 登录：PC webprofile（`_fetch_gid` / profileData） | `_fetch_gid` | 测试通过 | mock 端到端（gid、指纹就绪） |
| 登录：PC 二维码 create / poll / status | `qrcode_login` | 测试通过 | mock 端到端（get-login-mode、X25519 握手） |
| 登录：PC 手机号（send_code / check_code / login/code） | `phone_login` | 测试通过 | mock 端到端 |
| JS 引擎：`websectiga` | `websectiga_cli.js` | 测试通过 | 内嵌 QuickJS（rquickjs）+ 按规格重写的宿主环境；合成程序/宿主自查/超时中断测试通过，真实下发程序待 XHSCTL_LIVE 抓取比对 |
| MCP：13 个只读工具（stdio 传输） | —（上游缺失） | 测试通过 | `xhs_status` / `xhs_get_me` / `xhs_search_notes` / `xhs_search_users` / `xhs_search_suggest` / `xhs_get_note` / `xhs_get_note_comments` / `xhs_get_user` / `xhs_get_user_notes` / `xhs_get_feed` / `xhs_get_notifications` / `xhs_download_note` / `xhs_research`；带 limit/fields 体积控制与 readOnlyHint |
| MCP：Streamable HTTP 传输（`--http`）+ 安装器（`mcp install` / `skill install`） | —（上游缺失） | 测试通过 | HTTP 仅绑定指定地址（默认示例 127.0.0.1，rmcp StreamableHttpService，`/mcp` 路由）、`mcp install --client auto|claude-code|claude-desktop|cursor|gemini`（写配置前备份 `.xhsctl.bak`）、`skill install` 安装内嵌 SKILL.md 到 `~/.agents/skills/xhsctl/` |
| CLI：命令骨架（login / logout / status / me / search / note / user / feed / doctor） | —（上游缺失） | 测试通过 | 输出信封 schema_version=1、退出码 0–8、会话持久化 `~/.xhsctl/session.json`（0600） |
| CLI：指标与内容工具（track / report / export / research / download） | —（上游缺失） | 测试通过 | SQLite 指标库（`~/.xhsctl/xhsctl.db`：notes/note_metrics/audit_log）、增长报告、CSV 导出、选题聚合（中位数/分位数/标题词频）、去水印图片/视频下载 |
| 限流 / 重试 / 错误退出码 | —（上游缺失） | 测试通过 | 令牌桶 1rps/突发3/日预算800、429/5xx 退避 3 次、461/471 交人工、退出码 0–8 |
| 登录：Creator 冷启动 / 派生 | `xhs_creator_login_apis.py` | 暂缓 | M5 |
| 业务：PC 读接口（bootstrap / get_user_me / search_note） | `apis/xhs_pc_apis.py` | 测试通过 | 通用签名请求装配（12 步）+ RAP + 限流重试；mock 契约测试；其余方法随 M2 补齐 |
| 业务：PC 读接口（其余读方法） | `apis/xhs_pc_apis.py` | 测试通过 | 40+ 方法实装（翻页聚合、Cookie 回写、RAP/xy/`c_device_id`/缓存头、无痕图链接、`og:video` 提取）；`risk_qr_verify` 不做（合规） |
| 业务：PC 写接口 | 同域 | 暂缓 | 按合规边界单次 + 人工确认 |
| Creator 读接口（get_user_info / get_topic / get_location_info / posted notes 分页） | `apis/xhs_creator_apis.py` | 测试通过 | CreatorProfile + CreatorApi：Creator 签名装配（b1b1、dsl_pair `undefined` 回落、完整 cookie 作签名串、头契约 CREATOR_NOTE_MANAGER* / CREATOR_SIGNED_POST）、note_manager → steady 档案切换、翻页聚合；`deviceTag != nop` 时在 QuickJS 沙箱执行服务端 `_dsf` 程序（24 字节输入 → 16 字节，`DsSig::Provided`）；登录链与发布链待 M5 余项 |
| Creator `_dsf` 程序执行 | `apis/xhs_creator_apis.py`（`_dsf`） | 测试通过 | `vm::run_dsf_program`：独立 QuickJS Runtime + 10s 超时中断，校验导出与 16×u8 输出 |
| Creator 登录链（导航/本地 Cookie/honeypot/redcaptcha/DS scripting/sbtsource/activate/CAS 会话探测/seccallback/webprofile） | `apis/xhs_creator_login_apis.py` | 测试通过 | `CreatorLoginClient`（`api/creator_login.rs`）：12 步冷链、`0201→0101` 档位切换、406 门禁重试（不重签）、websectiga 转小写、Creator profileData（`ProfileTemplate::embedded_creator` + `build_creator_profile_data`）；mock 全链契约测试 |
| Creator 二维码 / 手机号登录、`user/info` 验收、发布页桥接 | `apis/xhs_creator_login_apis.py` | 测试通过 | `generate_qrcode` / `query_qrcode_status` / `send_phone_code` / `login_by_phone` / `get_user_info` / `bootstrap_publish_navigation`（手动跟随重定向）；二维码轮询有界 [`QR_POLL_MAX`]（有意偏离） |
| Creator 发布：`get_fileIds` / `upload_media` / `query_transcode` / `encryption` / `post_note`（图文） | `apis/xhs_creator_apis.py`、`xhs_creator_util.py` | 测试通过 | 许可 3 次重签、`getSignature`（HMAC-SHA1，Node 向量）、上传头 13 项、`urlSing`、图文 body 逐字模板、话题/地点、Creator `x-rap-param`（436 B 指纹模板 + Uuid 随机化，payload 对拍上游 `rap.js`）、发布请求头与 Cookie 发布顺序；写操作单次发送（不自动重发 `code=-1`） |
| Creator CLI：`creator login / status / logout / me / notes / topics / publish` | `demo.py`、`apis/xhs_creator_login_apis.py` | 测试通过 | 会话持久化到 `creator_session.json`（0600，含 dsl/ds_program）；`publish` 默认 dry-run 预览，加 `--yes` 才单次发布并写 `audit_log` |
| IM/直播 纯协议层：手写 protobuf、RWP 信封与帧、事件解码、RSA 私信兜底 | `apis/xhs_live.py` §3.1–§3.5、§3.9 | 测试通过 | `api/im.rs`：protobuf 原语（不省略默认值）、`ChatCommand`/`ChatSendMessage`/`ChatOneMessage` 编解码、`ChatACK`/`ChatMessage` 解码、信封与握手/注册/进房/状态同步/业务帧/观众心跳、直播间推送与 IM 文本帧解码、抓包帧校验、RSAES-PKCS1-v1_5 短链私信 |
| 直播域 / 消息域 HTTP 客户端（`LiveApi`） | `apis/xhs_live.py` §3.6–§3.8、§3.10 | 测试通过 | 直播域自管签名装配（无 trace 头、`xy-common-params`、`PC_LIVE_GET/POST` 严格头顺序、限流、x-ratelimit-meta）；消息域复用 `PcApi` 业务装配；直播 15+ 接口、消息域读接口与捕获参数型接口；`get_celestial_lt` 刷新 `RWP_LOGIN_TOKEN` |
| RWP WebSocket 推送客户端（`PushClient`） | `apis/xhs_live.py` §3.5 | 测试通过 | `WireClient::connect_websocket`（wreq `ws` feature）；握手串行等应答（10s）、注册 im/room、进房、私信/直播弹幕帧、抓包帧回放、事件流与 pending 缓冲；本地 WS 服务端端到端测试 |
| 风控暂停 / 人工验证交接（`risk status/verify/clear`） | 计划 §5.4 | 测试通过 | `RiskStore`（`risk.json` 0600）；461/471 自动记录并在后续命令本地拦截（exit 6）；`risk clear` 后 PC 请求限流减半（0.5 rps）；`doctor` 输出风控状态 |
| M9 只读冒烟测试（默认忽略） | 计划 §9 | 已实现 | `crates/xhsctl/tests/live_smoke.rs`：`XHSCTL_LIVE=1` 才执行，顺序 user/me → 搜索 1 页 → 笔记详情 → 一级评论 1 页 → 用户信息 → 下载 1 张图，遇 461/471 停止并写 `risk.json` |
| IM/直播 CLI（`live categories/square/room`、`im chats/history/unread/following/send`） | — | 测试通过 | 读接口直接调用；`im send` 需要 `--yes`（否则 exit 8 write-blocked），单次发送并写审计 |
| Creator 发布：视频分支（`extract_video_cover_and_metadata`、`get_post_note_video_data`、转码轮询） | `xhs_creator_apis.py`、`xhs_creator_util.py` | 测试通过 | `api/video.rs`：MP4（ISO BMFF）解析（avcC/SPS/PPS、stts/stsz/stsc/stco、tkhd/mdhd）→ OpenH264 解码首帧 → JPEG 封面（`openh264` + `jpeg-encoder` 依赖）；元数据逐字模板（AVC/BT.709/AAC 48000/双声道，`round(fps,3)`，`duration=frame_count/fps*1000` 截断）；`build_post_note_video_data` 逐字 body；`upload_media` 视频分支校验 `X-Ros-Video-Id`；转码轮询 20×3s（`success=false` 跳过等待）；OpenH264 编码合成 MP4 的端到端测试 |
| Creator `XYW_` 签名（xhshow 旧版协议，Spider_XHS 未使用） | `xhshow/core/xyw_crypto.py` | 测试通过 | `sign/creator.rs`：AES-128-CBC（标准 S-box、PKCS#7）+ `xyw_content_string` + `sign_xyw`，GET/POST 输出与 xhshow 两个向量逐字节一致；当前发布链仍走 MNS0101/x-s 信封 |
| 私信 / 直播 | `apis/xhs_live.py` 等 | 暂缓 | M6；弹幕、批量合作邀请列为高风险 |
| 蒲公英（pgy） | `xhs_pugongying_apis.py` | 测试通过 | 签名头（只签 x-s/x-t 轻量路径，API 不含 query）、ensure_ascii JSON、类目解析、博主列表三步请求、详情/粉丝/笔记、self_info（不签名）、抓包回放、send_invite |
| 千帆（qf） | `xhs_qianfan_apis.py` | 测试通过 | 无签名头模板、类目数据/分页、详情/合作/店铺/商品/粉丝（distribuitor 拼写原样保留） |
| 数据下载（去水印） | `xhs_utils/download_util.py` | 暂缓 | M3（修掉上游并发/去重缺陷） |
| 无人值守循环 / 自动回复 / 模拟互动 / 多账号矩阵 / 代理池 / 验证码自动绕过 | 上游部分脚本提供 | 不做 | 平台合规边界（见 [compliance.md](compliance.md)） |
| 发布工程（README 双语、Dockerfile、install.sh、release workflow、benchmark） | — | 已实现 | M8 进行中：release.yml 需在真实 tag 上验证 musl/BoringSSL 交叉构建 |
