# 02b MNS 签名三档：`mns0301_` / `mns0201_` / `mns0101_`

> 上游：`_ref/Spider_XHS` @ `7b5a8f3`。本文是重写的唯一依据，不要回看上游源码。
> 约定同 `02a-sign-core.md` 第 0 节（路径前缀、已确认/⚠️ 未确认、JS 语义、测试向量来源）。

## 1. 概述

MNS 是 X-S 头的核心签名：把请求与会话状态打包成一段定长字节（"明文"），按档位用三种方式之一变成文本，加上档位前缀。整串作为 X-S JSON 的 `x3`（见 02a 第 3 节）。

| 档位 | 前缀 | 变换 | 载荷编码 | 典型总长（PC 默认输入） |
|---|---|---|---|---|
| `0301` | `mns0301_` | 与 2048 字节固定密钥流逐字节 XOR | 自定义 base64（`ALPHA_MNS`） | 200 |
| `0201` | `mns0201_` | XXTEA（自定义 DELTA） | 自定义 base64（`ALPHA_MNS`） | 208 |
| `0101` | `mns0101_` | 与 160 字节固定密钥流逐字节 XOR | 自定义 Base58（`ALPHA_B58`） | 205 |

唯一实现在 `core/js/mns.js`；PC 的 `pc/js/mns.js` 只是 re-export（`pc/js/mns.js:1-4`）。三档共用同一个明文打包函数 `packPlaintext`。

调用链：`signFull`（`core/js/sign.js:155-171`）→ `signTier(p, tier)`（`core/js/mns.js:325-332`）→ `sign` / `sign0201` / `sign0101`。

## 2. 输入与输出

```
signTier(p, tier) -> str
  p.api            被签名的 URL 字符串（路径 + 可选 query）
  p.data           已规范化的请求体字符串（见 02a 3.3(b)），空为 ''
  p.a1             Cookie 中的 a1
  p.ts             签名时间戳，毫秒
  p.loadts         页面加载时间戳，毫秒
  p.seq            请求序列号（会话自增计数器）
  p.version        uint32 随机数
  p.envConst       环境常量（uint32）
  p.envFpTail      14 字节数组
  p.appId          默认 'xhs-pc-web'
  p.deviceTag      默认 'a3'
  p.dsSigBytes     可选，16 字节；缺省时按第 3.3 节规则推导
  p.md5FullBytes   可选，md5(api + data) 的 16 字节；缺省则本地计算
  p.md5UrlBytes    可选，md5(api) 的 16 字节；缺省则本地计算
  p.fullLen        可选，api + data 的 UTF-8 字节数；缺省则本地计算
```

- `tier` 为空或 `'0301'` → 0301；`'0201'`、`'0101'` 同名档；其它 → `Error('unsupported mns tier: {tier}')`（`mns.js:330`）。
- 输出是完整字符串 `mnsXXXX_<载荷>`，`x3.slice(0, 12)` 即前缀（8 字符前缀 + 4 字符载荷）。
- HTTP 方法不参与；Cookie 中只有 `a1` 参与。

## 3. 明文打包 `packPlaintext`（`mns.js:144-202`）

### 3.1 字节布局

记 `a1Len` = `a1` 的 UTF-16 码元数（JS `.length`），`appLen` = appId 的 UTF-8 字节数，`tagLen` = deviceTag 的 UTF-8 字节数。所有多字节整数都是**小端**。

