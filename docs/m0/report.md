# M0 技术验证与许可阶段报告

> 周期：2026-12-23（单日完成）。仓库：`/Users/kabishou11/媒体运营/xhsctl`（git，私有，待用户决定公开时机）。
> 结论先行：**四项验证三项通过、一项按计划并入 M1；许可立场由用户决定与上游一致（学习用途、禁止商用）；M0 全部交付物完成，进入 M1。**

## 1. 验证结果

### 验证 1：HTTP 栈 —— ✅ 通过（Windows 留给 CI）

| 项 | 结果 |
|---|---|
| 选型 | `wreq` 6.0.0-rc.31 + `wreq-util` 3.0.0-rc.14（`rquest` 已从 crates.io 消失，改名 `wreq`） |
| Chrome 模拟档案 | 已发布版含 `Profile::Chrome146`（上游所用版本），主干已到 v157 |
| 头顺序 | 本地 TLS+HTTP/2 回显实测：16 头顺序**原样上线**；`Emulation` 构建器 `.headers(false)` 关掉默认头后，**库不追加任何多余头**；唯一自动行为是 POST 末尾补 `content-length`（与上游 curl_cffi 行为同类） |
| 构建 | macOS arm64 ✓（BoringSSL 约 48 秒，**前提装 cmake**）；Linux x86_64/arm64 musl 交叉编译 ✓（cargo-zigbuild，各约 4 分钟，9–11MB）；Windows x86_64-gnu ✗（BoringSSL CMake 在 mingw 下失败）→ 在 GitHub Actions 的 windows-latest（MSVC）构建 |
| 推论 | `cargo install` 只能作次要安装渠道（需 cmake）；预编译二进制是主渠道 |

### 验证 3：签名基座 —— ✅ 通过（超额完成）

- **已知答案测试 194 项全部通过**，与参考实现逐字节一致；
- 覆盖：MNS 三档（0101/0201/0301）、`x-s` 信封（含 webSsk 的 x5/x6/x7）、`x-s-common`（含 x12）、`b1`、`a1`/`webId`/两个 traceid/`search_id`/`xy-direction`、SSK 握手（X25519+AES-256-GCM）、`profileData`（DES-ECB 零填充）、`x-rap-param`（xxHash32 + 自定义 S-box 分组密码 + TLV + gzip + 信封，移植自 xhshow）；
- 双来源向量：Spider_XHS 的 JS（165 项）+ xhshow 的 Python（29 项，含其测试套件的完整已知对）；
- 质量门：fmt ✓、clippy `-D warnings`（pedantic）✓、单元测试 44 项 ✓。

**实现过程中的关键实测结论**（都已进代码注释或提交说明）：
- `b1` 的 RC4 输出按 Latin-1 转字符再做 UTF-8 编码（≥0x80 字节膨胀为 2 字节）；
- CryptoJS 的 ZeroPadding 在长度已对齐时**不**追加整块（三个对齐用例实测）；
- flate2 的 `zlib-rs` 后端小数据压缩流与 C 版 zlib 不同（均合法但不逐字节同），对拍必须用 `zlib` 后端；
- `profileData` 的 `i12` 内层对象要复现 JS 的整数键升序重排；
- DES/ECB、XXTEA 的端序与字长细节全部以向量锁定。

### 验证 4：许可审计 —— ✅ 完成，用户已决策

- 审计结论（[license-audit.md](license-audit.md)）：Spider_XHS 无 LICENSE 正文；xhshow 是完整 MIT；jackwener 声明 Apache-2.0 但无正文，其签名本就委托 xhshow；MNS 0101/0201、websectiga、webSsk、profileData、x5/x6/x7、x12、Creator 登录/XYW、`q-sign-algorithm`、手机号登录、视频发布**只有 Spider_XHS 有实现**；
- **用户决定（2026-12-23）**：与上游同一立场——学习交流、禁止商用。LICENSE 为自写非商用条款；发布渠道 GitHub/crates.io（license-file），放弃 Homebrew；原发布门槛解除，礼节性告知信备好待发（[upstream-license-inquiry.md](upstream-license-inquiry.md)）；
- **用户决定：聚合多仓库**。[aggregation-map.md](aggregation-map.md) 逐产物标注来源与双源交叉验证计划；xhshow 直接补上了 `x-rap-param` 与 Creator `XYW_` 签名两个原本的来源缺口。

### 验证 2：JS 引擎 —— ⏸ 按计划并入 M1

抓真实 `websectiga`/`_dsf` 样本需先跑通冷启动链；决定等自研 Rust HTTP 层就位后用它抓取，再在 rquickjs 里比对 20 组，避免为上游搭一套 Python 运行时。
**风险已预先收窄**：PC 数据接口的 DS 签名恒走本地静态 ARX 哈希（02e 规格确认），只有 Creator 与冷启动需要执行下发程序。

## 2. 行为规格（重写的唯一依据）

`docs/spec/` 共 18 份（00–12，其中 02 分 a–f），全部由只读代理产出、每条关键事实带 `文件:行号` 出处，标注已确认/未确认。要点修正：

- 请求头顺序表实为 **28 张**（27 张命名静态 + 1 张运行时拼接），不是我们最初以为的 13 张；Creator `post_note` 绕过顺序表（上游自述未经抓包核对）；
- 上游直播/私信域按当前源码**本来就会抛异常**（头契约矛盾），我们按意图实现；
- 两套 Cookie 视图（线上按 host 穿插 `acw_tc`；签名用 `document_cookie`：PC 黑名单 7 项 / Creator 白名单 10 项固定序）；
- 上游工程缺陷（按声明安装登录链大概率不可用、`cryptography` 未声明、Dockerfile 缺 `npm install`）——Rust 版不存在这些问题。

## 3. 工程现状

- workspace：`crates/xhsctl-core`（签名层 9 个模块）+ `crates/xhsctl`（占位入口）+ `spikes/`（验证程序，不入 workspace）；
- 提交链：`7bf7ee6` → `e15b7c7` → `44bc3a6` → `708e550` → `769d772` → `79ddc83` → `4f040e1` → `dbca607` → `d893a94`；
- 全部提交均通过质量门。

## 4. go / no-go

| 事项 | 决定 |
|---|---|
| wreq 作 HTTP 层 | **go**（Windows 走 CI/MSVC；cmake 依赖记录在案） |
| 纯 Rust 签名层 | **go**（194 项 KAT；仅 websectiga/_dsf 留 JS 引擎，M1 实测） |
| 许可 | **go**（非商用学习条款，用户拍板） |
| 聚合策略 | **go**（xhshow 直搬 + SPX 洁净室 + 双源对拍） |
| 公开发布 | 待用户执行：建 GitHub 仓库并推送（本地已就绪） |

## 5. M1 计划（下一步）

1. `ClientProfile`（版本常量外置：webBuild/signVersion/UA/TLS 档案）；
2. HTTP 层：wreq 接入 + **28 张**头顺序表契约测试 + 有序 Cookie 存储（host 隔离）；
3. `SessionState`（seq/loadts/ets/dsllt/tiga/DS 刷新规则、tier 决策树）；
4. 冷启动链 + 二维码/手机号登录（按 04/05 规格）；
5. 用自研客户端抓 `websectiga`/`_dsf` 样本 → rquickjs 比对 20 组（补验证 2）；
6. 限流/重试/错误与退出码；
7. xhshow 双源向量补齐（`sign_xs`/`sign_xs_common`/`XYW`）。

M1 放行条件：KAT 继续全绿 + 用真实账号完成一次登录与一次搜索。
