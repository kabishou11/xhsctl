# 04 PC 登录链（`apis/xhs_pc_login_apis.py`）

> 上游提交 `7b5a8f3`。来源路径相对参考仓库根目录（`_ref/Spider_XHS/`），行号以该提交为准。
> 行号前未写文件名的 `:行号` 一律指 `apis/xhs_pc_login_apis.py`。
> 会话状态对象（`PcDeviceProfile`、`XHSPcAuth`、Cookie 存储语义）见 `03-session-state.md`；签名算法本体不在本文范围。
> 本文全部内容为静态阅读所得，未执行上游代码，也未向任何接口发请求。服务端的实际响应内容一律视为未确认。
>
> **相关文档**：`a1`/`webId` 算法与测试向量见 `02a-sign-core.md` §1，追踪头见 §2，`X-S-Common` 字段布局见 §4，`webSsk` 到 X-S `x6`/`x7` 的派生见 §7；MNS 输出门禁见 `02b-mns.md` §9；登录链 `_signed_request_params` 的参数视角见 `02c-ids-and-params.md` §4.8。

## 1. 概述

`XHSLoginApi` 是 PC Web 的纯 HTTP 登录客户端（`apis/xhs_pc_login_apis.py:46-986`）。它负责：本地生成匿名设备、跑安全初始化链、换取访客会话与 SSK、上报 webprofile、创建并轮询二维码或发送/校验短信验证码、用 `user/me` 验收正式会话，最后返回一个完整的 Cookie 头字符串。

被谁调用：

- `XHSPcAuth.from_qrcode_login()`（`xhs_utils/xhs_pc/auth.py:458-497`）→ `qrcode_login(show_in_terminal)`。
- `XHSPcAuth.from_phone_login()`（`xhs_utils/xhs_pc/auth.py:499-531`）→ `phone_login()`。
- 两者随后都把 `login.profile`、`login.host_cookies_snapshot()`、`login.host_cookie_state()` 交给 `XHSPcAuth` 构造，再跑 `XHS_Apis(auth).bootstrap()`。

**公共常量**

| 项 | 值 | 来源 |
|---|---|---|
| `base_url`（api） | `https://edith.xiaohongshu.com` | `apis/xhs_pc_login_apis.py:74` |
| `as_url`（security） | `https://as.xiaohongshu.com` | `:75` |
| `web_url`（web） | `https://www.xiaohongshu.com` | `:76` |
| `sem_url`（sem） | `https://pages.xiaohongshu.com` | `:77` |
| `home_url` | `https://www.xiaohongshu.com/explore` | `:78` |
| `REQUEST_TIMEOUT` | 15（秒，所有 HTTP 调用） | `xhs_utils/http_util.py:1` |
| `PC_LOGIN_ACCEPT_LANGUAGE` | `zh-CN,zh;q=0.9` | `xhs_utils/xhs_pc/params.py:13` |
| `PC_SEC_CH_UA` | `"Google Chrome";v="155", "Chromium";v="155", "Not(A:Brand";v="24"` | `xhs_utils/xhs_pc/params.py:15-18` |
| 传输 | `PcHttpClient`：impersonate `chrome146`、HTTP/2（`v2tls`）、`accept-encoding` `gzip, deflate, br, zstd`、不自动积累 Cookie | `xhs_utils/xhs_pc/http.py:10-29`、`xhs_utils/xhs_core/http.py:101-107` |

**构造函数**（`apis/xhs_pc_login_apis.py:56-96`）：位置参数 `proxies=None`；仅关键字参数 `b1=''`、`dsl=''`、`local_storage=None`、`session_storage=None`、`b1_state=None`、`web_build=''`、`mns_env=None`、`rap_fingerprint_hex=''`、`web_profile_fields=None`、`web_profile_i12_seed=None`、`web_profile_fi=None`、`http_client=None`。运行期字段：`profile=None`、`profile_data=''`、`_webprofile_reported=False`、`_login_b1=''`、`_cookie_store=HostCookieStore()`。`close()` 关闭 HTTP 客户端（`:98-99`）。

**输入与输出**

| 方法 | 输入 | 输出 | 副作用 |
|---|---|---|---|
| `generate_init_cookies()` | 无 | 匿名 Cookie 字典（含访客 `web_session`） | 新建 `profile`；`_login_b1`、`profile_data`、`_webprofile_reported` 复位；9 或 10 次 HTTP 请求（`_dsl` 已有进程级缓存时 9 次，否则多 1 次 DS GET） |
| `ensure_webprofile(cookies)` | Cookie 字典 | `gid` 字符串 | 写入 `cookies['gid']`；`fingerprint_ready=True`、`profile_count += 1`、`_webprofile_reported=True`、生成 `_login_b1` |
| `generate_qrcode(cookies)` | Cookie 字典 | `(success, msg, data)`，`data` 含 `cookies`/`qr_id`/`code`/`qr_url` | 合并响应 Cookie |
| `check_qrcode_status(qr_id, code, cookies)` | 二维码标识 | `(success, msg, cookies)`；状态为 2 时内部完成登录 | 可能替换 `web_session` |
| `get_user_info(cookies)` | Cookie 字典 | `(success, data, cookies)` | 合并响应 Cookie |
| `send_phone_code(phone, cookies, zone='86')` | 手机号 | `(success, msg, res_json)` | 合并响应 Cookie |
| `login_by_phone(phone, code, cookies, zone='86')` | 手机号、验证码 | `(success, msg, {'cookies', ['res_json']})` | 可能替换 `web_session` |
| `qrcode_login(show_in_terminal=True, timeout_seconds=180, poll_interval=2.0)` | 无 | Cookie 头字符串，失败为 `None` | 终端或图片显示二维码 |
| `phone_login()` | 无（终端 `input()` 交互） | Cookie 头字符串，失败为 `None` | 阻塞等待用户输入两次 |

## 2. 公共构件

### 2.1 本地生成：`a1`、`webId`、初始 Cookie

`generate_a1()`（`xhs_utils/common_util.py:10,34-39`）：

1. `ts_hex` = 当前毫秒时间戳的十六进制小写串（不带 `0x`，当前约 11 位）。
2. `random_str` = 30 个字符，取自 `_A1_CHARSET = 'abcdefghijklmnopqrstuvwxyz1234567890'`（注意 0 排在最后）。
3. `a_part = ts_hex + random_str + '5' + '0' + '000'`。
4. `crc = binascii.crc32(a_part.encode()) & 0xFFFFFFFF`，转十进制字符串。
5. 返回 `(a_part + str(crc))[:52]`——总共截断到 52 个字符。

`generate_web_id(a1)`：`a1` 的 MD5，32 位小写十六进制（`xhs_utils/common_util.py:42-43`）。

`initial_pc_cookies(a1, web_id, *, ab_request_id, timestamp_ms=None, loadts_ms=None, web_build=None, app_id=None)`（`xhs_utils/xhs_pc/state.py:44-71`）返回字典，**键序固定**：

| 键 | 取值 |
|---|---|
| `abRequestId` | 必填，空则 `ValueError('initial_pc_cookies requires server-issued abRequestId')` |
| `ets` | `str(normalize_ets_timestamp(timestamp_ms 或 now_ms()))`；末位为 1 时加 1（`state.py:38-41`） |
| `webBuild` | `web_build 或 '6.57.6'`（模板 `release.webBuild`） |
| `xsecappid` | `app_id 或 'xhs-pc-web'` |
| `loadts` | `str(loadts_ms 或 timestamp)` |
| `a1` | 入参 |
| `webId` | 入参 |