| 偏移 | 长度 | 字段 | 内容 |
|---|---|---|---|
| 0 | 4 | magic | 固定 `79 68 60 29`（十进制 `[121,104,96,41]`） |
| 4 | 4 | version | `version >>> 0`，uint32 LE |
| 8 | 8 | ts | uint64 LE |
| 16 | 8 | loadts | uint64 LE |
| 24 | 4 | seq | `seq >>> 0`，uint32 LE |
| 28 | 4 | envConst | `envConst >>> 0`，uint32 LE |
| 32 | 4 | fullLen | `fullLen >>> 0`，uint32 LE：`api + data` 的 UTF-8 字节数 |
| 36 | 8 | md5 前缀 | `md5(api + data)` 的**前 8 字节**，每字节 XOR `vKey` |
| 44 | 1 | a1Len | 单字节长度，**不校验上限** |
| 45 | a1Len | a1 | UTF-8 |
| 45+a1Len | 1 | appLen | 单字节长度，> 255 抛 `'mns appId too long'` |
| 46+a1Len | appLen | appId | UTF-8 |
| 46+a1Len+appLen | 16 | envFp | `01`，`vKey ^ 115`，`envFpTail[0..14)` |
| 62+a1Len+appLen | 1 | tagLen | 单字节长度，> 255 抛 `'mns deviceTag too long'` |
| 63+a1Len+appLen | tagLen | deviceTag | UTF-8 |
| 63+a1Len+appLen+tagLen | 1 | dsLen | 固定 `10`（十进制 16） |
| 64+a1Len+appLen+tagLen | 16 | dsSig | 16 字节的 DS 签名，每字节 XOR `vKey`（见 3.3） |

总长 = `80 + a1Len + appLen + tagLen`。`vKey = version & 0xFF`。

PC 默认输入（a1 52 字符、`xhs-pc-web` 10 字节、`a3` 2 字节）→ **144 字节**，此时各段偏移：a1 在 45–96，appLen 在 97，appId 在 98–107，envFp 在 108–123，tagLen 在 124，deviceTag 在 125–126，dsLen 在 127，dsSig 在 128–143。

其它已知组合的明文长度：PC `nop` → 145；Creator（appId `ugc` 3 字节，deviceTag `a1`）→ 137；Creator `nop` → 138。

### 3.2 `envFp`

`envFp(vKey, tail) = [1, vKey ^ 115] ++ tail`（`mns.js:137-142`）。`115 = 0x73`。

`envFpTail` 与 `envConst` **不是算法常量**，是按档位/阶段配置的环境材料（`mns.js:34-35` 注释）。上游固化值在 `pc/js/reference_profile.json`：

| 阶段 | tier | envConst | envFpTailHex（14 字节） | 来源 |
|---|---|---|---|---|
| security | 0201 | 1315 | `f8536767c9b581635e0744fa8415` | `reference_profile.json:193-198` |
| coldContent | 0101 | 1327 | `f9536767c9b581635e0744fa8415` | `:199-204` |
| steadyContent | 0301 | 1352 | `f9416767c9b581635e0744fa8415` | `:205-210` |

登录链另有 6 组按阶段切换的材料（`loginMnsProfiles`，`:212-249`）：envConst 依次为 1322、1332、1335、1350、1351、1358，尾串只有前两个字节在不同阶段间变化（`f853…` / `f953…` / `f952…` / `f941…`），其余 12 字节恒为 `6767c9b581635e0744fa8415`。Creator 的值见 `xhs_utils/xhs_creator/js/reference_profile.json:229-240`（bootstrap：`nop`/0201/1306；ready：`a1`/0101/1341）。

⚠️ 未确认：这些数值与真实浏览器状态的对应关系。`steadyContent` 的 evidence 写着 "webprofile x61; runtime-state dependent"，且 webProfile 字段 `x61` 恰为 1354（`reference_profile.json:147`），推测 `envConst` 就是当时 webprofile 的 `x61`；服务端是否交叉校验未知。

### 3.3 DS 签名 `dsSig`（`mns.js:162-176`）

先求 16 字节 `rawDsSig`，再逐字节 XOR `vKey`：

| 条件（按序判断） | rawDsSig |
|---|---|
| `deviceTag === 'nop'` | `md5(api)` 的 16 字节（**MD5 原值直接当签名**） |
| 传入了 `dsSigBytes`（数组或 TypedArray） | 原样使用；长度 ≠ 16 抛 `'mns dsSigBytes must be 16 bytes'` |
| 其它 | `dsf( le64(ts) ++ md5(api) )`（第 4 节的本地 ARX 哈希） |

谁走哪条路（已确认）：

