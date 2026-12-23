# 02d 风控签名：`x-rap-param` 完整生成链

> 参考实现：`Spider_XHS` @ `7b5a8f3`，目录前缀 `R = /Users/kabishou11/媒体运营/_ref/Spider_XHS/`。
> 本文所有行号均以该提交为准。标注「已确认」= 直接读代码/数据得出；标注「⚠️ 未确认」= 需要执行代码、访问服务端或参考实现本身没有交代才能确定。
> 本文**没有执行**参考仓库中的任何代码；所有“核对”均由独立脚本把参考文件当**数据**读取后完成。

## 0. 与任务假设不符之处（先读）

任务描述里有三处假设与参考实现不一致，重写时以本节为准：

| 任务假设 | 参考实现的事实 | 来源 |
|---|---|---|
| AES-128-ECB 后接 **PKCS#7** 填充 | **不是 PKCS#7**。填充是“随机 alphabet36 ASCII 字符对齐到 16 字节”，每个填充字节 ∈ `0-9a-z`。`pkcs7()` 函数虽被导出，但生成链中从未调用 | `R/xhs_utils/xhs_pc/js/rap_crypto.js:23-32`、`:55-57` |
| S-box 可能是标准 AES S-box | **自定义 S-box**，内联为 256 项 JS 数组字面量，与标准 AES S-box 完全不同（已核对：256 项、是 0..255 的双射、前 16 项与标准表无一项相同） | `R/xhs_utils/xhs_pc/js/rap_crypto.js:16` |
| 指纹模板“约 219 字节” | PC 模板**恰好 219 字节**（明文载荷 235 = 16 + 219）。Creator 发布接口另有一份 **436 字节** 模板，走同一套代码 | `R/xhs_utils/xhs_pc/js/rap_fingerprint_template.json:5-7`；`R/xhs_utils/xhs_creator/js/rap_fingerprint_creator.json:5` |

---

## 1. 概述

`x-rap-param` 是小红书 Web 端部分业务接口（PC 端 homefeed / search / feed / user_posted / comment/post，以及 Creator 端发布接口）携带的风控请求头。它的值是一个以 `ByQB` 开头的 base64 字符串，解码后是一个二进制“信封”，里面装着：

1. 一段固定密钥、自定义 S-box 的 **AES-128-ECB** 密文；
2. 密文明文是“gzip(载荷) + 随机 ASCII 填充”再与一把 16 字节随机 `xorKey` 循环异或的结果；
3. 载荷 = 16 字节明文头 + 与单字节 `mask` 异或后的“指纹模板 TLV”（模板里只有请求哈希等少数槽位是动态的）。

**调用关系（已确认）**

| 层 | 位置 |
|---|---|
| 业务入口（PC） | `R/apis/xhs_pc_apis.py:55-62`（RAP 白名单 `_RAP_PATH_MARKERS`）、`:105-112`（`_needs_rap`）、`:164-170`（调用 `generate_x_rap_param`） |
| 业务入口（Creator 发布） | `R/apis/xhs_creator_apis.py:724-732` |
| Python 适配层 | `R/xhs_utils/xhs_pc/params.py:250-281`（`generate_x_rap_param`：参数序列化、起 Node 子进程、输出门禁） |
| 命令行入口 | `R/xhs_utils/xhs_pc/js/rap_cli.js:1-30` |
| 纯算法 | `R/xhs_utils/xhs_pc/js/rap.js:111-171`（`buildRapPure`） |
| 加密侧 | `R/xhs_utils/xhs_pc/js/rap_crypto.js:36-62`（`encryptPayload`） |
| AES 单块 | `R/xhs_utils/xhs_pc/js/aes_encrypt.js:3-29`；解密 `aes_decrypt.js:4-21`（仅验证用） |
| DEFLATE | `R/xhs_utils/xhs_pc/js/deflate.js:216-318` |
| 指纹模板 | PC：`rap_fingerprint_template.json`；Creator：`xhs_creator/js/rap_fingerprint_creator.json` + `R/xhs_utils/xhs_creator_util.py:46-60` |

---

## 2. 输入与输出

### 2.1 Rust 侧应对外的函数（对应 JS 的 `buildRapPure`）

```
build_rap_pure(api: &str, data: &str, fingerprint: &[u8]) -> String
```

- `api`：接口路径或完整 URL。空串时 JS 取默认值 `/api/sns/web/v1/homefeed`（`rap.js:112`）。
- `data`：请求体字符串；JS 中非字符串会被 `JSON.stringify(data || {})`（`rap.js:113`）。
- `fingerprint`：未加 mask 的指纹模板原始字节（PC 219 B / Creator 436 B）。
- 返回：base64 字符串（`x-rap-param` 的值）。

`rap.js:111` 的完整形参还有 `fingerprint, mask, xorKey, ts, nonce, mtime, padBytes, bodyEncryTime, returnLayers`，这些是“为逐字节复现而提供的覆盖项”，**命令行入口一个都不传**（`rap_cli.js:25` 只传 `api, data, fingerprint`），因此生产路径上它们全部取随机值。

