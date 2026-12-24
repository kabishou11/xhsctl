# 聚合映射：每个产物从哪来

> 依据：[license-audit.md](license-audit.md)（2026-12-23 审计）。
> 来源缩写：**SPX** = cv-cat/Spider_XHS（规格洁净室）；**XH** = Cloxl/xhshow（MIT，可移植）；
> **JW** = jackwener/xiaohongshu-cli（声明 Apache-2.0，工程借鉴）。
> “现状”列：✅ 已在 `xhsctl-core` 实现并通过测试/KAT。

## 1. 签名与协议产物

| 产物 | 首选来源 | 交叉验证 | 现状 |
|---|---|---|---|
| `a1` / `webId` | XH `utils/random_gen.py`（与 SPX 公式一致，两家同值） | XH 测试 | ✅ |
| `x-t`、`x-b3-traceid`、`x-xray-traceid` | XH | — | ✅ |
| `xy-direction`（MurmurHash3） | XH `utils/sharding.py` | XH | ✅ |
| `search_id` / `request_id` | XH（注意 JW 用大写 base36，以 SPX 规格的小写为准） | XH | ✅ |
| 自定义 Base64 / Base58 字母表 | XH 与 SPX 同值 | 双源 | ✅ |
| MNS `mns0301_` | XH `core/crypto.py`（静态环境指纹尾）+ SPX 规格（动态 envFpTail） | **双源对拍** | ✅ |
| MNS `mns0201_`（XXTEA 变体） | 仅 SPX 规格 | 无第二来源 | ✅ |
| MNS `mns0101_`（Base58） | 仅 SPX 规格 | 无第二来源 | ✅ |
| 静态 dsf ARX 哈希 | XH `core/crypto.py::_custom_hash_v2` | **双源对拍** | ✅ |
| `x-s` 信封（x0–x4） | XH `client.py::sign_xs`（4.3.5 形态） | XH | ✅（按 SPX 4.4.3 规格） |
| `x-s` 的 x5 | 仅 SPX 规格 | 无 | ✅ |
| `x-s` 的 x6/x7（webSsk 派生） | 仅 SPX 规格 | 无 | ✅ |
| `x-s-common`（无 x12 形态） | XH `core/common_sign.py` | **双源对拍** | ✅ |
| `x-s-common` 的 x12（dslPair） | 仅 SPX 规格 | 无 | ✅ |
| `b1`（x8） | XH `generators/fingerprint.py`（RC4 同密钥；合成指纹档案） | **双源对拍**（算法层） | ✅ |
| `webSsk`（X25519 + AES-256-GCM） | 仅 SPX 规格（密码学原语用 Rust crate） | 无 | ✅ |
| `profileData`（webprofile / gid） | 仅 SPX 规格（DES 密钥 XH 同值） | 无 | ✅ |
| `x-rap-param`（PC 形态） | **XH `core/xrap.py`（MIT）** —— S-box、轮密钥与 SPX 同值，且自带已知对测试 | XH `tests/test_xrap.py` | ✅ |
| `x-rap-param` 的交互轨迹 / 环境快照 | XH 的两段默认快照（196+84B，与 SPX 模板不同值，属可替换采集件） | XH | ✅（默认值内置，可注入替换） |
| Creator `XYW_` AES-128-CBC 签名 | **XH `core/xyw_crypto.py`（MIT）**（JW 的移植版本反而有来源瑕疵） | XH | ✅ `sign/creator.rs`（KAT + CLI `--sign-format xyw`） |
| Creator `urlSing`（MD5+盐） | 仅 SPX 规格 | 无 | ✅ `sign/creator.rs`（上传许可签名） |
| `q-sign-algorithm`（ROS 直传鉴权） | 仅 SPX 规格（HMAC-SHA1/SHA1，标准原语） | 无 | ✅ `sign/creator.rs`（`upload_media_*`） |
| 服务端 DS 程序执行（`_dsf` VM） | 无静态来源（程序运行时下发） | — | ✅ `vm`（rquickjs；Creator 登录/发布实测） |
| `websectiga`（JSVMP） | 无静态来源 | — | ✅ `vm`（rquickjs；PC 登录/风控链） |

## 2. 流程与工程形态

| 能力 | 来源 | 说明 |
|---|---|---|
| 冷启动链（访客 `web_session`） | SPX 规格 `04-login-pc.md`（完整 9 步） | JW 只有最简 activate 形态，作降级路线 |
| 二维码登录 | SPX 规格（完整）；JW `qr_login.py`（纯 HTTP 最简形态） | 以 SPX 为主，JW 作对照 |
| 手机号登录 | 仅 SPX 规格 | — |
| Creator 登录 | 仅 SPX 规格（12 步） | 注意审计发现的“406 重试不重签”等真实行为 |
| 图文发布 | SPX 规格（`07-api-creator.md`）；JW `client_mixins.py`（不带 rap 的最简形态） | 以 SPX 为主 |
| 视频发布（封面/转码轮询） | 仅 SPX 规格 | OpenCV 部分用 ffprobe 或纯 Rust 替代 |
| 下载（去水印/视频 CDN） | SPX 规格 `10-data-download.md` | 修掉上游缺陷：并发、跳过已下载 |
| CLI 命令面与输出信封 | JW（29 命令、`ok/schema_version/data` 信封、`--json/--yaml`） | 我们再加 `meta`（count/cursor/has_more）与字段裁剪 |
| 限流与退避 | JW（高斯抖动 ~1–1.5s、5% 长停、429/5xx 指数退避、验证码渐进冷却） | 默认开启，参数外置 |
| SKILL.md / Agent 技能 | JW `SKILL.md` | 我们自写，形式借鉴 |
| 私信 / 直播（WebSocket + protobuf） | 仅 SPX 规格 `08-api-live-im.md` | 注意上游该域当前实际是坏的（头契约矛盾） |
| 蒲公英 / 千帆 | 仅 SPX 规格 `09-api-pgy-qf.md` | 交互式 `input()` 去掉 |

## 3. 交叉验证计划（重叠算法的双源对拍）

对 XH 与 SPX 都覆盖的算法，Rust 实现必须同时通过两家的向量：

1. **向量来源 A（已有）**：`spikes/sign/vectors/core_vectors.json`（165 项，SPX JS 参考实现产出）；
2. **向量来源 B**：运行 XH 的公开 API（`a1`、`sign_xs`、`sign_xs_common`、
   `x_rap_param`、`sign_xyw`、`get_sharding_key` 等）在相同注入参数下产出第二组向量；
   XH 自带的 `tests/test_xrap.py` 已知对直接转录；
3. 两组合计通过 = 双源一致；只有单源的部分在 `docs/parity.md` 标注“单源验证”。

## 4. 数据文件的处理

采集类常量（密钥流、指纹模板、参考档案）不进源码，作为外置数据文件在运行时加载
（路径与格式记录在 `docs/spec/12-data-files.md`）；`spikes/` 的向量文件仅含输出，
不含上游源码——两者都符合“学习用途、非商用”的立场与致谢要求。