- **PC**：适配层不转发 `dsSigBytes`/`dsfProgram`，且不设置 `deviceTag`（默认 `a3`）→ 恒走**本地 `dsf`**（`pc/runtime.py:103-108`；`sign.js:137`、`:145`）。
- **Creator 就绪态**（`a1`）：`signFull` 在 VM 里执行**服务端下发的 DS 程序**取 `_dsf(null, le64(ts) ++ md5(api))`（`sign.js:85-104`、`:145-154`）；适配层要求 0101 必须带 `dsProgram`，否则 `ValueError('Creator mns0101 requires the server-issued DS program for exact _dsf')`（`xhs_creator/runtime.py:96-103`）。
- **冷启动**（`nop`）：PC 的 Python 路径从不使用；Creator bootstrap 阶段（0201）使用。

VM 执行的约束（`sign.js:85-104`）：源码必须包含 `__$c` 或 `_dsf`（否则 `'Creator DS program is missing or invalid'`）；在空沙箱里以超时（默认 10000 ms）运行后必须导出函数 `_dsf`（否则 `'Creator DS program did not export _dsf'`）；`_dsf(null, bytes)` 必须返回恰好 16 个 0–255 的整数（否则 `'Creator _dsf output must be 16 bytes'`）。

**重写影响**：Creator `a1` 路径的精确 DS 签名**依赖运行服务端下发的 JS**，无法静态重写。Rust 侧要么内嵌 JS 引擎执行该程序，要么只能对 Creator 使用本地 `dsf`（与浏览器不逐字节一致，⚠️ 未确认服务端是否接受）。PC 路径不受影响。

### 3.4 校验与错误（`mns.js:145-150`、`:172`、`:191`、`:196`）

- `loadts == null` → `'mns loadts required'`
- `seq == null` → `'mns seq required'`
- `envConst == null` → `'mns envConst required'`
- `envFpTail` 不是 14 长数组 → `'mns envFpTail required (14 bytes)'`
- `appId`/`deviceTag` 的 UTF-8 长度 > 255 → 见上表
- `dsSigBytes` 长度 ≠ 16 → `'mns dsSigBytes must be 16 bytes'`
- `a1` 长度**无校验**：超过 255 时长度字节会写成 > 255 的数，后续 XOR/base64 行为未定义（上游缺陷，重写应直接拒绝）。

### 3.5 MD5 与长度的来源

`md5FullBytes` / `md5UrlBytes` / `fullLen` 由 `signFull` 预先算好传入（`sign.js:133-135`）。缺省时本地计算：`md5Bytes(String(api) + (data || ''))`、`md5Bytes(String(api))`、`UTF8 字节长度`。`md5Url` 始终是 **`md5(api)`，不含请求体**。

注意：`mns.js:10` 的文件头注释写的是 `dsf(le64(ts)++md5(api+data))`，与代码不符；以代码为准（`:174` 用 `md5api`，`:164` 的内联注释也写 `MD5(url)`）。

## 4. ARX 哈希 `dsf`（本地 `_dsf`，`mns.js:104-135`）

输入：字节串 `data`（此处恒为 24 字节 = `le64(ts) ++ md5(api)`）。输出：16 字节。全部运算 mod 2^32；`rotl(x, r)` 为 32 位循环左移。

**初始化**（`len` = 输入字节长度 = 24）：

```
h1 = 0x6d2b79f5 ^ len
h2 = 0x1b873593 ^ (len << 8)
h3 = 0x85ebca6b ^ (len << 16)
h4 = 0xc2b2ae35 ^ (len << 24)
```

**主体**：每次取 8 字节为一组（`i` 从 0 起，步长 8，仅处理完整组），`w0 = LE32(data[i..i+4))`，`w1 = LE32(data[i+4..i+8))`。四条语句**顺序执行，后两条用到前两条刚更新的值**：

```
h1 = rotl( (h1 + w0) ^ h3 , 7 )
h2 = rotl( (h2 ^ w0) + h4 , 11 )
h3 = rotl( (h3 + w1) ^ h1 , 13 )     # 这里的 h1 是本轮新值
h4 = rotl( (h4 ^ w1) + h2 , 17 )     # 这里的 h2 是本轮新值
```

**尾部**：不足 8 字节的剩余**直接忽略**（24 字节输入无剩余）。

**终结**：