### 2.2 命令行接口（Python 实际调用的形式）

```
node rap_cli.js <api> [dataJsonString] [appId] [fingerprintHex]        (rap_cli.js:2)
```

| argv | 含义 | 处理 |
|---|---|---|
| `[2]` | api | 必填，缺失时 stderr 写 `usage: rap_cli.js <api> [data] [appId]` 并 `exit 2`（`:13`） |
| `[3]` | 请求体字符串 | 缺省为 `''`（`:10`） |
| `[4]` | appId | **读了但没用**（`:11`，之后无任何引用） |
| `[5]` | 指纹模板 hex | 缺省或空串时读 `rap_fingerprint_template.json` 的 `bodyUnmaskedHex`（`:16-18`） |

stdout 只写 base64 结果，不带换行（`:26`）；异常时 stderr 写 `rap gen failed: <message>` 并 `exit 1`（`:27-29`）；指纹为空时 stderr 写 `rap gen failed: fingerprint is empty` 并 `exit 2`（`:19-22`）。

### 2.3 Python 侧的输入序列化与门禁（`xhs_utils/xhs_pc/params.py:250-281`）

- `body = data if isinstance(data, str) else json.dumps(data or {}, ensure_ascii=False)`（`:263`）。注意非字符串时用的是**非紧凑** `json.dumps`（默认分隔符 `, ` / `: `）；现有调用方传的都是已紧凑化的字符串。
- argv 组装（`:264-270`）：`[node, cli, api, body]`，`app_id` 真值则追加；`fingerprint_hex` 真值时若没有 `app_id` 则先追加一个空串占位，再追加 hex。即 hex 始终落在 `argv[5]`。
- 子进程：`cwd = rap_cli.js 所在目录`，`timeout=30`，`capture_output=True, text=True`（`:272-275`）。
- 输出门禁：`stdout.strip()` 非空且 `startswith('ByQ')` 才返回（`:276-278`）；`OSError`/`TimeoutExpired` 被吞掉；最终统一抛 `RuntimeError('JS x-rap-param 生成失败')`（`:279-281`）。

### 2.4 Python 调用方传入的实参

| 调用方 | api | body | 指纹 |
|---|---|---|---|
| PC 业务（`apis/xhs_pc_apis.py:164-170`） | 原样传入的 `api`（**含查询串**；`_needs_rap` 判定时会去掉 `?` 之后部分再比对白名单，但传给签名的是完整串） | `body or ""` | `auth.profile.rap_fingerprint_hex`，默认空串 → 用内置 PC 模板 |
| Creator 发布（`apis/xhs_creator_apis.py:728-732`） | `post_api = "/web_api/sns/v2/note"`（纯路径） | 紧凑 JSON 字符串 | `load_creator_rap_fingerprint_hex()`：读 Creator 模板并**随机化 Uuid** |

`load_creator_rap_fingerprint_hex`（`xhs_utils/xhs_creator_util.py:46-60`）：读 JSON 的 `bodyUnmaskedHex` → `bytearray`；校验前 6 字节 == `03ea00000010`，否则抛 `RuntimeError('creator rap fingerprint template 03ea Uuid section not found')`；把 `[6:22]` 替换为 16 个 `random.choice('0123456789abcdefghijklmnopqrstuvwxyz')` 的 ASCII；返回 hex。

### 2.5 输出

base64（标准字母表，带 `=` 填充，无换行）字符串。前缀由信封头 3 个固定字节 `07 24 01` 决定：

| nonce 长度 N | 前 8 个字符 | 概率 |
|---|---|---|
| 4 | `ByQBBAAA` | 86/256 |
| 5 | `ByQBBQAA` | 86/256 |
| 6 | `ByQBBgAA` | 84/256 |

（已用独立脚本对 `07 24 01 0N 00 00 00 01` 做 base64 核对。）Python 门禁只检查前 4 个字符 `ByQ`。

---

## 3. 精确规则：链式流程

记号：`F` = 指纹模板字节数（PC 219 / Creator 436）；`N` = nonce 长度 ∈ {4,5,6}。

```
输入 (api, data, fingerprint)
  │
  ├─ 步骤 0  规范化：url 字符串、body 字符串、ts
  ├─ 步骤 1  抽随机数：mask(1B) / xorKey(16B) / nonce(N B)
  ├─ 步骤 2  明文载荷 payload = 16B 头 + (模板 ⊕ mask)        → 16+F 字节 (235 / 452)
  ├─ 步骤 3  gzip(payload)（纯 JS DEFLATE，失败回退 zlib）     → G 字节 = 18 + D
  ├─ 步骤 4  alphabet36 随机填充到 16 的倍数（至少 1、至多 16 字节） → P 字节
  ├─ 步骤 5  与 xorKey 循环异或                                 → P 字节
  ├─ 步骤 6  AES-128-ECB(自定义 S-box, 固定密钥)                → body = P 字节；encR = AES(xorKey) = 16 字节
  ├─ 步骤 7  拼信封 + 计算 chk16                                 → E = 60 + N + P 字节
  └─ 步骤 8  base64(env)                                        → 4·ceil(E/3) 个字符
```

