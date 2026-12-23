# 01 · HTTP 线上形态：传输层、Cookie 存储、固定请求头、请求头顺序表

> 参考仓库：`/Users/kabishou11/媒体运营/_ref/Spider_XHS` @ `7b5a8f3`。`路径:行号` 相对仓库根目录。
> 标注约定：**[已确认]** 直接读自源码/数据；**[库源码]** 在线只读核对 curl_cffi `v0.15.0` 源码得出，未运行；**⚠️ 未确认** 推断或需实测。

---

## 1. 概述

HTTP 层由三部分组成：

1. **传输**：`BrowserHttpClient`（`xhs_utils/xhs_core/http.py`）封装一个 curl_cffi `Session`，用 Chrome 的 TLS/HTTP2 指纹发请求，**不**让 libcurl 自动补浏览器默认头、**不**把响应 Cookie 存进会话 jar。PC 与 Creator 各有一个子类只改默认值。
2. **请求头契约**：`ordered_wire_headers()` 把「模板头 + Cookie + Accept-Encoding」按一张**显式顺序表**重排，多一个少一个都抛异常。
3. **Cookie 状态**：`HostCookieStore`（`xhs_utils/xhs_core/cookies.py`）按 host 分桶保存 Cookie 并记住「首次出现顺序」，`cookies_for_url()` 据此为每个目标 host 生成有序 Cookie 映射。

调用关系：`XHS_Apis._request_params` → `generate_request_params`（签名 + 模板头）→ `cookies_for_url` → `build_pc_business_headers`（顺序表）→ `self.http.get/post`。登录链、直播链、Creator 链结构相同，只是换 builder。

本文件覆盖：`BrowserHttpClient`、`PcHttpClient`、`CreatorHttpClient`、`HostCookieStore`、全部固定头常量、**28 张请求头顺序表**（逐字）、RAP 白名单、`cache-control`/`pragma` 规则。

---

## 2. 输入与输出（函数签名）

### 2.1 `xhs_utils/xhs_core/http.py`

| 符号 | 签名 | 返回 / 副作用 | 行 |
|---|---|---|---|
| `DEFAULT_IMPERSONATE` | `'chrome146'` | — | :16 |
| `DEFAULT_ACCEPT_ENCODING` | `'gzip, deflate, br, zstd'` | — | :17 |
| `DEFAULT_HTTP_VERSION` | `'v2tls'` | — | :18 |
| `_cookie_header(cookies)` | `Any → str` | Cookie 头字符串；空输入 → `''` | :21-31 |
| `ordered_wire_headers(headers, *, order, cookies=None, accept_encoding=DEFAULT_ACCEPT_ENCODING, strict=True, optional=())` | → `dict[str, str]` | 有序 dict；契约不符抛 `RuntimeError` | :34-83 |
| `BrowserHttpClient(*, proxies=None, impersonate=DEFAULT_IMPERSONATE, accept_encoding=DEFAULT_ACCEPT_ENCODING, http_version=DEFAULT_HTTP_VERSION)` | 构造 | 创建 `curl_requests.Session` | :86-107 |
| `.request(method, url, *, headers=None, cookies=None, proxies=None, **kwargs)` | → curl_cffi `Response` | `kwargs` 原样透传（`data`/`json`/`multipart`/`timeout`/`allow_redirects`…） | :109-168 |
| `.get/.post/.put(url, **kwargs)` | → `Response` | 分别等价于 `.request('GET'/'POST'/'PUT', …)` | :170-177 |
| `.close()` | — | 关闭 Session | :179-180 |
| `.state_snapshot()` | → `dict` | `{'backend': 'curl_cffi', 'impersonate': …, 'httpVersion': …, 'defaultHeaders': False, 'cookieJarPersistence': False}` | :182-189 |

### 2.2 `xhs_utils/xhs_pc/http.py` / `xhs_utils/xhs_creator/http.py`

| 类 | 常量 | 行 |
|---|---|---|
| `PcHttpClient(BrowserHttpClient)` | `PC_IMPERSONATE = 'chrome146'`；`PC_ACCEPT_ENCODING = 'gzip, deflate, br, zstd'`；`PC_HTTP_VERSION = 'v2tls'`；构造参数仅 `*, proxies=None, impersonate=PC_IMPERSONATE` | xhs_pc/http.py:10-29 |
| `CreatorHttpClient(BrowserHttpClient)` | `CREATOR_IMPERSONATE = 'chrome150'`；`CREATOR_ACCEPT_ENCODING = 'gzip, deflate, br, zstd'`；`CREATOR_HTTP_VERSION = 'v2tls'`；构造参数仅 `*, proxies=None, impersonate=CREATOR_IMPERSONATE` | xhs_creator/http.py:13-32 |

### 2.3 `xhs_utils/xhs_core/cookies.py`

| 符号 | 签名 | 行 |
|---|---|---|
| `HOST_ONLY_COOKIE_NAMES` | `frozenset({'acw_tc'})` | :10 |
| `parse_cookie_kv(value)` | `Any → dict[str,str]`（保序） | :13-31 |
| `cookie_header(value)` | `Any → str` | :34-37 |
| `url_host(url)` | → 小写 hostname | :40-41 |
| `HostCookieStore(host_cookies=None)` | 构造 | :52-62 |
| `HostCookieStore.from_state(state)` | 类方法；`state = {'values': {host: {k: v}}, 'order': [[scope, host, name], …]}` | :65-78 |
| `.snapshot()` | → `{host: {name: value}}` | :92-96 |
| `.export_state()` | → `{'values': snapshot, 'order': [[scope, host, name], …]}`（按序号升序） | :98-103 |
| `.update(host_or_url, cookies)` | 副作用：写入该 host 的桶 | :105-113 |
| `.extract_host_only(shared: dict, source_url, names=HOST_ONLY_COOKIE_NAMES)` → `dict` | **原地**从 `shared` 弹出 host-only 名并登记其余名为 shared | :115-131 |
| `.cookies_for_url(url, shared)` | → 有序 `dict[str,str]` | :133-145 |
| `.merge_response(shared: dict, response, *, append_shared=())` → `dict` | 用 `response.cookies` 更新 `shared` 与 host 桶 | :147-171 |

---

## 3. 精确规则

### 3.1 `BrowserHttpClient` **[已确认]**

**构造**（:89-107）：保存 `proxies`、`impersonate`、`accept_encoding`、`http_version`（均 `str()` 化），然后

```
Session(proxies=proxies, impersonate=<impersonate>, default_headers=False,
        discard_cookies=True, http_version=<http_version>)
```

**`request()`**（:109-168）逐步：

1. 把 `headers` 复制进 `wire_headers`：键名保持原大小写；**键名小写等于 `authority` 的项丢弃**（:120-126）。值：`None` 保持 `None`，否则 `str(value)`。
2. `cookie = _cookie_header(cookies)`；若非空且 `wire_headers` 中没有小写 `cookie` 键 → 追加 `wire_headers['cookie'] = cookie`（:129-132）。**已有的显式 `cookie` 头优先。**
3. 若没有小写 `accept-encoding` 键 → 追加 `self.accept_encoding`（:133-134）。
4. **空 POST 的 content-type**：当 `method.upper()=='POST'` 且 `kwargs` 无 `json`、无 `multipart`，`data in (None, '', b'')`，且头里没有 `content-type` → 置 `wire_headers['content-type'] = None`（:136-154）。目的（源码注释 :147-153）：libcurl 对空 POST 会自动合成 `Content-Type: application/x-www-form-urlencoded`；curl_cffi 把 `None` 值映射成 `Content-Type:`，libcurl 据此**抑制**内置头；浏览器实抓的契约是 `Content-Length: 0` 且**没有** `Content-Type` 字段。
5. `request_proxies = self.proxies if proxies is None else proxies`（:156）。
6. 调用（:157-168）：`session.request(method.upper(), url, headers=wire_headers, proxies=request_proxies, impersonate=…, default_headers=False, discard_cookies=True, http_version=…, accept_encoding=self.accept_encoding, **kwargs)`。

`_cookie_header`（:21-31）：`None`/空 → `''`；`str` → 原样；`Mapping` → `'; '.join(f'{k}={v}')`；其他有 `.items()` 的对象同样处理；否则 `TypeError('transport cookies must be a string or mapping')`。

**curl_cffi 侧语义** **[库源码]**（v0.15.0 `requests/utils.py::set_curl_options`、`requests/session.py`）：