```
h1 ^= len;  h2 ^= h1;  h3 += h2;  h4 ^= h3
h1 = rotl(h1, 9); h2 = rotl(h2, 13); h3 = rotl(h3, 17); h4 = rotl(h4, 19)
h1 += h3;  h2 ^= h4;  h3 += h1;  h4 ^= h2
```

**输出**：`LE32(h1) ++ LE32(h2) ++ LE32(h3) ++ LE32(h4)`。

测试向量（独立实现）：`ts = 1760000000000`，`api = '/api/sns/web/v2/user/me'`（md5 = `e66aa8f9e80c2f74fda53620925c6723`）→ `dsf = 90d718b9dec328a1e34c555a526c832d`；XOR `vKey = 0x78` 后写入明文的 16 字节为 `e8af60c1a6bb50d99b342d222a14fb55`。

## 5. `0301` 档：XOR 密钥流 + 自定义 base64（`mns.js:230-234`、`:53-65`）

```
KS  = mns_keystreams.json 的 b64 解码（2048 字节）
cipher[i] = plain[i] ^ KS[i]        # i 从 0 起，每个明文字节用下标相同的密钥字节
x3 = 'mns0301_' + base64_custom(cipher, ALPHA_MNS)
```

- 下标就是明文字节下标，从 0 开始，**与长度无关、没有偏移、不随请求变化**。
- `sign()` **不检查**明文是否超出密钥流长度：超出部分 `b ^ undefined` 在 JS 里等于 `b ^ 0`，即**明文原样输出**（实际上不可达，需要明文 > 2048 字节）。
- `base64_custom`：标准 base64 规则（3 字节 → 4 字符，`ALPHA_MNS[b >> 2]`、`ALPHA_MNS[((b0 & 3) << 4) | (b1 >> 4)]`、`ALPHA_MNS[((b1 & 15) << 2) | (b2 >> 6)]`、`ALPHA_MNS[b2 & 63]`），末尾补 `=` 到 4 的倍数。与标准 base64 的唯一区别是字母表。

## 6. `0201` 档：XXTEA（`mns.js:257-322`）

### 6.1 常量

- `MNS0201_DELTA = 1013904243`（`0x3C6EF373`）。**不是**标准 XXTEA 的 `0x9E3779B9`。
- `MNS0201_KEY_STR = 'e6483ca2a1eed5e3'`：按 UTF-8 取 16 个 ASCII 字节，**不是**把它当十六进制解码。
- 源码注释明确指出 `"99754106633f94d350db34d548d6091a"` 是字节码里的**诱饵**，其派生值随即被覆盖，不要使用（`mns.js:256`）。

密钥展开为 4 个小端 uint32（`mnsKeyWords`，`mns.js:260-264`；不足 16 字节补零，此处不需要）：

`k[0] = 0x38343665`（"e648"）、`k[1] = 0x32616333`（"3ca2"）、`k[2] = 0x65653161`（"a1ee"）、`k[3] = 0x33653564`（"d5e3"）。

### 6.2 流程（`encrypt0201` / `sign0201`，`mns.js:313-322`）

```
words  = toWordsLE(plain, includeLength = true)   # ceil(n/4) 个数据字 + 1 个长度字
cipher = XXTEA_encrypt(words, k)                  # 原地，返回同样数量的字
out    = fromWordsLE(cipher, includeLength = false)   # 全部字 → 字节，不去掉长度字
x3     = 'mns0201_' + base64_custom(out, ALPHA_MNS)
```

- `toWordsLE(bytes, true)`：字数 `a = ceil(len/4)`；第 `o` 个字节落到字 `o >> 2` 的第 `(o & 3) * 8` 位（小端）；最后一个不足 4 字节的字高位补零；**追加一个字 `t[a] = len`（字节长度，不是字数）**（`mns.js:265-273`）。
- `fromWordsLE(words, false)`：每个字按小端展开成 4 字节，**全部输出**（`mns.js:274-280`）。
- 144 字节 → 37 个字 → 148 字节密文 → base64 200 字符（末尾 `==`，因 148 mod 3 = 1）→ 总长 208。

### 6.3 XXTEA 加密（`mns.js:281-297`）

