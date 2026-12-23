# 02a 核心签名算法：a1 / webId / 追踪头 / x-s 信封 / X-S-Common / b1 / profileData / webSsk / xy-direction / search_id

> 上游：`_ref/Spider_XHS` @ `7b5a8f3`（cv-cat/Spider_XHS，无许可证，只读参考）。
> 本文是重写的**唯一依据**，不要回看上游源码。所有"来源"均指上游文件行号，仅用于复核。

## 0. 约定

| 约定 | 含义 |
|---|---|
| 路径前缀 | `core/` = `xhs_utils/xhs_core/`，`pc/` = `xhs_utils/xhs_pc/`，其余路径相对仓库根 |
| **已确认** | 直接读上游源码得出的事实 |
| ⚠️ 未确认 | 推断、依赖仓库外知识、或无法在不运行上游的前提下核实的内容 |
| 测试向量 | 由本文作者按本文描述**独立重写**的实现算出，**没有运行上游代码**。只用来验证"重写结果与本文一致"，不等价于浏览器实测 |

JS 语义（全文适用，重写时必须复刻）：

- `JSON.stringify` 输出紧凑 JSON：无空格、键按插入顺序、非 ASCII 字符原样输出（不转义）、控制字符用最短转义（`\n`、`\t` 等，其余 `\u00XX`）。
- `String(number)`：整数不带小数点（`5` 而非 `5.0`）；浮点为最短往返十进制（`1792233124057.2`）；绝对值 ≥ 1e21 或 < 1e-6 时用指数记法。
- `>>> 0`：转成 uint32。`| 0`：转成 int32（仅影响符号，不影响位模式）。本文一律用 uint32 位模式描述。
- MD5/SHA-1 输入都是字符串的 UTF-8 字节。

三个自定义字母表（已确认，均为 ASCII、无重复字符）：

| 名称 | 字母表 | 长度 | 用途 | 来源 |
|---|---|---|---|---|
| `ALPHA_XS` | `ZmserbBoHQtNP+wOcza/LpngG8yJq42KWYj0DSfdikx3VT16IlUAFM97hECvuRX5` | 64 | X-S、X-S-Common、b1 | `core/js/sign.js:18`、`core/js/xs_common.js:9`、`core/js/b1.js:6`（三处逐字符相同） |
| `ALPHA_MNS` | `MfgqrsbcyzPQRStuvC7mn501HIJBo2DEFTKdeNOwxWXYZap89+/A4UVLhijkl63G` | 64 | mns0301 / mns0201 载荷 | `core/js/mns.js:21` |
| `ALPHA_B58` | `NOPQRStuvwxWXYZabcyz012DEFTKLMdefghijkl4563GHIJBC7mnop89+/` | 58 | mns0101 载荷 | `core/js/mns.js:22` |

后两个字母表与 MNS 明文打包见 `02b-mns.md`；参数装配与签名上下文见 `02c-ids-and-params.md`。

---

## 1. `a1` 与 `webId`

### 1.1 概述

`a1` 是 Cookie 中的匿名设备标识，是 MNS 明文、X-S `x5`、X-S-Common `x5` 的输入。仅在"本地生成初始 Cookie"（扫码/短信登录链）时由本地生成；Cookie 登录链直接沿用用户提供的 `a1`，不重算（`pc/auth.py:21-27` 把 `a1`、`webId` 归类为 `local_algorithm`）。

### 1.2 输入与输出

```
generate_a1() -> str          # 无参数，输出长度通常 52（见 1.4）
generate_web_id(a1: str) -> str   # 32 个小写十六进制字符
```

来源：`xhs_utils/common_util.py:34-39`、`:42-43`。调用点：`apis/xhs_pc_login_apis.py:553-554`，随后写入初始 Cookie（`pc/state.py:44-71`）。

### 1.3 精确规则

`a1`：

1. `ts_hex = hex(int(time.time() * 1000))[2:]`：当前毫秒时间戳的**小写十六进制**，去掉 `0x` 前缀，不补零。2004–2527 年间恒为 11 个字符。
2. `rand = 30 个字符`，每个独立均匀取自字符集
   `_A1_CHARSET = 'abcdefghijklmnopqrstuvwxyz1234567890'`（36 个字符，注意数字部分是 `1-9` 再 `0`），**有放回**抽样。
3. `a_part = ts_hex + rand + '5' + '0' + '000'`，即固定尾串 `5000`。
4. `crc = crc32(a_part 的 ASCII 字节) & 0xFFFFFFFF`：标准 CRC-32（IEEE，反射式，多项式 `0xEDB88320`，初值 `0xFFFFFFFF`，结果异或 `0xFFFFFFFF`），即 zlib / `binascii.crc32` 的结果，**按无符号 32 位十进制**输出（不是十六进制、不补零）。
5. `a1 = (a_part + str(crc))[:52]`：把十进制 CRC 接在后面后**硬截断到 52 个字符**，不补位。

`webId = md5(a1 的 UTF-8 字节)` 的小写十六进制，32 位定长（`hexdigest` 自带前导零）。

### 1.4 边界与异常

- 无任何校验，不抛错。
- `a_part` 长 45，CRC 十进制有 1–10 位，拼接后 46–55 位。只有 CRC ≥ 10^6（7 位以上）时结果才正好 52 位；CRC < 10^6 的概率约 2.3×10^-4，此时 `a1` **短于 52 位且不补零**（已确认，源码只做切片）。重写不要"修正"这个行为。

### 1.5 重写注意

- CRC 用十进制字符串拼接，是最容易写错的一步。
- 毫秒时间戳用整数运算取（`SystemTime` 毫秒），不要用浮点乘法再取整。
- `webId` 不是 `abRequestId`：后者由首次 `www` 导航的服务端下发，禁止用 `md5(a1)` 伪造（`pc/state.py:54-58`、`:61-62`，缺失时抛 `ValueError('initial_pc_cookies requires server-issued abRequestId')`）。

---

## 2. 追踪头：`x-t`、`x-b3-traceid`、`x-xray-traceid`

### 2.1 概述

三个头都不参与任何签名计算，只被放进请求头。`x-t` 在签名核心内生成（浏览器先算 MNS 再取一次 `Date.now()`，见 `core/js/sign.js:190-191` 注释），另两个在 Python 侧生成。

### 2.2 `x-t`

- 取值：`String(Date.now())`，毫秒时间戳的十进制字符串（`core/js/sign.js:191`）。若输入显式带 `xt` 则 `String(input.xt)`；PC 的 Python 适配层**不转发** `xt`（`pc/runtime.py:103-108` 的转发键表里没有它），所以 PC 路径恒为签名时刻的毫秒时间戳。
- Python 兜底：`node_ret.get('xt') or str(int(time.time() * 1000))`（`pc/params.py:198`、`:230`）。

