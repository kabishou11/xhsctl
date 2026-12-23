# 12 · 数据文件：JSON 结构、读取方与搬运核对

> 参考仓库：`/Users/kabishou11/媒体运营/_ref/Spider_XHS` @ `7b5a8f3`。`路径:行号` 相对仓库根目录。
> 本文只描述结构与示意片段，**不整文件复制**；重写者搬运数据时请以 SHA-256 核对。
> 标注约定：**[已确认]** 直接读自文件/源码（`jq`/`wc`/`shasum` 实测）；**⚠️ 未确认** 推断。

---

## 1. 概述

仓库里共 6 个 JSON 数据文件，分三类：

| 类别 | 文件 | 作用 | 读取方 |
|---|---|---|---|
| MNS 密钥流 | `xhs_utils/xhs_core/js/mns_keystreams.json` | 0201/0301 档位 XOR 密钥流 | `xhs_core/js/mns.js`（Node） |
| MNS 密钥流 | `xhs_utils/xhs_core/js/mns_0101_keystream.json` | 0101 档位密钥流 | 同上 |
| 平台模板 | `xhs_utils/xhs_pc/js/reference_profile.json` | PC release / b1 / MNS 档位 / webProfile 字段 / RAP 版本 | `xhs_pc/state.py`（Python，import 时加载）与 `xhs_pc/js/profile.js`（Node `require`） |
| 平台模板 | `xhs_utils/xhs_creator/js/reference_profile.json` | Creator 同上 | `xhs_creator/state.py` 与 `xhs_creator/js/profile.js` |
| RAP 指纹 | `xhs_utils/xhs_pc/js/rap_fingerprint_template.json` | PC `x-rap-param` 指纹模板（219 B） | `xhs_pc/js/rap_cli.js`（Node） |
| RAP 指纹 | `xhs_utils/xhs_creator/js/rap_fingerprint_creator.json` | Creator 发布指纹模板（436 B） | `xhs_utils/xhs_creator_util.py`（Python） |

全部为 UTF-8、合法 JSON；除 `mns_keystreams.json` 与 `rap_fingerprint_template.json` 外均以 `\n` 结尾。

---

## 2. 搬运核对表 **[已确认]**

| 文件 | 字节 | 行 | 缩进 | 末尾换行 | 非 ASCII | SHA-256 |
|---|---|---|---|---|---|---|
| `xhs_utils/xhs_core/js/mns_keystreams.json` | 2753 | 0（单行） | 无 | **无** | 无 | `b3b5d635c03429990cb4ebbe9a1515253c255261939c476c87f1e3d2455aace4` |
| `xhs_utils/xhs_core/js/mns_0101_keystream.json` | 301 | 5 | 2 空格 | 有 | 无 | `178d780acdbe9e96f5dd4b7c7e54ca79aab40c49b65600ee7aa69a6a19de87d3` |
| `xhs_utils/xhs_pc/js/reference_profile.json` | 19305 | 254 | 2 空格 | 有 | 无 | `4b9072ef572ab6ea50096bcfcd5636047d0c3546e3094ee1ad8b1759c6a7200c` |
| `xhs_utils/xhs_creator/js/reference_profile.json` | 11061 | 317 | 2 空格 | 有 | 无 | `64516ae2ad55f41d1394c803501d1bf5e474c0f76b15a9a797edbd2c8faa259e` |
| `xhs_utils/xhs_pc/js/rap_fingerprint_template.json` | 608 | 7 | 2 空格 | **无** | 无 | `9e269794ee294116b3750291a90ac6945e507060a45347f3507bc9bdd3fe6142` |
| `xhs_utils/xhs_creator/js/rap_fingerprint_creator.json` | 1279 | 6 | 2 空格 | 有 | **第 4 行 `note`**（中文） | `38ac6b8d1e279e251a569c981e5365a94828225c304686df3e741aeec5a17547` |

「行」= `wc -l`（换行符个数），所以单行无换行的文件显示 0。JSON 解析不依赖缩进与末尾换行；SHA-256 仅用于确认搬运前后字节一致。

---

## 3. 逐文件结构

### 3.1 `xhs_utils/xhs_core/js/mns_keystreams.json` **[已确认]**