结构与标准 XXTEA（Wheeler–Needham `btea` 编码方向）完全相同，只是 DELTA 不同。全部运算 mod 2^32；`<<` 结果只保留低 32 位，`>>>` 是逻辑右移。

```
n = words 数量（144 字节明文时为 37）
若 n < 2 直接返回
nn = n - 1
rounds = floor(6 + 52 / n)          # n=37 → 7
sum = 0；z = v[nn]
重复 rounds 次：
    sum = (sum + DELTA) mod 2^32      # 先加 DELTA，再算本轮
    e = (sum >>> 2) & 3
    对 p = 0 … nn-1：
        y = v[p + 1]
        v[p] = (v[p] + MX(sum, y, z, p, e, k)) mod 2^32
        z = v[p]
    y = v[0]
    v[nn] = (v[nn] + MX(sum, y, z, nn, e, k)) mod 2^32
    z = v[nn]

MX(sum, y, z, p, e, k) =
    ( ((z >>> 5) ^ (y << 2)) + ((y >>> 3) ^ (z << 4)) )
      ^ ( (sum ^ y) + (k[(p & 3) ^ e] ^ z) )          # 每个加法都 mod 2^32
```

- 第一轮的 `sum` 就是 DELTA（先加再用）。
- `z` 在轮内逐元素传递，跨轮保留上一轮最后的 `v[nn]`。
- 端序：字节 → 字 → 字节都是小端；端序错了结果会完全不同。

## 7. `0101` 档：XOR 密钥流 + 自定义 Base58（`mns.js:238-245`、`:69-83`）

```
KS01 = mns_0101_keystream.json 的 b64 解码（160 字节）
若 plain.length > KS01.length → Error('mns0101 keystream too short: 160 < {n}')
cipher[i] = plain[i] ^ KS01[i]
x3 = 'mns0101_' + base58_custom(cipher)
```

`base58_custom`：把整段密文按**大端**解释成无符号整数，反复 `divmod(…, 58)`，余数 `d` 映射为 `ALPHA_B58[d]`，得到的就是高位在前；再在前面补上"前导零字节数"个字符 `'1'`（`'1'` 是 `ALPHA_B58[21]`，代码里硬编码为字面量 `'1'`）。全零输入 → 全是 `'1'`。输出**长度不固定**，取决于整数的位数。

为什么 PC 的 0101 恒为 197 位：密文前 4 字节固定为 magic XOR KS01 前四字节 = `d6 3f 4b bc`，最高字节 `0xd6` 非零且固定，所以 144 字节整数的十进制（58 进制）位数恒为 197 → 总长 205。明文 145 字节时为 198 位 → 206，**通不过 PC 门禁**；137/138 字节（Creator）对应 196/197。

## 8. 密钥流文件结构

两个 JSON 都是**标准 base64** 的数据常量；代码只读取 `b64` 键，其余键不被校验。

| 文件 | 行 | 键 | 内容 |
|---|---|---|---|
| `core/js/mns_keystreams.json` | 1（单行） | `len` | `2048`（信息性） |
| | | `b64` | 2732 字符、1 个 `=` → 解码 2048 字节 |
| `core/js/mns_0101_keystream.json` | 2 | `source` | `"browser-cold-start-fixtures-20260716"` |
| | 3 | `length` | `160`（信息性） |
| | 4 | `b64` | 216 字符、2 个 `=` → 解码 160 字节 |

校验用摘要（解码后字节的 SHA-256）：

- 0301：`1b282c38312c09e3441ccbbb4a6505247c8573bb0a881fe53d75dddea651e1f9`
- 0101：`096a5efc0fbff76df82dd138cbd1d88c9f41f7e51f9cda067a3eafe95fd6c911`

片段示意（前 16 字节，十六进制）：

- 0301：`71 a3 02 25 77 93 27 1d dd 27 3b ce e3 e4 b9 8d`；第 144–159 字节 `ba 2c 83 cc d0 26 ec ae db d0 cf 0f 13 ea b1 19`（即 145 字节明文的最后一字节也有密钥）。
- 0101：`af 57 2b 95 ca 65 b2 d9 ec 76 bb 5d 2e 97 cb 65`；第 144–159 字节 `e9 74 ba dd ee 77 3b 1d 8e 47 a3 51 28 14 8a c5`。

