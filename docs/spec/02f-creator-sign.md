# 02f Creator（创作者平台）签名

> 参考实现：`Spider_XHS` @ `7b5a8f3`，目录前缀 `R = /Users/kabishou11/媒体运营/_ref/Spider_XHS/`。
> 行号以该提交为准。「已确认」= 直接读代码/数据得出；「⚠️ 未确认」= 需执行代码、访问服务端或参考实现没有交代。
> 本文没有执行参考仓库的任何代码。涉及的第三方库 `crypto-js@4.2.0`（MIT）语义，是用 curl 下载其**公开发布**的源码只读核对的，文件在 `/tmp/xhs_spec_check/cj_*.js`。

## 0. 与任务假设不符之处（先读）

| 任务假设 | 参考实现的事实 | 来源 |
|---|---|---|
| profileData 用 **AES-128-CBC**，有密钥/IV | **单 DES、ECB、无 IV**。密钥是 8 字节 ASCII `zbp30y86`；填充是 crypto-js 的 `ZeroPadding`；明文是“字段 JSON → UTF-8 → base64 字符串”的 Latin-1 字节 | `R/xhs_utils/xhs_creator/js/profile.js:6`, `:71-83` |
| 上传授权的 HMAC 密钥来自某处配置 | 密钥是**字面量字符串 `"null"`**；第一轮 HMAC 的 hex 结果再作为第二轮 HMAC 的密钥（按 UTF-8 字符串用，不做 hex 解码） | `R/xhs_utils/xhs_creator/js/xhs_creator_signature.js:3-18` |
| Creator 的 `authorization` 头携带令牌 | 模板里写入的是**空字符串**，仓库内没有任何位置再给它赋值 | `R/xhs_utils/xhs_creator/params.py:186-187`；全仓库 grep 仅命中顺序表 |

---

## 1. 概述

Creator 平台（`creator.xiaohongshu.com`）的签名族与 PC 共用同一套核心算法（`xhs_utils/xhs_core/js/{sign.js,mns.js,xs_common.js,b1.js}`），差别全在**输入材料**与**请求头/请求体形态**。本文覆盖：

1. 请求头顺序表与请求头模板值；
2. `X-s` / `X-t` / `X-S-Common` 的 Creator 输入与信封；
3. `profileData`（webprofile 指纹）的构造；
4. 上传授权头 `q-sign-algorithm=sha1`（ROS 对象存储 PUT）；
5. `urlSing`（文件加密查询参数 `sign`）；
6. 与 PC 签名的逐项差异。

`x-rap-param`（发布接口）见 `02d-rap.md`；`websectiga` / `_dsf` 见 `02e-websectiga-dsf.md`。

**调用关系（已确认）**

| 层 | 位置 |
|---|---|
| 业务入口 | `R/apis/xhs_creator_apis.py`（`XHS_Creator_Apis._request_params` `:171-232`；`get_fileIds` `:343-448`；`upload_media` `:454-518`；`encryption` `:556-582`；`post_note` `:587-757`） |
| 请求参数组装 | `R/xhs_utils/xhs_creator/params.py:211-330`（`generate_request_params` → `generate_profile_request_params`） |
| 签名状态 | `R/xhs_utils/xhs_creator/state.py`（`CreatorDeviceProfile`、`CreatorSessionState`、`CreatorB1RuntimeState`） |
| Node 适配 | `R/xhs_utils/xhs_creator/runtime.py`（`run_signer` `:68-158`、`generate_profile_data` `:161-181`） |
| 核心算法 | `R/xhs_utils/xhs_core/js/sign.js:106-210`、`mns.js:144-245`、`xs_common.js:44-76` |
| profileData | `R/xhs_utils/xhs_creator/js/profile.js`、`reference_profile.json` |
| 上传授权 / urlSing | `R/xhs_utils/xhs_creator/js/xhs_creator_signature.js`、`xhs_creator_sign.js`；Python 侧 `R/xhs_utils/xhs_creator_util.py:39-40`, `:94-115` |
| 固化材料 | `R/xhs_utils/xhs_creator/js/reference_profile.json` |

---

## 2. 输入与输出

### 2.1 固化的发布材料（`reference_profile.json:4-14`）

| 键 | 值 |
|---|---|
| `release.appId` | `ugc` |
| `release.platform` | `Windows` |
| `release.signVersion` | `4.3.6` |
| `release.b1SdkVersion` | `3.5.6` |
| `release.webProfileSdkVersion` | `4.3.6` |
| `release.webBuild` | `1.26.0` |
| `release.userAgent` | `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36` |
| `release.secChUa` | `"Google Chrome";v="155", "Chromium";v="155", "Not(A:Brand";v="24"` |

常量（`xhs_utils/xhs_creator/params.py:22-33`）：`CREATOR_SEC_CH_UA`、`CREATOR_CURRENT_BROWSER_UA` 同上；`CREATOR_ACCEPT_LANGUAGE = 'zh-CN,zh;q=0.9'`。传输层 `CREATOR_IMPERSONATE = 'chrome150'`、`CREATOR_ACCEPT_ENCODING = 'gzip, deflate, br, zstd'`、`CREATOR_HTTP_VERSION = 'v2tls'`（`xhs_utils/xhs_creator/http.py:13-15`）。

### 2.2 对外函数

```
generate_request_params(auth, api, data='', method='POST', *,
    tier=None, b1_profile=None, mns_profile=None,
    origin='https://creator.xiaohongshu.com', referer='https://creator.xiaohongshu.com/',
    sec_fetch_site='same-site', include_client_hints=True, include_trace_headers=True,
    include_authorization=True, include_origin=None,
    b1_value=None, dsl_pair_value=None) -> (headers: dict, cookies: dict, body: str)
```