| 项 | 值 |
|---|---|
| 顶层键（按序） | `len`（number）、`b64`（string） |
| `len` | `2048` |
| `b64` 长度 | 2732 字符（标准 base64，末尾 `=` 一个） |
| 解码后 | **2048 字节**；SHA-256 `1b282c38312c09e3441ccbbb4a6505247c8573bb0a881fe53d75dddea651e1f9` |
| 示意 | `b64` 前 48 字符 `caMCJXeTJx3dJzvO4+S5jZ15NeHaM/V2Xi6or7bcd6UaSZ0j`，末 24 字符 `SnPehuAdbboPITim0nxdrG4=`；解码后前 16 字节 hex `71a302257793271ddd273bcee3e4b98d`，末 16 字节 `73de86e01d6dba0f2138a6d27c5dac6e` |
| 编码 | 单行 JSON，无缩进，无末尾换行，纯 ASCII |
| 读取方 | `xhs_utils/xhs_core/js/mns.js:24-27`：模块加载时 `JSON.parse(fs.readFileSync(path.join(__dirname, 'mns_keystreams.json'), 'utf8'))` → `Buffer.from(j.b64, 'base64')` → 展开为普通数组 `KEYSTREAM`（长度 2048 的 number 数组） |
| 消费方 | `mns.js` 导出的 `KEYSTREAM`；0201/0301 签名的 XOR 密钥流（算法见 MNS 规格） |

文件名是复数 `keystreams`，但文件内只有一份密钥流（`b64` 单键）；`len` 字段在 JS 中**未被读取**，只是元数据。

### 3.2 `xhs_utils/xhs_core/js/mns_0101_keystream.json` **[已确认]**

| 项 | 值 |
|---|---|
| 顶层键（按序） | `source`（string）、`length`（number）、`b64`（string） |
| `source` | `browser-cold-start-fixtures-20260716` |
| `length` | `160` |
| `b64` 长度 | 216 字符（末尾 `==`） |
| 解码后 | **160 字节**；SHA-256 `096a5efc0fbff76df82dd138cbd1d88c9f41f7e51f9cda067a3eafe95fd6c911` |
| 示意 | `b64` 前 48 字符 `r1crlcplstnsdrtdLpfLZTKZzGYzmcxmM5nM5nM5nM5nMxkM`，末 24 字符 `6XS63e53Ox2OR6NRKBSKxQ==`；解码后前 16 字节 hex `af572b95ca65b2d9ec76bb5d2e97cb65` |
| 编码 | 2 空格缩进、5 行、末尾换行、纯 ASCII |
| 读取方 | `mns.js:29-32`，同样方式读 `b64` → `MNS0101_KEYSTREAM`（160 元素数组） |
| 消费方 | `sign0101` / `signTier(tier='0101')` |

注意 0101 密钥流与 0201/0301 **不是同一份前缀**（首字节 `af` vs `71`），且只有 160 字节 —— 0101 的明文更短（Base58 编码路径）。

### 3.3 `xhs_utils/xhs_pc/js/reference_profile.json`（PC）**[已确认]**

| 项 | 值 |
|---|---|
| 字节 / 行 | 19305 / 254 |
| 顶层键（按序，9 个） | `schemaVersion`(1)、`source`(string)、`release`(object)、`b1Reference`(object)、`b1Profiles`(object)、`webProfile`(object)、`mnsStages`(object)、`loginMnsProfiles`(object)、`rap`(object) |
| `schemaVersion` | `1` |
| `source` | `xhs-pc-browser-fixtures-20260718` |
| 读取方 | `xhs_utils/xhs_pc/state.py:20-28`：`_load_reference()` 在模块 import 时 `json.load(open(path, encoding='utf-8'))` 赋给 `REFERENCE_PROFILE`；`xhs_utils/xhs_pc/js/profile.js:4`：`require('./reference_profile.json')` |

**`release`**（逐字；state.py:370 用 `dict(REFERENCE_PROFILE['release'])` 作 `PcDeviceProfile.release` 默认值，:447-472 会按 `webBuild` 覆盖其中四项）：

```
appId            "xhs-pc-web"
platform         "Windows"
signVersion      "4.4.3"
b1SdkVersion     "3.5.6"
webProfileSdkVersion "4.4.3"
webBuild         "6.57.6"
userAgent        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36"
secChUa          "\"Google Chrome\";v=\"155\", \"Chromium\";v=\"155\", \"Not(A:Brand\";v=\"24\""
source           "xhs-pc-browser-fixtures-20261017"
```