### 2.2 签名请求组装 `_signed_request_params`（`apis/xhs_pc_login_apis.py:164-224`）

签名：`(cookies, api, data='', method='POST', sec_domain=False, tier=None, include_trace_headers=True, include_b1=None, mns_profile=None) -> (headers, body_str)`。步骤：

1. 确保 `profile` 存在并把 `cookies` 合并进去（`:157-162`）。
2. `sign_context = profile.next_sign_context(api, tier=tier, mns_profile=mns_profile)`——每次调用 `mns_seq` 加 1（`03-session-state.md` 3.7）。
3. **b1 策略**（`:188-194`）：
   - `include_b1` 未显式给出时取 `bool(self._login_b1 or self._webprofile_reported)`。
   - `include_b1` 为真且 `_login_b1` 为空：`_login_b1 = profile.current_b1(sign_context['now'], profile_name='login')`——按名缓存，整个登录会话只生成一次。
   - `b1 = _login_b1 if include_b1 else ''`。
4. `self.dsl` 为空时先 `get_dsl(proxies, http_client)`（`:195-199`）。
5. **`dsl_pair` 形态**（`:200-207`）：
   - `profile.session.last_tiga_update_time` 非零：`profile.dsl_pair(self.dsl, timestamp_ms=sign_context['now'])`，即 `"{dsllt};{dsl}"`。
   - 为零（seccallback 完成之前）：`"null;" + self.dsl`。
6. `generate_request_params(cookie_header(cookies), api, data, method, b1=b1, dsl_pair=dsl_pair, doc_cookie=profile.document_cookie, tier=sign_context['tier'], sign_context=sign_context)`（`xhs_utils/xhs_pc/params.py:536-564`）。它做三层校验后调签名器：
   - 签名用 Cookie 串必须有 `a1=`，否则 `ValueError('generate_request_params: cookies 须含 a1（Network Cookie 或 document.cookie）')`；
   - `b1` 为 `None` → `ValueError('generate_request_params: b1 必须显式传入（允许空字符串）')`；空串允许；
   - `dsl_pair` 不含 `;` → `ValueError('generate_request_params: dsl_pair 必传')`；
   - 生成 `x-s`、`x-t`、`x-s-common`（`params.py:200-234`）。签名器输出不达标时 `RuntimeError(f'JS mnsv2 签名失败或未达到硬门禁（档位 mns{tier}_，无短签/静态兜底）')`；缺 `xs_common` 时 `RuntimeError('JS X-S-Common 生成失败（缺 b1/dsl_pair 或运行时异常）')`。
   - 档位门禁（`xhs_utils/xhs_pc/runtime.py:30-34,141-160`）：`0101` → `x3` 以 `mns0101_` 开头且长 205；`0201` → `mns0201_` / 208；`0301` → `mns0301_` / 200。
7. `headers['accept-language'] = 'zh-CN,zh;q=0.9'`（`:216`；覆盖模板里的业务语言表）。
8. `sec_domain` 为真时（`:217-223`）：只保留签名头 `x-s`、`x-t`、`x-s-common`（`include_trace_headers` 为真时再加 `x-b3-traceid`、`x-xray-traceid`），其余请求头改由 `_get_sec_headers` 生成（见 2.4）。为假时保留业务模板头（见 2.3）。

**`x8` 是什么**：`X-S-Common` 的第 9 个字段，值为 b1。b1 为空串时签名器输出 JSON `null`，且 `x9` 取对字符串 `"null"` 的变体 CRC（`xhs_utils/xhs_core/js/xs_common.js:57-70`）。冷链里直到 webprofile 之前所有请求都传 `b1=''`，因此线上是 `"x8":null`；webprofile 之后（除二维码创建）携带缓存的 `login` 档 b1。

**Body 与签名输入**（`xhs_utils/xhs_pc/params.py:500-534`、`xhs_utils/xhs_core/js/sign.js:126-134`）：

- `data` 是字典 → 签名器拿到的是对象，内部 `JSON.stringify`；随后 Python 用 `json.dumps(data, separators=(',', ':'), ensure_ascii=False)` 生成实际 body。两者都是无空格、键按插入序、非 ASCII 原样。
- `data` 是字符串 → 原样作 body 与签名输入；`''`/`None` → body 为空、签名输入为空。
- 签名串 `c = api + body`，其中 `api` 是**含查询串的路径**（GET 请求用拼接后的路径签名）。`x4` 标签：对象 → `object`，非空字符串 → `string`，其余空串。
- `X-t` 是签名器算完 MNS 后采样的毫秒（`sign.js:191`），不等于 `sign_context['now']`。

### 2.3 业务签名头模板（`sec_domain=False`）

来源 `xhs_utils/xhs_pc/params.py:362-402`，再经 2.2 第 7 步改写语言：

| 头 | 取值 |
|---|---|
| `referer` | `https://www.xiaohongshu.com/` |
| `x-t` / `x-s-common` / `x-s` | 签名输出 |
| `user-agent` | `sign_context['userAgent']`（默认模板 UA） |
| `accept` | `application/json, text/plain, */*` |
| `accept-language` | `zh-CN,zh;q=0.9` |
| `origin` | `https://www.xiaohongshu.com` |
| `priority` | `u=1, i` |
| `sec-fetch-dest` / `sec-fetch-mode` / `sec-fetch-site` | `empty` / `cors` / `same-site` |
| `x-xray-traceid` | 32 位十六进制：`((now_ms << 23) \| seq)` 取低 64 位补零到 16 位，再接 64 位随机数补零到 16 位（`params.py:238-246`） |
| `x-b3-traceid` | 16 个字符，取自 `abcdef0123456789`（`params.py:131-135`） |
| `sec-ch-ua-platform` / `sec-ch-ua` / `sec-ch-ua-mobile` | `"Windows"` / `sign_context['secChUa']` / `?0` |
| `content-type` | `application/json;charset=UTF-8`，仅当 `data not in ('', None)`（字典 `{}` 也算有 body） |

### 2.4 安全域头模板（`sec_domain=True`，`apis/xhs_pc_login_apis.py:124-143`）

| 头 | 取值 |
|---|---|
| `sec-ch-ua-platform` | `"Windows"` |
| `referer` | `https://www.xiaohongshu.com/` |
| `sec-ch-ua` | `sign_context['secChUa']` |
| `sec-ch-ua-mobile` | `?0` |
| `user-agent` | `sign_context['userAgent']` |
| `accept` | `application/json, text/plain, */*` |
| `accept-language` | `zh-CN,zh;q=0.9` |
| `origin` | `https://www.xiaohongshu.com` |
| `priority` | `u=1, i` |
| `sec-fetch-dest` / `sec-fetch-mode` / `sec-fetch-site` | `empty` / `cors` / `same-site` |
| `content-type` | `application/json;charset=UTF-8`，仅非 GET |

### 2.5 线上请求头顺序（`xhs_utils/xhs_pc/params.py:25-62,405-431`）

`build_pc_login_headers(headers, cookies, kind)` 按下表重排并拼入 Cookie；请求头里没有 `content-type` 时把它从顺序表里去掉；出现顺序表之外的请求头直接抛错（见 `03-session-state.md` 2.4）。