重写时需要把解码后的字节作为常量嵌入（它们是数据常量，不是代码）。完整字节请直接从上述 JSON 的 `b64` 键标准 base64 解码得到，并用 SHA-256 核对。

⚠️ 未确认：密钥流的来源与适用范围。文件头只说"XOR 固定密钥流（stream cipher）"，0101 的 `source` 指向"浏览器冷启动夹具"。0301 的 2048 字节远超 144，像是完整提取的固定表；0101 只有 160 字节且有明显的重复模式（如 `3299cc66 3399cc66`），更像由若干夹具反推出来的填充。上游声称与夹具逐字节一致，但"任意明文按此方式加密服务端都接受"本文无法验证。

## 9. 输出长度门禁（Python 侧）

签名核心本身**不做**长度门禁，只保证前缀；门禁在 Python 适配层。

**PC**（`pc/runtime.py:30-34`、`:141-161`）：

```
_TIER_GATE = {'0101': ('mns0101_', 205), '0201': ('mns0201_', 208), '0301': ('mns0301_', 200)}
```

校验方式：从 stdout **自下而上**找第一行以 `{` 开头且含 `"x3"` 的非空行，解析后要求 `xs` 非空、`x3.startswith(前缀)`、`len(x3) == 目标长度`（**精确相等**）。通过则返回结果并补 `len`、`prefix`；不通过**立即返回 `None`**（不再尝试其它行，也不抛异常）。上游调用方把 `None` 转成：`generate_xs` → `'JS X-s 生成失败（档位 mns{tier}_）'`；`generate_xs_xs_common` → `'JS mnsv2 签名失败或未达到硬门禁（档位 mns{tier}_，无短签/静态兜底）'`。

**Creator**（`xhs_creator/runtime.py:26-32`、`:147-157`）：`0201 → 200`；`0101 → 196 / 197 / 198`（Base58 位数随前导幅值与字段长度变化）；同时要求 `xs_common` 非空；失败抛 `RuntimeError('Creator signer gate failed: tier=…, prefix=…, len=…')`。

门禁的隐含约束：PC 三档的目标长度都对应"a1 52 字符 + `xhs-pc-web` + `a3`"。但长度门禁**不是严格的 a1 长度校验**——例如 a1 只有 51 字符时明文 143 字节，0301 与 0201 的 base64/字数恰好不变，仍能通过 200/208；只有 0101 会因位数变化被拦下（143 字节 → 196 位 → 204）。

## 10. 测试向量（独立实现）

固定输入：`api = '/api/sns/web/v2/user/me'`，`data = ''`，`ts = 1760000000000`，`version = 0x12345678`（`vKey = 0x78`），`loadts = 1759999999000`，`seq = 7`，`envConst = 1352`，`envFpTail = f9416767c9b581635e0744fa8415`，`a1 = '199c82cc000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa50001234567'`（52 字符），`appId = 'xhs-pc-web'`，`deviceTag = 'a3'`（→ 本地 `dsf`）。

派生：`md5(api) = e66aa8f9e80c2f74fda53620925c6723`，`fullLen = 23`，`dsf = 90d718b9dec328a1e34c555a526c832d`。

明文 144 字节（十六进制）：

```
79686029 78563412 00c02cc899010000 18bc2cc899010000 07000000 48050000 17000000
9e12d0819074570c 34
31393963383263633030306161616161616161616161616161616161616161616161616161616161613530303031323334353637
0a 7868732d70632d776562
010b f9416767c9b581635e0744fa8415
02 6133
10 e8af60c1a6bb50d99b342d222a14fb55
```

三档输出：

```
mns0301_gRaKqMGsr9G2i+obDp0idH1sb7NqR85V07jxYGkI2jnS7I4dPbk9iifC4vgQypUaBXWkcqaH1bo8RDhwFuvgzIQ90ShpAeugdiffU8Ri2mWtKdq/U/JA0JHKX20xVE670CMCnpsRzRJPUaT3l2nKSndVZlckE0JRIk0OHNRRTMbyOKS0Ner+RfeDy3TCjhOS
```
（200 字符）