**`b1Reference`**（12 键，按序）：`frameCount`(2)、`x39`(22)、`x50`(`"131,88,103"`)、`secCanvas`(`"__SEC_CAV__1-1-1-1-1|"`)、`timeOriginOffsetMs`(-2618.8)、`telemetryProfile`(`"active"`)、`selectedGlobalNames`(array, 14 项)、`mouse`(`{"me":1,"mm":15}`)、`keyboard`(`{}`)、`page`(`{"ulr":0,"ps":1,"f":1}`)、`state`(`{"h":0,"f":1,"kr":0}`)、`features`(对象：`ae` 2.5540932739850417、`ak` 4.927237887556826、`cdr` 0.15566784512304102、`bf` `{"ar":1.463768115942029,"fr":3.19351939237125}`、`fi` 732.2000000476837)。无 `x37`/`x38`（JS 用内置默认串）。

**`b1Profiles`**（1 键 `login`，内含 12 键）：`frameCount`(2)、`x39`(`"2"` 字符串)、`x50`(`""`)、`generatedAtOffsetMs`(1839)、`secCanvas`、`timeOriginOffsetMs`(-2618.8)、`telemetryProfile`(`"login"`)、`telemetryTemplate`(string, 含 `__TIME_ORIGIN__` 占位)、`x37`、`x38`（两串 0/1 竖线分隔的布尔向量，与 `xhs_core/js/b1.js:12-13` 的 `DEFAULT_X37`/`DEFAULT_X38` 逐字相同）、`x82`（300 字符，以 `1|_BHjFmfUMEtxhI|_AUuXfEG27Xa3x|__XHS_AGENT_V2|__xhsPendingNotePoint25300ReportMap|…` 开头，即 `selectedGlobalNames` 用 `|` 连接并加前缀 `1|`，已按 300 截断）、`evidence`。

**`webProfile`**（7 键，按序）：

| 键 | 类型 | 值 / 说明 |
|---|---|---|
| `algorithm` | string | `base64-des-ecb-zero-padding-hex` |
| `i12Seed` | number | `70` |
| `i12DynamicIndexes` | array | **空数组 `[]`** |
| `telemetryFi` | number | `732` |
| `timeOriginOffsetMs` | number | `-2618.8` |
| `telemetryTemplate` | string | 206 字符，含占位 `__TIME_ORIGIN__`：`{mt:{to:__TIME_ORIGIN__},m:{mm:31,me:4},k:{},p:{ulr:2,ps:1,f:1},st:{h:0,f:1,kr:0},ft:{ae:2.5540932739850417,ak:4.927237887556826,cdr:null,bf:{ar:1.463768115942029,fr:3.19351939237125},fi:732.2000000476837}}` |
| `fields` | object | **81 项**，见下 |

`webProfile.fields` **键名规律**（按出现顺序）：`x1…x31` 连续 31 个 → `x33…x80` 连续 48 个，**但 `x53` 排在 `x56` 之后**（顺序为 `…x52, x54, x55, x56, x53, x57…`）→ `x82`、`x83`。**缺 `x32`、`x81`、`x84`**。
**值类型分布**：78 个 string、2 个 object（`x66` = `{referer:"", location:"https://www.xiaohongshu.com/explore", frame:0}`；`x78` = 9 个数值字段 `x,y,left,right,bottom,height,top,width,font`）、1 个 array（`x70` = 6 个字符串 `location, getElementById, getElementsByTagName, querySelector, querySelectorAll, evaluate`）。
**所有标量都是字符串**（如 `x36` = `"2"`，`x42` = `"3.5.6"`，`x44` = 13 位时间戳字符串），没有 number/boolean 类型。
示意（截断）：`x1` = Chrome/155 UA；`x3` = `"zh-CN"`；`x9` = `"2560;1440"`；`x10` = `"2560;1392"`；`x11` = `"-480"`；`x12` = `"Asia/Shanghai"`；`x19` = `"Win32"`；`x43` = `"Canvas not supported"`；`x45` = `"__SEC_CAV__1-1-1-1-1|"`；`x50` = `""`；`x57` = 以 `abRequestId=…; ets=…; w…` 开头的 Cookie 串（运行时被 `documentCookie` 覆盖）；`x82` = `1|_BHjFmfUMEtxhI|…`（300 字符）；`x83` = base64，解码后形如 `{"d":{"0":132,"1":162,"2":209,…}}`（运行时按 `i12Seed` 重写部分索引再编码）。