- `method` **不参与签名**（`params.py:230-234`），只影响请求头模板（是否带 `origin`/`content-type`）与顺序表选择。
- 返回的 `headers` 是无序（插入序）字典，线序由 `ordered_wire_headers` 施加（见 3.1）。

### 2.3 传给 Node 签名器的 payload（`xhs_creator/runtime.py:105-126`）

```
{ api, data, cookie, b1, dslPair, tier,
  now, version, loadts, seq, envConst, envFpTail, deviceTag, b1b1, signCount,
  webBuild, signVersion, appId, platform, dsProgram, [xt], [dsfProgram] }
```

写入临时文件（紧凑 JSON），以 `node sign.js @<file>` 调用，`cwd = xhs_core/js`，超时 30 s，解码 `errors='replace'`（`:128-138`）。

### 2.4 输出

- `x-s`：`XYS_` + 自定义 base64；`x-t`：13 位毫秒字符串；`x-s-common`：自定义 base64。
- `profileData`：小写 hex。
- 上传：`authorization` 头字符串；`urlSing`：32 位小写 hex。

---

## 3. 精确规则

### 3.1 请求头顺序表（逐张、逐字）

全部定义在 `R/xhs_utils/xhs_creator/params.py`，元素顺序即线上顺序。`ordered_wire_headers`（`R/xhs_utils/xhs_core/http.py:34-83`）的规则：键统一小写；丢弃 `authority`；`accept-encoding` 缺省补入；`cookie` 由 Cookie 映射拼成 `k=v; k=v` 放在表中 `cookie` 的位置（无 Cookie 则删掉该键）；表中存在但请求里没有的键（且不在 `optional`）或请求里多出的键 → `RuntimeError('wire header contract drifted: missing=[…], unexpected=[…]')`。