### 步骤 0：规范化（`rap.js:111-122`）

1. `api` 为假值 → `'/api/sns/web/v1/homefeed'`。
2. `data` 非字符串 → `JSON.stringify(data || {})`。
3. `ts = ts || Date.now()`：**毫秒**时间戳。生产路径每次调用重新取当前时间。
4. `url` 的取法：
   - 匹配 `/^https?:\/\//` → 原样；
   - 以 `//` 开头 → 原样；
   - 否则 → `'//edith.xiaohongshu.com' + api`（**协议相对形式**，主机名写死）。

> ⚠️ 未确认：`rap.js:116-118` 的注释声称“浏览器对发布接口用完整 https URL 求哈希”，但 Creator 调用方传的是纯路径 `/web_api/sns/v2/note`，实际参与哈希的是 `//edith.xiaohongshu.com/web_api/sns/v2/note`。代码行为与注释不一致；服务端是否严格校验 RequestHash 无法从仓库判断。

### 步骤 1：随机数（`rap.js:124-139`）

`ALPHABET36 = '0123456789abcdefghijklmnopqrstuvwxyz'`（`rap.js:23`）。三者的取法都是“先取密码学随机字节，再 `b % 36` 映射到字母表”，因此**取值只会是 `0x30-0x39` 或 `0x61-0x7A`**，且带有轻微的取模偏置（256 mod 36 = 4，`0/1/2/3` 概率 8/256，其余 7/256）：

| 量 | 规则 | 字节数 |
|---|---|---|
| `mask` | `ALPHABET36.charCodeAt(randomBytes(1)[0] % 36)`（`:125`） | 1 |
| `xorKey` | 16 个独立字节各做同样映射（`randomAscii(16)`，`:58-63`, `:128`） | 16 |
| `nonce` | 先定长 `N = 4 + floor(randomBytes(1)[0] / 86)`，再 `randomAscii(N)`（`:137-138`） | N ∈ {4,5,6} |

模板 JSON 里的 `"mask": "0x38"` 字段**没有被任何代码读取**（`rap_cli.js:17-18` 只取 `bodyUnmaskedHex`）；mask 每次都是新随机值。

### 步骤 2：明文载荷 payload（`rap.js:68-106`）

长度 `16 + F`。布局：

| 偏移 | 长度 | 内容 |
|---|---|---|
| 0..1 | 2 | 固定 `03 e8` |
| 2..9 | 8 | `ts` 的 **8 字节大端**（`tsHi = floor(ts / 2^32)`、`tsLo = ts >>> 0`，各 4 字节大端） |
| 10..11 | 2 | 固定 `03 e9` |
| 12..15 | 4 | `xorKeyVerify = XXH32([mask], seed=0)`，大端 |
| 16..16+F | F | `fingerprint[i] ^ mask`（逐字节与同一个 mask 异或，`:104`） |

写 mask 之前，先在模板里定位 **RequestHash 槽位**并覆写（`:92-102`）：

- 从 `i = 0` 到 `F - 6`（不含上界，循环条件 `i < F - 5`）顺序扫描，找到**第一处** `03 eb`，槽位 = 其后 4 字节；
- 覆写为 `XXH32(utf8(url + body), seed=0)` 大端 4 字节。`url + body` 直接拼接，**无分隔符**；`Buffer.from(string)` 即 UTF-8 编码；
- 找不到 `03 eb` 时静默跳过（不报错）。

两份模板里 `03 eb` 都只出现在偏移 22（已核对），所以槽位固定在模板 `[24..27]`、载荷 `[40..43]`。

**XXH32**（`rap.js:26-55`）：标准 xxHash32 算法，种子 0。已用独立实现核对：公共测试向量 `""→02cc5d05`、`"a"→550d7456`、`"abc"→32d153ff` 均吻合，且按 JS 控制流转写的版本与标准写法在 3000 组随机输入上零差异。Rust 可直接用 `twox-hash`/`xxhash-rust` 的 xxh32(seed=0)。细节：输入按小端读 32 位字；`len ≥ 16` 走四累加器路径，否则 `h = seed + P5`；随后 `h += len`，处理剩余 4 字节块与单字节尾，最后做雪崩。常量 `P1=9E3779B1 P2=85EBCA77 P3=C2B2AE3D P4=27D4EB2F P5=165667B1`。

**步骤 2 输出**：`Uint8Array`，PC 235 字节 / Creator 452 字节。

#### 指纹模板的字节布局（推断，⚠️ 见下）