```
mns0201_OUng93f7e0GJ2ZpgTPGsXcbXsENXKZWah79ZPyE63an98NdQSmp/CD0mfUtL08hRFvr6nCW1FYlaHGm7311jNB+90yf9gSr0jsVuaLJFt24mZm7joHkiDMAYTuTqZMeBxAeFW7zfVprgcIZZgetNOzc2o066s2PxgVVtBDCiLvXCMLg6HJbLj6LbdOh9TGgBJ7X8UM==
```
（208 字符）

```
mns0101_W9Qe4dc2BjwyCnuRegnMCxepcx52FKzXO8LidC5gEWKo8oBiTTmOi82y2HI2+Sm2Icgv6TydSxPxLXTyOvYEvD+/CBYWY2E3ChWYeSiGxf4fRmwyCjnk4kepB44J0b0WE/TpSFWxJt7HG9fw5SKTPyEhjB1CdWWxmM/TebRRz1l7MGhF/o/MBiKLCwIXOiDbcT0xy
```
（205 字符）

## 11. 重写注意汇总

1. **端序**：明文里所有整数、`dsf` 的读字/写字、XXTEA 的字全部小端；Base58 则把密文当大端整数。
2. `ts` / `loadts` 是 64 位毫秒；`seq` / `envConst` / `fullLen` / `version` 是 32 位；`version` 只以低字节 `vKey` 参与三次 XOR（md5 前缀、`envFp[1]`、整段 dsSig）和自身的 uint32 出现。
3. `dsf` 主体必须顺序更新（`h3` 用新 `h1`，`h4` 用新 `h2`）；输入非 8 的倍数时尾巴被丢弃。
4. XXTEA：DELTA 是 `0x3C6EF373`；轮数 `floor(6 + 52/n)` 按加密前的字数（含长度字）计算；密文**保留**长度字，不去尾。
5. 0201 密钥是 16 个 ASCII 字符，不要按 hex 解码；不要用诱饵串。
6. 0301 没有"密钥流太短"检查，0101 有。
7. 三档的明文完全相同，只是变换不同；同一请求换档只需重跑变换。
8. `seccoreSignV2`（`mns.js:213-228`）是等价的备用入口（自己算 MD5、只调 0301），`signFull` 不走它。

## 12. 来源索引

| 主题 | 来源 |
|---|---|
| 字母表、密钥流加载 | `xhs_utils/xhs_core/js/mns.js:21-32` |
| `le32` / `le64` / `md5Bytes` / `strBytes` | `mns.js:37-52` |
| `base64Custom` | `mns.js:53-65` |
| `base58Custom` / 解码 | `mns.js:69-101` |
| `rotl` / `dsf` | `mns.js:104-135` |
| `envFp` | `mns.js:137-142` |
| `packPlaintext`（含 DS 规则与注释） | `mns.js:144-202`（DS `:162-176`） |
| `sign` / `sign0101` | `mns.js:230-245` |
| 0201 常量与注释 | `mns.js:247-258` |
| `toWordsLE` / `fromWordsLE` / `xxteaMx` / `xxteaEncrypt` | `mns.js:260-297` |
| `encrypt0201` / `sign0201` / `signTier` | `mns.js:313-332` |
| 密钥流文件 | `xhs_utils/xhs_core/js/mns_keystreams.json:1`；`mns_0101_keystream.json:2-4` |
| PC 分档门禁 | `xhs_utils/xhs_pc/runtime.py:30-34`、`:141-161` |
| Creator 分档门禁与 DS 程序要求 | `xhs_utils/xhs_creator/runtime.py:26-32`、`:88-103`、`:147-157` |
| DS 程序 VM 执行与调用 | `xhs_utils/xhs_core/js/sign.js:85-104`、`:137-154` |
| envConst / envFpTail 固化值 | `xhs_utils/xhs_pc/js/reference_profile.json:192-211`、`:212-249`；`xhs_utils/xhs_creator/js/reference_profile.json:229-240` |
| PC 适配层转发键表 | `xhs_utils/xhs_pc/runtime.py:103-108` |