| `kind` | 顺序 |
|---|---|
| 导航 | `upgrade-insecure-requests, user-agent, sec-ch-ua, sec-ch-ua-mobile, sec-ch-ua-platform, accept, accept-encoding, accept-language, cookie, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site, sec-fetch-user`（`cookie` 可缺省） |
| `honeypot` | `sec-ch-ua-platform, referer, user-agent, accept, sec-ch-ua, content-type, sec-ch-ua-mobile, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `security` | `sec-ch-ua-platform, referer, sec-ch-ua, sec-ch-ua-mobile, x-t, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `sem` | `sec-ch-ua-platform, referer, sec-ch-ua, sec-ch-ua-mobile, x-t, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `post` | `sec-ch-ua-platform, referer, sec-ch-ua, x-xray-traceid, sec-ch-ua-mobile, x-t, x-b3-traceid, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `get` | `sec-ch-ua-platform, referer, sec-ch-ua, x-xray-traceid, sec-ch-ua-mobile, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `get-login-mode` | `sec-ch-ua-platform, x-login-mode, referer, sec-ch-ua, x-xray-traceid, sec-ch-ua-mobile, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |

导航请求头取值（`get_common_headers`，`params.py:283-305`）：`upgrade-insecure-requests: 1`；`user-agent` 默认模板 UA；`sec-ch-ua` 同 `PC_SEC_CH_UA`；`sec-ch-ua-mobile: ?0`；`sec-ch-ua-platform: "Windows"`；`accept: text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7`；`accept-language: zh-CN,zh;q=0.9`；`priority: u=0, i`；`sec-fetch-dest: document`；`sec-fetch-mode: navigate`；`sec-fetch-site: none`；`sec-fetch-user: ?1`。

### 2.6 Cookie 合并与线上 Cookie 头

- `_cookies_for_url(url, cookies)`（`apis/xhs_pc_login_apis.py:151-155`）：`HostCookieStore.cookies_for_url(url, cookies)`，语义见 `03-session-state.md` 2.3。只有 `acw_tc` 是主机级，其余 Cookie 对所有主机共享。
- `_merge_response_cookies(cookies, response, append_shared=())`（`:226-232`）：把响应的 `Set-Cookie` 合并进登录用的 `cookies` 字典与主机存储，再把整个字典写回 `profile`。`acw_tc` 只进主机存储。
- 登录成功类响应额外传 `append_shared=('web_session', 'id_token', 'x-rednote-datactry', 'x-rednote-holderctry')`（`:700-705,832-837`）：这四个若被重新下发，会移到 Cookie 顺序的末尾。
- 请求里显式不带 Cookie 的情况只有两处：首次导航、`sem_sdk`。

## 3. 冷启动链 `generate_init_cookies`（`apis/xhs_pc_login_apis.py:548-569`）

```text
navigation_cookies = {}
profile = _new_profile(navigation_cookies)                 # 空档案
_initialize_navigation(navigation_cookies)                 # 步骤 1
ts = now_ms；a1 = generate_a1()；web_id = generate_web_id(a1)
cookies = initial_pc_cookies(a1, web_id, ab_request_id=navigation_cookies['abRequestId'],
                             timestamp_ms=ts, loadts_ms=ts + randint(50, 200),
                             web_build=self.web_build 或 None)        # 步骤 2
profile = _new_profile(cookies)；profile_data=''；_webprofile_reported=False；_login_b1=''
_initialize_security(cookies)                              # 步骤 3-8
_activate(cookies)                                         # 步骤 9
return cookies
```

要点：

- 步骤 1 收到的导航 Cookie **除 `abRequestId` 外全部丢弃**（`cookies` 是只含 7 个键的新字典）。主机存储里若留有 `www.xiaohongshu.com` 的 `acw_tc`，它只会发给 `www`。
- 步骤 2 新建档案后 `mns_seq` 从 0 重新计数；下表的 `seq` 即从 1 开始。
- `loadts = ts + [50, 200]` 的随机整数；`ets = normalize_ets_timestamp(ts)`；两者相差 50–200 毫秒。

### 3.1 逐步规格

| # | 请求 | `seq` | 档位 / 材料（`envConst`） | b1 → `x8` | `dsl_pair` | 请求头 | Cookie | Body |
|---|---|---|---|---|---|---|---|---|
| 1a | GET `https://www.xiaohongshu.com/` | — | 不签名 | — | — | 导航 | 无 | 无 |
| 1b | GET `https://www.xiaohongshu.com/explore` | — | 不签名 | — | — | 导航 | `www` 主机视角 | 无 |
| 3 | POST `https://as.xiaohongshu.com/api/p/pj` | — | 不签名 | — | — | `honeypot` | `as` 主机视角 | `{"callFrom":"xhs-pc-web"}` |
| 4 | POST `https://edith.xiaohongshu.com/api/redcaptcha/v2/getconfig` | 1 | `0201` / `security_initial`（1322） | `''` → `null` | `null;{_dsl}` | `post` | `edith` 主机视角 | `{}` |
| 5 | GET `https://pages.xiaohongshu.com/data/sem_sdk` | 2 | `0201` / `security_initial` | `''` → `null` | `null;{_dsl}` | `sem` | **无** | 无 |
| 6 | POST `https://as.xiaohongshu.com/api/sec/v1/scripting` | 3 | `0201` / `security_initial` | `''` → `null` | `null;{_dsl}` | `security` | `as` 主机视角 | `{"callFrom":"web","callback":"","type":"ds","appId":"xhs-pc-web"}` |
| 7 | POST `https://as.xiaohongshu.com/api/sec/v1/sbtsource` | 4 | `0201` / `security_initial` | `''` → `null` | `null;{_dsl}` | `security` | `as` 主机视角 | `{"callFrom":"web","appId":"xhs-pc-web"}` |
| 8 | POST `https://as.xiaohongshu.com/api/sec/v1/scripting` | 5 | `0101` / `security_callback`（1332） | `''` → `null` | `null;{_dsl}` | `security` | `as` 主机视角 | `{"callFrom":"web","callback":"seccallback"}` |
| 9 | POST `https://edith.xiaohongshu.com/api/sns/web/v1/login/activate` | 6 | `0101` / `activate`（1335） | `''` → `null` | `{tiga_time};{_dsl}` | `post` | `edith` 主机视角 | `{"client_public_key_base64":"<44 字符>"}` |

三份材料的 `envFpTailHex`：`security_initial` = `f8536767c9b581635e0744fa8415`；`security_callback` 与 `activate` = `f9526767c9b581635e0744fa8415`。

**步骤 1：导航**（`_initialize_navigation`，`:523-546`）

- 1a：`allow_redirects=False`，不带 Cookie。合并响应 Cookie。
- 1b：同样不跟随重定向，Cookie 取 `www` 主机视角。合并响应 Cookie。
- 1c：`navigation_cookies['abRequestId']` 不存在 → `RuntimeError('initial www navigation did not issue abRequestId')`。
- 不检查状态码，不解析响应体。

**步骤 2：本地 Cookie**（`:552-566`）：见上文伪码。`self.web_build` 非空时作为 `webBuild`，否则用模板值 `6.57.6`。

**步骤 3：honeypot**（`_fetch_honeypot`，`:264-293`）

- 请求头取值：`sec-ch-ua-platform "Windows"`；`referer` `https://www.xiaohongshu.com/`；`user-agent` 与 `sec-ch-ua` 取模板 `release` 的值；`accept application/json, text/plain, */*`；`content-type application/json;charset=UTF-8`；`sec-ch-ua-mobile ?0`；`accept-language zh-CN,zh;q=0.9`；`origin https://www.xiaohongshu.com`；`priority u=1, i`；`sec-fetch-dest empty`；`sec-fetch-mode cors`；`sec-fetch-site same-site`。
- Body 是字节串 `{"callFrom":"xhs-pc-web"}`。不签名、不检查响应、不解析。