| 上游传法 | curl_cffi 行为 |
|---|---|
| `http_version='v2tls'` | `normalize_http_version('v2tls') → CurlHttpVersion.V2TLS` → `CURLOPT_HTTP_VERSION` |
| `impersonate='chrome146'/'chrome150'` + `default_headers=False` | `c.impersonate(impersonate, default_headers=False)`：只套 TLS/HTTP2 指纹，不注入浏览器默认头；不支持的值抛 `ImpersonateError` |
| 头值 `None` | 生成 `Name:` —— 注释「Explictly disable this header」 |
| 头值 `''` | 生成 `Name;` —— 注释「Add an empty valued header」 |
| 头遍历 | 按 `multi_items()` 顺序逐条转成 HTTPHEADER，重复名保留 |
| `Expect` | 总是被置空（`update_header_line("Expect", "", replace=True)`） |
| 自动 Content-Type | 仅在缺失时补：`json is not None` → `application/json`；`data` 为 dict 且 method ≠ POST → `application/x-www-form-urlencoded`；`data` 为非空 `str/bytes` → `application/octet-stream` |
| 空 `bytes` 体 | `POSTFIELDS=b""`、`POSTFIELDSIZE=0`（POST/PUT/PATCH 必设），即 `Content-Length: 0` |
| `discard_cookies=True` | `_parse_response` 里跳过把 `COOKIELIST` 写回会话 jar；`cookies=` 入参只是并入本次请求的 `Cookies` 对象 |
| Cookie 引擎 | 始终启用（`COOKIEFILE b""`，每次先 `COOKIELIST "ALL"` 清空），`cookies=` 以 Netscape morsel 喂入，由 libcurl 自己生成 Cookie 头 |
| `accept_encoding` | `CURLOPT_ACCEPT_ENCODING`（同时开启自动解压） |

⚠️ 未确认（需抓包）：两条路径同时存在时谁是最终线上值 —— (a) `headers` 里显式 `cookie` 与 Cookie 引擎生成的 `Cookie`（按 libcurl 惯例，自定义头存在时不再生成内置同名头，上游代码也依赖这一点）；(b) 显式 `accept-encoding` 头与 `CURLOPT_ACCEPT_ENCODING`（同上）。**重写建议**：只发显式头，值取顺序表产出的那一份。

### 3.2 `ordered_wire_headers()` 逐条校验 **[已确认]**（:34-83）

```
输入: headers(Mapping|None), order(小写头名序列), cookies, accept_encoding, strict=True, optional=()

1. values = { str(k).lower(): str(v)  for k,v in dict(headers or {}).items()  if str(k).lower() != 'authority' }
   注意: 值被 str() 化 —— 传 None 会变成字符串 'None'。
2. values.setdefault('accept-encoding', accept_encoding)         # 缺省才补
3. cookie = _cookie_header(cookies)
   if cookie: values['cookie'] = cookie                           # 覆盖已有的 cookie
   else:      values.pop('cookie', None)                          # 无 Cookie 时连显式的也删
4. normalized_order = [str(k).lower() for k in order]; optional_names = {…}
5. missing    = [k for k in normalized_order if k not in values and k not in optional_names]
6. unexpected = sorted(set(values) - set(normalized_order) - optional_names)
7. if missing or (strict and unexpected):
       raise RuntimeError('wire header contract drifted: missing={missing}, unexpected={unexpected}')
   （f-string 形式，例：missing=['content-type'], unexpected=['x-foo']；unexpected 按字母序）
8. result = {k: values[k] for k in normalized_order if k in values}   # 按表排序
9. for k in values: if k in optional_names and k not in result: result[k] = values[k]   # 可选项若不在表里则追加到末尾
10. return result
```

要点：
- `strict=False` 时只检查 `missing`。上游所有调用点都用默认 `strict=True`。
- `optional` 的两个作用：允许缺（不计入 `missing`）、允许不在表里（不计入 `unexpected`，并追加到末尾）。上游用法里可选项都在表中，实际只用到「允许缺」。
- 顺序表里出现但头里没有的键：直接不出现（如 GET 无 `content-type`）。**但**若该键不是 optional，则计入 `missing` 并抛错 —— 所以上游 builder 在调用前先把 `content-type` 从表里删掉（见 §3.5）。
- 返回的 dict 键为小写，即线上头名全小写。

### 3.3 `HostCookieStore` 全部语义 **[已确认]**

**内部状态**：
- `_values: {host: {name: value}}` —— host 专属桶（目前只放 `acw_tc`）。
- `_order: {(scope, host, name): seq}` —— 每个名字的登记序号；`scope ∈ {'shared', 'host'}`，shared 的 host 为 `''`。
- `_next_order` —— 自增计数。

**`_remember(scope, host, name, *, move=False)`**（:80-86）：`move=True` 先删旧序号；若键不存在则登记新序号。即：**首次登记决定位置，之后不变**，除非 `move`。

**构造**（:52-62）：对每个 `host`：`normalized = url_host(str(host)) or str(host).lower().strip()`（支持传 URL 或裸域名），非空则解析其 Cookie 值进 `_values[normalized]`，并按解析顺序登记 `('host', normalized, name)`。

**`from_state(state)`**（:65-78）：先用 `state['values']` 构造（此时会按 values 的迭代顺序登记一遍），若 `state['order']` 非空则**清空并按 `order` 列表重放**登记（每个元素须是三元组，否则跳过）。序号因此由导出时的顺序决定。

**`update(host_or_url, cookies)`**（:105-113）：host 解析同上，空则 `ValueError('host Cookie update requires a host or URL')`；解析 Cookie，逐项 `target[name] = value` 并 `_remember('host', host, name)`。

**`extract_host_only(shared, source_url, names=HOST_ONLY_COOKIE_NAMES)`**（:115-131）：遍历 `shared` 的键（list 快照）：名字在 `names` 内 → 从 `shared` **弹出**，若 `source_url` 有 host 则写入 `_values[host]` 并登记为 host 名；否则登记为 `('shared', '', name)`。返回**同一个** `shared` dict（被原地修改）。

**`cookies_for_url(url, shared)`**（:133-145）：

```
values = parse_cookie_kv(shared)
对 values 的每个名字 _remember('shared', '', name)          # 只登记不存在的，不改旧序
host = url_host(url)
combined = []
for name, value in values.items():                           # shared 桶
    combined.append((order[('shared','',name)], name, value))
for name, value in _values.get(host, {}).items():            # 该 url 的 host 桶
    _remember('host', host, name)
    combined.append((order[('host',host,name)], name, value))
combined.sort(key=序号)                                       # 稳定排序
return {name: value for _, name, value in combined}
```

语义：**同一 host 的专属 Cookie 与共享 Cookie 按首次出现顺序穿插**；`acw_tc` 在哪个 host 上首次出现，就只对那个 host 输出。若 `shared` 中同名键与 host 桶重名（理论上不会，因为 `extract_host_only` 已弹出），后者会覆盖前者（dict 构造时后写胜出，位置取先者）。

**`merge_response(shared, response, *, append_shared=())`**（:147-171）：

```
host = url_host(response.url)
_sync_shared(shared)                                   # 现有 shared 名先登记
for name, value in response.cookies.items():
    if name in HOST_ONLY_COOKIE_NAMES:
        if host: _values[host][name] = value; _remember('host', host, name)
        continue                                       # 不进 shared
    if name in append_shared and name in shared:
        shared.pop(name); _remember('shared', '', name, move=True)   # 挪到末尾
    else:
        _remember('shared', '', name)
    shared[name] = content
return shared
```

`append_shared` 的用途：PC 登录成功响应（二维码 `qrcode/status`、短信 `login/code`）把 `web_session`、`id_token`、`x-rednote-datactry`、`x-rednote-holderctry` **移到 Cookie 末尾**（apis/xhs_pc_login_apis.py:697-706, 829-838）。

**`parse_cookie_kv`（core 版，:13-31）**：`None` → `{}`；`Mapping` → 跳过 key/value 为 `None` 的项；字符串 → 按 `;` 切、每段 `strip()`、空段跳过、`partition('=')`，**有 key 即收录**（无 `=` 时值为 `''`）。重复键：值取后者、位置取前者（dict 语义）。

**`url_host`**（:40-41）：`urlparse(str(url or '')).hostname or ''` 再 `lower()`。

### 3.4 Cookie 组装：各 Auth 如何使用 `HostCookieStore` **[已确认]**