⚠️ 未确认：`i12DynamicIndexes` 为空数组时 `xhs_pc/js/profile.js:89` 的 `profileReference.i12DynamicIndexes ?? I12_DYNAMIC_INDEXES` 不会回退（`??` 只对 `null/undefined` 生效），即运行时 `x83` 实际**不改任何索引**，只做 base64 解码→重编码。按 JS 语义如此推断，未运行验证。

**`mnsStages`**（3 键，按序；每项含 `tier, envConst, envFpTailHex, evidence`）：

| 键 | `tier` | `envConst` | `envFpTailHex`（14 字节） |
|---|---|---|---|
| `security` | `"0201"` | 1315 | `f8536767c9b581635e0744fa8415` |
| `coldContent` | `"0101"` | 1327 | `f9536767c9b581635e0744fa8415` |
| `steadyContent` | `"0301"` | 1352 | `f9416767c9b581635e0744fa8415` |

**`loginMnsProfiles`**（6 键，按序；同四字段）：

| 键 | `tier` | `envConst` | `envFpTailHex` |
|---|---|---|---|
| `security_initial` | `"0201"` | 1322 | `f8536767c9b581635e0744fa8415` |
| `security_callback` | `"0101"` | 1332 | `f9526767c9b581635e0744fa8415` |
| `activate` | `"0101"` | 1335 | `f9526767c9b581635e0744fa8415` |
| `qrcode_create` | `"0301"` | 1350 | `f9416767c9b581635e0744fa8415` |
| `qrcode_poll` | `"0301"` | 1351 | `f9416767c9b581635e0744fa8415` |
| `webprofile` | `"0301"` | 1358 | `f9416767c9b581635e0744fa8415` |

`envFpTailHex` 只在第 2 字节变化（`f8`/`f9`、`53`/`52`/`41`），其余 12 字节固定 `6767c9b581635e0744fa8415`。读取方：`state.py:138-152`（`_reference_mns_stages`）、`:571-586`（`next_sign_context` 按 `mns_profile` 名取 `REFERENCE_PROFILE['loginMnsProfiles'][name]`）。

**`rap`**（2 键）：`fingerprintVersion`(10301)、`fingerprintTemplate`(`"rap_fingerprint_template.json"`)。Python 侧 `PcDeviceProfile` 默认 `rap_fingerprint_hex=''`（state.py:374），RAP CLI 在未传指纹时自行读模板文件；`rap` 段的两个字段在全部 `.py`/`.js` 中**没有任何读取点**（grep 确认），属于元数据。

### 3.4 `xhs_utils/xhs_creator/js/reference_profile.json`（Creator）**[已确认]**

| 项 | 值 |
|---|---|
| 字节 / 行 | 11061 / 317 |
| 顶层键（按序，8 个） | `schemaVersion`、`source`、`release`、`webProfile`、`b1Reference`、`b1Profiles`、`mnsStages`、`mnsProfiles` |
| `source` | `creator-browser-4.3.6-20260906` |
| 读取方 | `xhs_utils/xhs_creator/state.py:17-18`（`Path(__file__).with_name('js') / 'reference_profile.json'`，import 时 `json.loads(read_text(encoding='utf-8'))`）；`xhs_creator/js/profile.js:4` |

**`release`**（逐字）：

```
appId            "ugc"
platform         "Windows"
signVersion      "4.3.6"
b1SdkVersion     "3.5.6"
webProfileSdkVersion "4.3.6"
webBuild         "1.26.0"
userAgent        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36"
secChUa          "\"Google Chrome\";v=\"155\", \"Chromium\";v=\"155\", \"Not(A:Brand\";v=\"24\""
source           "xhs-creator-browser-fixtures-20261017"
```