两份模板的 TLV 结构可被同一套规则无歧义地从偏移 0 走到末尾（已核对：PC 终点 219、Creator 终点 436）。**每个标签的值宽度在仓库里没有任何定义**，下表是我按两份样本反推出来的，属于“推断”：

- 顶层标签 2 字节：`03 ea`（后接 u32 大端长度 + 载荷）、`03 eb`（后接固定 4 字节）。
- 其余标签形如 `04 xx`，值宽度按标签分四类：1 字节（值恒为 `00`）、u32 大端、u64 大端、`u32 大端长度 + 载荷`。

PC 模板（219 B，来源 `rap_fingerprint_template.json:7`，键 `bodyUnmaskedHex`）：

| 偏移 | 标签 | 值 | 说明 |
|---|---|---|---|
| 0 | `03 ea` | `00 00 00 10` + 16 字节 | Uuid：16 个 alphabet36 字符，PC 模板中是**固定值**（样本 `4l2k2jjg6himdr6b`） |
| 22 | `03 eb` | 4 字节 | **RequestHash 槽**（样本值 `b0 03 7b bb`，每次覆写） |
| 28..87 | `04 1b`…`04 2d` | `00` | 20 条 1 字节记录，标签依次为 `1b 1c 1d 1e 1f 20 21 22 23 24 25 26 27 28 29 2e 2a 2b 2c 2d` |
| 88 | `04 4c` | u32 = 0 | |
| 94..102 | `04 2f` `04 30` `04 31` | `00` | |
| 103 | `04 36` | 长度 0 | |
| 109 | `04 3a` | u32 = 0 | |
| 115 | `04 3c` | 长度 0 | |
| 121 | `04 40` | u32 = 0 | |
| 127 | `04 42` | u32 = 0 | |
| 133 | `04 49` | 长度 18 + 18 字节 | |
| 157 | `04 44` | u32 = 2560 | |
| 163 | `04 46` | u32 = 1271 | |
| 169 | `04 47` | u64 | 量级为 epoch 毫秒 |
| 179 | `04 45` | u32 = 0 | |
| 185 | `04 48` | `00` | |
| 188 | `04 43` | 8 字节 | |
| 198 | `04 84` | `00` | |
| 201 | `04 85` | u32 = 0 | |
| 207..218 | `04 80` `04 81` `04 82` `04 83` | `00` | |

Creator 模板（436 B，来源 `xhs_creator/js/rap_fingerprint_creator.json:5`）：前 103 字节与 PC 同构（Uuid 槽 `[6..21]` 每次随机、RequestHash 槽 `[24..27]` 每次覆写），之后多出 `04 33`(u32 691)、`04 34`(u32 1225)、`04 35`(u64 毫秒)、`04 36`(长度 42 的载荷)、`04 3b`(u64 毫秒)，以及 **`04 3c`（长度 164）的键盘遥测段**：载荷为 `00 00 00` 后接若干条 `[名长][ASCII 键名][00][t][01/00]` 记录（键名如 `KeyP`/`KeyI`/`Minus`/`Space`，成对出现，`01` 在前 `00` 在后，`t` 递增），最后一条 `Space` 记录只有 `[05]"Space"`、没有尾随 3 字节；长度前缀 164 与实际字节数一致（195 + 164 = 359，恰为下一条 `04 40` 的偏移）。随后是 `04 40`/`04 42`/`04 49`(长度 0)/`04 44`(u32 1278)/`04 46`(u32 1270)/`04 47`(u64)/`04 45`/`04 48`/`04 43`(8B)/`04 7f`/`04 80`…`04 84`。

> ⚠️ 未确认：(a) 各标签的语义与宽度只是从两份样本反推，没有协议文档；(b) Creator 键盘段最后一条 `Space` 记录缺尾部是其格式本就如此还是采集时如此，无法判断。**对重写没有影响**：实现把模板当不透明字节，只改写上面两个（Creator 三个）槽位。Rust 侧请直接从上述两个 JSON 文件的 `bodyUnmaskedHex` 键取原始字节作为常量，不要从本表转抄。

### 步骤 3：gzip（`rap_crypto.js:38-53`，`deflate.js:304-318`）

输入步骤 2 的载荷，输出 **gzip 封装**（RFC 1952），`G = 10 + D + 8`，其中 `D` 为 DEFLATE 流长度（数据相关）：

| 偏移 | 长度 | 值 |
|---|---|---|
| 0 | 2 | `1f 8b` |
| 2 | 1 | `08`（CM = deflate） |
| 3 | 1 | `00`（FLG） |
| 4 | 4 | MTIME，**小端**；生产路径 `mtime = opts.mtime || 0` → 恒为 0 |
| 8 | 1 | XFL = `00` |
| 9 | 1 | OS = `03` |
| 10 | D | DEFLATE 流（见 3.3） |
| 10+D | 4 | CRC-32(载荷)，小端 |
| 14+D | 4 | 载荷长度 mod 2^32，小端 |