**PC `XHSPcAuth`**（xhs_utils/xhs_pc/auth.py）：
- 构造（:203-214）：`cookie_map = parse_cookie_kv(self.cookies)`（PC state 版，见下）；`_cookie_store = HostCookieStore.from_state(host_cookie_state) if host_cookie_state else HostCookieStore(host_cookies)`；`_cookie_store.extract_host_only(cookie_map, cookie_source_url or origin('api'))` → 把输入 Cookie 里的 `acw_tc` 归到 `edith.xiaohongshu.com`（或登录链传入的 `cookie_source_url`）；`self.cookies = cookie_header(cookie_map)`（字符串）。
- `cookies_for_url(url, cookies=None)`（:297-301）→ `_cookie_store.cookies_for_url(url, profile.cookie_map if cookies is None else cookies)`。
- `update_cookies(cookies, source_url='')`（:325-336）：`updates = parse_cookie_kv(cookies)`；`extract_host_only(updates, source_url or origin('api'))`；`values.update(updates)`；`profile.update_cookies(values)`；刷新 `self.cookies`、`self.host_cookies`。
- `sign_cookie`（:293-295）= `profile.document_cookie`（见下）。
- `XHS_Apis._request_params`（apis/xhs_pc_apis.py:142-174）：先 `generate_request_params(self.auth.cookies, …)` 得到有序 `cookies` dict（来自 `trans_cookies` 解析 Cookie 字符串），再 `wire_cookies = self.auth.cookies_for_url(target, cookies)`。
- 响应 Cookie 回写：`XHS_Apis._merge_response_cookies`（:931-936）、`XHSLiveAPI._request`（apis/xhs_live.py:932-938）、`XHS_Creator_Apis.get_user_info`/`get_fileIds`（apis/xhs_creator_apis.py:271-274, 401-404）都调 `auth.update_cookies(dict(response.cookies.items()), source_url=target)`。`XHS_Apis` 的旧式形态 A 方法里只有 `get_web_config`、`get_system_config` 回写（:700, :719），其余 30 个**不**回写；新式形态 B 的 16 个中后 11 个（`get_trending_queries` 起，:727-929）回写，前 5 个（`share_code` … `report_history_web`，:565-663）不回写。
- 登录链 `XHSLoginApi._merge_response_cookies(cookies, response, append_shared=())`（apis/xhs_pc_login_apis.py:226-232）→ `_cookie_store.merge_response(cookies, response, append_shared=…)` 后 `_ensure_profile(cookies)`。登录链自建一个空 `HostCookieStore()`（:96），登录完成后以 `host_cookies=login.host_cookies_snapshot()`、`host_cookie_state=login.host_cookie_state()` 交给 Auth（xhs_utils/xhs_pc/auth.py:489-490）。

**PC `document_cookie`**（xhs_utils/xhs_pc/state.py:478-494）—— **剔除清单（黑名单，7 项，逐字）**：

```
acw_tc, web_session, secure_session, id_token, customer-sso-sid,
access-token-creator.xiaohongshu.com, galaxy_creator_session_id
```

算法：按 `_cookie_map` 原顺序，跳过以上名字，`'; '.join(f'{k}={v}')`。这是签名用的 Cookie 视图（`doc_cookie`），传给 `generate_request_params(doc_cookie=…)`，而**线上 Cookie 头**用的是完整集合（含 `web_session`）。两者不同。

**PC `parse_cookie_kv`（state.py:90-101）**：`Mapping` → `str/str`；字符串 → `split(';')`、`strip`、`partition('=')`，**只有含 `=` 的段才收录**（与 core 版的差异）。`cookie_header`（:104-105）同 `'; '.join`。

**`trans_cookies`（xhs_utils/cookie_util.py:1-6）**：字符串含 `'; '` 则按 `'; '` 切，否则按 `';'` 切；每段 `split('=')[0]` 为键、`'='.join(split('=')[1:])` 为值；**不 strip**。仅 `generate_request_params` 用它取 `a1` 与产出 `cookies` dict（xhs_utils/xhs_pc/params.py:553-556）。

**Creator `XHSCreatorAuth`**（xhs_utils/xhs_creator/auth.py）：构造 :120-131、`cookies_for_url` :183-187、`update_cookies` :267-277 与 PC 同构（`cookie_source_url` 默认 `origin('api')` = creator 域）。

**Creator `document_cookie_header`**（xhs_utils/xhs_creator/state.py:57-69）—— **白名单 + 固定顺序（逐字，`_DOCUMENT_COOKIE_ORDER`，:21-24）**：

```
ets, a1, webId, gid, abRequestId, webBuild, xsecappid, websectiga, sec_poison_id, loadts
```

只输出**存在**的名字，且**按此顺序**（不按到达顺序）。Creator 的 `parse_cookie_kv`（:31-48）与 core 版等价。

**Creator 线上 Cookie 的两级重排**：
1. 登录链 `XHSCreatorLoginApi._cookies_for_url(url, cookies)`（apis/xhs_creator_login_apis.py:163-176）：先 `cookies_for_url`；**若 host == `customer.xiaohongshu.com` 且结果同时含 `gid` 与 `websectiga`** → `_order_creator_login_cookies`：保持其余顺序，把 `loadts` 移到末尾（:62-67）。
2. 业务链 `XHS_Creator_Apis._request_params`（apis/xhs_creator_apis.py:206-224）：`wire_cookies = cookies_for_url(target, cookies)`；**若 `target.startswith(self.base_url)`（creator.xiaohongshu.com）** → 先按 `CREATOR_PUBLISH_COOKIE_ORDER` 取存在的名字，再 append 其余名字（保持原相对顺序）。`CREATOR_PUBLISH_COOKIE_ORDER`（:52-60，逐字）：

```
abRequestId, ets, a1, webId, gid, x-rednote-datactry, x-rednote-holderctry, _gray_did, id_token,
customer-sso-sid, x-user-id-creator.xiaohongshu.com, customerClientId,
access-token-creator.xiaohongshu.com, galaxy_creator_session_id, galaxy.creator.beaker.session.id,
web_session, unread, webBuild, xsecappid, acw_tc, websectiga, sec_poison_id, loadts
```

   注意 `acw_tc` 排在 `websectiga` 之前（源码注释 :209-212：creator 域 host-only 的 `acw_tc` 位置是边缘指纹的一部分）。
3. 非 creator 域（edith / as / customer）的 Creator 请求不重排，只用 `cookies_for_url` 结果。
4. 登录链 `XHSCreatorLoginApi._merge_response_cookies(response)`（:178-182）→ `_cookie_store.merge_response(profile.cookie_map, response)`（无 `append_shared`）→ `profile.update_cookies`。

**`from_pc_auth` 的 Cookie 搬运**：见 `00-overview.md` §9 第 1 条（xhs_utils/xhs_creator/auth.py:346-372）；并整体继承 PC 的 `HostCookieStore`（:398-399）。

### 3.5 固定请求头常量（逐字）**[已确认]**