**`webProfile`**（3 键）：`algorithm`(`base64-des-ecb-zero-padding-hex`)、`svn`(`"2"`)、`fields`（**82 项**）。键序与 PC 完全相同（含 `x53` 在 `x56` 后），**多一个 `x84`**（遥测串，如 `{mt:{to:1792235225952},m:{},k:{},p:{ulr:0,rs:1,ps:1},st:{h:0,f:1,kr:0},ft:{ae:null,ak:null,cdr:null,bf:null,fi:null}}`）。值类型分布：79 string、2 object（`x66` 的 `location` 是 `https://creator.xiaohongshu.com/publish/publish?source=official`）、1 array（`x70`）。与 PC 同名键中 **14 个值不同**：`x36, x39, x44, x55, x57, x58, x59, x61, x66, x73, x78, x79, x82, x83`。

**`b1Reference`**（14 键，按序）：`frameCount`(2)、`x39`(16)、`x50`(`""`)、`x51`(`""`)、`generatedAtOffsetMs`(1895)、`secCanvas`(`"__SEC_CAV__1-1-1-1-1|__SEC_UD__|"`)、`timeOriginOffsetMs`(-870.4)、`x37`、`x38`（与 PC 相同的两串布尔向量）、`selectedGlobalNames`(array, 14 项，首项 `_AUuXfEG27Xa3x`)、`page`(`{"ulr":5,"rs":1,"ps":1}`)、`state`、`features`(全 null)、`evidence`。无 `mouse`/`keyboard`/`telemetryProfile`/`telemetryTemplate`。

**`b1Profiles`**（1 键 `note_manager`，内含 15 键）：`frameCount`(7)、`x39`(`"2"`)、`x50`(`"1,1"`)、`x51`(`"3,4,2,3,4"`)、`x37`、`generatedAtOffsetMs`(-5816)、`timeOriginOffsetMs`(-901.0)、`selectedGlobalNames`、`mouse`、`keyboard`、`page`、`state`、`features`、`evidence`、`secCanvas`。

**`mnsStages`**（2 键；每项含 `tier, deviceTag, envConst, envFpTailHex, evidence`）：

| 键 | `tier` | `deviceTag` | `envConst` | `envFpTailHex` |
|---|---|---|---|---|
| `bootstrap` | `"0201"` | `"nop"` | 1306 | `f8536767c9b581635e0744fa8415` |
| `ready` | `"0101"` | `"a1"` | 1341 | `f9536767c9b581635e0744fa8415` |

**`mnsProfiles`**（10 键，按序；同五字段；`deviceTag` 全为 `"a1"`，`envFpTailHex` 全为 `f9536767c9b581635e0744fa8415`）：

| 键 | `tier` | `envConst` |
|---|---|---|
| `login_early` | `"0101"` | 1325 |
| `login_callback` | `"0101"` | 1327 |
| `login_ready` | `"0101"` | 1350 |
| `publish_user_info` | `"0101"` | 1337 |
| `note_manager` | `"0101"` | 1339 |
| `note_manager_steady` | `"0101"` | 1339 |
| `publish_mountable` | `"0101"` | 1341 |
| `publish_permit` | `"0101"` | 1349 |
| `publish_permit_image` | `"0101"` | 1349 |
| `publish_permit_video` | `"0101"` | 1349 |

### 3.5 `xhs_utils/xhs_pc/js/rap_fingerprint_template.json` **[已确认]**

| 项 | 值 |
|---|---|
| 字节 / 行 | 608 / 7（单行紧凑，无末尾换行） |
| 顶层键（按序，6 个） | `captured`、`source`、`mask`、`plLen`、`bodyLen`、`bodyUnmaskedHex` |
| `captured` | `"2026-07-14"` |
| `source` | `"capture_20260714.json sample[1] (homefeed 235B)"` |
| `mask` | `"0x38"` |
| `plLen` | `235` |
| `bodyLen` | `219` |
| `bodyUnmaskedHex` | 438 个 hex 字符 = **219 字节**；SHA-256（解码后）`81bf50b946c0ed66182f1cc7043b139805295391b177ab06dc153fe9db67fd46` |
| 示意 | 前 24 字节 hex `03ea00000010346c326b326a6a673668696d6472366203eb`；末 16 字节 `00000000048000048100048200048300` |
| 读取方 | `xhs_utils/xhs_pc/js/rap_cli.js:16-18`：`JSON.parse(fs.readFileSync(path.join(__dirname, 'rap_fingerprint_template.json'), 'utf8'))` → `Buffer.from(tpl.bodyUnmaskedHex, 'hex')`。仅当 argv[5]（`fingerprintHex`）为空时使用 |
| 消费方 | `buildRapPure({api, data, fingerprint})`（`rap.js`）；`03ea` 段（前 6 字节 `03ea 0000 0010` + 16 字节 Uuid）与 `03eb` 段（RequestHash 槽位）由生成侧处理（算法见 RAP 规格） |