CRC-32 调用的是 `zlib.crc32`（`deflate.js:314`），即标准 CRC-32（多项式 `EDB88320`，反射，初值/终值取反）。

**回退分支**（`rap_crypto.js:40-53`）：`encodeGzip` 抛出**任何异常**时，改用 `zlib.deflateRawSync(payload, { level: 9 })` 得到裸 deflate 流，再手工套同样的 gzip 头尾（MTIME 同上、XFL=00、OS=03、CRC32、ISIZE）。

> ⚠️ 未确认：回退分支的实际触发条件。注释（`rap_crypto.js:41-43`）称“大 payload（如 Creator 452B 指纹）会让自研 Huffman 树深超过 15 触发 overflow”。但静态推演：`buildHuffmanLengths` 在 2026-07-25 移植了 pako 的溢出修正（`deflate.js:90-123`），溢出分支中 `bl_count` 总数守恒，`leaves[h++]` 不应越界；而且字面量树要出现深度 16 需要约 4180 个以上词元（Huffman 深度的 Fibonacci 下界：深度 d 至少需要总频次 F(d+3) − 1），452 字节载荷不可能达到；更可能超限的是码长树（上限 7 位，深度 8 需要 ≥ 88 个 RLE 符号）。因此“是否回退、何时回退”在不执行代码的前提下无法确定。重写建议：忠实实现纯 JS 路径；若要和参考实现逐字节一致，必须实现同样的“任何异常即回退”规则并自行实测 Creator 模板；若只关心服务端可接受，注释声称服务端“只做 AES-ECB + XOR + gunzip 校验，不逐字节比对 deflate”（同样 ⚠️ 未确认）。

#### 3.3 纯 JS DEFLATE 的精确算法（`deflate.js`）

这是**非 zlib 兼容的自研编码器**，要逐字节一致必须照抄以下规则。三张查找表 `LEN_BASE/LEN_EXTRA/DIST_BASE/DIST_EXTRA` 与 `CLC_ORDER`（`deflate.js:5-9`）是 RFC 1951 的标准表；自定义之处在于：LZ77 匹配参数、Huffman 构树与同频排序、码长 RLE、以及 lit/dist 码长合并后再 RLE。没有“压缩级别”的概念。

**(a) LZ77 分词**（`lz77Tokenize`，`:29-55`；参数 `maxMatchLen=5, minMatchLen=3, windowSize=128`）

```
pos = 0
while pos < n:
    best_len = 0; best_dist = 0
    search_start = max(0, pos - 128)
    for back in (pos-1, pos-2, …, search_start):        # 由近及远
        dist = pos - back
        max_len = min(5, n - pos)
        len = 0
        while len < max_len and input[back+len] == input[pos+len]: len += 1   # 允许重叠匹配
        if len >= 3 and len > best_len:                  # 严格大于：并列时取更近的距离
            best_len = len; best_dist = dist
            if len == max_len: break                     # 已达上限即停止
    if best_len >= 3: emit Match(best_len, best_dist); pos += best_len
    else:              emit Literal(input[pos]);        pos += 1
emit End
```

**(b) 频率**（`:219-231`）：`litFreq[286]`（先置 `litFreq[256] = 1`），`distFreq[30]`。字面量 `litFreq[v]++`；匹配按 `lenToCode(len)`（标准长度码 `257 + i`）与 `distToCode(dist)`（标准距离码）各 `++`。本实现最大长度 5、最大距离 128，所以只会用到长度码 257/258/259 与距离码 0..13。

**(c) Huffman 码长**（`buildHuffmanLengths(freqs, maxBits)`，`:58-124`；字面量/距离树 `maxBits=15`，码长树 `maxBits=7`）

1. 节点 = 所有 `freq > 0` 的符号，按符号升序排列，记录 `{freq, sym}`。无节点 → 全 0；恰 1 个节点 → 该符号码长 1。
2. 按 `freq` 升序稳定排序（同频保持符号升序）。
3. 反复：取出堆首两个 `a`、`b`（最小频，同频先入先出），父节点 `freq = a.freq + b.freq`，**插入到第一个满足 `heap[idx].freq > parent.freq` 的位置之前**（即排在所有频次 ≤ 它的节点之后）。
4. 叶子深度即码长。
5. 若存在码长 `> maxBits`：`overflow` = 超限叶子数；进入 pako `gen_bitlen` 式修正：`bl_count[l]` = 各码长计数（超限的计入 `maxBits`）；循环 `bits = maxBits-1; while bl_count[bits]==0: bits--`，然后 `bl_count[bits]--`、`bl_count[bits+1] += 2`、`bl_count[maxBits]--`、`overflow -= 2`，直到 `overflow <= 0`；再把叶子按 `(freq 升序, 原深度升序, 符号升序)` 排序，从 `bits = maxBits` 往下，依次把前 `bl_count[bits]` 个叶子赋成该码长。
   - ⚠️ `while bl_count[bits]==0` 没有下界保护；若 `bl_count[1..maxBits-1]` 全 0 会写到索引 -1。实际输入不会触发（需要全部叶子深度 ≥ maxBits，即 ≥ 128 个符号），但逐字复现时需知晓。