| 常量 | 值 | 来源 |
|---|---|---|
| `PC_SEC_CH_UA` / `CREATOR_SEC_CH_UA` | `"Google Chrome";v="155", "Chromium";v="155", "Not(A:Brand";v="24"` | xhs_pc/params.py:15-18；xhs_creator/params.py:22-25 |
| `PC_CURRENT_BROWSER_UA` / `CREATOR_CURRENT_BROWSER_UA` | `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36` | xhs_pc/params.py:20-23；xhs_creator/params.py:26-29 |
| `PC_LOGIN_ACCEPT_LANGUAGE` | `zh-CN,zh;q=0.9` | xhs_pc/params.py:13 |
| `PC_BUSINESS_ACCEPT_LANGUAGE` | `zh-CN,zh;q=0.9,en;q=0.8,zh-TW;q=0.7,ja;q=0.6` | xhs_pc/params.py:14 |
| `CREATOR_ACCEPT_LANGUAGE` | `zh-CN,zh;q=0.9` | xhs_creator/params.py:33 |
| `CREATOR_LOGIN_ACCEPT_LANGUAGE` | `zh-CN,zh;q=0.9` | apis/xhs_creator_login_apis.py:36 |
| `CREATOR_USER_AGENT` | 同 `CREATOR_CURRENT_BROWSER_UA` | apis/xhs_creator_login_apis.py:37-41 |
| `BROWSER_UA`（直播/推送） | 同上 Chrome/155 | apis/xhs_live.py:32-35 |
| DS 拉取 UA | 同上 Chrome/155；`Referer` = `https://www.xiaohongshu.com/`（PC）或 `https://creator.xiaohongshu.com/`（Creator）；`Accept: */*` | xhs_core/dsl.py:83-91；xhs_pc/dsl.py:123-129；xhs_creator/dsl.py:6 |
| 蒲公英 `PC_CURRENT_BROWSER_UA`（**同名不同值**） | `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/152.0.0.0 Safari/537.36` | xhs_pugongying_util.py:8-11 |
| 旧 release（webBuild `6.32.2`）UA / sec-ch-ua | `…Chrome/150.0.0.0 Safari/537.36` / `"Not;A=Brand";v="8", "Chromium";v="150", "Google Chrome";v="150"` | xhs_pc/state.py:461-472 |
| 导航 `accept` | `text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7` | xhs_pc/params.py:294-298；apis/xhs_creator_login_apis.py:288-292 |
| XHR `accept` | `application/json, text/plain, */*` | xhs_pc/params.py:382；xhs_pc_login_apis.py:133；xhs_creator/params.py:178 |
| XHR `priority` / 导航 `priority` | `u=1, i` / `u=0, i` | 同上各模板 |
| `sec-fetch-dest` / `mode` | `empty` / `cors`（XHR）；`document` / `navigate`（导航） | 同上 |
| `sec-fetch-site` | 业务默认 `same-site`；`XHS_Creator_Apis.get_user_info`/`get_fileIds` 用 `same-origin`（apis/xhs_creator_apis.py:250, 370）；Creator 登录页导航 `none`、发布页导航 `same-site`（xhs_creator_login_apis.py:297, 355） | — |
| `sec-fetch-user` | `?1`（仅导航） | xhs_pc/params.py:304 |
| `upgrade-insecure-requests` | `1`（仅导航） | xhs_pc/params.py:285 |
| `sec-ch-ua-mobile` / `sec-ch-ua-platform` | `?0` / `"Windows"` | 各模板 |
| PC XHR `referer` / `origin` | `https://www.xiaohongshu.com/` / `https://www.xiaohongshu.com` | xhs_pc/params.py:378, 385 |
| Creator XHR `referer` / `origin`（默认） | `https://creator.xiaohongshu.com/` / `https://creator.xiaohongshu.com` | xhs_creator/params.py:162-163 |
| PC 业务 content-type | `application/json;charset=UTF-8` | xhs_pc/params.py:401 |
| Creator 业务 content-type | `application/json` | xhs_creator/params.py:198 |
| `report_history_web` 覆盖 | `application/json` | apis/xhs_pc_apis.py:654 |
| IM 已读覆盖 | `application/json; charset=UTF-8`（带空格） | apis/xhs_live.py:1489 |

**各模板函数的键插入顺序**（决定未进顺序表时的线上顺序）：

- `get_common_headers()`（xhs_pc/params.py:283-305，导航）：`upgrade-insecure-requests, user-agent, sec-ch-ua, sec-ch-ua-mobile, sec-ch-ua-platform, accept, accept-language, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site, sec-fetch-user`。无 `accept-encoding`（由 `ordered_wire_headers` 补）。源码注释 apis/xhs_pc_apis.py:1507-1510 称其为「legacy 150 UA」，但实际值是 Chrome/155 —— 注释已过时。
- PC `get_request_headers_template(sign_context=None, *, method='POST', accept_language=PC_BUSINESS_ACCEPT_LANGUAGE, has_body=None, include_client_hints=True, include_trace_headers=True)`（:362-402）：`referer, x-t, x-s-common, user-agent, accept, x-s, accept-language, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` → `include_trace_headers` 时追加 `x-xray-traceid, x-b3-traceid` → `include_client_hints` 时追加 `sec-ch-ua-platform, sec-ch-ua, sec-ch-ua-mobile` → `has_body`（缺省 = method ≠ GET；`generate_headers` 传 `data not in ('', None)`）时追加 `content-type`。`user-agent` 取 `sign_context['userAgent']`，`sec-ch-ua` 取 `sign_context['secChUa']`。
- 登录链 `_get_sec_headers(sign_context, *, method='POST')`（apis/xhs_pc_login_apis.py:124-143）：`sec-ch-ua-platform, referer, sec-ch-ua, sec-ch-ua-mobile, user-agent, accept, accept-language(=PC_LOGIN_ACCEPT_LANGUAGE), origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` → 非 GET 追加 `content-type`。
- 登录链 honeypot 头（:266-280）：`sec-ch-ua-platform, referer(=web_url+'/'), user-agent, accept, sec-ch-ua, content-type, sec-ch-ua-mobile, accept-language, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`；体为字面量 `{"callFrom":"xhs-pc-web"}`。
- Creator `get_request_headers_template(sign_context=None, *, method='POST', origin=…, referer=…, sec_fetch_site='same-site', include_client_hints=True, include_trace_headers=True, include_authorization=True, include_origin=None)`（xhs_creator/params.py:158-208）：`user-agent, accept, accept-language, sec-fetch-dest, sec-fetch-mode, sec-fetch-site, referer, priority` → `include_authorization` 追加 `authorization=''` → `include_trace_headers` 追加 `x-b3-traceid, x-xray-traceid` → `include_origin`（缺省 = method ≠ GET）追加 `origin` → 非 GET 追加 `content-type` → `include_client_hints` 追加 `sec-ch-ua, sec-ch-ua-mobile, sec-ch-ua-platform`。**没有 `x-s`/`x-t`/`x-s-common` 占位**，由调用方 `update` 追加。
- Creator 登录链 `_signed()`（apis/xhs_creator_login_apis.py:184-226）生成后强制 `headers['accept-language'] = CREATOR_LOGIN_ACCEPT_LANGUAGE`；`_add_service_ratelimit_header()`（:228-229）加 `x-ratelimit-meta: host=creator.xiaohongshu.com`。
- Creator 登录页/发布页导航头（:282-299, 340-357）：键序同 PC `get_common_headers`，`accept-language` 用短列表。
- ROS 上传头 `get_upload_media_headers(message, signature, token, *, user_agent, upload_host='')`（xhs_utils/xhs_creator_util.py:94-115），键序：`accept('*/*'), accept-encoding('gzip, deflate, br, zstd'), accept-language('zh-CN,zh;q=0.9,en;q=0.8,zh-TW;q=0.7,ja;q=0.6'), authorization, cache-control(''), content-type(''), origin('https://creator.xiaohongshu.com'), referer('https://creator.xiaohongshu.com/'), sec-fetch-dest('empty'), sec-fetch-mode('cors'), sec-fetch-site('cross-site' if 'xhscdn.com' in upload_host else 'same-site'), user-agent, x-cos-security-token`；`authorization` = `q-sign-algorithm=sha1&q-ak=null&q-sign-time={message}&q-key-time={message}&q-header-list=content-length;host&q-url-param-list=&q-signature={signature}`。不传 Cookie。⚠️ 未确认：`cache-control`/`content-type` 为空字符串时 curl_cffi 生成 `Name;`（§3.1），libcurl 对该写法的最终处理（发空头 vs 不发）需实测；源码注释（:95-97）只说明「无 pragma 头」。
- 蒲公英 `get_pugongying_headers_template()`（xhs_pugongying_util.py:57-78）与 `get_pugongying_user_info_headers()`（:14-26）、`get_pugongying_signed_user_info_headers()`（:29-55）、千帆 `get_qianfan_headers_template()`（xhs_qianfan_util.py:4-20）、`get_qianfan_userDetail_headers_template(user_id)`（:22-40）：均为**普通 dict 直传 `requests`**，不经顺序表；UA 是 Edge 122 / Chrome 122，`sec-ch-ua` 是 `v="122"`，`authority` 键原样在 dict 中。两者均带 `cache-control: no-cache` 与 `pragma: no-cache`（蒲公英 `user/info` 两条不带）。
- 推送 WebSocket（apis/xhs_live.py:619-629）：`aiohttp.ClientSession(cookies=auth.cookies_for_url('https://apppush-rws.xiaohongshu.com/rwp'), headers={'User-Agent': BROWSER_UA})`；`ws_connect(PUSH_URL, heartbeat=None, origin='https://www.xiaohongshu.com')`。

### 3.6 请求头 builder 的选表逻辑 **[已确认]**

**`build_pc_navigation_headers(headers, cookies=None)`**（xhs_pc/params.py:405-411）：表 = `PC_NAVIGATION_HEADER_ORDER`，`optional=('cookie',)`。

**`build_pc_login_headers(headers, cookies=None, *, kind='post')`**（:414-431）：