`mask`、`plLen`、`bodyLen` 三个字段在 JS 中**未被读取**（CLI 只取 `bodyUnmaskedHex`），属于抓包元数据。

### 3.6 `xhs_utils/xhs_creator/js/rap_fingerprint_creator.json` **[已确认]**

| 项 | 值 |
|---|---|
| 字节 / 行 | 1279 / 6 |
| 顶层键（按序，4 个） | `schemaVersion`、`source`、`note`、`bodyUnmaskedHex` |
| `schemaVersion` | `1` |
| `source` | `"creator-publish-rap-decrypt-20260725"` |
| `note` | 193 字符中文说明（唯一含非 ASCII 的字段）：说明来自浏览器 Creator `post_note`（build 1.19.3）信封 AES 解密的 436 B 指纹，`03ea` 段为 16 字符 Uuid（每次随机化）、`03eb` 段为 RequestHash 槽位（生成时覆写） |
| `bodyUnmaskedHex` | 872 个 hex 字符 = **436 字节**；SHA-256（解码后）`a5288b40113ab25b0bcdc704b702ea7ef4cd60d6cb06847cabfc98470e3510ef` |
| 示意 | 前 24 字节 hex `03ea0000001038697236613636656a3471637239793403eb`；第 6..22 字节 ASCII `8ir6a66ej4qcr9y4`（模板里的 Uuid）；末 16 字节 `00048000048100048200048300048400` |
| 读取方 | `xhs_utils/xhs_creator_util.py:42-60`：`load_creator_rap_fingerprint_hex()` —— 打开文件取 `bodyUnmaskedHex` → `bytearray.fromhex` → 校验前 6 字节 `hex() == '03ea00000010'`（否则 `RuntimeError('creator rap fingerprint template 03ea Uuid section not found')`）→ 用 `random.choice('0123456789abcdefghijklmnopqrstuvwxyz')` 生成 16 字符覆盖 `[6:22]` → 返回 `raw.hex()` |
| 消费方 | `XHS_Creator_Apis.post_note` → `generate_x_rap_param(post_api, body, fingerprint_hex=…)`（apis/xhs_creator_apis.py:728-732） |

注意：PC 模板不做 Uuid 随机化（CLI 原样使用），Creator 模板**每次调用都随机化** Uuid；Creator 模板末尾多一个 `0x484` 段（PC 止于 `0x483`）。

---

## 4. 边界与异常

| 条件 | 行为 | 来源 |
|---|---|---|
| `reference_profile.json` 缺失 / 非法 JSON | **import 时**抛异常（`FileNotFoundError` / `JSONDecodeError`），整个 `xhs_utils.xhs_pc` / `xhs_utils.xhs_creator` 包不可用；Node 侧 `require` 同样在模块加载时失败 | state.py:20-28；xhs_creator/state.py:17-18；profile.js:4 |
| `mns_keystreams.json` / `mns_0101_keystream.json` 缺失 | `mns.js` 模块加载时 `fs.readFileSync` 抛错 → `sign.js` 无法启动 → Python 侧 `run_signer` 返回 `None`（PC）/ `RuntimeError('Creator signer failed: …')` | mns.js:24-32 |
| `rap_fingerprint_template.json` 缺失 | `rap_cli.js` 启动即抛 → `returncode != 0` → Python `RuntimeError('JS x-rap-param 生成失败')` | rap_cli.js:16-17；xhs_pc/params.py:281 |
| `rap_fingerprint_creator.json` 的前 6 字节不是 `03ea00000010` | `RuntimeError('creator rap fingerprint template 03ea Uuid section not found')` | xhs_creator_util.py:57-58 |
| `REFERENCE_PROFILE['webProfile']['fields']` 缺失 | Node：`Error('webProfile reference fields are missing')` | xhs_pc/js/profile.js:40-42 |
| `envFpTailHex` 不是 14 字节 | `_hex_tail()` → `ValueError(f'MNS envFpTail 必须为 14 bytes，当前 {len(raw)}')`（PC）；Creator 文案 `f'Creator MNS envFpTail must be 14 bytes, got {n}'` | xhs_pc/state.py:108-115；xhs_creator/state.py:72-79 |
| `webProfile.fields` 运行时传入未知键 | Node：`TypeError('unsupported webProfile field: …')` / `'unsupported Creator webProfile field: …'`；Python（`profile_data_from_capture`）：`ValueError('captured profile fields schema mismatch: …')` | profile.js；xhs_pc/state.py:659-676 |
| `exactFields` 模式字段集合不一致 | `TypeError('exactFields schema mismatch; missing=…; extra=…')` | xhs_pc/js/profile.js:53-58 |