**(d) 规范 Huffman 码字**（`buildCanonical`，`:127-145`）：RFC 1951 标准做法（`bl_count` → `next_code` 递推）。

**(e) HLIT / HDIST / HCLEN**（`:238-260`）：`HLIT = (大于 256 且码长非 0 的最大符号, 否则 256) - 256`；`HDIST = (大于 0 且码长非 0 的最大符号，否则 0)`；码长树按 `CLC_ORDER` 从下标 18 向下找到第一个非 0 的下标 `i ≥ 4`，`HCLEN = i - 3`，找不到则 0。

**(f) 码长序列的 RLE**（`rleCodeLens`，`:176-214`）：对 `litLens[0 .. HLIT+257)` 与 `distLens[0 .. HDIST+1)` **拼接后**的数组按“连续相同值”分段处理（因此一段可以跨越 lit/dist 边界）：

- 值为 0 的段：只要剩余 ≥ 11 就发符号 18（额外 7 位，值 `min(剩余,138) - 11`）；然后只要剩余 ≥ 3 就发符号 17（额外 3 位，值 `min(剩余,10) - 3`）；剩余 1..2 个直接发字面量 0。
- 值非 0 的段：先发一次字面量 `cur`；然后只要剩余 ≥ 3 就发符号 16（额外 2 位，值 `min(剩余,6) - 3`）；剩余 1..2 个再发字面量 `cur`。
- 注意两处与 zlib 不同：18 的切分是朴素的 `min(剩余,138)`；码长 16 的语义是“重复**上一个发出的码长**”，在本实现里上一个一定是 `cur`，所以等价于重复 `cur`。

**(g) 比特写入**（`BitWriter`，`:147-173`）：LSB-first。`writeBits(val, n)` 把 `n` 位从低位起依次放入当前字节；`writeCode(code, len)` 先把码字**按位反转**再写（即 Huffman 码从其最高位开始发出——RFC 1951 的规定）；`flush` 不足 8 位补 0。

**(h) 输出顺序**（`encodeDeflate`，`:268-300`）

1. `BFINAL = 1`（1 位）
2. `BTYPE = 2`（2 位，动态 Huffman）
3. `HLIT`（5 位）、`HDIST`（5 位）、`HCLEN`（4 位）
4. 按 `CLC_ORDER[0 .. HCLEN+4)` 依次写 `clenLens[...]`（各 3 位）
5. 依次写 (f) 的 RLE 符号：码长树的 Huffman 码字 + 对应额外位（16→2 位，17→3 位，18→7 位）
6. 依次写词元：字面量 → 其 lit 码字；匹配 → 长度码字 + 长度额外位（`LEN_EXTRA`）+ 距离码字 + 距离额外位（`DIST_EXTRA`）；`End` → 符号 256 的码字
7. flush

**步骤 3 输出**：gzip 字节串，`G = 18 + D`。

### 步骤 4：alphabet36 随机填充（`alpha36Pad`，`rap_crypto.js:24-30`）

- `n = 16 - (G mod 16)`，恒在 1..16（`n === 0 ? 16 : n` 分支不可达）。**即使 G 已是 16 的倍数也补满 16 字节。**
- 填充字节：`crypto.randomBytes(n)` 每字节 `ALPHABET36.charCodeAt(b % 36)`，即 ASCII `0-9a-z`。
- 结果 `padded = gzip || pad`，长度 `P = 16 · (floor(G/16) + 1)`。
- 若调用方显式传了 `padBytes`（生产路径不传），则**原样追加** `Buffer.from(padBytes)` 且不再补齐——调用方自己负责对齐。

**步骤 4 输出**：`P` 字节，16 的倍数。

### 步骤 5：XOR 层（`rap_crypto.js:58`）

`xored[i] = padded[i] ^ xorKey[i mod 16]`。`xorKey` 即步骤 1 的 16 个 alphabet36 ASCII 字节（不是独立随机字节，也不是密钥派生）。

### 步骤 6：AES-128-ECB（`rap_crypto.js:20`, `:59-60`；`aes_encrypt.js`）