| `kind` | 表 |
|---|---|
| `'honeypot'` | `PC_HONEYPOT_HEADER_ORDER` |
| `'security'` | `PC_SECURITY_HEADER_ORDER` |
| `'sem'` | `PC_SEM_HEADER_ORDER` |
| `'get'` | `PC_SIGNED_GET_HEADER_ORDER` |
| `'get-login-mode'` | `('sec-ch-ua-platform', 'x-login-mode') + PC_SIGNED_GET_HEADER_ORDER[1:]`（运行时拼接，:424-426） |
| 其他（含 `'post'`） | `PC_SIGNED_POST_HEADER_ORDER` |

随后：若 `headers` 无 `content-type` → 从表中删除 `content-type`；`ordered_wire_headers(headers, order=order, cookies=cookies)`（无 optional）。

**`build_pc_business_headers(headers, cookies, *, api, method='POST')`**（:434-480），`api` 形参未被使用：

```
has_rap = 'x-rap-param' ∈ headers; has_xy = 'xy-direction' ∈ headers
has_client_hints = 'sec-ch-ua-platform' ∈ headers; has_device_header = 'c_device_id' ∈ headers
GET = method.upper()=='GET'
if not client_hints and device_header : PC_BUSINESS_CDEVICE_GET_HEADER_ORDER
elif not client_hints and xy         : PC_XY_RAP_POST_HEADER_ORDER
elif not client_hints and rap and GET: PC_RAP_GET_HEADER_ORDER
elif not client_hints and rap        : PC_RAP_POST_HEADER_ORDER
elif not client_hints and not rap and not xy: PC_BUSINESS_SIGNED_{GET,POST}_HEADER_ORDER
elif xy                              : PC_XY_RAP_POST_HEADER_ORDER
elif rap and GET                     : PC_RAP_GET_HEADER_ORDER
elif rap                             : PC_RAP_POST_HEADER_ORDER
elif GET                             : PC_SIGNED_GET_HEADER_ORDER
else                                 : PC_SIGNED_POST_HEADER_ORDER
若 headers 无 content-type → 从表删除 content-type
若 'cache-control' ∈ headers 且不在表中 → 插到 'cookie' 之前（表无 cookie 则插到 'origin' 之前）
若 'pragma' ∈ headers 且不在表中       → 插到 'priority' 之前（表无 priority 则追加末尾）
ordered_wire_headers(headers, order=order, cookies=cookies)
```

边界：带 `c_device_id` 的表没有 `xy-direction`、`content-type`、`x-rap-param`，所以「c_device_id + 这些头」会触发 `unexpected` 报错；上游只在 GET `celestial/lt` 上用它。

**`build_pc_live_headers(headers, cookies, *, method='POST')`**（:483-498）：表 = `PC_LIVE_{GET,POST}_HEADER_ORDER`；无 `content-type` 则删；`optional=('xy-common-params', 'x-ratelimit-meta')`。

**`build_creator_navigation_headers(headers, cookies=None)`**（xhs_creator/params.py:100-106）：`CREATOR_NAVIGATION_HEADER_ORDER`，`optional=('cookie',)`。

**`build_creator_login_headers(headers, cookies=None, *, kind='security')`**（:109-128）：

| `kind` | 表 |
|---|---|
| `'honeypot'` | `CREATOR_HONEYPOT_HEADER_ORDER` |
| `'redcaptcha'` | `CREATOR_REDCAPTCHA_HEADER_ORDER` |
| `'get'` | `CREATOR_SIGNED_GET_HEADER_ORDER` |
| `'cas-get'` | `CREATOR_CAS_GET_HEADER_ORDER` |
| `'cas-post'` | `CREATOR_CAS_POST_HEADER_ORDER` |
| `'cas-get-no-rate'` | `CREATOR_CAS_GET_NO_RATE_HEADER_ORDER` |
| `'cas-post-no-rate'` | `CREATOR_CAS_POST_NO_RATE_HEADER_ORDER` |
| `'login-user-info'` | `CREATOR_LOGIN_USER_INFO_HEADER_ORDER` |
| 其他（含 `'security'`） | `CREATOR_SECURITY_HEADER_ORDER` |

**不删 `content-type`**（与 PC 不同）：Creator GET 请求本就没有该头，表里也不含。直接 `ordered_wire_headers(headers, order=order, cookies=cookies)`。

**`build_creator_business_headers(headers, cookies=None, *, method='GET')`**（:131-146）：若 `headers` 含 `x-rap-param` → `RuntimeError('Creator RAP Header order is not verified by this builder')`；否则表 = `CREATOR_SIGNED_{GET,POST}_HEADER_ORDER`。

**`_creator_note_manager_headers(headers, cookies, *, user_info=False)`**（apis/xhs_creator_apis.py:119-136）：表 = `CREATOR_NOTE_MANAGER_USER_INFO_HEADER_ORDER if user_info else CREATOR_NOTE_MANAGER_HEADER_ORDER`；`accept_encoding=CREATOR_ACCEPT_ENCODING`。

**后处理**：PC `_request_params` 在 builder 之后把 `headers['user-agent']` 覆盖为 `sign_context.get('userAgent', PC_CURRENT_BROWSER_UA)`（apis/xhs_pc_apis.py:184）；Creator 同样覆盖为 `CREATOR_CURRENT_BROWSER_UA`（apis/xhs_creator_apis.py:231）；直播 `headers['user-agent'] = BROWSER_UA`（apis/xhs_live.py:911，在 builder 之前）。键已存在，位置不变。

### 3.7 全部请求头顺序表（逐字，28 张）

**计数结论**：命名静态表 **27** 张（PC 14 + Creator params 11 + `apis/xhs_creator_apis.py` 2）+ 运行时拼接 **1** 张（`get-login-mode`）= **28**。其中 23 种不同序列；`PC_NAVIGATION` ≡ `CREATOR_NAVIGATION`、`PC_BUSINESS_SIGNED_POST` ≡ `CREATOR_REDCAPTCHA`、`CREATOR_SECURITY` ≡ `CREATOR_CAS_POST_NO_RATE`、`CREATOR_SIGNED_GET` ≡ `CREATOR_NOTE_MANAGER`（内容相同，仅常量名不同）。

记号：`⟨可选⟩` 表示该键允许缺席。

#### PC（`xhs_utils/xhs_pc/params.py`）

**P01 `PC_NAVIGATION_HEADER_ORDER`**（:25-30，14 项）
`upgrade-insecure-requests, user-agent, sec-ch-ua, sec-ch-ua-mobile, sec-ch-ua-platform, accept, accept-encoding, accept-language, cookie⟨可选⟩, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site, sec-fetch-user`
触发：PC 登录链首次导航 `GET https://www.xiaohongshu.com/`（无 Cookie）与 `GET …/explore`（带 Cookie）（apis/xhs_pc_login_apis.py:524-543）；`XHS_Apis.get_note_no_water_video` 抓公开笔记页（:1511-1517，无 Cookie，UA 覆盖为 Chrome/155）。

**P02 `PC_HONEYPOT_HEADER_ORDER`**（:31-36，15 项）
`sec-ch-ua-platform, referer, user-agent, accept, sec-ch-ua, content-type, sec-ch-ua-mobile, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`POST {as}/api/p/pj`（apis/xhs_pc_login_apis.py:264-293）。

**P03 `PC_SECURITY_HEADER_ORDER`**（:37-42，18 项）
`sec-ch-ua-platform, referer, sec-ch-ua, sec-ch-ua-mobile, x-t, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`kind='security'`：`POST {as}/api/sec/v1/scripting`（:234-262）、`POST {as}/api/sec/v1/sbtsource`（:341-365）、`POST {as}/api/sec/v1/shield/webprofile`（:471-508）。这三处都 `include_trace_headers=False`，故无 trace 头。

**P04 `PC_SEM_HEADER_ORDER`**（:43-48，16 项）
`sec-ch-ua-platform, referer, sec-ch-ua, sec-ch-ua-mobile, x-t, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`kind='sem'`：`GET {sem}/data/sem_sdk`，`cookies=None` 故无 Cookie 头（:320-339）。

**P05 `PC_SIGNED_POST_HEADER_ORDER`**（:49-55，20 项）
`sec-ch-ua-platform, referer, sec-ch-ua, x-xray-traceid, sec-ch-ua-mobile, x-t, x-b3-traceid, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`kind='post'`：`POST {edith}/api/redcaptcha/v2/getconfig`（:295-318）、`POST {edith}/api/sns/web/v1/login/activate`（:420-445）、`POST …/login/qrcode/create`（:580-604）、`POST …/qrcode/userinfo`（:621-642）、`POST …/v2/login/code`（:817-828）、风控 `POST …/redcaptcha/v2/qr/init` 与 `/qr/status/query`（apis/xhs_pc_apis.py:1142-1150）。这些调用带 trace 头与 `sec-ch-ua*`，`accept-language` 为登录短列表。