---

## 5. 重写注意

1. **数据文件是算法输入的一部分**：两份密钥流、两份 webProfile 字段模板、两份 RAP 指纹模板都必须逐字节一致。建议 Rust 侧用 `include_str!` + `serde_json` 内嵌，并用 §2 的 SHA-256 写单元测试。
2. **`fields` 的键顺序就是序列化顺序**：`profile.js` 用 `JSON.stringify(fields)`（保持对象插入顺序）再 Base64/DES。Rust 侧若用 `HashMap` 会打乱顺序导致 `profileData` 完全不同 —— 必须用保序结构（`serde_json::Map` 配 `preserve_order` feature，或 `IndexMap`，或 `Vec<(String, Value)>`）。
3. **`x53` 排在 `x56` 之后**是模板里的事实，不要「修正」成数值顺序。
4. **`webBuild` 决定 release 覆盖**：PC `6.47.2`/`6.57.6` → Chrome/155 + signVersion 4.4.3；`6.32.2` → Chrome/150 + 4.3.7（xhs_pc/state.py:447-472）。模板默认是 `6.57.6`。Creator 固定 `1.26.0` / `4.3.6`。
5. **MNS `envConst` 是档位/页面状态，不是永久常量**：PC 3 个 stage + 6 个登录 profile，Creator 2 个 stage + 10 个 profile；`envFpTailHex` 只有 4 种取值。
6. **Creator RAP 模板每次随机化 Uuid**；PC 不随机化。两者的 `bodyUnmaskedHex` 不能互换（PC 219 B 用在 Creator 发布会被 `-9059` 打回，源码注释 apis/xhs_creator_apis.py:724-727）。
7. **`i12DynamicIndexes: []`** 的语义见 §3.3 的 ⚠️ 条目；重写时若要复刻上游行为，应先验证这一点。
8. 所有文件的「行数」对解析无意义，但 `mns_keystreams.json` 与 `rap_fingerprint_template.json` **无末尾换行**，逐字节对拍时注意。

---

## 6. 来源索引

| 主题 | 来源 |
|---|---|
| 文件清单与大小 | `find` + `wc -l -c` 实测 |
| 结构 / 键序 / 类型 | `jq` 实测：`keys_unsorted`、`to_entries`、`group_by(type)` |
| SHA-256 / 字节数 | `shasum -a 256`、`base64 -D`、`xxd` 实测 |
| 非 ASCII 检测 | `perl -ne '/[^\x00-\x7F]/'`；`iconv -f UTF-8 -t UTF-8` |
| 读取代码 | xhs_utils/xhs_core/js/mns.js:24-32；xhs_utils/xhs_pc/state.py:20-28, 108-152, 370, 447-472, 559-607, 640-676；xhs_utils/xhs_creator/state.py:17-18, 72-79, 348-358, 530-563, 603-618；xhs_utils/xhs_pc/js/profile.js:4, 38-101, 121-135；xhs_utils/xhs_creator/js/profile.js:4, 40-69, 89-107；xhs_utils/xhs_pc/js/rap_cli.js:16-18；xhs_utils/xhs_creator_util.py:42-60 |
| b1 默认串对照 | xhs_utils/xhs_core/js/b1.js:7-17 |
| RAP 调用点 | apis/xhs_creator_apis.py:724-732 |
