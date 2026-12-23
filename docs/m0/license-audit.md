# 许可审计：`xhshow` 与 `jackwener/xiaohongshu-cli`（M0）

> 审计对象：`_ref/xhshow` @ `b242a84`、`_ref/xiaohongshu-cli` @ `ff27766`；对照基线 `_ref/Spider_XHS` @ `7b5a8f3`。审计日期 2026-12-23。
> 方法：静态阅读，**未执行任何参考仓库代码**，未联网。许可证与提交信息取自 `git log` / 文件原文；“是否同值”用只读脚本比对（仅标准库做正则与 JSON 解析，`python3 -I`，工作目录在仓库之外，不导入仓库模块）。
> 行号约定：`xhshow/` 路径省略前缀 `src/xhshow/`；`xiaohongshu-cli/` 路径省略前缀 `xhs_cli/`；`Spider_XHS/` 写全路径。
> 标注：【已确认】= 有文件、行号或比对结果支撑；【未确认】= 未能核实，不作推断。三个本地克隆均为浅克隆（各 1 个提交），看不到历史。

---

## 0. 结论速览

| 问题 | 结论 |
|---|---|
| xhshow 的实现方式 | 【已确认】**纯 Python 重实现**。无 JS 文件、无 JS 引擎、无网络代码；唯一第三方依赖 `pycryptodome`，且只用到 RC4，AES 为自写纯 Python |
| xiaohongshu-cli 的实现方式 | 【已确认】**签名全部委托 PyPI 依赖 `xhshow`（纯 Python）**，自身不含签名算法；自有的只有 Creator `XYW_` AES-128-CBC 签名、搜索 id、二维码登录与图文发布等 HTTP 流程。无 JS 引擎；浏览器辅助扫码会启动 Camoufox 真实浏览器 |
| 许可声明 | xhshow：MIT，有正文，有版权人。xiaohongshu-cli：声明 Apache-2.0（SPDX），但**无许可证正文、无版权人行** |
| 无许可明确来源的产物 | 见 [§6](#6-结论来源缺口)。两家都不覆盖：MNS `mns0101_`、`mns0201`、服务端 DS 程序执行、`websectiga`、`webSsk`、`profileData`、`x-s` 的 x5/x6/x7、`x-s-common` 的 x12、`q-sign-algorithm`、手机号登录、Creator 域登录、视频发布 |

---

## 1. 许可证声明与提交信息【已确认】

| 项目 | xhshow | jackwener/xiaohongshu-cli | （对照）Spider_XHS |
|---|---|---|---|
| 许可证文件 | `xhshow/LICENSE`，21 行，MIT 标准全文 | 无 `LICENSE`、`NOTICE`、`COPYING` | 无；`git ls-files` 与可见历史均无 |
| 声明位置与逐字原文 | `xhshow/LICENSE:1` `MIT License`<br>`xhshow/LICENSE:3` `Copyright (c) 2024 Cloxl`<br>`xhshow/pyproject.toml:17` `"License :: OSI Approved :: MIT License"`<br>`xhshow/README.md:200-202` `## License` / `[MIT](LICENSE)` | `xiaohongshu-cli/pyproject.toml:10` `license = "Apache-2.0"`<br>`xiaohongshu-cli/pyproject.toml:17` `"License :: OSI Approved :: Apache Software License"`<br>`xiaohongshu-cli/README.md:491-493` `## License` / `Apache-2.0` | `Spider_XHS/README.md:18` 徽章标 `license-MIT` 并链接 `LICENSE`（该文件不存在）<br>`Spider_XHS/README.md:74` 写明仅供学习交流、禁止商业化 |
| 版权人 | Cloxl（`LICENSE:3`；作者邮箱见 `pyproject.toml:12`） | 未声明 | 未声明 |
| 上游地址 | `https://github.com/cloxl/xhshow`（`pyproject.toml:38`） | `https://github.com/jackwener/xiaohongshu-cli`（`pyproject.toml:37`） | `https://github.com/cv-cat/Spider_XHS` |
| 最近一次提交 | `b242a84f9c5a6a971bc4c90c63ad43345a4bf8a1 2026-06-11T19:35:34+08:00 docs(readme): add LINUX DO community section (#109)` | `ff277664f37d28f5c2c8db2cff5dbace676b434d 2026-12-20T19:09:49Z docs: feature EveryInfra in the first README sponsor row` | `7b5a8f35516276fb18ec21e50dab5e081d689ca1 2026-12-18T16:02:50+08:00 docs: add AdsPower sponsor ad (#199)` |
| 本地分支 / 工作区 | `master` / 干净 | `main` / 干净 | `master` / 干净 |

补充说明（许可证文本的字面要求，非法律意见）：

- MIT 只有一个条件：在副本或实质部分中保留版权声明与许可声明。移植 xhshow 的算法时，需在产物中带上 `LICENSE:1-13` 那段声明。
- Apache-2.0 声明本身明确，但仓库没有正文。移植时需自行附上 Apache-2.0 标准全文，并注意其第 4 条的保留声明、标注修改等要求。
- 【已确认】来源瑕疵：`xiaohongshu-cli/xhs_cli/creator_signing.py:7` 写有 `Ported from: ~/readers/redbook/src/lib/creator-signing.ts`。该上游不在仓库内，其许可证【未确认】。仓库把它声明为 Apache-2.0，但作者并非从零重写。
- 两家仓库内再无其它来源声明（检索 `ported from`、`based on`、`致谢`、`移植` 等均无命中）。
- 范围提示：这两份许可证只覆盖两家作者自己的表达。其中的协议常量（自定义字母表、密钥流、S-box 等）是从小红书客户端提取的事实，其权利状态不因这两份许可证而改变。xhshow 的实现是否派生自其它仓库：【未确认】（浅克隆无历史可查）。

---

## 2. 运行时依赖与“无 JS 运行时”判定【已确认】

### 2.1 依赖清单（逐字）

| 仓库 | 位置 | 运行时依赖（逐字） | 开发依赖（不随包分发） |
|---|---|---|---|
| xhshow | `xhshow/pyproject.toml:25-27` | `"pycryptodome>=3.23.0"` | `pytest`、`pytest-asyncio`、`black`、`ruff`（`:29-35`、`:86-90`） |
| xiaohongshu-cli | `xiaohongshu-cli/pyproject.toml:21-31` | `"httpx>=0.27"`、`"click>=8.0"`、`"rich>=13.0"`、`"browser-cookie3>=0.19"`、`"pycryptodome>=3.20"`、`"xhshow>=0.1.9"`、`"PyYAML>=6.0"`、`"qrcode>=7.0"`、`"camoufox>=0.4.11"` | `pytest`、`pytest-asyncio`、`ruff`、`mypy`（`:34`） |
| （对照）Spider_XHS | `Spider_XHS/requirements.txt`、`Spider_XHS/package.json` | `PyExecJS`、`requests`、`curl_cffi==0.15.0`、`loguru`、`python-dotenv`、`retry`、`openpyxl`、`aiohttp`、`opencv-python`、`numpy`、`qrcode`；npm `crypto-js`；另需 Node.js 20+（`README.md:228`） | — |

### 2.2 判定

| 判据 | xhshow | xiaohongshu-cli |
|---|---|---|
| JS 引擎类依赖（execjs、quickjs、mini-racer、nodejs-bin 等） | 无 | 无 |
| 仓库内 `.js` / `.mjs` / `.cjs` / `.ts` 文件 | 0 个 | 0 个 |
| 源码实际 import 的第三方包 | `pycryptodome`（仅 `Crypto.Cipher.ARC4`，`generators/fingerprint.py:10`） | `httpx`、`click`、`rich`、`yaml`、`browser_cookie3`、`Crypto`（AES 与 `pad`）、`xhshow`；`qrcode` 与 `camoufox` 为函数内延迟导入 |
| 外部进程 | 无 | 只有 Python 子进程：读浏览器 cookie 库（`cookies.py:376-420`）、探测 Camoufox（`qr_login.py:323-328`）。无 node |
| 浏览器 | 无 | Camoufox（Playwright 接口的 Firefox 系浏览器），仅浏览器辅助扫码登录使用（`qr_login.py:340-443`） |
| 结论 | “无 JS 运行时”成立 | “无 JS 运行时”成立；但 `camoufox` 是硬依赖，不能说“完全不依赖浏览器” |

对照：Spider_XHS 的签名与指纹几乎全部是“内置 JS 文件 + 外部 `node` 执行”（`subprocess.run(['node', …])`，见 `xhs_utils/xhs_pc/runtime.py:48`、`:121`、`:168`、`:242`、`:308`；`execjs.compile` 见 `xhs_utils/xhs_creator_util.py:16`；npm `crypto-js` 见 `xhs_utils/xhs_pc/js/profile.js:3`）。

---

## 3. 算法覆盖矩阵

实现方式标注：
**【纯Py】** 纯 Python 重实现，不需要 JS 运行时；
**【经xhshow】** 该仓库不含算法，调用 PyPI 依赖 `xhshow` 的公开方法；
**【纯HTTP】** 流程代码，签名走纯 Python；
**【浏览器】** 启动真实浏览器内核；
**【无】** 未实现。

**两家的所有格子都不属于“内置 JS 文件 + JS 引擎执行”**，没有任何一格使用 quickjs、execjs、mini-racer 或外部 node。【已确认】

| 产物 | xhshow（MIT） | jackwener/xiaohongshu-cli（Apache-2.0 声明） | 备注 |
|---|---|---|---|
| `a1` | 【纯Py】`utils/random_gen.py:104-116` `RandomGenerator.generate_a1`；对外 `client.py:456-469` `Xhshow.generate_a1`。52 字符，含 CRC32 尾 | 【纯Py】`qr_login.py:256-261` `_generate_a1`（私有，仅扫码登录用）。52 字符，无 CRC 尾，格式与 xhshow 不同 | 两家格式不同 |
| `web_id` | 【纯Py】`utils/random_gen.py:118-129` `generate_web_id`，即 MD5(a1)；对外 `client.py:471-486` | 【纯Py】`qr_login.py:264-266` `_generate_webid`，随机 32 位 hex，不由 a1 推导 | 两家不同 |
| `x-t` | 【纯Py】`client.py:488-507` `Xhshow.get_x_t`；`sign_headers` 内统一取值见 `client.py:615` | 【经xhshow】`signing.py:56-75` `sign_main_api`；Creator 另见 `creator_signing.py:53`、`:70` | — |
| `x-s-common` | 【纯Py】`core/common_sign.py:22-49` `XsCommonSigner.sign`；模板 `config/config.py:123-140`（s0、s1、x0–x11）；对外 `client.py:215-230` `sign_xs_common`。x9 的变体 CRC32 在 `core/crc32_encrypt.py:95-125` | 【经xhshow】经 `sign_headers`；`signing.py:31-46` 把模板覆盖为 macOS | 两家模板都**没有 x12** |
| `b1`（即 x8） | 【纯Py】`generators/fingerprint.py:28-70` `FingerprintGenerator.generate_b1`（RC4 取自 pycryptodome，再自定义 Base64）。输入指纹由 `generators/fingerprint.py:72-193` `generate` 随机拼装，数据表在 `data/fingerprint_data.py`。无独立公开方法，只在 `core/common_sign.py:36-37` 内部调用 | 【经xhshow】同左 | xhshow 的指纹是随机拼装的合成档案，不是采集件 |
| `x-b3-traceid` | 【纯Py】`utils/random_gen.py:65-72` `generate_b3_trace_id`；对外 `client.py:394-406` | 【经xhshow】经 `sign_headers` | — |
| `x-xray-traceid` | 【纯Py】`utils/random_gen.py:74-98` `generate_xray_trace_id`；对外 `client.py:408-426` | 【经xhshow】经 `sign_headers` | — |
| `xy-direction` | 【纯Py】`utils/sharding.py:19-59` `get_sharding_key`（MurmurHash3，无 user_id 时取 10–100 随机数）；调用点 `client.py:626` | 【经xhshow】经 `sign_headers`，但 `signing.py:69-75` 未传 `user_id`，恒为随机值 | — |
| `x-mns` | 【纯Py】固定字符串 `"x-mns": "unload"`（`client.py:625`），不是算法 | 【经xhshow】同一常量 | Spider_XHS 明确移除此头（`apis/xhs_pc_apis.py:133`、`:153`）。服务端是否需要计算值：【未确认】 |
| `x-rap-param` | 【纯Py】`core/xrap.py:326-382` `x_rap_param`；子过程 `_build_body_structure`（`:201-267`）、`_compress_body`（`:270-277`）、`_pack_envelope`（`:284-323`）、`encrypt_block16`（`:132-165`）；xxHash32 在 `utils/hash.py:13-60`。开关 `sign_headers(x_rap=True)`，`client.py:629-633` | 未调用（`xhs_cli/` 内无 `x_rap` 引用） | 只有 PC 形态，没有 Creator 发布指纹模板 |
| `x-s`（`XYS_` 信封） | 【纯Py】`client.py:110-163` `Xhshow.sign_xs`；信封模板 `config/config.py:86-94`（x0–x4，版本串 4.3.5）；x3 载荷 `core/crypto.py:80-162` → XOR `utils/bit_ops.py:62-82` → 编码 `utils/encoder.py:97-110` | 【经xhshow】`sign_main_api` 默认走 `sign_xs`；`signing.py:22-30` 覆盖为版本 4.2.6、macOS | 两家信封都**没有 x5/x6/x7** |
| MNS `mns0301_` | 【纯Py】支持。`core/crypto.py:80-162` `build_payload_array`（144 字节载荷）→ XOR 144 字节密钥（`config/config.py:30`）→ `utils/encoder.py:97-110` `encode_x3`；前缀常量 `config/config.py:97` | 【经xhshow】支持 | 环境指纹尾是静态常量（`config/config.py:70-75`） |
| MNS `mns0201` | 【无】全仓库无该字符串 | 【无】 | 仅 Spider_XHS |
| MNS `mns0101_` | 【无】仅在 `xhshow/README.md:161` 的示例字符串里出现；无 Base58 字母表，无 0101 密钥流 | 【无】 | 仅 Spider_XHS |
| DS 签名（`_dsf` / Sabo VMP） | 【纯Py】只有静态路径。`core/crypto.py:38-78` `_custom_hash_v2`（4 轨 ARX 哈希，IV 在 `config/config.py:78`），在 `core/crypto.py:158-160` 拼入 0301 载荷尾部（a3 设备标签）。不执行服务端下发的程序，无 VM | 【经xhshow】同左 | 服务端 `_dsf` 程序的执行两家都没有 |
| `websectiga` | 【无】 | 【无】只在浏览器辅助登录时把 `websectiga` 当作要导出的 cookie 名（`qr_login.py:40-53`） | 仅 Spider_XHS |
| `webSsk`（X25519 + AES-256-GCM） | 【无】全仓库无 `ssk`、`25519` 字样 | 【无】 | 仅 Spider_XHS |
| `profileData`（webprofile / `gid`） | 【无】只在 `config/config.py:12-17` 声明了 `DES_KEY`、`GID_URL`、`DATA_*`，全仓库无引用 | 【无】只导出 cookie 名 `gid`（`qr_login.py:49`） | 仅 Spider_XHS |
| 搜索 id（`search_id`、`request_id`） | 【纯Py】`utils/random_gen.py:131-140` `generate_search_id`；`:142-151` `generate_search_request_id`；对外 `client.py:428-454` | 【纯Py】`client_mixins.py:44-57` `_generate_search_id`；`:197-198` `_search_request_id`；调用 `:274-316` `search_notes` | 公式相同，但 xhshow 用小写 base36，xiaohongshu-cli 用大写 |
| 冷启动链（访客 `web_session`） | 【无】纯签名库，无网络代码 | 【纯HTTP】最简形态。`client_mixins.py:683-684` `login_activate`（POST `/api/sns/web/v1/login/activate`）；`qr_login.py:68-78` `_apply_session_cookies` 把响应写入 `web_session`、`web_session_sec`；调用点 `qr_login.py:458-468` | 不含 websectiga、gid、webSsk、DS 程序等安全初始化。现在是否仍能拿到可用访客会话：【未确认】 |
| 二维码登录 | 【无】 | 【纯HTTP】`qr_login.py:446-532` `_http_qrcode_login`：activate → qrcode/create → 轮询 qrcode/userinfo → qrcode/status → user/me；端点封装 `client_mixins.py:686-701`<br>【浏览器】`qr_login.py:340-443` `_browser_assisted_qrcode_login`，用 Camoufox 完成扫码后导出 cookie。CLI 入口先试浏览器（`commands/auth.py:68`） | CLI 默认登录方式其实是读取本机浏览器的 cookie（`commands/auth.py:101-123`） |
| 手机号登录 | 【无】 | 【无】 | 仅 Spider_XHS |
| Creator 登录 | 【无】 | 【无】没有 Creator 域的登录或激活流程，复用主站 cookie 的 a1 | 仅 Spider_XHS |
| Creator 签名（AES-128-CBC） | 【纯Py】`client.py:165-213` `sign_xyw`；`core/xyw_crypto.py:392-406` `build_xyw_payload_hex`；自写 AES-128-CBC 在 `core/xyw_crypto.py:365-389`；密钥与 IV 在 `config/config.py:105-106` | 【纯Py】`creator_signing.py:30-71` `sign_creator`（pycryptodome，`:22-27`；信封 appId 为 `ugc`）；用于 `client.py:222-256` `_creator_get`、`_creator_post` | 两家 x2 环境标志取值不同；来源瑕疵见 §1 |
| `q-sign-algorithm` | 【无】 | 【无】上传只用 `X-Cos-Security-Token`（`client_mixins.py:561-569`） | 仅 Spider_XHS |
| 发布图文或视频笔记 | 【无】没有发布流程；只能用 `sign_headers(x_rap=True)` 给任意端点签名（`xhshow/README.md:74`） | 【纯HTTP】仅图文。`client_mixins.py:538-547` `get_upload_permit` → `:549-571` `upload_file` → `:573-608` `create_image_note`（POST `/web_api/sns/v2/note`，走主站 `XYS_` 签名，不带 x-rap-param）。视频：无（`client_mixins.py:603`） | 视频发布仅 Spider_XHS |

### 3.1 与 Spider_XHS 的结构差异（影响移植）

| 项 | xhshow / xiaohongshu-cli | Spider_XHS | 性质 |
|---|---|---|---|
| `x-s` 版本与字段 | 版本 4.3.5（xhshow）/ 4.2.6（xiaohongshu-cli），信封只有 x0–x4 | 版本 4.4.3，`xhs-pc-web` 另带 x5、x6、x7（`Spider_XHS/xhs_utils/xhs_core/js/sign.js:67-83`、`:172-188`） | x6/x7 由 webSsk 派生，两家无来源 |
| `x-s-common` x12 | 无 | `x12` 为 dslPair（`…/xhs_core/js/xs_common.js:73`） | 依赖 DS 锚点，两家无来源 |
| MNS 载荷的环境指纹尾 | 静态常量（`config/config.py:70-75`，`core/crypto.py:154-156`） | 由会话状态传入 `envFpTail`（`…/xhs_core/js/mns.js:34-35`、`:137-142`） | xhshow 的 `build_payload_array` 与 `mns.js:144-202` 的 `packPlaintext` 逐槽位对应（人工阅读比对）。输出是否逐字节一致：【未确认】，未做对拍 |
| `x-mns` | 固定 `unload` | 不发送 | 见矩阵 |

---

## 4. 同值常量比对

只说明有无、位置与规模，不复制内容。“同值”指字符串或字节序列完全相等，由只读脚本比对得出。【已确认】

| 常量类别 | xhshow | xiaohongshu-cli（自有代码） | 与 Spider_XHS 是否同值 | Spider_XHS 的位置与规模 |
|---|---|---|---|---|
| 自定义 Base64 字母表（x-s、x-s-common、b1 用） | `config/config.py:26`，64 字符 | 无自有 | **同值** | `…/xhs_core/js/b1.js:6`、`sign.js:18`、`xs_common.js:9` |
| 自定义 Base64 字母表（`mns0301_` 用） | `config/config.py:27`，64 字符 | 无自有 | **同值** | `…/xhs_core/js/mns.js:21` |
| MNS 0301 XOR 密钥流 | `config/config.py:30` `HEX_KEY`，144 字节 | 无自有 | **同值**：等于 Spider_XHS 密钥流的前 144 字节 | `…/xhs_core/js/mns_keystreams.json`，解码 2048 字节；`mns.js:232` 只用前 144 字节 |
| MNS 0101 密钥流、0101 字母表 | 无 | 无 | — | `…/xhs_core/js/mns_0101_keystream.json`，160 字节；`mns.js:22`，58 字符 |
| MNS 0201 XXTEA 常量 | 无 | 无 | — | `mns.js:257-258`，1 个 u32 增量 + 16 字符密钥串 |
| MNS 载荷常量（魔数、a3 前缀、哈希 IV、环境头） | `config/config.py:38`、`:43`、`:78`、`:70-72`，共 4+4+16+15 字节 | 无自有 | **同值** | `mns.js:110-113`、`:137-142`、`:180` |
| b1 的 RC4 密钥 | `config/config.py:118`，12 字符 | 无自有 | **同值** | `…/xhs_core/js/b1.js:5` |
| 设备档案 / 指纹数据 | `data/fingerprint_data.py`：GPU 83 条（8371 字符）、分辨率 6 档、字体 297 字符等；`generators/fingerprint.py:90-191` 约 70 键 | 无自有 | **不同值**：83 条 GPU 无一出现在 Spider_XHS | `…/xhs_pc/js/reference_profile.json`，19305 字节；`…/xhs_creator/js/reference_profile.json`，11061 字节 |
| x-rap 自研 S-box | `core/xrap.py:38-55`，256 项 | 无自有 | **同值** | `…/xhs_pc/js/rap_crypto.js` `SBOX`，256 项 |
| x-rap 固定 AES-128 密钥 | 以预展开轮密钥内置：`core/xrap.py:21-33`，10×4 + 4 = 44 个 u32。密钥字符串本身不在仓库 | 无自有 | **同值**：这 44 个字等于 Spider_XHS 固定密钥（16 字符）在自研 S-box 下的 AES 轮密钥 | `…/xhs_pc/js/rap_crypto.js` `AES_KEY`，16 字节 |
| x-rap 指纹模板 | `core/xrap.py:182-195`，两段默认快照 196 + 84 字节 | 无自有 | **不同值**：与 Spider_XHS 模板的最长公共连续字节只有 4–5 | `…/xhs_pc/js/rap_fingerprint_template.json`，219 字节；`…/xhs_creator/js/rap_fingerprint_creator.json`，436 字节 |
| XYW AES-128-CBC 密钥与 IV | `config/config.py:105-106`，16 + 16 字节 | `creator_signing.py:18-19`，16 + 16 字节，与 xhshow 同值 | Spider_XHS 没有 XYW 签名 | 无 |
| 标准 AES S-box 与 RCON | `core/xyw_crypto.py:10-268`，256 + 10 项 | 无自有（用 pycryptodome） | 公开标准常量，未比对 | `…/xhs_pc/js/aes_encrypt.js` |
| webprofile DES 密钥 | `config/config.py:12`，8 字符，**声明但未被引用** | 无 | **同值** | `…/xhs_pc/js/profile.js:5`、`…/xhs_creator/js/profile.js:5` |
| webSsk 服务器公钥 | 无 | 无 | — | `…/xhs_core/ssk.py:21-23`，32 字节 |

小结：

- **xhshow 带有与 Spider_XHS 同值的常量**：两套自定义字母表、0301 密钥流前 144 字节、b1 RC4 密钥、x-rap S-box 与固定密钥、webprofile DES 密钥、MNS 载荷常量。
- **xiaohongshu-cli 自有代码里与 Spider_XHS 同值的常量：无**。它唯一自有的密码学常量是 XYW 密钥与 IV，而 Spider_XHS 没有 XYW。其余常量通过 PyPI 依赖 `xhshow` 间接带入。
- xiaohongshu-cli 的 `uv.lock:1457-1458` 锁定的是 PyPI 上的 xhshow **0.1.9**（`uv.lock:1463` 显示 2026-02-17 发布），早于本次审计的仓库 HEAD（2026-06-11）。两者源码差异：【未确认】。

---

## 5. 可用的测试向量【已确认】

| 仓库 | 位置 | 内容 |
|---|---|---|
| xhshow | `xhshow/tests/test_xrap.py:17`、`:22`；`xhshow/tests/test_public_api.py:14` | 已知对（known pair）测试，可作为 Rust 移植的一致性向量 |
| xhshow | `xhshow/tests/test_crypto.py`、`test_public_api.py`、`test_session.py`、`test_cookie_parsing.py`、`test_url_utils.py` | 格式与行为测试 |
| xiaohongshu-cli | `xiaohongshu-cli/tests/test_signing.py`、`tests/test_creator_signing.py` | 结构检查（前缀、头是否存在），无已知对 |

---

## 6. 结论：来源缺口

### 6.1 只从这两家移植，仍然没有许可明确来源的产物【已确认】

| 产物 | 仅 Spider_XHS 有的位置 | 性质与对 Rust 移植的影响 |
|---|---|---|
| MNS `mns0101_` | `Spider_XHS/xhs_utils/xhs_core/js/mns.js:22`、`:29-32`、`:69-101`、`:238-245`；`mns_0101_keystream.json`（160 字节） | 纯算法 + 固定密钥流 + 58 字符字母表。可重写，但密钥流是采集常量，无第二来源 |
| MNS `mns0201` | `mns.js:257-322` | 纯算法（XXTEA 变体）+ 固定密钥串与增量 |
| 服务端 DS 程序执行（`_dsf` / Sabo VMP） | 抓取 `…/xhs_core/dsl.py:11`、`:33`、`:78-114`；执行 `…/xhs_core/js/sign.js:85-104`、`:138-154` | 程序本身**不在任何仓库里**，运行时从 `as.xiaohongshu.com/api/sec/v1/ds` 下发。Spider_XHS 提供的只是用 `vm.runInNewContext` 执行它的外壳。Rust 侧要么内嵌 JS 引擎，要么逆向该 VM，都没有可移植的许可来源 |
| `websectiga` | `…/xhs_core/runtime.py:54`；`…/xhs_pc/runtime.py:217-270`；`…/xhs_core/js/websectiga_cli.js`（220 行）；`…/xhs_core/js/websectiga_env.js`（512 行）；程序来源 `apis/xhs_pc_login_apis.py:234` | 同上：执行服务端下发的 JSVMP 代码，外加 512 行浏览器环境模拟。不是算法 |
| `webSsk`（X25519 + AES-256-GCM） | `…/xhs_core/ssk.py:28-75`（公钥 `:21-23`）；`…/xhs_pc/js/web_ssk.js:32-57`；`…/xhs_pc/runtime.py:164-215`；握手 `apis/xhs_pc_login_apis.py:423-466`、`:666-737` | 密码学原语是标准件（Rust 有成熟 crate），但**协议常量**（服务器公钥、握手线格式）只有 Spider_XHS 有。`ssk.py:3-6` 引用的溯源文档不在仓库内 |
| `x-s` 的 x5/x6/x7 | `…/xhs_core/js/sign.js:45-65`、`:172-188` | x6/x7 依赖 webSsk |
| `x-s-common` 的 x12 | `…/xhs_core/js/xs_common.js:73` | 依赖 DS 锚点 |
| `profileData`（webprofile / `gid`） | `…/xhs_pc/runtime.py:272` 起 `generate_profile_data`；`…/xhs_pc/js/profile.js`（141 行）；`…/xhs_pc/js/reference_profile.json`（19305 字节，webProfile 字段 81 项）；Creator 对应 `…/xhs_creator/js/profile.js`（115 行）、`reference_profile.json`（11061 字节，82 项） | 算法是纯算（字段组装 + Base64 + DES-ECB + hex），可重写；但 81–82 项字段模板是采集的设备档案，只有 Spider_XHS 有。DES 密钥本身 xhshow 也有同值 |
| `q-sign-algorithm`（ROS 直传鉴权） | `…/xhs_creator_util.py:94-115`；`…/xhs_creator/js/xhs_creator_signature.js:3-18` | HMAC-SHA1 / SHA1 组合，纯算法 |
| Creator URL 签名 `urlSing`（清单外补充） | `…/xhs_creator/js/xhs_creator_sign.js:19-26` | MD5 + 固定盐串 |
| 手机号登录 | `apis/xhs_pc_login_apis.py:761`、`:782`、`:951`；`apis/xhs_creator_login_apis.py:1000`、`:1053`、`:1230` | 流程；依赖上面的安全初始化 |
| Creator 域登录与激活 | `apis/xhs_creator_login_apis.py`（1278 行）；`…/xhs_creator/auth.py:471`、`:506` | 流程；依赖 DS 程序、websectiga |
| 视频笔记发布 | `apis/xhs_creator_apis.py`（`post_note` 在 `:587`）；Creator RAP 指纹模板 `…/xhs_creator/js/rap_fingerprint_creator.json`（436 字节） | 上传与转码轮询流程；Creator 指纹模板是采集件 |
| PC RAP 指纹模板 | `…/xhs_pc/js/rap_fingerprint_template.json`（219 字节） | 算法可从 xhshow 移植；模板本身是采集件 |

### 6.2 两家已提供许可明确来源的产物

`a1`、`web_id`、`x-t`、`x-b3-traceid`、`x-xray-traceid`、`xy-direction`、`x-mns`（常量）、`x-s-common`（无 x12）、`b1`、`x-s`（`XYS_`，x0–x4）、`mns0301_`、静态 dsf 哈希（a3 路径）、`x-rap-param`（PC 形态算法）、`search_id` 与 `request_id`、`XYW_` AES-128-CBC 签名、二维码登录（纯 HTTP 形态）、冷启动 `login/activate`、图文发布。

### 6.3 未确认清单

| # | 事项 |
|---|---|
| 1 | 两家生成的签名现在是否仍被服务端接受。未执行、未联网。特别是 xhshow 的 `x-s` 是 4.3.5 形态（无 x5/x6/x7），xiaohongshu-cli 是 4.2.6 |
| 2 | xiaohongshu-cli 锁定的 xhshow 0.1.9 与本次审计的 xhshow HEAD 之间的源码差异 |
| 3 | `x-mns` 是否需要计算值，固定 `unload` 是否足够 |
| 4 | `creator_signing.py:7` 所指上游 `~/readers/redbook` 的许可证 |
| 5 | xhshow 的实现是否派生自其它仓库。只确认了常量同值，同值不能证明代码派生关系 |
| 6 | xhshow 的 `build_payload_array` 与 Spider_XHS `packPlaintext` 的输出是否逐字节一致（只做了人工槽位比对） |
| 7 | xhshow 的 `x_rap_param` 用于 Creator 发布端点时，其默认指纹快照是否可用 |