**P06 `PC_SIGNED_GET_HEADER_ORDER`**（:56-62，19 项）
`sec-ch-ua-platform, referer, sec-ch-ua, x-xray-traceid, sec-ch-ua-mobile, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`kind='get'`：`GET {edith}/api/sns/web/v2/user/me`（:741-755）、`GET …/v2/login/send_code`（:761-777）、`GET …/v1/login/check_code`（:782-798）。

**P07 `get-login-mode`（运行时拼接，:424-426，20 项）**
`sec-ch-ua-platform, x-login-mode, referer, sec-ch-ua, x-xray-traceid, sec-ch-ua-mobile, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：唯一一处 `GET {edith}/api/sns/web/v1/login/qrcode/status?qr_id=…&code=…&client_public_key_base64=…`，`x-login-mode` 的值为空字符串 `''`（apis/xhs_pc_login_apis.py:685-690）。

**P08 `PC_BUSINESS_SIGNED_POST_HEADER_ORDER`**（:63-68，17 项）
`referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`build_pc_business_headers` 的默认分支（无 `sec-ch-ua*`、无 RAP、无 xy、无 c_device_id）+ POST：`XHS_Apis` 全部 POST 业务接口（除 homefeed/feed/search/notes 这些带 RAP 的），如 `/api/sns/web/v1/note/metrics_report`、`/api/sns/web/v1/search/onebox`、`/api/sns/web/v1/search/usersearch`；`XHSLiveAPI._request` 对非直播域（edith）的 POST，如 IM 已读 `/api/im/web/v2/messages/read`。

**P09 `PC_BUSINESS_SIGNED_GET_HEADER_ORDER`**（:69-74，16 项）
`referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：同上的 GET：`/api/sns/web/v1/homefeed/category`、`/v1/user/otherinfo`、`/v2/user/me`、`/v1/note/like/page`、`/v2/note/collect/page`、`/v2/comment/page`、`/v1/search/recommend`、`/v1/system/config`、消息类、`XHS_Apis` 新式 16 个中的 GET 等；`XHSLiveAPI` 对 edith 的 GET（IM 列表/历史等）。`/api/sns/web/v1/config` 的空 POST 走 P08。

**P10 `PC_BUSINESS_CDEVICE_GET_HEADER_ORDER`**（:75-80，17 项）
`referer, x-xray-traceid, c_device_id, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`GET {edith}/api/sns/web/v1/celestial/lt`。两条路径都落到这张表：`XHSLiveAPI.get_celestial_lt` 经 `extra_headers={"c_device_id": …}`，`_request` 把它插在 `x-xray-traceid` 之后再调 builder（apis/xhs_live.py:914-919, 1433-1438）；`XHS_Apis.get_celestial_lt` 则是先 builder 再用 `_insert_header_after(headers, "c_device_id", …, "x-xray-traceid")` 插入（apis/xhs_pc_apis.py:766-771）。结果一致。`c_device_id` 取 session storage 的 `XHS_TAB_DEVICE_ID`（缺失抛 `ValueError("XHS_TAB_DEVICE_ID is required for celestial/lt")`，apis/xhs_live.py:1425-1432）。

**P11 `PC_LIVE_POST_HEADER_ORDER`**（:81-86，17 项）
`referer, xy-common-params⟨可选⟩, x-t, x-s-common, x-ratelimit-meta⟨可选⟩, accept, content-type, x-s, user-agent, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`build_pc_live_headers` + POST，即 `XHSLiveAPI._request` 目标 origin = `LIVE_ORIGIN` 的 POST（如 `join/room`、`send_comment`）。直播域请求**不带** trace 头（`include_trace_headers=origin != self.base_url`，apis/xhs_live.py:906-907）。`xy-common-params` 固定值 `platform=web`，插在 `referer` 后（:913）。

**P12 `PC_LIVE_GET_HEADER_ORDER`**（:87-92，16 项）
`referer, xy-common-params⟨可选⟩, x-t, x-s-common, x-ratelimit-meta⟨可选⟩, accept, x-s, user-agent, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：直播域 GET（`feed/category`、`squarefeed`、`current_room_info`、`user_card`、`gift_panel` 等）。注意此表 `accept` 在 `user-agent` **之前**，与业务表不同。`x-ratelimit-meta` 的值形如 `roomId={id}` 或 `roomId={id}&hostId={hid}`（:971, 1050）。

**P13 `PC_RAP_POST_HEADER_ORDER`**（:93-98，18 项）
`referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, x-rap-param, accept, content-type, x-s, user-agent, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：带 `x-rap-param` 的 POST（无 xy）：`POST {edith}/api/sns/web/v1/feed`、`POST {so}/api/sns/web/v2/search/notes`。注意 RAP 表里 **`user-agent` 排在 `x-s` 之后、`accept-encoding` 之前**，业务表则是 `user-agent` 在 `accept` 之前。

**P14 `PC_XY_RAP_POST_HEADER_ORDER`**（:99-105，19 项）
`xy-direction, referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, x-rap-param, accept, content-type, x-s, user-agent, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：同时带 `xy-direction` 与 `x-rap-param`：仅 `POST {edith}/api/sns/web/v1/homefeed`。`xy-direction` 在**最前**。

**P15 `PC_RAP_GET_HEADER_ORDER`**（:106-111，17 项）
`referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, x-rap-param, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：带 `x-rap-param` 的 GET：仅 `GET {edith}/api/sns/web/v1/user_posted?…`。此表 `user-agent` 又回到 `accept` 之前。

**`cache-control` / `pragma` 插入后的 P09 实际形态**（`/api/sns/web/v1/system/config`、`/api/sns/web/v2/user/me`）：
`referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cache-control, cookie, pragma, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
**插入后的 P08**（`/api/sns/web/v1/config` 空 POST，无 content-type）：
`referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cache-control, cookie, pragma, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
（推导自 :468-475 的插入规则：`cache-control` 紧贴 `cookie` 前，`pragma` 紧贴 `priority` 前；[已确认规则，顺序为推导]。）

#### Creator（`xhs_utils/xhs_creator/params.py`）

**C01 `CREATOR_NAVIGATION_HEADER_ORDER`**（:34-39，14 项）—— 与 P01 完全相同。
触发：`GET {creator}/login`（apis/xhs_creator_login_apis.py:282-306，无 Cookie）、`GET {creator}/publish/publish?source=official`（:340-365，带 Cookie，`allow_redirects=True`）。

**C02 `CREATOR_HONEYPOT_HEADER_ORDER`**（:40-44，12 项）
`referer, user-agent, accept, content-type, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`POST {as}/api/p/pj`（:381-405）。头来自 `get_request_headers_template(method='POST', include_client_hints=False, include_trace_headers=False, include_authorization=False, include_origin=True)` —— 无签名头、无 `sec-ch-ua*`。

**C03 `CREATOR_REDCAPTCHA_HEADER_ORDER`**（:45-50，17 项）
`referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`kind='redcaptcha'`：`POST {edith}/api/redcaptcha/v2/getconfig`（:523-541）。带 trace 头。

**C04 `CREATOR_SECURITY_HEADER_ORDER`**（:51-56，16 项）
`authorization, referer, x-t, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`kind='security'`（默认）：`POST {as}/api/sec/v1/scripting`（DS、seccallback，:439-455, 626-641, 701-716）、`POST {as}/api/sec/v1/sbtsource`（:557-573）。`include_trace_headers=False`。`authorization` 值为空字符串（模板占位）。

**C05 `CREATOR_SIGNED_GET_HEADER_ORDER`**（:57-62，16 项）
`authorization, referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`build_creator_business_headers` + GET：`XHS_Creator_Apis` 全部 GET 业务接口（`/api/media/v1/upload/creator/permit`、`/web_api/sns/capa/postgw/query_transcode`、note-manager 列表等）。无 `origin`。

**C06 `CREATOR_SIGNED_POST_HEADER_ORDER`**（:63-68，18 项）
`authorization, referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`build_creator_business_headers` + POST：`/web_api/sns/v1/search/topic`、`/web_api/sns/v1/local/poi/creator/search`、`encryption` 等（对 edith 域）。**不含** `post_note`（见 §3.8）。

**C07 `CREATOR_CAS_GET_HEADER_ORDER`**（:69-74，16 项）
`authorization, referer, x-t, x-s-common, user-agent, accept, x-ratelimit-meta, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`kind='cas-get'`：`GET {customer}/api/cas/customer/web/zones?…`（:783-822）。