- **分组密码**：标准 AES-128 轮函数与密钥扩展（10 轮、标准 Rcon `01 02 04 08 10 20 40 80 1b 36`、标准 MixColumns/ShiftRows、GF(2^8) 模数 `0x1b`）。**唯一替换点是 S-box**：SubBytes 与密钥扩展里的 SubWord 都用自定义表。
- **S-box 来源**：自定义表，内联在 `R/xhs_utils/xhs_pc/js/rap_crypto.js:16`，是 `const SBOX = [ …256 个十进制数… ]`，前 8 项为 `122,1,88,224,80,78,2,121`。没有生成算法，就是查表；Rust 侧请从该行提取 256 个数作为常量（已核对它是 0..255 的双射）。逆表由 `aes_decrypt.js:5` 现场求逆（仅解密验证用）。
- **固定密钥**：`AES_KEY = 'kqI1DTcwKX90ZtAy'` 的 16 个 ASCII 字节（`rap_crypto.js:17`）。
- **ECB**：无 IV，逐块独立加密。参考实现对每个块都重新做一次密钥扩展（结果相同，只是慢）。
- **两处输出**：
  - `body = AES-ECB(xored)`，长度 `P`；
  - `encR = AES-ECB(xorKey)`，恰好 16 字节（`xorKey` 正好一个块）。

**步骤 6 输出**：`body`（`P` 字节）+ `encR`（16 字节）。

> 解密方向（`rap_crypto.js:65-71`，`aes_decrypt.js`）：逆 S-box + 标准 InvShiftRows/InvMixColumns，用 `encR` 解出 `xorKey`，再解 `body`、异或、从尾部逐字节尝试 `gunzip` 定位 gzip 结束。仅供验证，生成链不使用。

### 步骤 7：信封（`rap.js:149-166`）

长度 `E = 60 + N + P`。全部多字节整数均为**大端**：

| 偏移 | 长度 | 字段 | 值 |
|---|---|---|---|
| 0 | 4 | 魔数 | `07 24 01 <N>` |
| 4 | 4 | protocolCryptVersion | `00 00 00 01` |
| 8 | 4 | keyLength | `00 00 00 14`（20 = encR 16 + encRlen 4） |
| 12 | 4 | payloadLen | `P + 4` |
| 16 | 4 | chk16 | `XXH32(env[36 .. E], seed=0)`，**在其余字节全部写完后才计算并回填**（`:165-166`） |
| 20 | 4 | Version | `00 00 28 3d`（= 10301，与 `reference_profile.json:251` 的 `fingerprintVersion` 相同；代码里是硬编码，不读 JSON） |
| 24 | 4 | bodyEncryTime | `encryptTimeMs`，见下 |
| 28 | 8 | 保留 | 全 0（`Buffer.alloc` 清零后不再写） |
| 36 | N | nonce | 步骤 1 的 nonce 原始字节 |
| 36+N | 16 | encR | 步骤 6 的 `encR` |
| 52+N | 4 | encRlen | `00 00 00 10` |
| 56+N | P | body | 步骤 6 的 `body` |
| 56+N+P | 4 | trailing | `G`（**未填充的 gzip 长度**，不是 `P`） |

`encryptTimeMs = bodyEncryTime != null ? bodyEncryTime : max(1, Date.now() - encryptStart)`（`:147`），其中 `encryptStart` 在调用 `encryptPayload` 之前取（`:145`）。**生产路径上这是非确定性的**（通常是 1 到几毫秒）。Rust 侧要逐字节复现某一次输出时必须把它当作显式输入。

**`ByQB` 前缀的来历**：base64 的前 3 个字节 `07 24 01` 恒定 → 前 4 个字符恒为 `ByQB`；第 4 个字节是 `N`（4/5/6），与随后的 `00 00` 一起决定第 5..8 个字符（`BAAA`/`BQAA`/`BgAA`）。⚠️ 未确认：`07 24` 的语义在仓库中没有说明（注释只称其为信封头）。

### 步骤 8：base64（`rap.js:168`）

`Buffer.toString('base64')`：标准字母表、带 `=` 填充、无换行，长度 `4 · ceil(E / 3)`。

---

## 4. 边界与异常

| 条件 | 行为 | 来源 |
|---|---|---|
| CLI 缺 `api` | stderr `usage: rap_cli.js <api> [data] [appId]`，exit 2 | `rap_cli.js:13` |
| 指纹 hex 解码后长度为 0 | stderr `rap gen failed: fingerprint is empty`，exit 2 | `rap_cli.js:19-22` |
| `buildRapPure` 抛异常 | stderr `rap gen failed: <message>`，exit 1 | `rap_cli.js:27-29` |
| 模板里没有 `03 eb` | 不写 RequestHash，正常继续 | `rap.js:96` |
| 模板里有多处 `03 eb` | 只改第一处 | `rap.js:93-95` |
| 指纹长度不是 219/436 | 没有长度校验，任意长度都会被处理 | `rap.js:75` |
| `encodeGzip` 抛异常 | 回退 zlib level 9 | `rap_crypto.js:40-53` |
| `writeUInt32BE` 的值超出 u32 | Node 抛 `ERR_OUT_OF_RANGE`（`encryptTimeMs` 超大、`P+4` 超 2^32 时）；生产路径不会触发 | Node 语义 |
| Python：子进程失败/超时/输出不以 `ByQ` 开头 | `RuntimeError('JS x-rap-param 生成失败')` | `params.py:276-281` |
| Python：Creator 模板前 6 字节不符 | `RuntimeError('creator rap fingerprint template 03ea Uuid section not found')` | `xhs_creator_util.py:57-58` |
| 运行环境 | `zlib.crc32` 需要 Node ≥ 20.15 / 22.2；参考 `Dockerfile` 装 Node 20.x | `deflate.js:314`、`R/Dockerfile:12-14` |