| 表名 | 行 | 顺序 |
|---|---|---|
| `CREATOR_NAVIGATION_HEADER_ORDER` | `:34-39` | `upgrade-insecure-requests, user-agent, sec-ch-ua, sec-ch-ua-mobile, sec-ch-ua-platform, accept, accept-encoding, accept-language, cookie, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site, sec-fetch-user`（`cookie` 为 optional，`:100-106`） |
| `CREATOR_HONEYPOT_HEADER_ORDER` | `:40-44` | `referer, user-agent, accept, content-type, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `CREATOR_REDCAPTCHA_HEADER_ORDER` | `:45-50` | `referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `CREATOR_SECURITY_HEADER_ORDER` | `:51-56` | `authorization, referer, x-t, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `CREATOR_SIGNED_GET_HEADER_ORDER` | `:57-62` | `authorization, referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `CREATOR_SIGNED_POST_HEADER_ORDER` | `:63-68` | `authorization, referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `CREATOR_CAS_GET_HEADER_ORDER` | `:69-74` | `authorization, referer, x-t, x-s-common, user-agent, accept, x-ratelimit-meta, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `CREATOR_CAS_POST_HEADER_ORDER` | `:75-80` | `authorization, referer, x-t, x-s-common, user-agent, accept, x-ratelimit-meta, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `CREATOR_CAS_GET_NO_RATE_HEADER_ORDER` | `:81-85` | `authorization, referer, x-t, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `CREATOR_CAS_POST_NO_RATE_HEADER_ORDER` | `:86-91` | `authorization, referer, x-t, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `CREATOR_LOGIN_USER_INFO_HEADER_ORDER` | `:92-97` | `authorization, referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `CREATOR_NOTE_MANAGER_HEADER_ORDER` | `R/apis/xhs_creator_apis.py:62-79` | `authorization, referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `CREATOR_NOTE_MANAGER_USER_INFO_HEADER_ORDER` | `apis/xhs_creator_apis.py:80-99` | 同上，但在 `accept-language` 之后多 `cache-control, pragma` |

**选表规则**

- `build_creator_business_headers(headers, cookies, method)`（`params.py:131-146`）：含 `x-rap-param` → `RuntimeError('Creator RAP Header order is not verified by this builder')`；否则 GET 用 `CREATOR_SIGNED_GET_*`、其他用 `CREATOR_SIGNED_POST_*`。
- `build_creator_login_headers(headers, cookies, kind='security')`（`:109-128`）：`honeypot` / `redcaptcha` / `get` / `cas-get` / `cas-post` / `cas-get-no-rate` / `cas-post-no-rate` / `login-user-info`，其余一律 `security`。
- 笔记管理页两条 GET 走 `_creator_note_manager_headers`（`apis/xhs_creator_apis.py:119-131`），并强制 `accept-encoding = CREATOR_ACCEPT_ENCODING`。
- 业务请求一律 `include_client_hints=False`、`b1_profile='login'`（`apis/xhs_creator_apis.py:189-204`）；登录链的 `_signed` 同样不带客户端提示，并把 `accept-language` 覆盖为 `zh-CN,zh;q=0.9`（`apis/xhs_creator_login_apis.py:184-227`）。

**发布接口（`post_note`）的线序 ⚠️**：调用 `_request_params(..., order_wire_headers=False)` 跳过排序（`apis/xhs_creator_apis.py:716-723`），之后 `x-rap-param` 被追加到字典末尾（`:728-732`）。因此实际线序 = 下文 3.2 模板的插入序 + `x-rap-param` + 传输层追加的 `cookie`、`accept-encoding`（`xhs_core/http.py:128-134`）。参考实现自己也声明这条顺序“未经验证”。

### 3.2 请求头模板值与插入序（`params.py:158-208`）

按插入顺序：

| 键 | 值 | 条件 |
|---|---|---|
| `user-agent` | `context['userAgent']`（缺省 Chrome/155 串） | 总是 |
| `accept` | `application/json, text/plain, */*` | 总是 |
| `accept-language` | `zh-CN,zh;q=0.9` | 总是 |
| `sec-fetch-dest` | `empty` | 总是 |
| `sec-fetch-mode` | `cors` | 总是 |
| `sec-fetch-site` | 参数，缺省 `same-site` | 总是 |
| `referer` | 参数，缺省 `https://creator.xiaohongshu.com/` | 总是 |
| `priority` | `u=1, i` | 总是 |
| `authorization` | `''`（空串，且之后不再赋值） | `include_authorization` |
| `x-b3-traceid` | 16 个字符，取自 `abcdef0123456789`，每位 `alphabet[floor(16·random())]` | `include_trace_headers` |
| `x-xray-traceid` | `hex16((now_ms<<23) \| seq) ‖ hex16(random64)`，seq 为进程内自增（`R/xhs_utils/xhs_core/params.py:11-24`） | `include_trace_headers` |
| `origin` | 参数，缺省 `https://creator.xiaohongshu.com` | `include_origin` 缺省为 `method != GET` |
| `content-type` | `application/json` | `method != GET` |
| `sec-ch-ua` / `sec-ch-ua-mobile` / `sec-ch-ua-platform` | `context['secChUa']` / `?0` / `"Windows"` | `include_client_hints`（业务 XHR 为 False） |
| `x-s` / `x-t` / `x-s-common` | 见 3.4–3.6 | 之后 `update` 写入（`:319-323`） |

业务层最后把 `user-agent` 覆盖为 `CREATOR_CURRENT_BROWSER_UA`（`apis/xhs_creator_apis.py:231`）。

**Cookie 顺序（仅 creator.xiaohongshu.com 目标）**：先按 `CREATOR_PUBLISH_COOKIE_ORDER`（`apis/xhs_creator_apis.py:52-61`）取存在的键，再追加不在该表中的键（`:205-225`）：`abRequestId, ets, a1, webId, gid, x-rednote-datactry, x-rednote-holderctry, _gray_did, id_token, customer-sso-sid, x-user-id-creator.xiaohongshu.com, customerClientId, access-token-creator.xiaohongshu.com, galaxy_creator_session_id, galaxy.creator.beaker.session.id, web_session, unread, webBuild, xsecappid, acw_tc, websectiga, sec_poison_id, loadts`。

### 3.3 请求体与签名输入

- `body`（`params.py:324-330`）：`data` 为 `''`/`None` → `''`；字符串原样；其他 → `json.dumps(data, ensure_ascii=False, separators=(',', ':'))`（紧凑）。
- `sign.js` 内部：`dataStr = data == null ? '' : (typeof data === 'object' ? JSON.stringify(data) : String(data))`；`c = api + dataStr`；`md5Full = MD5(utf8(c))` 原始 16 字节；`md5Url = MD5(utf8(api))` 原始 16 字节；`fullLen = utf8(c)` 字节数（`sign.js:128-135`）。`api` 含查询串。
- 查询串拼接用 Creator 自己的 `splice_str`：`urlencode(..., doseq=True, safe=':')`（`params.py:149-155`），与 PC 的区别是**冒号不转义**。
- 签名用 Cookie 字符串 = `'; '.join(f'{k}={v}')` 遍历**整个** `cookie_map`（`params.py:302`），包含 HttpOnly 登录态 Cookie。`sign.js` 只从中取 `a1`（正则 `a1=([^;]*)`；取不到抛 `Error('cookie a1 required')`，`:115-116`）、`loadts`（缺省回退，`:119`）、`webBuild`（缺省回退，`:198`）。

### 3.4 MNS 档位与材料（Creator 特有输入）

**档位选择**（`state.py:435-441`）：显式 `tier` 必须是 `0101`/`0201`，否则 `ValueError(f'unsupported Creator MNS tier: {tier}')`；缺省 `security_ready ? '0101' : '0201'`。**Creator 没有 `0301`。**

**材料**（`state.py:443-508`；数据在 `reference_profile.json:229-316`）：

| 档位 | 基准 | `deviceTag` | `envConst` | `envFpTailHex` |
|---|---|---|---|---|
| `0201` | `mnsStages.bootstrap` | `nop` | 1306 | `f8536767c9b581635e0744fa8415` |
| `0101` 无 profile | `mnsStages.ready` | `a1` | 1341（无 profile 时被路由表改为 1351） | `f9536767c9b581635e0744fa8415` |

`mns_profile` 命中 `mnsProfiles[name]` 时，其 `tier` 必须等于当前档位，否则 `ValueError(f'Creator MNS profile {name!r} uses {tier}, request resolved to {resolved}')`。`0101` 档位下，除 `login_early`(1325)、`login_callback`(1327) 两个 profile 以及被 `set_mns_stage` 覆盖过的阶段外，`envConst` 由路由表决定：`publish_user_info` → 1337；`publish_mountable` → 1341；`publish_permit`/`publish_permit_image`/`publish_permit_video` → 1349；`note_manager`/`note_manager_steady` → 沿用材料自带值 1339；`login_ready` → 1350；其他（含无 profile）→ 1351。所有 profile 的 `envFpTailHex` 都是 `f9536767c9b581635e0744fa8415`，`deviceTag` 都是 `a1`。

**设备标签如何进入签名**（`mns.js:156`, `:167-176`, `:195-200`；`sign.js:137`, `:144-154`）：

- `deviceTag = 'nop'`（`0201` 冷启动）：包尾 16 字节 = `MD5(api) ⊕ vKey`，不执行 `_dsf`。
- `deviceTag = 'a1'`（`0101`）：包尾 16 字节 = `_dsf(null, le64(now) ‖ MD5(api)) ⊕ vKey`，`_dsf` 来自服务端 DS 程序，在 `vm.runInNewContext` 中执行（详见 `02e-websectiga-dsf.md`）。`vKey = version & 0xff`，`version` 是每次签名 `secrets.randbits(32)` 的随机 u32。
- 包尾前有 1 字节长度 `0x10`；`deviceTag` 本身以 `[长度][UTF-8 字节]` 写在包尾段之前。

**档位门禁**（`runtime.py:26-32`, `:147-157`）：

| 档位 | 前缀 | 允许长度 |
|---|---|---|
| `0201` | `mns0201_` | 200 |
| `0101` | `mns0101_` | 196 / 197 / 198 |

不满足 → `RuntimeError(f'Creator signer gate failed: tier={tier}, prefix={x3[:12]}, len={len(x3)}')`。`x3` 是 `mns.js` 的输出：`0201` = XXTEA(自定义 DELTA `1013904243`，密钥 `utf8("e6483ca2a1eed5e3")`) + 自定义 base64；`0101` = 与固定密钥流逐字节异或 + 自定义 Base58（`mns.js:21-31`, `:238-245`, `:257-322`）。包的其余字段与 PC 相同，见 `02b-mns.md` §3。

### 3.5 `X-s` 信封（`sign.js:67-83`, `:172-189`）

`signObj` 的键序固定：`x0, x1, x2, x3, x4`。

| 键 | 值 |
|---|---|
| `x0` | `String(signVersion)` → `4.3.6` |
| `x1` | `String(appId)` → `ugc` |
| `x2` | `String(platform)` → `Windows` |
| `x3` | MNS 结果（3.4） |
| `x4` | `data` 为 `null`/`''` → `''`；对象 → `'object'`；字符串 → `'string'` |

Creator（`appId !== 'xhs-pc-web'`）**删除** `x5/x6/x7`（`:184-188`）。编码：`'XYS_' + b64XS(utf8(JSON.stringify(signObj)))`；`b64XS` 是标准 base64 规则但字母表为 `ZmserbBoHQtNP+wOcza/LpngG8yJq42KWYj0DSfdikx3VT16IlUAFM97hECvuRX5`（`sign.js:18-30`），尾部 `=` 填充；`utf8` 用 `encodeURIComponent` 逐字节还原（`:19-22`）。

### 3.6 `X-t` 与 `X-S-Common`

- `X-t`：`input.xt != null ? String(input.xt) : String(Date.now())`（`sign.js:191`）——Creator 上下文不带 `xt`，所以是**算完 MNS 之后**再取一次当前毫秒。
- `X-S-Common`（`xs_common.js:44-76`）：`b64Custom(utf8(JSON.stringify(d)))`，字母表与 `X-s` 相同（`xs_common.js:9`）。`d` 的键序与值：

| 键 | 值 |
|---|---|
| `s0` | `5` |
| `s1` | `''` |
| `x0` | `b1b1`，缺省 `'1'`（来自 `local_storage['b1b1']`，`state.py:554`） |
| `x1` | `'4.3.6'` |
| `x2` | `'Windows'` |
| `x3` | `'ugc'` |
| `x4` | `'1.26.0'` |
| `x5` | `a1` |
| `x6`、`x7` | `''` |
| `x8` | `b1` 为空串 → `null`（JSON null）；否则 b1 字符串 |
| `x9` | `gens9(b1)`：变体 CRC32（多项式 `0xedb88320`，初值 −1，终值 `(-1 ^ c ^ 0xedb88320) \| 0`，**有符号 int32**）；`b1` 为空时对字符串 `'null'` 计算（`xs_common.js:22-29`, `:57-70`） |
| `x10` | `signCount`，会话状态里恒为 0（仓库内没有任何地方递增它） |
| `x11` | `'normal'` |
| `x12` | `dsl_pair` = `"<dsllt>;<dsl>"`，`dsl` 为空时写作 `undefined`（`state.py:598-601`） |

`b1` 的生成本身见 `02a-sign-core.md` §5；Creator 侧要点：`current_b1(now, profile_name)` 按 profile 名缓存同一页面的 b1（`state.py:565-596`），登录页与笔记管理页各有 `b1Profiles`（`reference_profile.json:169-228`）。

### 3.7 `profileData`（`R/xhs_utils/xhs_creator/js/profile.js`）

**明文构造**

1. `fields = JSON.parse(JSON.stringify(reference.webProfile.fields))`（深拷贝，保留键序）。键序模板（`reference_profile.json:19-121`）：`x1 … x31, x33 … x52, x54, x55, x56, x53, x57 … x80, x82, x83, x84`（没有 `x32`、`x81`）。值全部是字符串，除了 `x66`（对象 `{referer:'', location:'https://creator.xiaohongshu.com/publish/publish?source=official', frame:0}`）、`x70`（数组）、`x78`（对象，含数字）。
2. `timestampMs = Number(options.timestampMs ?? Date.now())`；不是正的安全整数 → `TypeError('timestampMs must be a positive safe integer')`。
3. `options.documentCookie == null` → `TypeError('documentCookie is required for Creator profileData')`。
4. 覆写：
   - `x44 = String(timestampMs)`；
   - `x57 = String(documentCookie)`；
   - `x84 = buildTelemetry({...options, timestampMs})`；
   - 若 `options.location || options.referer`：`x66 = {...x66, location: String(options.location || 旧location || ''), referer: String(options.referer || 旧referer || '')}`（键序保持 `referer, location, frame`）；
   - `options.fields` 中的每个键必须已存在于 `fields`，否则 `TypeError('unsupported Creator webProfile field: ${key}')`。
5. `x84` 在 Python 实际传参下（只给 `timeOrigin`，不给 `telemetry/mouse/keyboard/page/state/features`）的值为：
   `{mt:{to:<timeOrigin>},m:{},k:{},p:{ulr:1,ps:1},st:{h:0,f:1,kr:0},ft:{ae:null,ak:null,cdr:null,bf:null,fi:null}}`
   其中 `timeOrigin = Number(options.timeOrigin ?? (timestampMs - 613.5))`，按 JS 模板字符串规则输出（整数值不带 `.0`，非整数保留最短往返十进制）。若传了 `telemetry` 则 `x84 = String(telemetry)` 原样使用（`profile.js:16-38`）。
6. `JSON.stringify(fields)`（无空格）→ UTF-8 → 标准 base64 字符串 → `CryptoJS.enc.Latin1.parse(base64)`（base64 是 ASCII，Latin-1 即逐字节）。

**加密**

- 算法：`CryptoJS.DES`（单 DES，8 字节块、56 位有效密钥），`mode: ECB`，`padding: ZeroPadding`（`profile.js:77-81`）。
- 密钥：`CryptoJS.enc.Utf8.parse('zbp30y86')`，即 8 字节 `7a 62 70 33 30 79 38 36`。**无 IV。**
- `ZeroPadding` 语义（crypto-js 4.2.0 `pad-zeropadding.js`）：`sigBytes += blockSizeBytes - ((sigBytes % blockSizeBytes) || blockSizeBytes)`，即**总是**补 1..8 个零字节，长度已是 8 的倍数时补满 8 字节。
- 输出：`encrypted.ciphertext.toString(CryptoJS.enc.Hex)` → 小写 hex，长度 `16 · (floor(L/8) + 1)` 字符，`L` 为 base64 字符串长度。

**Python 输入**（`state.py:603-618`）：`{'timestampMs': now, 'timeOrigin': float(b1_state.time_origin_ms), 'documentCookie': profile.document_cookie, 'location': …, 'referer': …, 'fields': web_profile_fields}`，缺省 `location = referer = 'https://creator.xiaohongshu.com/login'`。`document_cookie` 是**白名单顺序**视图（`state.py:21-24`, `:57-69`）：只取 `ets, a1, webId, gid, abRequestId, webBuild, xsecappid, websectiga, sec_poison_id, loadts` 中存在者，按此顺序 `'; '` 连接——刻意不含登录态 Cookie。

**门禁**（`runtime.py:33`, `:161-181`）：`sdkVersion == '4.3.6'`、`int(length) == len(value)`、`^[0-9a-f]{5000,20000}$`（忽略大小写）全匹配，否则 `RuntimeError('Creator profileData output gate failed')`。Node 非零退出 → `RuntimeError(f'Creator profileData runtime failed: {message[:500]}')`；输出非 JSON → `RuntimeError(f'Creator profileData output invalid: …')`。

**上报**（`apis/xhs_creator_login_apis.py:680-726`）：`POST https://as.xiaohongshu.com/api/sec/v1/shield/webprofile`，紧凑 JSON 体 `{"platform":"Windows","sdkVersion":"4.3.6","svn":"2","profileData":"…"}`（键序即字典序），tier `0101`、profile `login_ready`、`b1_profile='login'`，请求头 `kind='security'` + `content-type: application/json`；响应通过 Set-Cookie 下发 `gid`（长度门禁 72）。

### 3.8 上传授权 `q-sign-algorithm=sha1`

**流程**（`apis/xhs_creator_apis.py:343-512`）：

1. `GET https://creator.xiaohongshu.com/api/media/v1/upload/creator/permit?biz_name=spectrum&scene=<image|video>&file_count=1&version=1&source=web`（`xhs_utils/xhs_creator_util.py:85-92` 给出字典，`splice_str` 按字典序编码）；tier `0101`，profile `publish_permit_image`/`publish_permit_video`；`referer = https://creator.xiaohongshu.com/publish/publish?source=official&from=tab_switch`，`sec_fetch_site='same-origin'`。HTTP 406 或 `code == -1` 时最多重试 3 次，每次重建签名。
2. 取 `data.uploadTempPermits[0]`：`uploadAddr`（主机名，如 `ros-upload-….xhscdn.com`；缺省回退 `ros-upload.xiaohongshu.com`）、`fileIds[0]`（取最后一段 `/` 之后作为 `fileId`）、`expireTime`、`token`。
3. `message = f"{xt[:10]};{expireTime[:10]}"`，其中 `xt` 是**permit 请求的 `x-t`**（13 位毫秒截前 10 位 = 秒），`expireTime` 同样截前 10 位（`:467-475`）。
4. `signature = getSignature(message, fileId, file_size, upload_host)`。
5. `PUT https://{upload_host}/spectrum/{fileId}`，头见下表，体为原始文件字节（`:502-510`）。视频上传响应头 `X-Ros-Video-Id` 缺失 → `ValueError('upload response missing X-Ros-Video-Id')`（`:512-515`）。

**`getSignature(message, fileId, contentLength, host)`**（`xhs_creator_signature.js:3-18`；`host` 缺省 `'ros-upload.xiaohongshu.com'`）：

```
k1      = UTF8("null")                                   # 字面量 4 字节 6e 75 6c 6c
h1      = HMAC-SHA1(key = k1, msg = UTF8(message))
k2      = hex(h1)                                         # 40 个小写 hex 字符（仍是字符串）
newMsg  = "put\n"
        + "/spectrum/" + fileId + "\n"
        + "\n"
        + "content-length=" + contentLength + "&host=" + host + "\n"
params  = SHA1(UTF8(newMsg)) 的 40 位小写 hex
msg2    = "sha1\n" + message + "\n" + params + "\n"
sig     = HMAC-SHA1(key = UTF8(k2), msg = UTF8(msg2)) 的 40 位小写 hex
```

要点：`newMsg` 是 5 行，第 3 行为空、第 5 行为空（以 `\n` 结尾）；`contentLength` 是文件字节数的十进制；`k2` 作为 **40 字节的 ASCII 字符串**参与第二轮 HMAC（crypto-js 对字符串密钥做 `Utf8.parse`，`hmac.js:43-46`），不是 20 字节的原始摘要。消息与密钥都以 UTF-8 进入 HMAC。`signature_js` 通过 PyExecJS 调用（`xhs_creator_util.py:14-40`）。

**上传请求头**（`get_upload_media_headers`，`xhs_creator_util.py:94-115`；字典插入序即发送序，不经过 `ordered_wire_headers`）：

| 键 | 值 |
|---|---|
| `accept` | `*/*` |
| `accept-encoding` | `gzip, deflate, br, zstd` |
| `accept-language` | `zh-CN,zh;q=0.9,en;q=0.8,zh-TW;q=0.7,ja;q=0.6` |
| `authorization` | `q-sign-algorithm=sha1&q-ak=null&q-sign-time={message}&q-key-time={message}&q-header-list=content-length;host&q-url-param-list=&q-signature={signature}`（子字段以 `&` 相连、`=` 赋值、无空格；`q-header-list` 以 `;` 分隔且顺序为 `content-length;host`） |
| `cache-control` | `''`（空串） |
| `content-type` | `''`（空串） |
| `origin` | `https://creator.xiaohongshu.com` |
| `referer` | `https://creator.xiaohongshu.com/` |
| `sec-fetch-dest` | `empty` |
| `sec-fetch-mode` | `cors` |
| `sec-fetch-site` | `'xhscdn.com' in upload_host ? 'cross-site' : 'same-site'` |
| `user-agent` | `profile.release['userAgent']` |
| `x-cos-security-token` | permit 的 `token` |