### 2.3 `x-b3-traceid`

- 16 个字符，每个独立均匀取自 `'abcdef0123456789'`，下标 `floor(16 * random.random())`（`pc/params.py:131-135`；`core/params.py:11-13` 是同一算法的另一份拷贝，默认长度 16）。
- 等价于 64 位随机数的 16 位小写十六进制（每位独立生成，所以天然定长）。
- `generate_headers` 把它写入头 `x-b3-traceid`（`pc/params.py:511`、`:522`）。

### 2.4 `x-xray-traceid`

32 位小写十六进制，两段拼接（`pc/params.py:236-246`；`core/params.py:16-24` 同算法，各自持有独立的 `seq` 计数器）：

1. `seq = (seq + 1) & 0x7FFFFF`，模块级状态，首次导入时初值为 `int(random.random() * 0x7fffff)`，**先自增再使用**。
2. `part1 = ((now_ms << 23) | seq) & 0xFFFFFFFFFFFFFFFF`，格式化为十六进制后**左补零到 16 位**。
3. `part2 = (getrandbits(32) << 32) | getrandbits(32)`，即 64 位随机数，十六进制左补零到 16 位。
4. 结果 `part1 + part2`。

重写注意：`now_ms` 当前 < 2^41，`<< 23` 后不满 64 位，掩码不生效，`part1 = now_ms·2^23 + seq`。补零必须保留（`rjust(16, '0')`），否则 `seq` 很小或随机数很小时会短于 16 位。

测试向量：`now_ms=1760000000000, seq=1` → `part1 = cce4166000000001`。

---

## 3. 签名主流程 `signFull` 与 `x-s` 信封

### 3.1 概述

`signFull` 是 X-S / X-S-Common 的唯一入口（`core/js/sign.js:106-210`）。PC 的 `pc/js/sign.js` 只是转发到它（`pc/js/sign.js:1-6`）；Python 通过 `node pc/js/sign.js <JSON 或 @文件>` 调用（`pc/runtime.py:70-161`）。

流程：提取 `a1` → 规范化 `data` → 算两个 MD5 → 选档算 `x3`（MNS，见 02b）→ 组 X-S JSON → 自定义 base64 → 组 X-S-Common。

### 3.2 输入与输出

输入 JSON（命令行参数；长度 > 8000 字符时上游改为写临时文件传 `@路径`，`pc/runtime.py:112-119`）：

| 键 | 必需 | 说明 |
|---|---|---|
| `api` | 是 | 被签名的 URL 字符串（路径 + 可选 `?query`，不含 scheme/host） |
| `data` | 否 | 请求体：字符串、对象或空 |
| `cookie` | 是 | Cookie 头字符串，必须含 `a1=` |
| `b1` | 否 | 见第 5 节；`''` 表示浏览器冷链 |
| `dslPair`（或旧名 `dsl_pair`） | 否 | `<dsllt>;<dsl>`；为空则不产出 `xs_common` |
| `tier` | 否 | `'0101'` / `'0201'` / `'0301'`，默认 `'0301'` |
| `now` | 否 | 签名时间戳（毫秒整数），默认 `Date.now()` |
| `version` | 否 | uint32，默认随机；低字节 `vKey` 散布在 MNS 明文中 |
| `loadts` | 二选一 | 或由 `cookie` 的 `loadts` 提供 |
| `seq`、`envConst` | 是 | 会话/环境状态 |
| `envFpTail` | 是 | 恰好 14 个字节的数组 |
| `webBuild` | 视情况 | `dslPair` 非空时必需（或 Cookie 含 `webBuild`） |
| `signVersion`、`appId`、`platform` | 否 | 见下表 |
| `deviceTag`（或旧名 `dsn`） | 否 | 见下 |
| `webSsk` | 否 | 见第 7 节 |
| `dsSigBytes`、`dsfProgram`/`dsProgram`、`dsfTimeoutMs` | 否 | 见 02b 第 3 节 |
| `xt` | 否 | 覆盖 x-t |

PC 适配层只转发固定键表（`pc/runtime.py:103-108`）：`now, version, loadts, seq, envConst, envFpTail, webBuild, signVersion, appId, platform, deviceTag, webSsk`。

输出（单行 JSON）：`{x3, xs, xt, len, prefix, tier, pure: true, xs_common?}`。`x3` 是 MNS 签名串，`xs` 是 `X-S` 头值，`xt` 是 `X-t` 头值，`xs_common` 是 `X-S-Common` 头值。

### 3.3 精确规则

**(a) Cookie 与 a1**

- `cookie` 为空 → `Error('cookie required (must be passed via CLI JSON)')`（`sign.js:109`）。
- `a1` 取 **Cookie 字符串中第一处正则 `a1=([^;]*)` 的捕获组**（`sign.js:115`），**不是**按 Cookie 名精确匹配：任何名字以 `a1=` 结尾或值里含 `a1=` 的 Cookie 都会先被命中。为空 → `Error('cookie a1 required')`。
- 输入 JSON 里的 `a1` 键被 `signFull` **忽略**（Python 传了，但签名只用上面正则提取的值）。
- 其余门禁（`sign.js:119-125`）：`loadts` 非有限数 → `'loadts required (input.loadts or cookie loadts)'`；`seq` 缺失 → `'seq required from PcDeviceProfile session state'`；`envConst` 缺失 → `'envConst required from PcDeviceProfile stage state'`；`envFpTail` 不是 14 长数组 → `'envFpTail required from PcDeviceProfile stage state (14 bytes)'`。

**(b) 被签名字符串与请求体字符串**（`sign.js:128-135`）

```
dataIn  = input.data
dataStr = dataIn == null            ? ''
        : typeof dataIn == 'object' ? JSON.stringify(dataIn)      # 对象/数组
        :                             String(dataIn)              # 其余（字符串）
c       = String(api) + dataStr
md5Full = MD5(UTF8(c))                # 16 字节
md5Url  = MD5(UTF8(String(api)))      # 16 字节
fullLen = UTF8(c) 的字节长度
```

- 空请求体就是空串：`c = api`，`md5Full = md5Url`。
- 查询串**不排序、不规范化**，`api` 是什么就签什么。
- `md5Full` 同时用于 MNS 明文、X-S 的 `x5`、以及 webSsk 的 `encSskSign`。

**(c) `x4` 标签**（`sign.js:132`）

`x4 = (dataIn == null || dataIn === '') ? '' : (typeof dataIn == 'object' ? 'object' : 'string')`。

**(d) `x3`**