**步骤 4：redcaptcha**（`_fetch_redcaptcha`，`:295-318`）：`_signed_request_params(..., sec_domain=True, tier='0201', mns_profile='security_initial', include_trace_headers=True)`，再套 `post` 顺序。不检查响应。

**步骤 5：sem_sdk**（`_fetch_sem_sdk`，`:320-339`）：GET、`data=''`、`include_trace_headers=False`，因此只有安全域头加三个签名头，没有 `content-type`。`build_pc_login_headers(headers, None, kind='sem')`——**不发送任何 Cookie**。不检查响应。

**步骤 6：DS scripting**（`_initialize_security`，`:369-391`）

- 进入 `_initialize_security` 先确保 `self.dsl` 非空（为空则 `get_dsl`，GET `https://as.xiaohongshu.com/api/sec/v1/ds?appId=xhs-pc-web`，进程级 5 分钟缓存，见 `03-session-state.md` 3.10）。
- `_post_scripting(cookies, {"callFrom": "web", "callback": "", "type": "ds", "appId": "xhs-pc-web"}, tier='0201', mns_profile='security_initial')`（`:234-262`）。`_post_scripting` 固定 `sec_domain=True`、`include_trace_headers=False`、`kind='security'`。
- 响应：`res = resp.json()`；`not resp.ok or not res.get('success')` → `RuntimeError(res.get('msg') or f'scripting HTTP {resp.status_code}')`。
- 取 `res['data']['data']`（字符串），用 `_GETDSS_RE` = `function\s+getdss\s*\(\s*\)\s*\{\s*return\s+'(\d+)'`（`:43`）取第一处匹配；无匹配 → `RuntimeError('DS scripting response is empty or missing getdss()')`；`self.dsl = 匹配组 1`。

⚠️ 注意：从这里起 `_dsl` 以 scripting 响应里的 `getdss()` 值为准，覆盖此前懒取的 DS GET 值。

**步骤 7：sbtsource**（`_fetch_sbtsource`，`:341-365`）：`sec_domain=True`、`tier='0201'`、`mns_profile='security_initial'`、`include_trace_headers=False`、`kind='security'`。不检查响应。

**步骤 8：seccallback**（`:395-416`）

- `_post_scripting(cookies, {"callFrom": "web", "callback": "seccallback"}, tier='0101', mns_profile='security_callback')`；响应检查同步骤 6。
- `response_data = res['data'] or {}`；`sec_poison_id = str(response_data['secPoisonId'] or '')`；`scripting_code = str(response_data['data'] or '')`。
- `sec_poison_id` 为空或 `len(scripting_code) < 1000` → `RuntimeError('seccallback response is missing secPoisonId or program data')`。
- `websectiga = generate_websectiga(scripting_code, profile={'userAgent': 模板 UA, 'platform': 'Win32', 'pageUrl': 'https://www.xiaohongshu.com/explore'})`（`xhs_utils/xhs_pc/runtime.py:217-269`）：
  - `len(code) < 1000` → `ValueError('scripting code is empty or truncated')`；
  - 子进程输入 `{code, userAgent, platform, pageUrl, timeoutMs: 15000}`（`max(1000, 20000 * 0.75)`），外层超时 20 秒；
  - 逐行找以 `{` 开头的 JSON 行，`websectiga` 字段须 `fullmatch` `^[0-9a-f]{64}$`（忽略大小写），**原样返回，不转小写**；
  - 失败文案：`RuntimeError('websectiga runtime failed to start: {exc}')`、`'websectiga runtime failed: {message[:500]}'`、`f'websectiga runtime output invalid: {(proc.stdout or "")[:300]}'`
- 写入：`cookies['websectiga']`、`cookies['sec_poison_id']`；`profile.update_cookies(cookies)`（`websectiga` 新增 → `mark_tiga_updated()`，`last_tiga_update_time = now`）；再 `tiga_time = profile.mark_tiga_updated()`（又一次取当前毫秒）；`session.dsllt = tiga_time`。
- 自此 `last_tiga_update_time` 非零，后续请求的 `dsl_pair` 变为 `"{dsllt};{_dsl}"`，且 `dsllt` 就是这里的 `tiga_time`。

**步骤 9：activate**（`_activate`，`:420-469`）

- `handshake = create_web_ssk_handshake()`（X25519，见第 6 节）；Body `{"client_public_key_base64": handshake['client_public_key_base64']}`。
- `_signed_request_params(cookies, api, payload, tier='0101', mns_profile='activate')`——`sec_domain=False`、`include_trace_headers=True`（默认），再套 `post` 顺序。它与步骤 4 的 redcaptcha 一样带 `x-xray-traceid`、`x-b3-traceid` 并用 `post` 顺序；区别只在其余请求头来自业务模板（2.3）而非安全域模板（2.4）——对 POST 而言两套模板的取值逐项相同，线上请求头因此完全同构。
- 响应：`not resp.ok or not res.get('success')` → `RuntimeError(res.get('msg') or f'login/activate HTTP {resp.status_code}')`。
- `data = res['data'] or {}`：
  - `session` 字段非空 → `cookies['web_session'] = 该值` 并写回 profile；此时若仍无 `web_session` → `RuntimeError('login/activate did not issue visitor web_session')`。
  - `ssk` 字段为空 → `RuntimeError('login/activate did not issue encrypted SSK')`。
  - `ssk = accept_web_ssk(handshake['private_key_base64'], encrypted_ssk)`。
  - `local_storage['webSsk'] = json.dumps({'xhs-pc-web': ssk}, ensure_ascii=False, separators=(',', ':'))`，即 `{"xhs-pc-web":"<44 字符 base64>"}`；`profile.update_storage(local_storage=...)`。
  - `profile.mark_fingerprint_ready(True)`——此后自动档位全部解析为 `0301`。
- 返回 `data`。任何异常直接上抛（由 `qrcode_login`/`phone_login` 的第 1 步捕获）。

**冷链各步的响应处理与失败行为汇总**

| 步骤 | 是否检查状态 | 从响应提取 | 写入 | 失败行为 |
|---|---|---|---|---|
| 1a / 1b | 否 | 仅 `Set-Cookie` | 登录 Cookie 字典与主机存储；除 `abRequestId` 外在步骤 2 被丢弃 | 不检查响应；1c 缺 `abRequestId` 时抛 `RuntimeError` |
| 3 honeypot | 否 | 仅 `Set-Cookie` | 同上 | 不检查 |
| 4 redcaptcha | 否 | 仅 `Set-Cookie` | 同上；`mns_seq` 加 1 | 不检查 |
| 5 sem_sdk | 否 | 仅 `Set-Cookie`（归 `pages.xiaohongshu.com` 主机） | 同上 | 不检查 |
| 6 DS scripting | 是：`resp.ok` 且 `res['success']` | `res['data']['data']` 里的 `getdss()` 数字串 | `self.dsl` | `RuntimeError`：响应 `msg` / `scripting HTTP {状态码}` / `DS scripting response is empty or missing getdss()` |
| 7 sbtsource | 否 | 仅 `Set-Cookie` | 同上 | 不检查 |
| 8 seccallback | 是：同步骤 6 | `res['data']['secPoisonId']`、`res['data']['data']`（程序） | `cookies['websectiga']`、`cookies['sec_poison_id']`、`last_tiga_update_time`、`dsllt` | `RuntimeError`：响应文案 / `seccallback response is missing secPoisonId or program data` / websectiga 生成失败 |
| 9 activate | 是：同步骤 6 | `res['data']['session']`、`res['data']['ssk']` | `cookies['web_session']`、`local_storage['webSsk']`、`fingerprint_ready=True` | `RuntimeError`：响应文案 / `login/activate did not issue visitor web_session` / `login/activate did not issue encrypted SSK` / 解密失败 |