该请求不带 Cookie（未传 `cookies`，`xhs_core/http.py:129-132`）。⚠️ 两个空串头的线上形态（是否真的发出 `cache-control:` 空值行）取决于 HTTP 客户端对空值头的处理，参考实现没有显式说明。

### 3.9 `urlSing`（`xhs_creator_sign.js:5-25`）

```
sign = MD5( "hIJXulBFYcGRQjrz" + value + hex(floor-ish(now_ms / 1000)) ) 的小写 hex
```

- `dec2hex(v)`：循环 `digit = 15 & number; number >>= 4`，即按 **ToInt32 截断**后取 hex，不补零，最终 `toLowerCase()`。对当前时间戳等价于“秒数的 hex”。
- 调用方式 `sign_js.call('urlSing', file_id)`（`apis/xhs_creator_apis.py:565`）不传 `timestampMs` → 用 `Date.now()`。
- 用途：`GET https://www.xiaohongshu.com/web_api/sns/v5/creator/file/encryption?file_id=<id>&type=image&ts=<毫秒>&sign=<urlSing(file_id)>`（`:556-582`），参数按字典序 `file_id, type, ts, sign`。
- ⚠️ 潜在缺陷：2038-03-14 之后（秒数 ≥ 2^31）`ToInt32` 变负，`>>= 4` 收敛到 −1 而非 0，`for (; number;)` 不会终止。