`x3 = signTier({...}, tier)`，参数为 `api`、`data: dataStr`、`a1`、`appId = String(appId || 'xhs-pc-web')`、`deviceTag = String(deviceTag || dsn || 'a3')`、`version`、`ts: now`、`loadts`、`seq`、`envConst`、`envFpTail`、`md5FullBytes`、`md5UrlBytes`、`fullLen`、`dsSigBytes`。算法见 02b。

**(e) X-S 信封**（`encodeXs`，`sign.js:67-83`）

`X-S = 'XYS_' + base64_custom(ALPHA_XS, UTF8(JSON.stringify(obj)))`

`obj` 的键按此顺序、按条件出现：

| 键 | 取值 | 出现条件 |
|---|---|---|
| `x0` | `String(signVersion \|\| '4.4.3')` | 总是 |
| `x1` | `String(appId \|\| 'xhs-pc-web')` | 总是 |
| `x2` | `String(platform \|\| 'Windows')` | 总是 |
| `x3` | `x3` 原串（`mns0301_...` 整串，含前缀） | 总是 |
| `x4` | (c) 的标签：`''` / `'object'` / `'string'` | 总是 |
| `x5` | `md5Full` 的**小写十六进制**（32 位），即 `md5(api + dataStr)` | 仅 `appId === 'xhs-pc-web'` |
| `x6` | 对象 `{ [appId]: encSskSign }` | 仅 `appId === 'xhs-pc-web'` 且 webSsk 可用 |
| `x7` | 对象 `{ [appId]: encSsk }` | 同上 |

- `appId` 非 `xhs-pc-web`（如 Creator 的 `ugc`）时 `x5/x6/x7` 全部删除，信封止于 `x4`（`sign.js:184-188`）。
- `x6`/`x7` 是**嵌套 JSON 对象**，不是字符串。键名就是 `appId`。
- `x5 = md5(url + body)` 的拼接就是 (b) 的 `c`，没有任何分隔符。
- 自定义 base64：标准 base64 规则（每 3 字节 → 4 字符，尾部补 `=`），仅字母表换成 `ALPHA_XS`。`sign.js:24-30` 按 16383 字节分块只是为了性能，分块长度是 3 的倍数，结果与不分块相同。
- UTF-8 编码用 `encodeURIComponent` 还原字节（`sign.js:19-23`），等价于标准 UTF-8。

### 3.4 边界与异常

见 3.3(a) 与 02b。另：`encodeUtf8` 遇到孤立代理项会抛 `URIError`，但 `JSON.stringify` 已把孤立代理项转义成 `\uXXXX`，实际不可达（⚠️ 未确认：基于 ES2019 "well-formed JSON.stringify" 的规范推断）。

### 3.5 重写注意

1. **签名的 `dataStr` 与实际发送的 request body 必须逐字节相同**。上游的 POST 路径把 Python `dict` 传给 JS，由 `JSON.stringify` 重新序列化；线上的 body 由 Python `json.dumps(data, separators=(',', ':'), ensure_ascii=False)` 生成（`pc/params.py:533`），并由 HTTP 层原样发送（`core/http.py:137`）。两者在常见输入下相同，但以下情况会**不一致**（上游潜在缺陷，重写时应保证"签名串 = 线上串"）：
   - 浮点整数值：Python 发 `1.0`，JS 发 `1`。
   - 超过 2^53 的整数：经 JSON→JS double 会丢精度。
   - 指数格式：Python `1e-07`，JS `1e-7`。
   建议：Rust 实现里先序列化成最终 body 字符串，再用同一字符串签名，彻底消除差异。
2. `api` 不含 scheme/host；GET 请求的 query 是 `api` 的一部分，参与 `md5Url`、`md5Full` 与 `fullLen`。
3. X-S 与 X-S-Common 相互独立，都只依赖 `x3`、时间和 Cookie 派生值；HTTP 方法不参与签名。
4. `x-t` 在 `x3` 与 `xs` 之后才取时间，与 `x3` 里的 `ts`（`now`）是两次独立采样。

---

## 4. `X-S-Common`

### 4.1 概述

`xsCommon(a1, xt, xs, dslPair, b1, options)`（`core/js/xs_common.js:44-76`）把一组会话/环境字段序列化成 JSON 后用 `ALPHA_XS` base64。形参 `xt`、`xs` **未被使用**，仅为调用约定保留。`pc/js/xs_common.js` 是纯转发（`pc/js/xs_common.js:1-4`）。

### 4.2 精确规则

`X-S-Common = base64_custom(ALPHA_XS, UTF8(JSON.stringify(d)))`，`d` 的键序与取值：

| 键 | 类型 | 取值 | 来源 |
|---|---|---|---|
| `s0` | number | `5` | 常量 |
| `s1` | string | `''` | 常量 |
| `x0` | string | `String(b1b1 \|\| '1')` | PC 恒为 `'1'`（适配层不转发 `b1b1`）；Creator 取 `localStorage.b1b1` |
| `x1` | string | `String(signVersion \|\| '4.4.3')` | PC：`4.4.3`（webBuild 6.47.2/6.57.6）或 `4.3.7`（6.32.2），见 `pc/state.py:447-472` |
| `x2` | string | `String(platform \|\| 'Windows')` | |
| `x3` | string | `String(appId \|\| 'xhs-pc-web')` | |
| `x4` | string | `String(webBuild \|\| '6.47.2')` | Cookie `webBuild` 或发布常量 `6.57.6` |
| `x5` | string | `a1`（3.3(a) 提取的值） | |
| `x6` | string | `''` | 常量（与 X-S 的 `x6` 无关） |
| `x7` | string | `''` | 常量 |
| `x8` | string \| null | `b1 === '' ? null : b1` | 冷链为 JSON `null` |
| `x9` | number | `gens9(b1 === '' ? 'null' : b1)` | 变体 CRC32，**有符号 int32** |
| `x10` | number | `Number(signCount \|\| 0)` | PC 恒 `0`（适配层不转发 `signCount`，`next_sign_count` 从未被调用） |
| `x11` | string | `'normal'` | 常量 |
| `x12` | string | `dslPair`（`<dsllt>;<dsl>`，冷链为 `null;<dsl>`） | |

`x8`/`x9` 的配对：浏览器在 b1 采集前发 `x8: null` 且 `x9 = gens9('null')`，而不是空串（`xs_common.js:54-57` 注释，实证于 2026-07-25）。

### 4.3 `gens9`：变体 CRC-32

```
输入 s（JS 字符串，按 UTF-16 码元逐个处理）
c = 0xFFFFFFFF
对每个码元 ch：c = TABLE[(c & 0xFF) ^ (ch & 0xFF)] ^ (c >>> 8)     # TABLE 为多项式 0xEDB88320 的反射表
返回 to_int32( c ^ 0xFFFFFFFF ^ 0xEDB88320 )
```