步骤 6、8、9 都会先 `resp.json()`，响应体不是 JSON 时异常直接上抛（未捕获）。冷链中任何未捕获异常都由 `qrcode_login` / `phone_login` 的第 1 步统一捕获并返回 `None`。

### 3.2 冷链里的状态写入汇总

| 时刻 | 写入 |
|---|---|
| 步骤 2 | `loadts/dsllt/ets`、`webBuild`、`fingerprint_ready=False`、`last_tiga_update_time=0`、`seq=0` |
| 步骤 6 | `self.dsl`（scripting 返回的 `getdss()` 值） |
| 步骤 8 | `websectiga`、`sec_poison_id`、`last_tiga_update_time`、`dsllt` |
| 步骤 9 | 访客 `web_session`、`local_storage['webSsk']`、`fingerprint_ready=True` |
| 每次签名 | `mns_seq += 1` |

## 4. webprofile：`ensure_webprofile` 与 `_fetch_gid`

`ensure_webprofile(cookies)`（`:571-578`）：`gid = _fetch_gid(cookies)`；为假 → `RuntimeError('webprofile succeeded without issuing gid')`；`cookies['gid'] = gid`；写回 profile；返回 `gid`。

`_fetch_gid(cookies)`（`:471-521`）：

1. `_webprofile_reported` 为真且 `cookies['gid']` 存在 → 直接返回（幂等）。
2. `api = '/api/sec/v1/shield/webprofile'`；`profile_data` 为空时生成一次并缓存：`generate_profile_data(**profile.profile_data_options())`。
   - `profile_data_options()`（`xhs_utils/xhs_pc/state.py:640-657`）给出 `fields`（默认空，由 profile.js 叠加模板）、`timestamp_ms`（当前毫秒）、`ets`、`document_cookie`、`time_origin`（`loadts + (-2618.8)`），可选 `i12_seed`、`telemetry_fi`。
   - 输出门禁（`xhs_utils/xhs_pc/runtime.py:272-343`）：`sdkVersion == '4.4.3'`、`length == len(value)`、`algorithm == 'base64-des-ecb-zero-padding-hex'`、值匹配 `^[0-9a-f]{10000,200000}$`；子进程超时 10 秒。
   - ⚠️ 已确认：profile.js 输出的 `sdkVersion` 恒取模板 JSON 的 `release.webProfileSdkVersion`（`4.4.3`，`xhs_utils/xhs_pc/js/profile.js:128`），与 Python 侧按 `web_build` 改写的 `release` 无关；而 Body 里的 `sdkVersion` 字段取 Python 侧的 `profile.release['webProfileSdkVersion']`（`web_build` 为 `6.32.2` 时是 `4.3.7`）。两者可能不一致。门禁不过时抛 `RuntimeError(f'profileData runtime output invalid: {(proc.stdout or "")[:300]}')`。
3. Body 键序：`platform`（`"Windows"`）、`sdkVersion`（模板 `release['webProfileSdkVersion']`，即 `4.4.3`）、`svn`（`"2"`）、`profileData`。
4. 签名：`sec_domain=True`、`tier='0301'`、`mns_profile='webprofile'`（`envConst` 1358）、`include_trace_headers=False`、`include_b1=True`——这是**第一次**生成 `_login_b1`（`login` 档，`now = loadts + 1839`）。
5. 请求：POST `https://as.xiaohongshu.com/api/sec/v1/shield/webprofile`，`security` 顺序，Cookie 取 `as` 主机视角。
6. 响应：`resp.ok and (res.get('success') is True or res.get('code') == 0)` 时，从合并后的 Cookie 里取 `gid`；取不到返回 `None`；取到则 `profile.mark_profile_reported()`、`_webprofile_reported = True` 并返回 `gid`。其余情况返回 `None`。
7. 整个"发送 + 解析"包在 `try` 里，任何异常只记 `logger.debug(f'fetch gid failed: {e}')` 并返回 `None`。

## 5. 二维码登录

### 5.1 `generate_qrcode(cookies)`（`:580-619`）

- POST `https://edith.xiaohongshu.com/api/sns/web/v1/login/qrcode/create`，Body `{"qr_type": 1}`。
- 签名：`tier='0301'`、`mns_profile='qrcode_create'`（1350）、`include_b1=False`（**显式不带 b1**，`x8` 为 `null`）、`include_trace_headers=True`；`post` 顺序；Cookie 取 `edith` 主机视角。
- 不检查 HTTP 状态。`res = resp.json()`；`success` 为假 → `(False, res.get('msg', '未知错误'), None)`。
- `data = res['data'] or {}`；`qr_id`、`code`、`url` 三个键不全 → `(False, res.get('msg', '二维码响应缺少必要字段'), {'cookies': cookies, 'res_json': res})`。
- 成功 → `(True, '成功', {'cookies': cookies, 'qr_id': data['qr_id'], 'code': data['code'], 'qr_url': data['url']})`。

### 5.2 `check_qrcode_status(qr_id, code, cookies)`（`:621-660`）

- POST `https://edith.xiaohongshu.com/api/qrcode/userinfo`，Body `{"qrId": qr_id, "code": code}`。
- 签名：`tier='0301'`、`mns_profile='qrcode_poll'`（1351）；b1 走 2.2 的默认策略——首次预检查时 `_login_b1` 尚空，`x8` 为 `null`；webprofile 之后的轮询带 b1。`post` 顺序。
- 不检查 `success`，只看 `res['data']['codeStatus']`：为 `None` → `(False, res.get('msg', '二维码状态响应缺少 codeStatus'), cookies)`。
- `codeStatus == 2` → 先调 `_login_by_qrcode_status` 完成登录（可能抛异常），再返回 `(True, '验证成功', cookies)`。
- 状态映射：`0` → `(False, '请扫描二维码')`；`1` → `(False, '请确认登录')`；`2` → `(True, '验证成功')`；`3` → `(False, '二维码已过期')`；其他 → `(False, f'未知状态: {status}')`。

### 5.3 `_login_by_qrcode_status(qr_id, code, cookies)`（`:662-739`）

1. 生成一对**新的** X25519 密钥（Python 侧 `ssk.generate_private_key`，见第 6 节）。
2. 查询参数按插入序：`qr_id`、`code`、`client_public_key_base64`；`splice_str` 用默认 `urlencode`，因此公钥里的 `+` `/` `=` 分别编码为 `%2B` `%2F` `%3D`。签名输入的 `api` 是拼接后的完整路径 `/api/sns/web/v1/login/qrcode/status?qr_id=...&code=...&client_public_key_base64=...`。
3. `visitor_session = cookies['web_session']`（用于事后判断是否仍是访客）。
4. 签名：GET、`tier='0301'`、`mns_profile='qrcode_poll'`；`headers['x-login-mode'] = ''`；`get-login-mode` 顺序；Cookie 取 `edith` 主机视角。
5. GET `https://edith.xiaohongshu.com` + 拼接路径，超时 15 秒；合并响应 Cookie（带 `append_shared` 四项）。
6. `not res.get('success') or res['data']['code_status'] != 2` → `RuntimeError(res.get('msg') or '二维码最终登录状态无效')`。
7. `login_info = res['data']['login_info'] or {}`；`session = str(login_info['session'] or '')`：
   - 非空：`cookies.pop('web_session', None)` 后重新写入（移到字典末尾），并写回 profile；
   - 为空：若当前没有 `web_session` 或它仍等于 `visitor_session` → `RuntimeError('二维码登录响应缺少正式 web_session')`。