---

## 4. 边界与异常

| 条件 | 文案 | 来源 |
|---|---|---|
| Cookie 缺 `a1` | `Creator profile Cookie must contain a1`（`generate_profile_request_params`）/ `Creator Cookie must contain a1`（`auth.validate`） | `params.py:286-287`；`auth.py:198-199` |
| 未登录态 | `Creator Cookie is not authenticated; pass the complete Cookie or use QR/phone login`（需 `customer-sso-sid`/`access-token-creator.xiaohongshu.com`/`galaxy_creator_session_id`/`web_session` 之一） | `auth.py:52-57`, `:200-204` |
| `run_signer` 参数 | `unsupported Creator MNS tier: {tier}`、`Creator signer cookie must contain a1`、`Creator signer b1 must be explicit (empty string is valid)`、`Creator signer dsl_pair must be dsllt;_dsl` | `runtime.py:79-86` |
| 上下文缺键 | `Creator sign_context missing: {keys}`（必需 `now, version, loadts, seq, envConst, envFpTail, deviceTag, webBuild, signVersion, appId, platform`） | `runtime.py:89-95` |
| `0101` 缺 DS 程序 | `Creator mns0101 requires the server-issued DS program for exact _dsf` | `runtime.py:96-103` |
| Node 失败 | `Creator Node runtime failed to start: {exc}` / `Creator signer failed: {message[:500]}` / `Creator signer output invalid: …` | `runtime.py:47-48`, `:139-146` |
| MNS 门禁 | `Creator signer gate failed: tier=…, prefix=…, len=…` | `runtime.py:155-157` |
| profileData | `timestampMs must be a positive safe integer`、`documentCookie is required for Creator profileData`、`unsupported Creator webProfile field: {key}`、`profile fields must be an object`、`Creator profileData output gate failed` | `profile.js:44-49`, `:63-65`, `:72-74`；`runtime.py:180` |
| 头顺序 | `wire header contract drifted: missing=[…], unexpected=[…]`；`Creator RAP Header order is not verified by this builder` | `xhs_core/http.py:70-74`；`params.py:137-140` |
| `envFpTail` 非 14 字节 | `Creator MNS envFpTail must be 14 bytes, got {n}` | `state.py:77-78` |
| 未知 profile | `unknown Creator MNS profile {name!r}; available: …` | `state.py:455-461` |
| 上传 | `获取上传许可失败 (HTTP {status}, code={code})`、`upload response missing X-Ros-Video-Id` | `apis/xhs_creator_apis.py:444-446`, `:515` |