**C08 `CREATOR_CAS_POST_HEADER_ORDER`**（:75-80，17 项）
`authorization, referer, x-t, x-s-common, user-agent, accept, x-ratelimit-meta, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`kind='cas-post'`：`POST {customer}/api/cas/customer/web/service-ticket`（:841-863, 1057-1083）、`POST …/verify-code`（:1004-1025）。`x-ratelimit-meta` 在 `accept` 之后、`content-type` 之前。

**C09 `CREATOR_CAS_GET_NO_RATE_HEADER_ORDER`**（:81-85，15 项）
`authorization, referer, x-t, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`kind='cas-get-no-rate'`：`GET {customer}/api/cas/customer/web/qr-code?…`（轮询，:904-925）。

**C10 `CREATOR_CAS_POST_NO_RATE_HEADER_ORDER`**（:86-91，16 项）—— 与 C04 完全相同。
触发：`kind='cas-post-no-rate'`：`POST {customer}/api/cas/customer/web/qr-code`（创建，:732-751）。

**C11 `CREATOR_LOGIN_USER_INFO_HEADER_ORDER`**（:92-97，17 项）
`authorization, referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：`kind='login-user-info'`：登录链 `GET {creator}/api/galaxy/user/info`（:956-995）。**GET 却带 `content-type: application/json;charset=UTF-8`**（:984 显式加），`referer` = `https://creator.xiaohongshu.com/login`，`sec-fetch-site: same-origin`，无 `origin`，无 `cache-control`/`pragma`。

#### Creator（`apis/xhs_creator_apis.py`）

**C12 `CREATOR_NOTE_MANAGER_HEADER_ORDER`**（:62-79，16 项）—— 与 C05 完全相同（双引号写法）。
触发：`_creator_note_manager_headers(user_info=False)`；当前代码中 `user_info` 恒为 `True`，此表在现有调用路径上**未被命中**。

**C13 `CREATOR_NOTE_MANAGER_USER_INFO_HEADER_ORDER`**（:80-99，18 项）
`authorization, referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cache-control, cookie, pragma, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`
触发：业务链 `XHS_Creator_Apis.get_user_info` → `GET {creator}/api/galaxy/user/info`（:241-266）。`cache-control` 在 `cookie` 前、`pragma` 在 `cookie` 后 —— 与 PC 的插入位置（都在 `cookie` 前/`priority` 前）碰巧一致，但这里是写死在表里而非动态插入。`referer` = `https://creator.xiaohongshu.com/new/note-manager`，`sec-fetch-site: same-origin`。同一接口在登录链用 C11。

### 3.8 未进顺序表的线上形态 **[已确认代码路径 / ⚠️ 顺序为推导]**

**Creator `post_note`**（apis/xhs_creator_apis.py:716-745）：`_request_params(..., order_wire_headers=False)` 跳过 `build_creator_business_headers`（否则因 `x-rap-param` 抛错），头直接来自 `get_request_headers_template` + `update({x-s, x-t, x-s-common})` + 追加 `x-rap-param`，再由 `BrowserHttpClient.request` 在末尾追加 `cookie`、`accept-encoding`。推导线上顺序：
`user-agent, accept, accept-language, sec-fetch-dest, sec-fetch-mode, sec-fetch-site, referer, priority, authorization, x-b3-traceid, x-xray-traceid, origin, content-type, x-s, x-t, x-s-common, x-rap-param, cookie, accept-encoding`
目标 `{edith}/web_api/sns/v2/note`，`referer` = `https://creator.xiaohongshu.com/`。上游自己在 :134-135 声明「Creator RAP publish requests … complete current Header order has not been recaptured in this audit」，即**此顺序未经浏览器抓包核对**。重写时可按推导顺序实现，但应在 parity 表标注。

**ROS 上传 `PUT https://{uploadAddr}/spectrum/{fileIds}`**（:504-510）：头为 §3.5 的上传 dict 原样（无顺序表、无 Cookie），体为文件字节。

**蒲公英 / 千帆**：普通 `requests`，头为模板 dict 原样（含 `authority` 键），Cookie 由 `requests` 的 `cookies=` 参数处理。

**DS 拉取**：`BrowserHttpClient.get(url, headers={'User-Agent','Referer','Accept'}, proxies=, timeout=8)`（xhs_pc/dsl.py:144-149；xhs_core/dsl.py:102-107）→ 追加 `accept-encoding`；无 Cookie。

**webprofile 之类经 `build_pc_login_headers` 的 GET 请求**：不存在（PC 登录链的 webprofile 是 POST）。

### 3.9 RAP 白名单与 xy-direction 白名单 **[已确认]**

`_RAP_PATH_MARKERS`（apis/xhs_pc_apis.py:55-62，逐字）：

```
api/sns/web/v1/homefeed
api/sns/web/v1/search/notes
api/sns/web/v2/search/notes
api/sns/web/v1/user_posted
api/sns/web/v1/feed
api/sns/web/v1/comment/post
```

`_needs_rap(api)`（:104-113）：
1. `path = api.split('?', 1)[0].rstrip('/').lstrip('/')` —— 去掉 query，去尾部 `/`，去头部 `/`。
2. 逐个 marker：**marker 含 `user_posted` → 子串匹配**（`m in path`）；**其余 → 完全匹配**（`path == m`）。
3. 命中任一即 `True`。

注意：`/api/sns/web/v1/homefeed/category` 不等于 `api/sns/web/v1/homefeed`，**不带** RAP。白名单里 `…/v1/search/notes` 与 `…/v1/comment/post` 在当前仓库**没有调用方**（搜索用 v2；评论只读），属于历史保留。

`_XY_PATH_MARKERS`（:64-67，逐字）：`api/sns/web/v1/homefeed`、`api/sns/web/v1/feed`。`_needs_xy` 完全匹配（:115-118）。需要 xy 而 `auth.user_id` 为空时自动 `bootstrap()`（:138-139）。

`_request_params` 中的处理（:164-172）：`_needs_rap` 为真 → `headers['x-rap-param'] = generate_x_rap_param(api, body or "", app_id=self.auth.profile.release['appId'], fingerprint_hex=self.auth.profile.rap_fingerprint_hex)`（`api` 为**带 query 的路径**，不含 origin；`app_id` = `'xhs-pc-web'`）；否则若头里已有 `x-rap-param` 则弹出。`generate_x_rap_param` 的调用协议见 `11-js-runtime.md`。

Creator 侧只有 `post_note` 显式加 `x-rap-param`（`fingerprint_hex=load_creator_rap_fingerprint_hex()`，不传 `app_id`，apis/xhs_creator_apis.py:728-732）。

### 3.10 `cache-control` / `pragma` **[已确认]**

| 场景 | 头 | 位置 | 来源 |
|---|---|---|---|
| `XHS_Apis._request_params`，`api.split('?',1)[0]` **完全等于** `/api/sns/web/v1/config`（空 POST）、`/api/sns/web/v1/system/config`（GET）、`/api/sns/web/v2/user/me`（GET） | `cache-control: no-cache` + `pragma: no-cache` | 动态插入：`cache-control` 紧贴 `cookie` 前，`pragma` 紧贴 `priority` 前 | apis/xhs_pc_apis.py:157-163；xhs_pc/params.py:468-475 |
| 同三个接口经 `XHSLiveAPI.get_web_config` / `get_system_config` / `get_user_me` | **不加** | — | apis/xhs_live.py:1222-1232（`_request` 无此逻辑） |
| `XHS_Creator_Apis.get_user_info`（`/api/galaxy/user/info`） | 两者 | 写死在 C13 表中 | apis/xhs_creator_apis.py:254-260 |
| `XHSCreatorLoginApi.get_user_info`（同接口，登录链） | **不加** | — | apis/xhs_creator_login_apis.py:956-995 |
| 蒲公英全部签名请求、千帆全部请求 | `cache-control: no-cache` + `pragma: no-cache` | 模板 dict | xhs_pugongying_util.py:63, 66；xhs_qianfan_util.py:9-10, 27, 30 |
| 蒲公英 `get_pugongying_user_info_headers`（未签名 `user/info`） | 不加 | — | xhs_pugongying_util.py:21-26 |
| ROS 上传 | `cache-control: ''`（空串） | 模板 dict | xhs_creator_util.py:106 |

源码注释（apis/xhs_pc_apis.py:154-156）：这是 Chrome 消息页 bootstrap 对可缓存 GET/空 POST 的显式标记，「ordinary feed and notification calls do not carry the two fields」。