---

## 5. 重写注意

1. **随机量有 5 处**：`ts`、`mask`、`xorKey`(16)、`nonce`(4–6)、填充(1–16)、`encryptTimeMs`。前四者都来自 alphabet36 映射（取值域是 ASCII `0-9a-z`，不是任意字节）。`xorKeyVerify = XXH32([mask])` 让服务端能反推 mask，所以 mask 与 body 的异或必须用同一个字节。
2. **两层 XOR 不要混淆**：载荷层的单字节 `mask`（在 gzip **之前**），密文层的 16 字节 `xorKey`（在 gzip **之后**、AES **之前**）。
3. **填充不是 PKCS#7**，是随机 alphabet36，且**总是**至少 1 字节。
4. `trailing` 写的是未填充的 gzip 长度 `G`；`payloadLen` 写的是填充后长度 `P + 4`。
5. `chk16` 覆盖 `env[36:]`（nonce + encR + encRlen + body + trailing），不含前 36 字节头。
6. 自定义 S-box 同时用于 SubBytes 和密钥扩展。Rust 的 `aes` crate 走固定 T 表/AES-NI，**不能**换 S-box，需要手写一轮一表的软件实现（10 轮、逐块 16 字节）。
7. XXH32 是标准算法，直接用现成 crate，种子 0。
8. `RequestHash` 的输入是 `url + body` 的 UTF-8，`url` 是协议相对形式 `//edith.xiaohongshu.com` + api（含查询串）。
9. 若要复刻纯 JS DEFLATE：注意 (a) 匹配窗口 128、最大长度 5；(b) Huffman 建堆时同频“先入先出”、父节点排在同频节点之后；(c) 码长 RLE 合并了 lit/dist 两段；(d) 符号 18 的切分是朴素贪心。这些都与 zlib/pako 不同，**不能**用 `flate2` 代替。
10. PC 与 Creator 走同一个 `rap_cli.js`，差别只在指纹模板（219 vs 436 字节）和 Creator 每次随机化 Uuid。

---

## 6. 来源索引

| 主题 | 文件:行 |
|---|---|
| 常量 `ALPHABET36`、XXH32、`randomAscii` | `R/xhs_utils/xhs_pc/js/rap.js:23`, `:26-55`, `:58-63` |
| `buildPayload`（16B 头 + 模板覆写 + mask） | `rap.js:68-106` |
| `buildRapPure`（url 规则、随机数、信封、base64） | `rap.js:111-171` |
| 命令行入口 | `rap_cli.js:1-30` |
| S-box / AES 密钥 / alphabet36 填充 / pkcs7（未用） | `rap_crypto.js:16`, `:17`, `:24-30`, `:32` |
| `encryptPayload`（gzip → 填充 → XOR → AES；回退） | `rap_crypto.js:36-62` |
| `decryptBody`（验证用） | `rap_crypto.js:65-71` |
| AES 单块加密 / 密钥扩展 | `aes_encrypt.js:3-29` |
| AES 单块解密 / 逆 S-box | `aes_decrypt.js:4-21` |
| DEFLATE 表与分词 | `deflate.js:5-9`, `:29-55` |
| Huffman 码长 / 规范码字 / 比特写入 / RLE | `deflate.js:58-124`, `:127-145`, `:147-173`, `:176-214` |
| `encodeDeflate` / `encodeGzip` | `deflate.js:216-301`, `:304-318` |
| PC 指纹模板 | `R/xhs_utils/xhs_pc/js/rap_fingerprint_template.json:1-7` |
| Creator 指纹模板 | `R/xhs_utils/xhs_creator/js/rap_fingerprint_creator.json:1-6` |
| `fingerprintVersion: 10301` | `R/xhs_utils/xhs_pc/js/reference_profile.json:250-253` |
| Python 适配 `generate_x_rap_param` | `R/xhs_utils/xhs_pc/params.py:248-281` |
| RAP 相关请求头顺序表 | `params.py:93-111`（`PC_RAP_POST_HEADER_ORDER` 等） |
| Creator Uuid 随机化 | `R/xhs_utils/xhs_creator_util.py:42-60` |
| PC 调用点 / 白名单 | `R/apis/xhs_pc_apis.py:54-62`, `:105-112`, `:164-172` |
| Creator 调用点 | `R/apis/xhs_creator_apis.py:716-732` |
| 依赖与运行时 | `R/package.json:6-8`；`R/Dockerfile:12-14` |