8. `encrypted_ssk = str(login_info['ssk'] or '')`；非空时尝试 `decrypt_ssk_base64(login_private_key, encrypted_ssk, server_public_key=SERVER_PUBLIC_KEY_9_43_1)`：
   - 成功：`self.local_storage['webSsk'] = json.dumps({'xhs-pc-web': ssk_b64})`——注意这里是**默认分隔符**，产物为 `{"xhs-pc-web": "..."}`（冒号后带空格），与 activate 的紧凑写法不同；日志 `'webSsk 已解密并存入 local_storage'`。
   - 抛 `ValueError`：只告警 `f'ssk 解密失败（web 服务器公钥可能不同于 App 9.43.1）: {exc}'`，不阻断。
9. 返回 `cookies`。

⚠️ 已确认（代码事实）：第 8 步只写 `XHSLoginApi.local_storage`，**没有**调用 `profile.update_storage`；而 `XHSPcAuth.from_qrcode_login` 构造 Auth 时只带走 `login.profile`。因此扫码得到的正式 SSK 不会进入签名状态，第 5 步验收与之后的业务请求仍使用 activate 阶段的访客 SSK。

### 5.4 `qrcode_login(show_in_terminal=True, timeout_seconds=180, poll_interval=2.0)`（`:875-949`）

| 阶段 | 动作 | 失败行为 |
|---|---|---|
| `[1/5] 正在初始化匿名设备...` | `generate_init_cookies()` | 任何异常：`logger.error(f'匿名设备初始化失败: {exc}')` → 返回 `None` |
| `[2/5] 正在获取二维码...` | `generate_qrcode(cookies)`；`cookies = qr_data['cookies']` | 失败：`logger.error(f'获取二维码失败: {msg}')` → `None` |
| `[3/5] 正在验证本地指纹环境...` | ① 预检查轮询 `check_qrcode_status`；② `ensure_webprofile` | ① 返回成功 → `'二维码在展示前已被确认，拒绝复用异常登录状态'` → `None`；① 文案不是 `'请扫描二维码'` → `f'二维码预检查状态异常: {msg}'` → `None`；任何异常 → `f'匿名指纹验收失败，未进入扫码阶段: {exc}'` → `None` |
| 展示 | 日志 `'请使用小红书APP扫描以下二维码:'`；按参数渲染终端或图片二维码 | — |
| `[4/5] 等待扫码和手机确认...` | 轮询，见下 | 见下 |
| `[5/5] 验证正式登录状态...` | `get_user_info(cookies)` | 不通过 → `'正式会话验证失败，拒绝返回访客 Cookie'` → `None` |
| 完成 | 日志 `f'用户: {nickname 或 "未知"} (RedID: {red_id 或 "未知"})'`、`'登录成功，Cookie 已通过返回值交给调用方'`；返回 `cookies_to_str(cookies)` | — |

浏览器顺序约束（`:896-908`）：创建二维码 → 首次匿名轮询 → webprofile → 才展示二维码。

轮询规则（`:920-938`）：

- `deadline = time.monotonic() + max(1.0, float(timeout_seconds))`。
- `while time.monotonic() < deadline:` 每轮调 `check_qrcode_status`；成功即 `break`；文案为 `'二维码已过期'` → 记错误并返回 `None`；否则 `time.sleep(max(0.5, float(poll_interval)))`。
- 循环自然结束（超时）→ `'等待扫码超时，请重新生成二维码'` → `None`。
- 轮询抛异常 → `f'二维码状态检查失败: {exc}'` → `None`。
- 实际间隔 = 单次请求耗时 + 2.0 秒；总时长上限 180 秒。

### 5.5 `get_user_info(cookies)`（`:741-759`）

- GET `https://edith.xiaohongshu.com/api/sns/web/v2/user/me`；签名走默认策略——档位自动解析为 `0301`（`fingerprint_ready` 已真），材料取 `steadyContent`（`envConst` 1352，**不是**登录专用材料）；b1 为缓存的 `_login_b1`；`get` 顺序；Cookie 取 `edith` 主机视角。
- 返回 `(res.get('success', False), res.get('data', {}), cookies)`。
- 验收条件（`:942`）：`success` 为真 **且** `user_info.get('guest') is not False` 不成立，即 `guest` 必须是布尔 `False`（JSON `false`）；缺失、`0`、`None` 都不通过。

### 5.6 终端二维码（`:858-873`）

- 库：Python `qrcode`（`requirements.txt` 未固定版本）。
- 终端：`qrcode.QRCode(box_size=1, border=1)`、`add_data(url)`、`make(fit=True)`、`print_ascii(invert=True)`，输出到标准输出。
- 图片：`qrcode.QRCode(box_size=10, border=4)`、`make_image(fill_color="black", back_color="white")`、`img.show()`（交给系统看图程序）。

⚠️ 未确认：`qrcode` 的默认纠错等级、掩码选择与 `print_ascii` 的具体字符画（半块字符）属于库行为，未固定版本也未执行验证。二维码渲染不影响协议字节，重写时可用任意等价渲染。

## 6. 手机号登录

### 6.1 `send_phone_code(phone, cookies, zone='86')`（`:761-780`）

- 查询参数按插入序 `phone`、`zone`、`type`（固定 `login`）；GET `https://edith.xiaohongshu.com/api/sns/web/v2/login/send_code?phone=...&zone=86&type=login`。
- 签名：默认策略（`0301` / `steadyContent` / 带 b1）；`get` 顺序；Cookie 取 `edith` 主机视角。
- 返回 `(res.get('success', False), res.get('msg', ''), res)`。

### 6.2 `login_by_phone(phone, code, cookies, zone='86')`（`:782-852`）

1. **校验验证码**：GET `/api/sns/web/v1/login/check_code?phone=...&zone=86&code=...`（参数序 `phone`、`zone`、`code`），签名与顺序同 6.1。
   - `success` 为假 → `(False, res.get('msg', '验证码验证失败'), {'cookies': cookies})`。
   - `res['data']['mobile_token']` 为空 → `(False, res.get('msg', '验证码响应缺少 mobile_token'), {'cookies': cookies, 'res_json': res})`。
2. **换取会话**：生成一对新的 X25519 密钥；POST `https://edith.xiaohongshu.com/api/sns/web/v2/login/code`，Body 键序 `mobile_token`、`zone`、`phone`、`client_public_key_base64`。签名：默认策略，`post` 顺序。
   - 合并响应 Cookie（带 `append_shared` 四项）。
   - `success` 为假 → `(False, res.get('msg', '登录失败'), {'cookies': cookies})`。
   - `res['data']['session']` 为空 → `(False, res.get('msg', '登录响应缺少 session'), {'cookies': cookies, 'res_json': res})`。
   - `cookies.pop('web_session', None)` 后写入正式 `session`；写回 profile；返回 `(True, '成功', {'cookies': cookies, 'res_json': res})`。