即 **标准 CRC-32 再异或多项式本身**，取有符号 int32。对 b1 这种纯 ASCII 输入，`ch & 0xFF` 就是字节。

### 4.4 边界与异常

- `b1 == null` → `Error('xsCommon: b1 必须显式传入（允许空字符串）')`；`dslPair` 为空 → `Error('xsCommon: dslPair 必传')`（`xs_common.js:49-50`）。上游把 `null` 与 `''` 区分：`''` 是真实的浏览器冷链状态。
- `options` 为字符串时视为 `{webBuild: options}`（旧调用约定）。

### 4.5 测试向量（独立实现）

- `gens9('null') = -931954833`，`gens9('') = -306674912`，`gens9('abc') = -660815134`。
- 冷链示例：`a1 = 199c82cc000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa50001625336`，`dslPair = 1760000000000;1759999999123`，`webBuild = 6.57.6`，`b1 = ''`，`x3` 取 02b 的 0301 向量 → 明文 JSON 为
  `{"s0":5,"s1":"","x0":"1","x1":"4.4.3","x2":"Windows","x3":"xhs-pc-web","x4":"6.57.6","x5":"199c82cc000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa50001625336","x6":"","x7":"","x8":null,"x9":-931954833,"x10":0,"x11":"normal","x12":"1760000000000;1759999999123"}`，
  编码结果（长 328）：

  ```
  2UQAPsHC+aIjqArjwjHjNsQhPsHCH0rjNsQhPaHCH0c1+shAHjIj2eHjwjQgynEDJ74AHjIj2ePjwjQhyoPTqBPT49pjHjIj2ecjwjH9N0L7N0GjNsQh+aHCH0rEwnPhPf+0PeZIGnbYGnbYGnbYGnbYGnbYGnbYGnbYGnbYGnbYGnbY+/ZIPerUPAcM+0qjNsQh+jHCHjHVHdW7H0ijHjIj2eWjwfEMJBIVHdWEH0iTw/Plw/LFwePANsQhP/Zjw0ZVHdWlPaHCHfE6qfMYJsHVHdWlPjHCH0r7+0ZIPeZIPeZIPeZvP/qMw/DEw/DEw/rUPUQR
  ```

- X-S 示例。输入同上（`api = '/api/sns/web/v2/user/me'`、空 body、`appId = xhs-pc-web`、`signVersion = 4.4.3`、`platform = Windows`；`b1`/webSsk 不参与 X-S，故无 `x6`/`x7`）。信封明文 JSON：

  `{"x0":"4.4.3","x1":"xhs-pc-web","x2":"Windows","x3":"mns0301_gRaKqMGsr9G2i+obDp0idH1sb7NqR85V07jxYGkI2jnS7I4dPbk9iifC4vgQypUaBXWkcqaH1bo8RDhwFuvgzIQ90ShpAeugdiffU8Ri2mWtKdq/U/JA0JHKX20xVE670CMCnpsRzRJPUaT3l2nKSndVZlckE0JRIk0OHNRRTMbyOKS0Ner+RfeDy3TCjhOS","x4":"","x5":"e66aa8f9e80c2f74fda53620925c6723"}`

  即 `x4 = ''`（空 body）、`x5 = md5(api)`。编码结果（长 408）：

  ```
  XYS_2UQhPsHCH0c1+shAHjIj2erjwjQhyoPTqBPT49pjHjIj2eHjwjQgynEDJ74AHjIj2ePjwjQTJdPIPAZlg94aGLTl/L4Aq0SoPfD3J9Qrqemk8rWlq9H7/dbawepnPe4x2bSoyFDUyfE/+FDF8bmjyASkyn8e+o8dLgSIpnbsnb43G7bYaebjJAYazBY7zdp987kQL/DIL9YIcnpM89zk8f8pwbQkPfMg4rTDqaRpNFkmPrkHaMWUPoYnz/G7Pr++c9EIqMQCLDkcpnbLP9IUJDT/Jfznnfl0yFLIaSQQyAmOarEaLSz+GdSOaMPI/fpUtMQf8LzEPMzeyfYOLUHVHdWFH0ijHjIj2eLjwjQS+08YG/YfwnLhPBPU80qF8fzY+/P9P0ZEP0p0+0qUPUQR
  ```

---

## 5. `b1`

### 5.1 概述

`b1` 是环境快照（不是稳定设备 ID）：把 19 个环境字段组成 JSON，RC4 加密后自定义 base64。放进 X-S-Common 的 `x8`。唯一实现在 `core/js/b1.js`，PC/Creator 共用；`pc/js/b1.js` 是转发（`pc/js/b1.js:1-9`）。Python 入口 `generate_b1(options, timeout=10.0)`（`pc/runtime.py:39-67`）以 `node core/js/b1.js --generate <紧凑JSON>` 调用。

### 5.2 输入与输出

```
generate_b1(options: Mapping | None, timeout=10.0) -> str
encodeB1FromMini(miniFields) -> str     # 纯函数
```

### 5.3 字段与键序

`MINI_FIELD_KEYS`（`core/js/b1.js:7-11`，**共 19 个键**，任务书写的"18 个"有误）按此固定顺序：

`x33, x34, x35, x36, x37, x38, x39, x42, x43, x44, x45, x46, x48, x49, x50, x51, x52, x82, x84`

`orderedMiniFields` 只保留输入里**存在**的键并按上表重排，其它键丢弃。所以最终键序恒等于上表的子序列，与输入顺序无关（`b1.js:19-25`）。

`buildMiniFields(options)` 的默认值（`b1.js:132-166`；`??` 表示"未传才用默认"，所有值都 `String()` 化）：

| 键 | 默认值 / 来源 |
|---|---|
| `x33` `x34` `x35` | `'0'` |
| `x36` | `String(frameCount ?? 2)` |
| `x37` | `DEFAULT_X37`（常量，见下） |
| `x38` | `DEFAULT_X38` |
| `x39` | `String(x39 ?? '22')` |
| `x42` | `String(sdkVersion ?? '3.5.6')` |
| `x43` | `String(canvasFingerprint ?? 'Canvas not supported')` |
| `x44` | `String(now)`，`now = Number(options.now ?? Date.now())` 毫秒 |
| `x45` | `String(secCanvas ?? '__SEC_CAV__1-1-1-1-1\|')` |
| `x46` | `String(webdriver ?? false)` → `'false'` |
| `x48` `x51` `x52` | `''` |
| `x49` | `'{list:[],type:}'` |
| `x50` | `String(x50 ?? globalCount ?? '131,88,103')` |
| `x82` | 若传了数组 `windowKeys`：`'1\|' + join('\|')`；否则 `x82 ?? DEFAULT_X82`。然后**按 UTF-16 码元截断到 300** |
| `x84` | `x84 ?? formatTelemetry({...telemetry, now})` |