---

## 4. 边界与异常

| 条件 | 行为 | 来源 |
|---|---|---|
| `ordered_wire_headers`：表中有键缺失（非 optional）或有表外键 | `RuntimeError('wire header contract drifted: missing=[…], unexpected=[…]')` | xhs_core/http.py:62-74 |
| `_cookie_header` 收到既非 str/Mapping 又无 `.items()` | `TypeError('transport cookies must be a string or mapping')` | :28-31 |
| `HostCookieStore.update` 的 host 解析为空 | `ValueError('host Cookie update requires a host or URL')` | cookies.py:106-108 |
| `build_creator_business_headers` 收到 `x-rap-param` | `RuntimeError('Creator RAP Header order is not verified by this builder')` | xhs_creator/params.py:137-140 |
| `generate_request_params`（PC）：签名 Cookie 不含 `a1=` / `b1 is None` / `dsl_pair` 无 `;` / 需要 xy 但无 `user_id` / `cookies_str` 解析后无 `a1` | `ValueError`：`'generate_request_params: cookies 须含 a1（Network Cookie 或 document.cookie）'` / `'generate_request_params: b1 必须显式传入（允许空字符串）'` / `'generate_request_params: dsl_pair 必传'` / `'generate_request_params: 该接口需要 xy-direction，user_id 必传'` / `'generate_request_params: cookies_str 须含 a1'` | xhs_pc/params.py:543-555 |
| `generate_xs_xs_common`：cookie 无 `a1=` / `b1 is None` / `dsl_pair` 非法 / `sign_context` 缺 | 对应 `ValueError`（文案含 `generate_xs_xs_common:` 前缀） | :210-219 |
| Node 签名失败 | `RuntimeError('JS mnsv2 签名失败或未达到硬门禁（档位 mns{tier}_，无短签/静态兜底）')` / `'JS X-S-Common 生成失败（缺 b1/dsl_pair 或运行时异常）'` | :225-233 |
| `generate_x_rap_param` Node 失败或输出不以 `ByQ` 开头 | `RuntimeError('JS x-rap-param 生成失败')` | :276-281 |
| `XHS_Apis` 形态 A 方法捕获以上任何异常 | `success=False`、`msg=str(e)`；形态 B 直接上抛 | apis/xhs_pc_apis.py |
| 响应 `461`/`471` 且带 `verifyuuid` 头 | `get_user_info` 调 `risk_qr_verify(verifyuuid, verifytype, str(status), proxies=)`，通过则重发一次 | apis/xhs_pc_apis.py:300-309 |
| HTTP 超时 | 业务 15s（`REQUEST_TIMEOUT`），DS 8s | xhs_utils/http_util.py:1 |
| `impersonate` 值不被 curl_cffi 支持 | `ImpersonateError`（库级；见 `00-overview.md` §6.4） | [库源码] |

---

## 5. 重写注意

1. **头名全小写、顺序即契约**。Rust 侧要用保序结构（`Vec<(String,String)>` 或 `IndexMap`），不能用普通 HashMap 发头。HTTP/2 下 libcurl 会把 `authority` 伪头交给 `:authority`，普通头按 `wire_headers` 的插入顺序发出。
2. **两套 Cookie 视图**：线上 Cookie 头 = `cookies_for_url` 结果（含 `web_session`、按 host 穿插 `acw_tc`、Creator 再按发布顺序重排）；签名用 Cookie = `document_cookie`（PC 黑名单剔除 7 项；Creator 白名单 10 项且固定顺序）。两者不能混用。
3. **`acw_tc` 的 host 归属来自首次出现的 URL**：`cookie_source_url` 缺省是 `origin('api')`（PC = edith、Creator = creator）。从浏览器复制整段 Cookie 时，若其中的 `acw_tc` 实际属于别的 host，上游无法区分。
4. **`extract_host_only` 原地修改入参 dict**（弹出 `acw_tc`），Rust 实现时注意别把这个副作用漏掉——`update_cookies` 之后 `values.update(updates)` 用的是被弹出后的 `updates`。
5. **空 POST 抑制 Content-Type** 只在「POST + 无 json/multipart + 空体 + 无 content-type 头」四条件同时成立时触发；`XHS_Apis.get_web_config`、`XHSLiveAPI.get_web_config` 走这条路（`data=b""` / `data=""`）。
6. **`ordered_wire_headers` 会把 `None` 值 `str()` 成 `'None'`**；抑制头的 `None` 是在之后的 `BrowserHttpClient.request` 才设置的，两者不要混淆。
7. **同一接口不同链路形态不同**：`/api/galaxy/user/info`（C11 vs C13）、`/api/sns/web/v1/config` 等（有无 cache-control）。做 parity 时以**调用链**而非接口路径为单位。
8. **28 张表**，不要按「13 张」的旧口径实现；P07 是运行时拼接的。
9. `build_pc_business_headers` 的 `api` 形参未使用，RAP/xy 的判定在调用方（`_request_params`）完成，builder 只看头里有没有 `x-rap-param` / `xy-direction`。
10. `requests`（蒲公英/千帆/媒体下载）与 curl_cffi（其余）是两条传输栈；蒲公英/千帆的 UA/sec-ch-ua 是 Chrome/Edge 122 的旧指纹。

---

## 6. 来源索引

| 主题 | 来源 |
|---|---|
| 传输层 | xhs_utils/xhs_core/http.py:16-18, 21-31, 34-83, 86-189 |
| PC / Creator 传输默认值 | xhs_utils/xhs_pc/http.py:10-29；xhs_utils/xhs_creator/http.py:10-32 |
| curl_cffi 语义 | 在线核对 `lexiforest/curl_cffi` tag `v0.15.0`：`curl_cffi/requests/session.py`（`BaseSession.__init__`、`_request_once`、`_parse_response`）、`curl_cffi/requests/utils.py`（`set_curl_options`、`normalize_http_version`）—— 未运行 |
| Cookie 存储 | xhs_utils/xhs_core/cookies.py:10-171 |
| Auth 使用 Cookie 存储 | xhs_utils/xhs_pc/auth.py:203-214, 293-301, 325-336, 489-490；xhs_utils/xhs_creator/auth.py:120-131, 175-187, 267-277, 398-399 |
| document_cookie | xhs_utils/xhs_pc/state.py:90-105, 478-494；xhs_utils/xhs_creator/state.py:21-24, 31-69, 399-416 |
| Cookie 顺序重排 | apis/xhs_creator_login_apis.py:49-67, 163-176, 178-182；apis/xhs_creator_apis.py:52-60, 206-224 |
| 固定头常量与模板 | xhs_utils/xhs_pc/params.py:13-23, 283-305, 362-402；xhs_utils/xhs_creator/params.py:22-33, 158-208；apis/xhs_pc_login_apis.py:124-143, 266-280；apis/xhs_creator_login_apis.py:34-41, 184-229, 282-299, 340-357；xhs_utils/xhs_creator_util.py:94-115；xhs_utils/xhs_pugongying_util.py:8-78；xhs_utils/xhs_qianfan_util.py:4-40；xhs_utils/xhs_core/dsl.py:83-91；apis/xhs_live.py:32-35, 619-629 |
| 请求头顺序表 | xhs_utils/xhs_pc/params.py:25-111, 405-498；xhs_utils/xhs_creator/params.py:34-146；apis/xhs_creator_apis.py:62-99, 119-136 |
| RAP / xy 白名单 | apis/xhs_pc_apis.py:54-67, 104-118, 138-139, 164-172 |
| cache-control / pragma | apis/xhs_pc_apis.py:154-163；xhs_utils/xhs_pc/params.py:466-475；apis/xhs_creator_apis.py:254-260, 80-99；apis/xhs_live.py:1222-1232；apis/xhs_creator_login_apis.py:956-995 |
| 顺序表计数 | 对三个文件做纯文本解析（`ast.literal_eval`）统计：27 命名表 + 1 运行时表；4 对内容相同 |
| 登录链各 kind 调用点 | apis/xhs_pc_login_apis.py:246, 281, 306, 332, 353, 434, 496, 524, 533, 594, 632, 686, 745, 767, 788, 818；apis/xhs_pc_apis.py:1146, 1513；apis/xhs_creator_login_apis.py:282, 340, 399, 449, 534, 566, 635, 710, 745, 796, 852, 919, 985, 1019, 1076 |
| c_device_id | apis/xhs_pc_apis.py:38-51, 761-778；apis/xhs_live.py:365-380, 914-919, 1419-1438 |