⚠️ 已确认：手机号链路**不读取、不解密、不存储**响应里的 `ssk`（`:840-852` 无相关代码），尽管 `:808-809` 的注释提到它会返回加密 SSK。登录后 `local_storage['webSsk']` 仍是 activate 阶段的访客 SSK，且此处生成的私钥被丢弃。

### 6.3 `phone_login()`（`:951-986`）

| 阶段 | 动作 | 失败行为 |
|---|---|---|
| `[1/5] 正在初始化匿名设备...` | `generate_init_cookies()` + `ensure_webprofile()`（同一 `try`） | `logger.error(f'匿名设备验收失败，未发送验证码: {exc}')` → `None` |
| 输入 | `phone = input('请输入手机号: ')` | — |
| `[2/5] 正在发送验证码...` | `send_phone_code(phone, cookies)` | 失败：`logger.error(f'发送失败: {msg}')` → `None`；成功日志 `'验证码已发送'` |
| 输入 | `code = input('请输入验证码: ')` | — |
| `[3/5] 正在验证...` | `login_by_phone(phone, code, cookies)`；`cookies = result['cookies']` | 失败：`logger.error(f'验证失败: {msg}')` → `None` |
| `[4/5] 正在合并正式会话...` | `get_user_info(cookies)`，验收条件同 5.5 | `'正式会话验证失败，拒绝返回访客 Cookie'` → `None` |
| `[5/5] 登录成功...` | 成功日志 `'[5/5] 登录成功，Cookie 已通过返回值交给调用方'`；返回 `cookies_to_str(cookies)` | — |

手机号链路没有预检查轮询、没有重试；`send_phone_code` 与 `login_by_phone` 抛出的异常（网络、JSON 解析等）不会被捕获，直接上抛。

## 7. X25519 与 SSK

两条链路用两套实现，但公钥编码与服务器公钥常量一致。

### 7.1 密钥对生成与公钥编码

| 链路 | 实现 | 私钥 | 公钥 |
|---|---|---|---|
| activate（步骤 9） | Node `xhs_utils/xhs_pc/js/web_ssk.js:32-40`，经 `create_web_ssk_handshake()`（`xhs_utils/xhs_pc/runtime.py:192-197`）调用 | `crypto.generateKeyPairSync('x25519')` 的 PKCS#8 DER 的**末 32 字节**，标准 base64（44 字符，带填充） | SPKI DER 的末 32 字节，标准 base64（44 字符，以 `=` 结尾） |
| 二维码 status / 手机号 `login/code` | Python `xhs_utils/xhs_core/ssk.py:28-43` | 32 个随机字节后钳位：`private[0] &= 248`、`private[31] = (private[31] & 127) \| 64` | X25519 公钥的原始 32 字节做 `base64.b64encode`，ASCII，44 字符 |

DER 前缀常量（`web_ssk.js:5-6`）：PKCS#8 `302e020100300506032b656e04220420`；SPKI `30a300506032b656e032100`。

公钥都是**原始 32 字节 + 标准 base64 + 单个 `=` 填充 + 无换行**。

`client_public_key_base64` 的传递位置：

- activate：POST JSON body 的同名字段。
- 二维码最终状态：GET 查询串的第三个参数（见 5.3）。
- 手机号：POST JSON body 的第四个字段（见 6.2）。

### 7.2 服务器公钥常量

| 位置 | 表示 | 值 |
|---|---|---|
| `web_ssk.js:7-10` | base64 | `Kr0iygsCu3inYJNXCL4k4JuzaYQ2afI1xbwc7BH6sm8=` |
| `xhs_utils/xhs_core/ssk.py:21-23` | 十六进制 | `2abd22ca0b02bb78a760935708be24e09bb369843669f235c5bc1cec11fab26f`（`SERVER_PUBLIC_KEY_9_43_1`） |

两者是同一个 32 字节公钥（已用标准库解码核对一致）。登录态下发的 `ssk`（`login_info.ssk`）用 Python 侧的 `SERVER_PUBLIC_KEY_9_43_1` 解密；activate 下发的 `ssk` 用 JS 侧同名常量。

### 7.3 解密

密文布局：`nonce[12] || ciphertext[N] || GCM tag[16]`，AES-256-GCM，密钥为 X25519 共享密钥（32 字节），无 AAD、无 KDF。

Node 侧 `acceptSsk`（`web_ssk.js:42-57`）：base64 解码后总长 `< 28` → `Error('encrypted SSK is truncated')`；认证失败由 `decipher.final()` 抛出；明文长度 `< 32` → `Error('decrypted SSK is too short')`；返回**整段明文**的 base64。Python 包装层（`xhs_utils/xhs_pc/runtime.py:200-214`）在 `ssk_base64` 为空时抛 `RuntimeError('webSsk acceptance returned an empty secret')`；缺少任一键时 `RuntimeError('webSsk handshake output is missing key material')`。

Python 侧 `decrypt_ssk_base64`（`ssk.py:69-75`）更严格：

1. 入参必须是匹配 `^[A-Za-z0-9+/]{79}=$` 的字符串，否则 `ValueError('encrypted SSK must be canonical 80-char base64')`。
2. 解码后必须恰好 60 字节，否则 `ValueError('encrypted 32-byte SSK must contain exactly 60 bytes')`。
3. 共享密钥计算失败或为全零 → `ValueError('invalid X25519 peer/shared secret')`。
4. `InvalidTag` → `ValueError('SSK authentication failed')`。
5. 返回 32 字节 SSK 的 base64（44 字符）。

### 7.4 解密后的存储与使用

- activate：`profile.local_storage['webSsk'] = '{"xhs-pc-web":"<base64>"}'`（紧凑 JSON）。`next_sign_context` 在该键为真时把它放进上下文 `webSsk`；签名器解析 JSON、取 `xhs-pc-web` 项、base64 解码（要求 ≥ 32 字节），随后给 `X-s` 追加 `x6`、`x7`（`xhs_utils/xhs_core/js/sign.js:32-65,172-188`）。
- 二维码：解密结果只写到 `XHSLoginApi.local_storage['webSsk']`（带空格的 JSON），不进 profile（见 5.3 的警示）。
- 手机号：不处理。

### 7.5 解密失败的处理

| 链路 | 行为 |
|---|---|
| activate | 任何失败（Node 异常、空结果）直接抛 `RuntimeError`，登录中止 |
| 二维码 | 捕获 `ValueError`，只告警，登录继续 |
| 手机号 | 不解密，无失败路径 |

## 8. 边界与异常汇总