之后 `Object.assign(fields, overrides)`：`overrides` 里的同名键**原位替换**（不改变键序）。

常量（`b1.js:12-17`，逐字引用）：

```
DEFAULT_X37 = '0|0|0|0|0|0|0|0|0|1|0|0|1|0|0|0|0|1|1|0|0|0|0|0'
DEFAULT_X38 = '0|0|1|0|1|0|0|0|0|0|1|0|1|0|1|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0'
DEFAULT_X82 = '1|_BHjFmfUMEtxhI|_AUuXfEG27Xa3x|__xhsPendingNotePoint25300ReportMap|__xhsReportedNotePoint25300RecordMap|setImDebugMode|anti_hp_sign_config|__rap_app_id__|__rap_report__|__rap_last_sign_cost__|__rap_last_transform_cost__|__rap_hijack_installed__|__ed1a7dddf7c818e4bd|__hp_xhs_search_input_state__|__h'
DEFAULT_X39 = '22'
DEFAULT_X45 = '__SEC_CAV__1-1-1-1-1|'
DEFAULT_X50 = '131,88,103'
```

`formatTelemetry`（`b1.js:92-127`）生成一个"类 JS 对象字面量"的字符串（**不是 JSON**，键不带引号）：

```
{mt:{to:<timeOrigin>},m:{<k:v,...>},k:{...},p:{...},st:{...},ft:{ae:<ae>,ak:<ak>,cdr:<cdr>,bf:<bfText>,fi:<fi>}}
```

- `timeOrigin = Number(options.timeOrigin ?? (now - sessionAgeMs ?? 2151.1))`，浮点按 JS 数字格式化。
- `profile` 为 `'active'` 或 `'legacy-active'` 时，鼠标/页面/特征取"活跃"默认值再被同名输入覆盖；否则鼠标为空、页面 `{ulr:2, ps:1}`、特征全为 `null`。`state` 恒以 `{h:0, f:1, kr:0}` 打底。
- `bfText`：`bf == null ? 'null' : '{ar:<ar>,fr:<fr>}'`。
- 各分组内按键值对 `key:value` 用逗号拼接，键序 = 对象展开后的顺序（默认键原位、新增键追加）。

PC 实际取值来自 `pc/js/reference_profile.json` 的 `b1Reference`（`:15-63`）与 `b1Profiles.login`（`:64-79`），经 `B1RuntimeState.to_b1_options`（`pc/state.py:216-239`）组装：`now`、`x39`、`x50`、`secCanvas`、`windowKeys`（→ `x82`）、`telemetry{profile,timeOrigin,mouse,keyboard,page,state,features}`、`overrides`（含 `x36`，命名 profile 另含带 `__TIME_ORIGIN__` 替换的 `x84`，以及 profile 里的 `x37/x38/x82`）。详见 02c。

### 5.4 编码规则

```
plain  = JSON.stringify(orderedMiniFields(miniFields))     # 紧凑 JSON
enc    = RC4(key = 'xhswebmplfbt', plain)                  # 按 UTF-16 码元运算，见下
bytes  = UTF8(enc)                                          # 把 enc 当作字符串做 UTF-8 编码
b1     = base64_custom(ALPHA_XS, bytes)                     # 标准 base64 规则 + '=' 填充
```

RC4（`b1.js:27-46`）：

- 密钥 `B1_RC4_KEY = 'xhswebmplfbt'`（12 个 ASCII 字节）。全仓库只有这一个 RC4 密钥，**没有变体**（已 grep 确认）。
- KSA 为标准 KSA：`S = 0..255`，`j = (j + S[i] + key[i % 12]) & 0xFF`，交换 `S[i]`、`S[j]`。
- PRGA 为标准 PRGA，**不丢弃任何前缀字节**（无 drop）：`i = (i+1) & 0xFF`，`j = (j + S[i]) & 0xFF`，交换，`K = S[(S[i] + S[j]) & 0xFF]`。
- 加密作用在**字符串的 UTF-16 码元**上：`enc[k] = fromCharCode(plain.charCodeAt(k) ^ K[k])`。XOR 只影响低 8 位，所以非 ASCII 码元（≥ 0x100）仍 ≥ 0x100，只是低字节被改。

**关键陷阱**：加密结果不是"字节"，而是 JS 字符串，随后被 **UTF-8 编码**。码元 < 0x80 → 1 字节，0x80–0xFF → 2 字节，≥ 0x100 → 3–4 字节。因此 `b1` 的长度随内容变化，不是定长。

### 5.5 边界与异常

Python 侧校验（`pc/runtime.py:65-66`）：`len(value) < 500 or len(value) % 4` → `RuntimeError('b1 length invalid: {len}')`。只检查"≥ 500 且是 4 的倍数"，**不校验内容**。

### 5.6 重写注意

- PC 业务路径**每次请求都重新生成** `b1`（`apis/xhs_pc_apis.py:141` 用 `sign_context['now']` 调 `current_b1`），所以 `x44` 每次都变；登录链用 `b1Profiles.login` 并缓存（`pc/state.py:609-638`）。`fixed_b1` 非空时直接原样使用。
- `decodeB1` 是逆过程（`b1.js:86-90`），可用于自测。
- 要与某条浏览器样本逐字节相等，必须把样本的 19 个字段原样传入，否则只能得到"格式合法"的快照。

### 5.7 测试向量（独立实现）

`miniFields = {"x33":"0","x44":"1760000000000"}` → `plain = {"x33":"0","x44":"1760000000000"}`（30 码元）→ RC4 码元十六进制 `b6442275887557f09ed7e347d506180feefe506837bb2316fc014af878f7783342` → UTF-8 后 46 字节 →
`b1 = I38rHdgsjopgIvesdVwgIC+oIELBBZ5e3VwXLBW7I3V0bVwuZL3e1o0eT7WAcW==`。

---

## 6. `profileData`（PC webprofile）

### 6.1 概述

webprofile 上报体里的加密指纹：字段 JSON → 标准 base64 文本 → 把文本当 Latin-1 字节做 DES-ECB → 十六进制。实现在 `pc/js/profile.js`（依赖 `crypto-js` 4.2.0 与 `pc/js/reference_profile.json`）。Python 入口 `generate_profile_data(...)`（`pc/runtime.py:272-343`）。

### 6.2 输入与输出

```
generate_profile_data(*, fields=None, timestamp_ms=None, ets=None, document_cookie=None,
                      time_origin=None, i12_seed=None, telemetry_fi=None, exact_fields=False,
                      timeout=10.0) -> str      # 小写十六进制字符串
```