---

## 5. Creator 与 PC 签名逐项差异

| 项 | PC | Creator | 来源 |
|---|---|---|---|
| `appId` | `xhs-pc-web` | `ugc` | 两份 `reference_profile.json:5` |
| `platform` | `Windows` | `Windows` | `:6` |
| `signVersion` | `4.4.3`（webBuild 6.47.2/6.57.6）或 `4.3.7`（6.32.2） | `4.3.6` | PC `state.py:447-472`；Creator `reference_profile.json:7` |
| `webBuild` | `6.57.6`（缺省） | `1.26.0` | `reference_profile.json:10` |
| `webProfileSdkVersion` / profileData 门禁 | `4.4.3`；hex 10000–200000；另要求 `algorithm == 'base64-des-ecb-zero-padding-hex'` | `4.3.6`；hex 5000–20000 | `xhs_pc/runtime.py:36`, `:336-343`；`xhs_creator/runtime.py:33`, `:175-180` |
| MNS 档位 | `0101/0201/0301`；缺省：`fingerprint_ready`→`0301`，`/api/sec/v1/`、`/api/redcaptcha/`、`sem_sdk`→`0201`，其余 `0101` | `0101/0201`；缺省：`security_ready`→`0101`，否则 `0201` | `xhs_pc/state.py:515-526`；`xhs_creator/state.py:435-441` |
| MNS 长度门禁 | `0101`:205、`0201`:208、`0301`:200 | `0101`:196/197/198、`0201`:200 | `xhs_pc/runtime.py:30-34`；`xhs_creator/runtime.py:26-32` |
| 设备标签 | JS 缺省 `'a3'`（`DSN_STATIC`），无 `nop` 阶段 | `'a1'`（就绪）/ `'nop'`（冷启动），来自 `mnsStages` | `xhs_pc/dsl.py:186`；`sign.js:137`；Creator `reference_profile.json:229-243` |
| `_dsf` 来源 | `mns.js` 本地静态 `dsf()` | 服务端 DS 程序，`vm.runInNewContext` 执行 | `mns.js:174`；`sign.js:85-104` |
| `X-s` 信封 | `x0..x4` + `x5 = md5Full 的 hex`；有 `webSsk` 时再加 `x6/x7` | 仅 `x0..x4` | `sign.js:174-188` |
| `X-S-Common` | 同结构 | 同结构；`x4 = '1.26.0'`，`x1 = '4.3.6'`，`x3 = 'ugc'` | `xs_common.js:58-74` |
| `dsl_pair` | `"{dsllt};{dsl}"`，`dsl` 为空抛 `ValueError('_dsl 为空')` | `"{dsllt};{dsl or 'undefined'}"` | `xhs_pc/state.py:678-689`；`xhs_creator/state.py:598-601` |
| DS 拉取 | `DsFetcher` 只取值；Referer `https://www.xiaohongshu.com/` | `DsFetcher('ugc')` 取 `(值, 程序全文)`；Referer `https://creator.xiaohongshu.com/` | 见 `02e-websectiga-dsf.md` §3 |
| DS 刷新 | 300 s 缓存 | 300 s 缓存 + `now - dsllt ≥ 15 min` 时强制重取并重置 `dsllt` | `xhs_creator/auth.py:243-261` |
| 参与 MNS 签名的 Cookie | `document_cookie`：去掉 `acw_tc, web_session, secure_session, id_token, customer-sso-sid, access-token-creator.xiaohongshu.com, galaxy_creator_session_id` | 整个 `cookie_map` 的 `'; '` 拼接（含登录态） | `xhs_pc/state.py:478-494`；`xhs_creator/params.py:302` |
| profileData `x57` | 同上 `document_cookie`；未提供时写 `ets={ets}; domain=.xiaohongshu.com; path=/; max-age=2592000` | 白名单顺序 `ets, a1, webId, gid, abRequestId, webBuild, xsecappid, websectiga, sec_poison_id, loadts` | `xhs_pc/js/profile.js:83-85`；`xhs_creator/state.py:21-24`, `:57-69` |
| profileData `x83` | base64 解码 JSON，把 `d[idx] = i12Seed` 写入 `i12DynamicIndexes`（参考文件中为 `[]`，即不改）再编码 | 不处理 | `xhs_pc/js/profile.js:7`, `:21-25`, `:86-90`；PC `reference_profile.json:82-83` |
| profileData `x84` | 用 `telemetryTemplate` 替换 `__TIME_ORIGIN__`（参考文件有模板） | 由 `buildTelemetry` 现拼（无模板） | `xhs_pc/js/profile.js:27-36`, `:91`；`xhs_creator/js/profile.js:16-38`, `:53` |
| profileData `x66` | 不处理 | 传了 `location`/`referer` 时覆写 | `xhs_creator/js/profile.js:54-60` |
| `exactFields` 回放模式 | 有 | 无 | `xhs_pc/js/profile.js:48-60` |
| profileData 输入键名 | 蛇形 `timestamp_ms/ets/document_cookie/time_origin/i12_seed/telemetry_fi` | 驼峰 `timestampMs/timeOrigin/documentCookie/location/referer/fields` | `xhs_pc/runtime.py:292-306`；`xhs_creator/state.py:611-617` |
| `content-type` | `application/json;charset=UTF-8` | `application/json` | `xhs_pc/params.py:401`；`xhs_creator/params.py:198` |
| 业务 `accept-language` | `zh-CN,zh;q=0.9,en;q=0.8,zh-TW;q=0.7,ja;q=0.6` | `zh-CN,zh;q=0.9` | `xhs_pc/params.py:14`；`xhs_creator/params.py:33` |
| `authorization` 头 | 无 | 恒为空串 | `xhs_creator/params.py:186-187` |
| 查询串编码 | `urlencode` 默认 | `urlencode(safe=':')` | `xhs_pc/params.py:566-570`；`xhs_creator/params.py:149-155` |
| 非字符串 `data` 的体序列化 | 紧凑 JSON（`generate_headers`） | 紧凑 JSON | `xhs_pc/params.py:533`；`xhs_creator/params.py:329` |
| `x-rap-param` | 219 B 模板，Uuid 固定；6 个白名单接口 | 436 B 模板，Uuid 每次随机；仅发布接口 | `02d-rap.md` |
| Cookie 线序 | 由 `HostCookieStore` 决定 | creator 目标额外按 `CREATOR_PUBLISH_COOKIE_ORDER` 重排 | `apis/xhs_creator_apis.py:205-225` |
| 传输指纹 | curl_cffi `chrome146` | `chrome150` | `xhs_pc/http.py:10`；`xhs_creator/http.py:13` |
| 发布页 b1 | 单一 `b1Reference` + `b1Profiles.login` | `b1Reference` + `b1Profiles.note_manager`；实况会话会对 `frameCount/x39/timeOrigin` 做去聚簇抖动（`_jitter`，仅 `reference()` 未传 `started_at` 时） | `xhs_pc/state.py:172-214`；`xhs_creator/state.py:159-240` |