| 文案 | 类型 | 触发 | 来源 |
|---|---|---|---|
| `initial_pc_cookies requires server-issued abRequestId` | `ValueError` | `abRequestId` 为空 | `xhs_utils/xhs_pc/state.py:61-62` |
| `initial www navigation did not issue abRequestId` | `RuntimeError` | 两次导航后仍无 `abRequestId` | `apis/xhs_pc_login_apis.py:545-546` |
| `scripting HTTP {status}` / `res['msg']` | `RuntimeError` | scripting 响应非 2xx 或 `success` 为假 | `:260-261` |
| `DS scripting response is empty or missing getdss()` | `RuntimeError` | DS scripting 无 `getdss()` | `:387-388` |
| `seccallback response is missing secPoisonId or program data` | `RuntimeError` | 缺 `secPoisonId` 或程序短于 1000 字符 | `:404-405` |
| `scripting code is empty or truncated` | `ValueError` | websectiga 程序短于 1000 字符 | `xhs_utils/xhs_pc/runtime.py:225-226` |
| `websectiga runtime ...` | `RuntimeError` | Node 执行失败或输出不是 64 位十六进制 | `xhs_utils/xhs_pc/runtime.py:253-269` |
| `login/activate HTTP {status}` / `res['msg']` | `RuntimeError` | activate 响应不成功 | `:449-450` |
| `login/activate did not issue visitor web_session` | `RuntimeError` | 无访客会话 | `:455-456` |
| `login/activate did not issue encrypted SSK` | `RuntimeError` | 无 `ssk` | `:457-459` |
| `webprofile succeeded without issuing gid` | `RuntimeError` | `ensure_webprofile` 拿不到 `gid` | `:574-575` |
| `fetch gid failed: {e}` | 仅 debug 日志 | webprofile 请求异常 | `:519-520` |
| `未知错误` / `二维码响应缺少必要字段` | 返回值文案 | 二维码创建失败 / 响应缺字段 | `:608-612` |
| `二维码状态响应缺少 codeStatus` | 返回值文案 | 轮询响应缺 `codeStatus` | `:647-648` |
| `二维码最终登录状态无效` | `RuntimeError` | 最终状态非 2 或 `success` 为假 | `:710-711` |
| `二维码登录响应缺少正式 web_session` | `RuntimeError` | 响应无正式会话 | `:721-722` |
| `二维码在展示前已被确认，拒绝复用异常登录状态` | 错误日志后返回 `None` | 预检查即成功 | `:902-904` |
| `二维码预检查状态异常: {msg}` | 错误日志后返回 `None` | 预检查文案不是"请扫描" | `:905-907` |
| `等待扫码超时，请重新生成二维码` | 错误日志后返回 `None` | 180 秒内未确认 | `:936-938` |
| `正式会话验证失败，拒绝返回访客 Cookie` | 错误日志后返回 `None` | `user/me` 的 `guest` 不是 `False` | `:942-944,978-981` |
| `验证码验证失败` / `验证码响应缺少 mobile_token` | 返回值文案 | `check_code` 失败 | `:801-805` |
| `登录失败` / `登录响应缺少 session` | 返回值文案 | `login/code` 失败 | `:841-845` |
| `XHS QR login did not return an authenticated Cookie` / `XHS phone login did not return an authenticated Cookie` | `RuntimeError` | 登录返回 `None` | `xhs_utils/xhs_pc/auth.py:481-483,515-517` |
| `bootstrap user/me failed: {msg}` / `bootstrap: user/me 未返回 user_id` | `RuntimeError` | 工厂收尾的 `user/me` 失败 | `apis/xhs_pc_apis.py:92-97` |

超时：HTTP 15 秒；DS GET 8 秒；Node 子进程 b1 10 秒、签名 30 秒、`web_ssk` 10 秒、websectiga 20 秒、profileData 10 秒；二维码总等待 180 秒、轮询间隔 2 秒。

## 9. 重写注意

1. **冷链里的签名请求全部显式指定档位**；自动档位只在 webprofile 之后生效（`user/me`、`send_code`、`check_code`、`login/code`），且此时 `fingerprint_ready` 已为真。
2. **`dsl_pair` 有两种形态**：seccallback 之前是 `null;{dsl}`，之后是 `{dsllt};{dsl}`。别把 `null` 写成空串。
3. **`_dsl` 在链条中途被替换**：DS scripting 的返回值覆盖懒取的 DS GET 值。
4. **b1 的三个状态**：空（webprofile 之前的全部请求、二维码创建）→ `x8: null`；`login` 档缓存值（webprofile、之后的轮询与登录请求、`user/me`）。Auth 建立后业务请求改用无缓存路径（见 `03-session-state.md` 3.11）。
5. **`sem_sdk` 不带 Cookie**；首次导航也不带。
6. **`acw_tc` 只回给签发它的主机**：`edith` 的不会发给 `as`。
7. **`append_shared` 会移动 Cookie 位置**：扫码/短信成功响应里若重发四个会话 Cookie，它们排到末尾。
8. **两处 JSON 序列化差异**：activate 的 `webSsk` 紧凑，二维码的带空格。若重写统一为一种，签名不受影响（签名器会解析 JSON），但 localStorage 快照字节不同。
9. **手机号链路丢弃 SSK、二维码链路不把 SSK 同步进 profile**——这是上游现状。重写时若要"修正"，属于有意偏离，需在对照表标注。
10. **`user/me` 用的是稳态材料 1352**，不是登录专用材料。
11. **二维码预检查是协议的一部分**：创建后、展示前必须先轮询一次，且其结果必须是 `codeStatus == 0`。
12. 所有日志文案用 `loguru` 输出；重写到 MCP stdio 模式时只能写 stderr。

## 10. 未确认清单

| 编号 | 事项 | 原因 |
|---|---|---|
| U1 | 导航、scripting、webprofile、activate、登录各接口的真实响应字段与 `Set-Cookie` | 仅能从消费方式反推 |
| U2 | `www` 导航实际下发哪些 Cookie（代码只保留 `abRequestId`） | 同上 |
| U3 | `curl_cffi` 对响应 Cookie 的解析语义 | 见 `03-session-state.md` U1 |
| U4 | 空值请求头 `x-login-mode: ''` 的上线形态 | 见 `03-session-state.md` U3 |
| U5 | `qrcode` 库的渲染细节 | 未固定版本，未执行 |
| U6 | 登录态 `ssk` 的服务器公钥是否与 App 9.43.1 常量相同 | 上游注释自述"暂用"并保留告警路径（`:724-726`） |
| U7 | `X-t` 与 `sign_context['now']` 的时间差是否被服务端校验 | 代码未体现 |

## 11. 来源索引

| 文件 | 行段 | 内容 |
|---|---|---|
| `apis/xhs_pc_login_apis.py` | 43、46-986 | 本文主体 |
| `xhs_utils/xhs_pc/params.py` | 13-23、25-62、131-135、200-234、238-246、283-305、362-431、500-570 | 常量、请求头顺序、签名入口、Body 规则 |
| `xhs_utils/xhs_pc/runtime.py` | 30-34、39-67、70-161、192-214、217-269、272-343 | Node 适配层与门禁 |
| `xhs_utils/xhs_pc/state.py` | 38-71、640-657 | `normalize_ets_timestamp`、`initial_pc_cookies`、`profile_data_options` |
| `xhs_utils/xhs_pc/auth.py` | 458-531 | 两个登录工厂 |
| `xhs_utils/xhs_pc/http.py` | 10-29 | 传输默认值 |
| `xhs_utils/xhs_core/ssk.py` | 21-75 | X25519 / AES-GCM |
| `xhs_utils/xhs_pc/js/web_ssk.js` | 5-57 | Node 侧握手与解密 |
| `xhs_utils/xhs_core/js/sign.js` | 32-65、115-134、172-191 | `webSsk` 消费、签名输入、`X-t` |
| `xhs_utils/xhs_core/js/xs_common.js` | 44-76 | `x8` 的 `null` 规则 |
| `xhs_utils/common_util.py` | 10、34-43 | `a1`、`webId` |
| `xhs_utils/http_util.py` | 1 | `REQUEST_TIMEOUT` |
| `apis/xhs_pc_apis.py` | 90-99 | `bootstrap` |