### 6.3 字段来源与装配（`profile.js:38-101`）

1. `fields` = 深拷贝 `reference.webProfile.fields`（`reference_profile.json:87-190`），**81 个键**，键序必须原样保留。顺序为：
   `x1 x2 x3 x4 x5 x6 x7 x8 x9 x10 x11 x12 x13 x14 x15 x16 x17 x18 x19 x20 x21 x22 x23 x24 x25 x26 x27 x28 x29 x30 x31 x33 x34 x35 x36 x37 x38 x39 x40 x41 x42 x43 x44 x45 x46 x47 x48 x49 x50 x51 x52 x54 x55 x56 x53 x57 x58 x59 x60 x61 x62 x63 x64 x65 x66 x67 x68 x69 x70 x71 x72 x73 x74 x75 x76 x77 x78 x79 x80 x82 x83`
   注意：**没有 `x32`；`x53` 排在 `x56` 之后**；`x84` 起初不在文件里，由下文 `x84 = buildTelemetryValue(...)` 一步**追加到末尾**。
   非字符串值的键：`x66` 是对象（键 `referer, location, frame`，`frame` 为数字）、`x70` 是 6 个字符串的数组、`x78` 是对象（键 `x, y, left, right, bottom, height, top, width, font`，含浮点如 `290.828125`）。其余都是字符串。
2. `exactFields === true`：要求 `options.fields` 与上面 81 个键**完全同集合**（不多不少），原样返回其深拷贝，不做任何替换。否则 `TypeError('exactFields requires captured fields')` 或 `TypeError('exactFields schema mismatch; missing=…; extra=…')`。
3. 否则依次：
   - 若 `documentCookie` 匹配 `/webBuild=6\.32\.2(?:;|$)/`，`x1` 改为 Chrome/150 的 UA 串。
   - `timestampMs = intOption(timestampMs, Date.now(), 1, MAX_SAFE_INTEGER)`；`ets = intOption(ets, timestampMs, 1, MAX_SAFE_INTEGER)`；`i12Seed = intOption(i12Seed, reference.i12Seed = 70, 0, 255)`；`telemetryFi = intOption(telemetryFi, reference.telemetryFi = 732, 0, 1000000)`。`intOption` 不在闭区间内或非整数 → `TypeError('integer option must be in [min, max]')`。
   - `x44 = String(timestampMs)`。
   - `x57 = documentCookie == null ? 'ets=' + ets + '; domain=.xiaohongshu.com; path=/; max-age=2592000' : String(documentCookie)`。
   - `x83 = buildI12Data(i12Seed, x83, reference.i12DynamicIndexes ?? [18,53,69,86,103,120])`：把 `x83`（base64 文本）解码成 JSON，把 `d` 里下标为给定列表的项替换成 `i12Seed`，再紧凑序列化并 base64。**PC 参考文件里 `i12DynamicIndexes` 是 `[]`**（`reference_profile.json:83`），`[]` 不是 `null`，所以 `??` 不回退，**一个下标都不替换**，`x83` 只经历一次"解码→紧凑重序列化→编码"的往返。`x83` 解码后是 `{"d":{"0":132,…,"792":…},"v":1,"e":"m"}`，`d` 有 793 项，键为升序数字串；已验证紧凑重序列化与原字节完全相同（7541 字节）。
   - `x84 = buildTelemetryValue(telemetryFi, options, reference)`：有 `telemetryTemplate` 时把其中 `__TIME_ORIGIN__` 替换为 `String(timeOrigin ?? '')`（PC 参考文件有模板，`reference_profile.json:86`）；否则用内置字面量并把 `fi` 设为 `telemetryFi`。
   - 应用 `options.fields` 覆盖：每个键必须已存在于 `fields`，否则 `TypeError('unsupported webProfile field: key')`。

PC 的实际输入由 `PcDeviceProfile.profile_data_options` 提供（`pc/state.py:640-657`）：`timestamp_ms`、`ets`、`document_cookie`（剔除 HttpOnly 名单后的 Cookie 串）、`time_origin = loadts + (-2618.8)`、可选 `i12_seed`/`telemetry_fi`、`fields` 覆盖项。

### 6.4 编码规则（`profile.js:103-115`）

```
json   = JSON.stringify(fields)                       # 紧凑，键序如上
b64    = 标准 base64(UTF8(json))，保留 '=' 填充
ct     = DES-ECB(key = UTF8('zbp30y86'), Latin1(b64), ZeroPadding)
输出    = ct 的小写十六进制
```

- 密钥：`DES_KEY = 'zbp30y86'`（8 个 ASCII 字节，直接作为 DES 密钥，**不经** OpenSSL EVP KDF——因为上游传的是已解析的 WordArray 而不是字符串）。
- 填充：crypto-js 的 `ZeroPadding`，用 `0x00` 补到 8 字节的倍数；长度已是 8 的倍数时**不补**整块。⚠️ 未确认：依据 crypto-js 4.2.0 公开源码的记忆（`pad = block - ((len % block) || block)`），该依赖不在参考仓库内，无法就地核对。
- 密文字节数 = `ceil(len(b64) / 8) * 8`，十六进制长度是其 2 倍。

DES-ECB 参考向量（系统 OpenSSL，自选明文，与上游无关）：密钥 `zbp30y86`（hex `7a62703330793836`），明文 `ABCDEFGH` → `a33d11cb5988c1a6`；明文 8 个 `0x00` → `52f1326fa9999c13`。

### 6.5 边界与异常（`pc/runtime.py:335-343`）

Python 自下而上扫描 stdout 中以 `{` 开头的行，取**第一行同时满足以下条件**的结果；没有则抛 `RuntimeError('profileData runtime output invalid: …')`：

- `sdkVersion == '4.4.3'`（JS 侧原样输出 `reference.release.webProfileSdkVersion`，`reference_profile.json:9`）。
- `length == len(profileData)`。
- `algorithm == 'base64-des-ecb-zero-padding-hex'`。
- `^[0-9a-f]{10000,200000}$`（`re.I`，实际只会是小写）。

换算：十六进制长度在 10000–200000 之间且为 16 的倍数（密文 5000–100000 字节）。

### 6.6 重写注意

- 嵌套对象里的数字走 JS 数字格式化（`"frame":0`、`290.828125`），不要输出 `0.0`。
- `timeOrigin` 是浮点毫秒（如 `1792233124057.2`），模板替换后按 JS 规则转字符串。
- `x57` 是完整 Cookie 串时可能很长，直接决定输出长度；不要用 `document.cookie` 以外的来源替换。

---

## 7. `webSsk`（X25519 + AES-256-GCM）与 X-S 的 `x6` / `x7`