---

## 6. 重写注意

1. **profileData 是 DES 不是 AES**：Rust 用 `des` crate（RustCrypto）的 ECB + 自行实现的“总补 1..8 个零字节”填充；密钥 8 字节 `zbp30y86`。明文是 base64 文本的字节，不是 JSON 原文。
2. `JSON.stringify(fields)` 的键序必须与 `reference_profile.json` 一致（含 `x56` 在 `x53` 之前、缺 `x32`/`x81`）；数字只出现在 `x66.frame`、`x70` 不含数字、`x78` 的若干字段，按 JS 规则序列化。
3. `x84` 里的 `timeOrigin` 是 Python `float` → JSON → JS number → 模板字符串，整数值不带 `.0`。
4. 上传授权的两轮 HMAC 密钥都是**字符串**：第一轮 `"null"`，第二轮是第一轮结果的 40 字符 hex 文本。
5. `q-sign-time` 与 `q-key-time` 是同一个 `"{秒};{秒}"` 串，起点取自 permit 请求的 `x-t` 而非当前时间。
6. `X-t` 在 MNS 算完之后才采样；`X-S-Common.x9` 是有符号 32 位整数（会出现负号）。
7. Creator 没有 `0301` 档位，也没有 `X-s` 的 `x5/x6/x7`。
8. `0101` 档位的包尾必须来自服务端 `_dsf` 程序——这意味着 Rust 侧同样需要嵌入 JS 引擎（见 `02e-websectiga-dsf.md`）。
9. 所有业务 XHR 不带 `sec-ch-ua*`；`authorization` 为空串是否要照搬请自行决定（参考实现如此）。
10. 发布接口（带 `x-rap-param`）的头顺序在参考实现里未经排序校验，照搬时注意 3.1 末尾说明。