### 7.1 概述

登录激活时客户端生成一次性 X25519 密钥对，服务端用其私钥 + 客户端公钥派生共享密钥，把 32 字节 SSK 用 AES-256-GCM 封装回传。客户端解出 SSK 存入 `localStorage.webSsk`；之后每次签名用 SSK 派生 `x6`/`x7`。实现有两份等价代码：`pc/js/web_ssk.js`（PC 登录链实际使用）与 `core/ssk.py`（扫码登录回包路径使用）。

### 7.2 常量

| 名称 | 值 | 来源 |
|---|---|---|
| 服务器公钥 `SERVER_PUBLIC_KEY`（JS） | base64 `Kr0iygsCu3inYJNXCL4k4JuzaYQ2afI1xbwc7BH6sm8=` | `pc/js/web_ssk.js:7-10` |
| 同一公钥 `SERVER_PUBLIC_KEY_9_43_1`（Python） | hex `2abd22ca0b02bb78a760935708be24e09bb369843669f235c5bc1cec11fab26f`（32 字节，已核对与上行 base64 相同） | `core/ssk.py:21-23` |
| `X25519_PKCS8_PREFIX` | hex `302e020100300506032b656e04220420` | `web_ssk.js:5` |
| `X25519_SPKI_PREFIX` | hex `302a300506032b656e032100` | `web_ssk.js:6` |
| 规范 base64 门禁 | `^[A-Za-z0-9+/]{79}=$`（80 字符 = 60 字节） | `core/ssk.py:25` |

公钥来源注释：App 9.43.1 的 `X25519KeyExchange` 协议常量，web 端实测同钥（2026-10-17，`core/ssk.py:20`）。⚠️ 未确认：该公钥是否对所有 web 发布版本长期稳定。

### 7.3 密钥对生成

- JS（`web_ssk.js:32-40`）：`generateKeyPairSync('x25519')`，导出 PKCS8/SPKI DER 后取**末尾 32 字节**分别作为私钥/公钥原始字节，再做标准 base64（44 字符，末尾一个 `=`）。前缀常量只是 DER 包装，核心是 32 字节原始密钥。
- Python（`core/ssk.py:28-43`）：32 个随机字节后钳位 `priv[0] &= 248; priv[31] = (priv[31] & 127) | 64`，公钥 = X25519(私钥) 的 32 字节原始值。
- 已用本机 Node/OpenSSL 观察：导出的原始私钥字节已是钳位形式，两份实现表示一致。私钥只保存在本地，不上线路。

### 7.4 解密

输入 `encrypted = nonce[12] || ciphertext[32] || tag[16]`（共 60 字节）。`ssk = AES-256-GCM(key = 共享密钥原始 32 字节, nonce, ct, tag)`，**无 AAD、无 KDF**（共享密钥直接当 AES 密钥，`core/ssk.py:59`）。

JS `acceptSsk`（`web_ssk.js:42-57`）：

1. 私钥 base64 解码必须 32 字节，否则 `Error('X25519 private key must be 32 bytes')`。
2. 共享密钥 = X25519(私钥, 服务器公钥)。
3. `encrypted` 解码后 `< 28` 字节 → `Error('encrypted SSK is truncated')`。
4. 解密后 `< 32` 字节 → `Error('decrypted SSK is too short')`。返回 `plain` 的标准 base64（不强制恰好 32 字节）。

Python `decrypt_ssk_base64`（`core/ssk.py:58-75`）更严格：必须匹配 80 字符规范 base64（`'encrypted SSK must be canonical 80-char base64'`）、恰好 60 字节（`'encrypted 32-byte SSK must contain exactly 60 bytes'`）、共享密钥不得全零（`'invalid X25519 peer/shared secret'`）、认证失败抛 `'SSK authentication failed'`。返回 32 字节 SSK 的 base64（44 字符）。

### 7.5 存储格式

`localStorage['webSsk']` 是一个**字符串**：`{"xhs-pc-web":"<SSK 的 44 字符 base64>"}`（`apis/xhs_pc_login_apis.py:461-466`、`:734`；键为 appId）。

### 7.6 `x6` / `x7` 的计算（`core/js/sign.js:32-65`）

```
parseWebSsk(value, appId):
  字符串 → JSON.parse（失败或空 → null）；取 storage[appId]，必须是非空字符串
  raw = 标准 base64 解码；raw.length >= 32 才可用，否则 null

buildEncSskSign(md5Full, webSsk, appId):
  secret = parseWebSsk(...)                      # 32 字节
  rnd    = 随机 4 字节按小端读成 uint32           # 可被 sskRandom 覆盖，PC 路径不覆盖
  ts     = Date.now() >>> 0                      # 可被 sskTimestamp 覆盖，PC 路径不覆盖
  nonce  = uint32LE( (ts + rnd) mod 2^32 )        # 4 字节
  digest = SHA-1( secret || nonce )               # 20 字节
  encSsk = nonce || digest || secret[32:]         # 通常 24 字节（secret 恰 32 字节时末段为空）
  encSskSign = 标准 base64( SHA-1( md5Full || encSsk ) )     # 输入 40 字节，摘要 20 字节 → 28 字符 base64
  return { encSskSign: {appId: …}, encSsk: {appId: base64(encSsk)} }
```

`md5Full` 就是 3.3(b) 的 `md5(api + dataStr)` 原始 16 字节。结果直接作为 X-S 的 `x6`、`x7`（嵌套对象）。只在 `appId === 'xhs-pc-web'` 且 `localStorage.webSsk` 存在时出现；否则 `x6`/`x7` 不出现（`sign.js:176-183`）。

### 7.7 重写注意

- `nonce` 是 4 字节小端的 `(now_ms 低 32 位 + 随机 uint32) mod 2^32`，不是 12 字节随机数。
- `encSsk` 用标准 base64，不是自定义字母表。
- SSK 激活成功后 `fingerprint_ready` 置真，档位切到 `0301`（`apis/xhs_pc_login_apis.py:468`）。
- 扫码登录回包里的 `ssk` 用 Python 路径解密；失败只告警不阻断（`:736-737`）。

---

## 8. `xy-direction`（murmurHash3_32）

### 8.1 概述

分片路由头，仅 homefeed / feed 两个接口携带（`apis/xhs_pc_apis.py:63-67`）。浏览器会缓存到 `localStorage.xhs_sharding_key`。

### 8.2 规则（`pc/params.py:306-359`）

```
generate_xy_direction(user_id: str) -> int
  user_id 为空 → 0
  否则 murmur_hash3_32(user_id, seed = 151488) % 100 + 1
```

头值 `str(结果)`。`murmur_hash3_32` 是标准 MurmurHash3 x86_32：