---

## 7. 来源索引

| 主题 | 文件:行 |
|---|---|
| 常量与全部头顺序表 | `R/xhs_utils/xhs_creator/params.py:22-97` |
| `build_creator_*_headers` | `params.py:100-146` |
| `splice_str`（`safe=':'`） | `params.py:149-155` |
| 请求头模板 | `params.py:158-208` |
| `generate_request_params` / `generate_profile_request_params` / `generate_xsc` | `params.py:211-344` |
| 签名状态：`document_cookie_header`、`CreatorSessionState`、`resolve_mns_material`、`next_sign_context`、`current_b1`、`dsl_pair`、`profile_data_options` | `R/xhs_utils/xhs_creator/state.py:21-24`, `:57-69`, `:306-335`, `:435-508`, `:530-618` |
| Auth 校验与 DS 物料 | `R/xhs_utils/xhs_creator/auth.py:52-57`, `:196-204`, `:230-265` |
| Node 适配与门禁 | `R/xhs_utils/xhs_creator/runtime.py:26-32`, `:68-181` |
| 核心签名 | `R/xhs_utils/xhs_core/js/sign.js:18-30`, `:67-83`, `:106-210`；`mns.js:21-31`, `:144-245`, `:257-322`；`xs_common.js:9-76` |
| trace id 生成 | `R/xhs_utils/xhs_core/params.py:11-24` |
| 头排序与传输 | `R/xhs_utils/xhs_core/http.py:21-83`, `:109-168`；`R/xhs_utils/xhs_creator/http.py:13-15` |
| profileData | `R/xhs_utils/xhs_creator/js/profile.js:1-116`；`reference_profile.json:15-123` |
| crypto-js 语义 | `pad-zeropadding.js`（ZeroPadding）、`hmac.js:43-73`、`tripledes.js:591`, `:720`（`C.DES`）、`cipher-core.js:486-512` |
| 上传授权与 urlSing | `R/xhs_utils/xhs_creator/js/xhs_creator_signature.js:1-22`；`xhs_creator_sign.js:1-29`；`R/xhs_utils/xhs_creator_util.py:11-60`, `:85-115` |
| permit / upload / encryption / post_note | `R/apis/xhs_creator_apis.py:46-99`, `:119-135`, `:171-232`, `:343-518`, `:556-582`, `:587-757` |
| webprofile 上报 | `R/apis/xhs_creator_login_apis.py:680-726` |
| 固化材料 | `R/xhs_utils/xhs_creator/js/reference_profile.json:1-317` |
| PC 对照材料 | `R/xhs_utils/xhs_pc/params.py:13-111`, `:362-480`, `:533`；`R/xhs_utils/xhs_pc/state.py:447-472`, `:478-494`, `:515-526`, `:678-689`；`R/xhs_utils/xhs_pc/runtime.py:30-36`, `:292-306`, `:336-343`；`R/xhs_utils/xhs_pc/js/profile.js:1-142` |
| 依赖 | `R/package.json:6-8`（`crypto-js ^4.2.0`）；`R/requirements.txt:1`（`PyExecJS`） |