- 输入 `user_id` 的 UTF-8 字节；`h = seed`。
- 每块 4 字节按小端读入 `k`；`k *= 0xcc9e2d51`；`k = rotl32(k, 15)`；`k *= 0x1b873593`；`h ^= k`；`h = rotl32(h, 13)`；`h = h*5 + 0xe6546b64`。
- 尾部不足 4 字节按小端零扩展成 `k`，执行同样的三次运算后 `h ^= k`。
- 终混：`h ^= len; h ^= h >> 16; h *= 0x85ebca6b; h ^= h >> 13; h *= 0xc2b2ae35; h ^= h >> 16`。

输入是 `user_id` **字符串**（如 24 位十六进制），不是整数。

测试向量（独立实现）：`murmur3_32('hello', 0) = 0x248bfa47`；`murmur3_32('', 0) = 0`；`xy-direction('123456789')`：`murmur = 0xef4a815b` → `4`；`xy-direction('5f1234567890abcdef123456')`：`0x5cb93a4a` → `55`。

---

## 9. `search_id` / `request_id` / `search_session_id`

来源：`pc/params.py:137-166`。

### 9.1 `generate_search_id(root_search_id=None) -> str`

- `root_search_id` 为真值时**原样返回**（不转换类型）。
- 否则 `ts = int(time.time() * 1000)`，`rnd = ceil(0x7ffffffe * random.random())`（取值 0 … `0x7ffffffe`），`value = (ts << 64) + rnd`，返回 `value` 的 **36 进制**字符串。

36 进制细节：字母表 `_BASE36_CHARS = '0123456789abcdefghijklmnopqrstuvwxyz'`，`divmod(value, 36)` 反复取余、**先得到低位**，所以结果要把余数**前置**拼接；`value == 0` 时返回 `'0'`；**不补零、无固定长度**（当前时间戳下为 21 位）。这是一个约 105 位的大整数运算，Rust 用 `u128` 即可。

测试向量：`ts = 1760000000000, rnd = 12345` → `2ffnn8mqv39kiv3xm6055`。

### 9.2 `generate_search_request_id() -> str`

`f"{rnd}-{ts}"`，`rnd` 同上。例：`12345-1760000000000`。

### 9.3 `generate_search_session_id() -> str`

`str(uuid.uuid4())`，用于 `/v2/search/notes` 的 `session_id`，与上面的数字 `request_id` 不同。

---

## 10. PC 薄封装如何调用 core

| PC 文件 | 作用 |
|---|---|
| `pc/js/sign.js`（`:1-6`） | `require` core 的 `sign.js`，作为 CLI 入口时执行其 `main`。Python 实际执行的就是这个文件（`pc/runtime.py:25`、`:122`） |
| `pc/js/b1.js`（`:1-9`） | 转发到 core `b1.js`；但 Python 直接调用 core 文件（`pc/runtime.py:24`、`:49`） |
| `pc/js/mns.js`（`:1-4`）、`pc/js/xs_common.js`（`:1-4`） | 纯 re-export |
| `pc/js/web_ssk.js`、`pc/js/profile.js` | PC 专有，见第 6、7 节 |

Python 侧对 JSON 的序列化：`run_signer` 用 `json.dumps(payload, ensure_ascii=False)`（默认分隔符 `, ` / `: `，`pc/runtime.py:112`）；`generate_b1`、`generate_profile_data`、`_run_web_ssk` 用紧凑分隔符。这只影响进程间传输，不影响签名结果。

---

## 11. 来源索引

| 主题 | 来源 |
|---|---|
| `a1` 字符集 | `xhs_utils/common_util.py:10` |
| `generate_a1` / `generate_web_id` | `xhs_utils/common_util.py:34-39` / `:42-43` |
| a1/webId 写入初始 Cookie | `xhs_utils/xhs_pc/state.py:44-71`；调用 `apis/xhs_pc_login_apis.py:548-569` |
| `ALPHABET_XS`、`encodeUtf8`、`b64XS` | `xhs_utils/xhs_core/js/sign.js:18-30` |
| `parseWebSsk`、`buildEncSskSign` | `sign.js:32-65` |
| `encodeXs`（X-S 信封） | `sign.js:67-83` |
| `runDsfProgram` | `sign.js:85-104` |
| `signFull` | `sign.js:106-210`（a1 提取 `:115-116`，data 规范化 `:128-135`，x4 `:132`，x3 `:155-171`，x5/x6/x7 `:172-188`，xt `:190-191`，xs_common `:193-208`） |
| CLI `main` | `sign.js:212-217` |
| X-S-Common | `xhs_utils/xhs_core/js/xs_common.js:9-76`（`gens9` `:22-29`，键表 `:58-74`） |
| b1 | `xhs_utils/xhs_core/js/b1.js:5-17`（常量）、`:19-25`（键序）、`:27-46`（RC4）、`:48-62`（base64）、`:80-84`（编码）、`:92-127`（遥测）、`:132-166`（字段）、`:168-192`（入口/CLI） |
| b1 Python 门禁 | `xhs_utils/xhs_pc/runtime.py:39-67`（门禁 `:65-66`） |
| profileData | `xhs_utils/xhs_pc/js/profile.js:6-7`、`:13-36`、`:38-101`、`:103-115`、`:117-135`；参考字段 `xhs_utils/xhs_pc/js/reference_profile.json:80-190` |
| profileData Python 门禁 | `xhs_utils/xhs_pc/runtime.py:272-343`（门禁 `:335-343`） |
| webSsk JS | `xhs_utils/xhs_pc/js/web_ssk.js:5-57`、`:59-72` |
| webSsk Python | `xhs_utils/xhs_core/ssk.py:21-75` |
| webSsk 存储与调用 | `apis/xhs_pc_login_apis.py:420-469`、`:724-737`；`xhs_utils/xhs_pc/runtime.py:164-214` |
| xy-direction / murmur | `xhs_utils/xhs_pc/params.py:306-359` |
| search_id / request_id / session_id | `xhs_utils/xhs_pc/params.py:137-166` |
| x-b3 / xray | `xhs_utils/xhs_pc/params.py:131-135`、`:236-246`；`xhs_utils/xhs_core/params.py:11-24` |
| x-t 兜底 | `xhs_utils/xhs_pc/params.py:198`、`:230` |
| 转发键表 / 分档门禁 | `xhs_utils/xhs_pc/runtime.py:30-34`、`:103-108`、`:141-161` |
| PC 薄封装 | `xhs_utils/xhs_pc/js/sign.js:1-6`、`b1.js:1-9`、`mns.js:1-4`、`xs_common.js:1-4` |
| 参数分类 | `xhs_utils/xhs_pc/auth.py:21-50` |
