# 06 · PC 数据接口 `XHS_Apis` 行为规格

> 上游：cv-cat/Spider_XHS，提交 `7b5a8f35516276fb18ec21e50dab5e081d689ca1`。
> 主文件：`apis/xhs_pc_apis.py`（1558 行）。辅助文件：`xhs_utils/xhs_pc/params.py`、`xhs_utils/xhs_pc/auth.py`、`xhs_utils/xhs_pc/state.py`、`xhs_utils/xhs_core/auth.py`、`xhs_utils/xhs_core/http.py`、`xhs_utils/xhs_core/cookies.py`、`xhs_utils/http_util.py`、`apis/xhs_pc_login_apis.py`。
> 行号格式 `文件:起-止`，均指上述提交。本文只描述行为与数据常量，不含上游源码。

## 0. 标记约定

| 标记 | 含义 |
|---|---|
| 【已确认】 | 直接读自源码，可按行号复核 |
| 【推导】 | 由多处源码逻辑串联得出，未做线上实测 |
| ⚠️ 未确认 | 读不透，或依赖仓库外行为（curl_cffi、Node、服务端），需实测 |

签名算法本体（x-s / x-t / x-s-common / b1 / MNS）与 `generate_request_params` 内部见签名规格文档；本文只写 `XHS_Apis` 如何调用它、传什么、读回什么。

## 1. 类骨架、基址、传输

【已确认】`xhs_pc_apis.py:70-88`

- 构造：`XHS_Apis(auth: XHSAuth)`。`auth` 不是 `XHSPcAuth` 实例则抛 `TypeError`（`xhs_pc_apis.py:83-84`）。
- 成员来源：

| 成员 | 取值 | 来源 |
|---|---|---|
| `self.auth` | 传入的 `XHSPcAuth` | `xhs_pc_apis.py:85` |
| `self.http` | `auth.http_client`（`PcHttpClient`） | `xhs_pc_apis.py:86` |
| `self.base_url` | `auth.origin('api')` = `https://edith.xiaohongshu.com` | `xhs_pc_apis.py:87`、`xhs_core/auth.py:60` |
| `self.so_base_url` | `auth.origin('search')` = `https://so.xiaohongshu.com` | `xhs_pc_apis.py:88`、`xhs_core/auth.py:61` |

- 传输（【已确认】`xhs_core/http.py:16-18, 86-180`、`xhs_pc/http.py:10-29`）：一个 `curl_cffi` 会话，`impersonate='chrome146'`，`http_version='v2tls'`，`accept_encoding='gzip, deflate, br, zstd'`，`default_headers=False`，`discard_cookies=True`。上游固定 `curl_cffi==0.15.0`（`requirements.txt:3`）。TLS/HTTP2 指纹属仓库外行为，⚠️ 未确认：Rust 侧重写后服务端是否按同一指纹口径校验。
- 超时：所有请求 `timeout=REQUEST_TIMEOUT`，值为 `15` 秒（`xhs_utils/http_util.py:1`）。
- 代理：`self._proxies(proxies)` = 调用方显式传入的 `proxies`，为 `None` 时回落到 `auth.proxies`（`xhs_pc_apis.py:101-102`）。
- 传输层的两条隐式规则（【已确认】`xhs_core/http.py:109-168`）：
  1. 传入的 `cookies=` 映射只在 headers 里没有 `cookie` 时才由传输层追加成 `cookie` 头；`accept-encoding` 同理。
  2. `POST` 且 body 为空（`None`/`''`/`b''`）且无 `content-type` 时，传输层把 `content-type` 设为 `None`（curl 语义：抑制 libcurl 自动合成的 `application/x-www-form-urlencoded`），线上是 `Content-Length: 0` 且无 `Content-Type`。
- body 类型：`data=` 传 `str` 时由 curl_cffi 按 UTF-8 编码发送；部分方法显式 `.encode('utf-8')`。二者字节等价【推导】。

## 2. 通用装配 `_request_params`（所有签名请求的唯一入口）

【已确认】`xhs_pc_apis.py:120-185`。签名：

```
_request_params(self, api: str, data='', method='POST', tier=None, *, target_origin=None)
   -> (headers: dict, wire_cookies: dict, body: str)
```

装配步骤（按执行顺序）：

1. `self.auth.validate(require_user_id=False)`：要求 Cookie 含 `a1` 与 `web_session`，否则 `ValueError`（`xhs_pc/auth.py:269-280`）。
2. 若 `_needs_xy(api)` 为真且 `auth.user_id` 为空 → 调 `self.bootstrap()`（见 §4.1）补 `user_id`（`xhs_pc_apis.py:138-139`）。
3. `sign_context = self.auth.next_sign_context(api, tier=tier)`（`xhs_pc_apis.py:140`）。`tier` 在本文件所有调用点都是 `None`，于是走 `profile.resolve_mns_tier(api)`（`xhs_pc/state.py:515-526`）：有 `gid` Cookie（`fingerprint_ready`）→ `'0301'`；否则 api 含 `/api/sec/v1/`、`/api/redcaptcha/` 或 `sem_sdk` → `'0201'`；其余 → `'0101'`。**每次调用消耗一个 MNS `seq`**（`state.py:594`），所以签名一旦生成即不可复用于下一次请求。
4. `b1 = self.auth.current_b1(sign_context['now'])`（`xhs_pc_apis.py:141`）。
5. 调 `generate_request_params(self.auth.cookies, api, data, method, user_id=auth.user_id, b1=b1, dsl_pair=auth.dsl_pair, doc_cookie=auth.sign_cookie, with_xy_direction=self._needs_xy(api), tier=sign_context['tier'], sign_context=sign_context, include_client_hints=False)`（`xhs_pc_apis.py:142-152`）。与本层相关的结论：
   - **签名输入 = `api` 字符串原样（含编码后的 query）+ body 字符串**。GET 类方法的 `api` 是 `splice_str` 的输出，因此 query 的编码方式参与签名（`xhs_pc/params.py:557-563, 507-510, 221-224`）。
   - body 序列化（`xhs_pc/params.py:528-533`）：`''`/`None` → `''`；`str` → 原样；其它（dict/list）→ `json.dumps(data, separators=(',', ':'), ensure_ascii=False)`，即**紧凑、键序=插入序、非 ASCII 原样输出**。
   - `auth.cookies` 是去掉 host-only `acw_tc` 之后的 Cookie 头字符串（`xhs_pc/auth.py:203-214`）；`auth.sign_cookie` 是 document.cookie 视图，额外剔除 `acw_tc`、`web_session`、`secure_session`、`id_token`、`customer-sso-sid`、`access-token-creator.xiaohongshu.com`、`galaxy_creator_session_id`（`xhs_pc/state.py:478-494`）。
   - `auth.dsl_pair` 在 `_dsl` 为空时会先联网取一次（`xhs_pc/auth.py:386-398`）。
   - 生成的业务头模板（无 client hints，`xhs_pc/params.py:362-402, 500-534`）含：`referer: https://www.xiaohongshu.com/`、`x-t`、`x-s-common`、`user-agent`、`accept: application/json, text/plain, */*`、`x-s`、`accept-language: zh-CN,zh;q=0.9,en;q=0.8,zh-TW;q=0.7,ja;q=0.6`、`origin: https://www.xiaohongshu.com`、`priority: u=1, i`、`sec-fetch-dest: empty`、`sec-fetch-mode: cors`、`sec-fetch-site: same-site`、`x-xray-traceid`、`x-b3-traceid`；body 非空时才有 `content-type: application/json;charset=UTF-8`；`with_xy_direction` 时加 `xy-direction`（此时 `user_id` 必填，否则 `ValueError`）。
6. `headers.pop("x-mns", None)`（`xhs_pc_apis.py:153`）。
7. 缓存头：`api.split('?', 1)[0]` 精确等于 `/api/sns/web/v1/config`、`/api/sns/web/v1/system_config`、`/api/sns/web/v2/user/me` 之一（带前导斜杠）时，加 `cache-control: no-cache` 与 `pragma: no-cache`（`xhs_pc_apis.py:157-163`）。命中方法：`get_web_config`、`get_system_config`、`get_user_me`。
8. RAP：`_needs_rap(api)` 为真时 `headers["x-rap-param"] = generate_x_rap_param(api, body or "", app_id=auth.profile.release['appId'], fingerprint_hex=auth.profile.rap_fingerprint_hex)`（`xhs_pc_apis.py:164-170`）；否则若头里已有 `x-rap-param` 则删掉（`171-172`）。`release['appId']` = `xhs-pc-web`（`xhs_utils/xhs_pc/js/reference_profile.json` 的 `release.appId`）。
9. `target = (target_origin or self.base_url) + api`；`wire_cookies = auth.cookies_for_url(target, cookies)`（`xhs_pc_apis.py:173-174`）：把该 target 主机专属的 `acw_tc` 按“首次出现顺序”合并进共享 Cookie（`xhs_core/cookies.py:10, 133-145`）。不同主机（edith / so）各自一份 `acw_tc`，互不混发。
10. `headers = build_pc_business_headers(headers, wire_cookies, api=api, method=method)`（`xhs_pc_apis.py:175-180`）：按下表选顺序表，注入 `cookie`（`k=v; k=v`，按 `wire_cookies` 顺序）与 `accept-encoding: gzip, deflate, br, zstd`；**严格模式**：出现顺序表外的头或缺必需头都抛 `RuntimeError('wire header contract drifted: ...')`（`xhs_core/http.py:60-74`）。
11. `headers['user-agent'] = sign_context.get('userAgent', PC_CURRENT_BROWSER_UA)`（`xhs_pc_apis.py:184`）。`webBuild` 为 `6.47.2`/`6.57.6` → Chrome/155；`6.32.2` → Chrome/150（`xhs_pc/state.py:447-472`）。
12. 返回 `(headers, wire_cookies, body)`。

### 2.1 头顺序选择表

【已确认】`xhs_pc/params.py:434-480`。业务请求固定 `include_client_hints=False`，因此只走“无 client hints”分支：

| 条件（按判断顺序） | 顺序表常量 | 行号 |
|---|---|---|
| 含 `c_device_id` 头 | `PC_BUSINESS_CDEVICE_GET_HEADER_ORDER` | `params.py:75-80` |
| 含 `xy-direction` | `PC_XY_RAP_POST_HEADER_ORDER` | `params.py:99-105` |
| 含 `x-rap-param` 且 GET | `PC_RAP_GET_HEADER_ORDER` | `params.py:106-111` |
| 含 `x-rap-param` | `PC_RAP_POST_HEADER_ORDER` | `params.py:93-98` |
| 都不含 | GET → `PC_BUSINESS_SIGNED_GET_HEADER_ORDER`；否则 `PC_BUSINESS_SIGNED_POST_HEADER_ORDER` | `params.py:69-74` / `63-68` |

各顺序表原文（逐字，即最终线上顺序）：

```
PC_BUSINESS_SIGNED_GET_HEADER_ORDER   = referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site
PC_BUSINESS_SIGNED_POST_HEADER_ORDER  = referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site
PC_RAP_GET_HEADER_ORDER               = referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, x-rap-param, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site
PC_RAP_POST_HEADER_ORDER              = referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, x-rap-param, accept, content-type, x-s, user-agent, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site
PC_XY_RAP_POST_HEADER_ORDER           = xy-direction, referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, x-rap-param, accept, content-type, x-s, user-agent, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site
PC_BUSINESS_CDEVICE_GET_HEADER_ORDER  = referer, x-xray-traceid, c_device_id, x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site
```

两条调整（`params.py:464-475`）：headers 中没有 `content-type` 时从顺序表删掉它；headers 中有 `cache-control` 而表里没有 → 插在 `cookie` 之前；有 `pragma` 而表里没有 → 插在 `priority` 之前。

`x-b3-traceid` = 16 个字符，逐位取自字符集 `abcdef0123456789`（`params.py:131-135`）。

### 2.2 RAP 白名单

【已确认】`xhs_pc_apis.py:54-62, 104-113`

```
_RAP_PATH_MARKERS = (
    "api/sns/web/v1/homefeed",
    "api/sns/web/v1/search/notes",
    "api/sns/web/v2/search/notes",
    "api/sns/web/v1/user_posted",
    "api/sns/web/v1/feed",
    "api/sns/web/v1/comment/post",
)
```

匹配规则：`path = api` 截到第一个 `?` 之前，去掉尾部所有 `/`，再去掉头部所有 `/`。`user_posted` 那条用**子串包含**判断，其余五条用**全等**判断。

本文件中的命中情况：`get_homefeed_recommend`（homefeed）、`get_note_info`（feed）、`get_user_note_info`（user_posted）、`search_note`（v2 search/notes）。白名单里的 `v1/search/notes` 与 `v1/comment/post` 在本文件**没有调用点**（已确认：全文无该路径的请求）。注意 `homefeed/category` 不等于 `homefeed`，不命中。

`x-rap-param` 生成入口 `generate_x_rap_param`（`params.py:250-281`）以子进程调 Node：`argv = ['node', rap_cli.js, api, body]`，`app_id` 为真则追加 `app_id`，否则若 `fingerprint_hex` 为真先追加 `''` 占位，再在 `fingerprint_hex` 为真时追加它。本文件恒传 `app_id='xhs-pc-web'`；`auth.profile.rap_fingerprint_hex` 默认空串（`xhs_pc/state.py:374`），此时 CLI 使用内置模板 `xhs_utils/xhs_pc/js/rap_fingerprint_template.json` 的 `bodyUnmaskedHex`（438 个十六进制字符 = 219 字节，`rap_cli.js:16-18`）。输出须以 `ByQ` 开头，否则 `RuntimeError('JS x-rap-param 生成失败')`。传入的 `api` 与 `body` 与第 5 步签名用的完全相同。算法本体见签名文档。

### 2.3 `xy-direction`

【已确认】`xhs_pc_apis.py:63-67, 115-118`

```
_XY_PATH_MARKERS = ("api/sns/web/v1/homefeed", "api/sns/web/v1/feed")
```

归一化路径**全等**命中才带。值 = `str(murmur_hash3_32(user_id, 151488) % 100 + 1)`；`user_id` 为空时为 `0`（`params.py:306-313`）。本文件命中方法：`get_homefeed_recommend`、`get_note_info`。

### 2.4 `splice_str`（query 编码）

【已确认】`xhs_pc/params.py:566-570`：`api + '?' + urlencode({k: '' if v is None else v}, doseq=True)`。即 Python `urllib.parse.urlencode` 默认规则（`quote_plus`：字母数字与 `_.-~` 原样，空格 → `+`，其余按 UTF-8 百分号编码且十六进制大写）。因此固定值 `jpg,webp,avif` 线上是 `jpg%2Cwebp%2Cavif`；空值写成 `key=`。Creator 侧的同名函数多了 `safe=':'`，二者不同，见 07 文档。

## 3. 返回风格

【已确认】全文件只有三种返回风格：

| 风格 | 形状 | 异常处理 | 方法 |
|---|---|---|---|
| A 三元组 | `(success: bool, msg: str, res_json: dict \| None)` | 整个函数体在 `try` 内；`success = res_json["success"]`（键缺失即 KeyError 被捕获），`msg = res_json.get('msg', '')`；任何异常 → `(False, str(异常), res_json 此时值，通常 None)` 并 `logger.exception` | 早期方法，见各节标注 |
| B 裸 JSON | `response.json()` 原样 | **无兜底**，网络/JSON 异常直接上抛；参数校验失败在上请求前抛 `ValueError`/`TypeError` | `share_code`、`get_widgets`、`worldcup_note_seo`、`report_note_metrics`、`report_history_web`、`get_trending_queries`、`get_celestial_lt`、`get_user_board`、`get_dqa_recommend`、`get_global_config`、`get_worldcup_display_period`、`get_worldcup_live_bar`、`sync_search_history`、`sync_search_history_captured`、`search_onebox`、`search_filter` |
| C 循环聚合 | `(success, msg, list)` | 任一页失败 → 抛出并被捕获 → `(False, msg, 已累计的 list)` | 所有 `*_some_*`、`get_*_all_*` |

风格 A 与 C 的错误信息来自 `_log_api_error`（`xhs_pc_apis.py:26-28`）：`logger.exception(...)` 后返回 `str(error)`。

响应 Cookie 回写：`get_web_config`、`get_system_config`（风格 A）与风格 B 的 `get_trending_queries` 到 `search_filter` 共 13 个方法（§4.21–§4.33）在请求后调用 `self._merge_response_cookies(response, target)`（`xhs_pc_apis.py:931-936`）：把该响应的 `Set-Cookie`（`response.cookies`）非空时经 `auth.update_cookies(updates, source_url=target)` 写回 Auth（`xhs_pc/auth.py:325-336`；`acw_tc` 按 `source_url` 主机归档）。**其余方法（含 `share_code`、`get_widgets`、`worldcup_note_seo`、`report_note_metrics`、`report_history_web` 与所有风格 C）一律不回写响应 Cookie**。

## 4. 方法逐个规格（按源码顺序）

### 4.1 `bootstrap(self, proxies: dict = None)` — `xhs_pc_apis.py:90-99`

- 调 `get_user_me(proxies)`；失败 → `RuntimeError('bootstrap user/me failed: <msg>')`。
- `uid = ((res or {}).get('data') or {}).get('user_id') or ''`；为空 → `RuntimeError('bootstrap: user/me 未返回 user_id')`。
- `auth.set_user_id(uid)`（写入 `auth.user_id`，`xhs_pc/auth.py:430-435`），返回 `self`。
- 【已确认】`XHSPcAuth.from_cookie / from_qrcode_login / from_phone_login` 三个工厂在返回前已自动执行一次 `XHS_Apis(auth).bootstrap()`（`xhs_pc/auth.py:454-455, 495-496, 529-530`），所以正常路径下 `user_id` 已就绪，`_request_params` 第 2 步的自动补调只是兜底。
- 读取的响应字段：`data.user_id`。

### 4.2 `get_homefeed_all_channel(self, proxies: dict = None)` — `187-202`，风格 A

- `GET {base_url}/api/sns/web/v1/homefeed/category`，无 query、无 body（`_request_params(api, '', 'GET')`）。不命中 RAP/xy/缓存头 → 顺序表 `PC_BUSINESS_SIGNED_GET_HEADER_ORDER`。
- 发送：`http.get(url, headers=..., cookies=..., proxies=..., timeout=15)`。
- 响应：只读 `success`、`msg`；`data` 形状未读取，⚠️ 未确认。

### 4.3 `get_homefeed_recommend(self, category, cursor_score, refresh_type, note_index, proxies: dict = None, *, num: int = 20, need_num: int = 10)` — `204-253`，风格 A

- `POST {base_url}/api/sns/web/v1/homefeed`。命中 RAP + xy → 顺序表 `PC_XY_RAP_POST_HEADER_ORDER`，首字段 `xy-direction`。
- body（键序逐字；`num`、`need_num` 先 `int()`）：

```json
{"cursor_score": <cursor_score>, "num": <int num>, "refresh_type": <refresh_type>, "note_index": <note_index>, "unread_begin_note_id": "", "unread_end_note_id": "", "unread_note_count": 0, "category": <category>, "search_key": "", "need_num": <int need_num>, "image_formats": ["jpg", "webp", "avif"], "need_filter_image": false}
```

- 发送：`http.post(url, headers, data=<body str>, cookies, proxies, timeout)`。
- 响应：读 `success`、`msg`；下游读 `data.items`（列表）与 `data.cursor_score`（原样回填，不转类型）（`269-273`）。

### 4.4 `get_homefeed_recommend_by_num(self, category, require_num, proxies: dict = None)` — `255-283`，风格 C

- 初值 `cursor_score=""`、`refresh_type=1`、`note_index=0`、`note_list=[]`。
- 循环：调 4.3（`num`/`need_num` 取默认 20/10）→ 失败即抛 → `data` 无 `items` 键则结束 → `extend(items)` → `cursor_score = data.cursor_score`，`refresh_type = 3`，`note_index += 20`（恒加 20，与 `num` 无关）→ `len(note_list) > require_num`（严格大于）则结束。
- 结束后若 `len(note_list) > require_num` 截到前 `require_num` 条。每页候选 20 条；**翻页无 sleep**。无 `has_more` 判断。

### 4.5 `get_user_info(self, user_id: str, proxies: dict = None)` — `285-315`，风格 A（唯一带 461/471 处理的方法）

- query 键序：`target_user_id`。`splice_api = splice_str("/api/sns/web/v1/user/otherinfo", {"target_user_id": user_id})`。
- `GET {base_url}{splice_api}`。不命中 RAP/xy。`_request_params(splice_api, '', 'GET')`。
- 发送后：若 `response.status_code in (461, 471)` **且**响应头有 `verifyuuid` → 调 `self.risk_qr_verify(response.headers['verifyuuid'], response.headers.get('verifytype'), str(response.status_code), proxies=proxies)`；返回 `True` 时**重新签名**（再调一次 `_request_params`，新 `x-t`/新 `seq`）并**重发一次**同样的 GET；返回 `False` 则不重发，直接对第一次的响应继续。只处理一轮，第二次仍是 461/471 不再触发（`300-309`）。
- 响应：读 `success`、`msg`；`data` 形状未读取。

### 4.6 `get_user_me(self, proxies: dict = None)` — `318-333`，风格 A

- `GET {base_url}/api/sns/web/v2/user/me`，无 query/body。命中缓存头规则（§2 第 7 步）：线上顺序为 `PC_BUSINESS_SIGNED_GET_HEADER_ORDER` 在 `cookie` 前插 `cache-control: no-cache`、在 `priority` 前插 `pragma: no-cache`。
- 响应：读 `success`、`msg`、`data.user_id`（被 `bootstrap` 读取）。

### 4.7 `get_user_note_info(self, user_id: str, cursor: str, xsec_token='', xsec_source='', proxies: dict = None)` — `335-361`，风格 A

- query 键序与固定值：`num="30"`, `cursor=<cursor>`, `user_id=<user_id>`, `image_formats="jpg,webp,avif"`, `xsec_token=<xsec_token>`, `xsec_source=<xsec_source>`。线上形如 `?num=30&cursor=&user_id=<id>&image_formats=jpg%2Cwebp%2Cavif&xsec_token=&xsec_source=`。
- `GET {base_url}/api/sns/web/v1/user_posted{query}`。命中 RAP（子串匹配）→ `PC_RAP_GET_HEADER_ORDER`，带 `x-rap-param`。
- `xsec_token`/`xsec_source` 可选，默认空串（仍出现在 query 中）。响应：读 `success`、`msg`；下游读 `data.notes`、`data.cursor`、`data.has_more`。

### 4.8 `get_user_all_notes(self, user_url: str, proxies: dict = None)` — `364-393`，风格 C

- 从 `user_url` 解析：`user_id = urlparse(url).path.split("/")[-1]`；query 解析取每个键的**最后一个**值（`_get_query_params`，`31-35`）；`xsec_token` 缺省 `""`，`xsec_source` 缺省 `"pc_search"`（`373-377`）。
- 循环：调 4.7 → 失败即抛 → `notes = data["notes"]` → `data` 有 `cursor` 键则 `cursor = str(data["cursor"])`，**否则直接结束且本页 notes 不追加** → `extend(notes)` → `len(notes) == 0` 或 `not data["has_more"]` 则结束。每页 30 条，无 sleep。

### 4.9 `get_user_like_note_info(self, user_id: str, cursor: str, xsec_token='', xsec_source='', proxies: dict = None)` — `395-421`，风格 A

- 同 4.7，路径为 `/api/sns/web/v1/note/like/page`，query 六键同序同值。不命中 RAP/xy → `PC_BUSINESS_SIGNED_GET_HEADER_ORDER`。响应读 `success`、`msg`；下游读 `data.notes`、`data.cursor`、`data.has_more`。

### 4.10 `get_user_all_like_note_info(self, user_url: str, proxies: dict = None)` — `423-452`，风格 C

- 同 4.8 的循环，差别只有 `xsec_source` 缺省为 `"pc_user"`（`436`），调 4.9。

### 4.11 `get_user_collect_note_info(self, user_id: str, cursor: str, xsec_token='', xsec_source='', proxies: dict = None)` — `454-480`，风格 A

- 同 4.7，路径 `/api/sns/web/v2/note/collect/page`。不命中 RAP。响应同 4.9。

### 4.12 `get_user_all_collect_note_info(self, user_url: str, proxies: dict = None)` — `482-511`，风格 C

- 同 4.8，`xsec_source` 缺省 `"pc_search"`（`495`），调 4.11。

### 4.13 `get_note_info(self, url: str, proxies: dict = None)` — `513-546`，风格 A

- 从 `url` 解析 `note_id = path 最后一段`；`xsec_source` 缺省 `"pc_search"`，`xsec_token` 缺省 `""`（`522-537`）。
- `POST {base_url}/api/sns/web/v1/feed`。命中 RAP + xy → `PC_XY_RAP_POST_HEADER_ORDER`。`user_id` 为空时 `_request_params` 自动 `bootstrap`。
- body 键序逐字：

```json
{"source_note_id": <note_id>, "image_formats": ["jpg", "webp", "avif"], "extra": {"need_body_topic": "1"}, "xsec_source": <xsec_source>, "xsec_token": <xsec_token>}
```

- 响应：读 `success`、`msg`；`data` 形状未读取（上游只整体透传）。

### 4.14 `_captured_json_body(data, required, *, operation)`（静态，内部） — `548-563`

- `data` 非 dict → `TypeError('<operation> requires a mapping body')`；缺任一 `required` 键 → `ValueError('<operation> missing captured fields: <缺失键逗号连接>')`；返回按**调用方传入 dict 的插入序**重建的同内容 dict（不按 `required` 顺序重排）。以下 4.15–4.19 都走它。

### 4.15 `share_code(self, note_id: str, proxies: dict = None)` — `565-581`，风格 B

- `note_id` 为空（含 `''`）→ `ValueError('share_code requires captured note_id')`。
- `POST {base_url}/api/sns/web/share/code`，body：`{"share_code": {"id": "<str(note_id)>"}}`。不命中 RAP/xy。

### 4.16 `get_widgets(self, note_id: str, *, source: str = 'web_feed', mode: int = 1, exp_flags: dict | None = None, proxies: dict = None)` — `583-604`，风格 B

- `note_id` 为空 → `ValueError('get_widgets requires captured note_id')`；`exp_flags` 为 `None` → `{'web_support_related_search': True}`。
- `POST {base_url}/api/sns/web/v2/widgets`，body 键序逐字：

```json
{"note_id": "<str(note_id)>", "scene": "web", "mode": <int(mode)>, "source": "<str(source)>", "exp_flags": <exp_flags>}
```

- 不回写响应 Cookie（风格 B 中此方法、4.15、4.17–4.19 均未调用 `_merge_response_cookies`）。

### 4.17 `worldcup_note_seo(self, note_ids, proxies: dict = None)` — `606-626`，风格 B

- `note_ids` 不是 list/tuple 或为空 → `ValueError('worldcup_note_seo requires captured note_ids')`。
- `POST {base_url}/api/sns/web/worldcup/note/seo`，body：`{"note_ids": ["<str>", ...]}`（每个元素 `str()` 化）。

### 4.18 `report_note_metrics(self, data: dict, proxies: dict = None)` — `628-644`，风格 B

- 必含键：`note_id`, `note_type`, `report_type`, `stress_test`, `trace`, `viewer`, `author`, `interaction`, `note`, `other`（`630-633`）。payload 保留调用方的键序（见 4.14）。
- `POST {base_url}/api/sns/web/v1/note/metrics_report`。各键内部形状由调用方提供，仓库未定义，⚠️ 未确认。

### 4.19 `report_history_web(self, data: dict, proxies: dict = None)` — `646-663`，风格 B

- 必含键：`events`, `extra_map`。
- `POST {base_url}/api/sns/v1/history/report_web`（注意路径**没有** `web` 段）。
- 特殊：装配后把 `content-type` 改为 `application/json`（不是默认的 `application/json;charset=UTF-8`），再重跑一次 `build_pc_business_headers(headers, cookies, api=api, method='POST')`（`654-657`）→ `PC_BUSINESS_SIGNED_POST_HEADER_ORDER`。

### 4.20 `get_search_keyword(self, word: str, proxies: dict = None)` — `666-684`，风格 A

- query 键序：`keyword=<urlencode(word)>`（注释明确：由 `urlencode` 一次编码，调用方勿预先 quote）。`GET {base_url}/api/sns/web/v1/search/recommend?keyword=...`。不命中 RAP。

### 4.21 `get_web_config(self, proxies: dict = None)` — `686-706`，风格 A + 回写 Cookie

- `POST {base_url}/api/sns/web/v1/config`，`_request_params(api, '', 'POST')` → body `''`，**无 `content-type`**（线上 `Content-Length: 0`）。命中缓存头规则。顺序表：`PC_BUSINESS_SIGNED_POST_HEADER_ORDER` 去掉 `content-type`，`cookie` 前插 `cache-control`，`priority` 前插 `pragma`。
- 发送 `data=b""`；响应后 `_merge_response_cookies`。读 `success`、`msg`。

### 4.22 `get_system_config(self, proxies: dict = None)` — `708-725`，风格 A + 回写 Cookie

- `GET {base_url}/api/sns/web/v1/system/config`，命中缓存头规则，GET 顺序表同 4.6。

### 4.23 `get_trending_queries(self, *, source: str = "UserPage", search_type: str = "trend", last_query: str = "", last_query_time: int = 0, word_request_situation: str = "FIRST_ENTER", hint_word: str = "", hint_word_type: str = "", hint_word_request_id: str = "", proxies: dict = None)` — `727-759`，风格 B + 回写 Cookie

- query 键序逐字：`source`, `search_type`, `last_query`, `last_query_time`, `word_request_situation`, `hint_word`, `hint_word_type`, `hint_word_request_id`。默认线上：`?source=UserPage&search_type=trend&last_query=&last_query_time=0&word_request_situation=FIRST_ENTER&hint_word=&hint_word_type=&hint_word_request_id=`。
- `GET {base_url}/api/sns/web/v1/search/trending/query{query}`。

### 4.24 `get_celestial_lt(self, *, device_id: str, proxies: dict = None)` — `761-778`，风格 B + 回写 Cookie

- `device_id` 为空 → `ValueError("device_id must come from browser session storage")`。
- `GET {base_url}/api/sns/web/v1/celestial/lt`。装配后用 `_insert_header_after(headers, "c_device_id", str(device_id), "x-xray-traceid")` 插入 `c_device_id`：重建 dict，跳过同名旧键，在 `x-xray-traceid` 之后插入；找不到锚则放末尾（`38-51`）。因此顺序表命中“含 `c_device_id`”分支 → `PC_BUSINESS_CDEVICE_GET_HEADER_ORDER`。

### 4.25 `get_user_board(self, user_id: str, *, num: int = 15, page: int = 1, proxies: dict = None)` — `780-793`，风格 B + 回写 Cookie

- query 键序：`user_id=<str(user_id)>`, `num=<num>`, `page=<page>`。`GET {base_url}/api/sns/web/v1/board/user?user_id=...&num=15&page=1`。

### 4.26 `get_dqa_recommend(self, *, source: str = "diandian", proxies: dict = None)` — `795-813`，风格 B + 回写 Cookie

- `source` 为 `None` 或空串 → `ValueError("source must match the captured browser query")`。
- so 域里唯一的 GET：`GET {so_base_url}/api/sns/web/v1/dqa/recommend/query?source=diandian`，`_request_params(..., target_origin=self.so_base_url)` → Cookie 取 so 主机范围。

### 4.27 `get_global_config(self, proxies: dict = None)` — `815-824`，风格 B + 回写 Cookie

- `GET {base_url}/api/sns/web/global/config`。

### 4.28 `get_worldcup_display_period(self, proxies: dict = None)` — `826-835`，风格 B + 回写 Cookie

- `GET {base_url}/api/sns/web/worldcup/dots/display_period`。

### 4.29 `get_worldcup_live_bar(self, proxies: dict = None)` — `837-846`，风格 B + 回写 Cookie

- `GET {base_url}/api/sns/web/worldcup/live_bar`。

### 4.30 `sync_search_history(self, query: str, *, client_time: int = None, proxies: dict = None)` — `848-866`，风格 B + 回写 Cookie

- `timestamp = int(client_time)`；`client_time` 为 `None` 时 `int(time.time() * 1000)`。
- `POST {so_base_url}/api/sns/web/search/history/sync`，body 键序逐字：

```json
{"client_time": <timestamp>, "ops": [{"act": "search", "q": "<str(query)>", "ct": <timestamp>}]}
```

- 同一个 `timestamp` 同时写入 `client_time` 与 `ct`。顺序表 `PC_BUSINESS_SIGNED_POST_HEADER_ORDER`。

### 4.31 `sync_search_history_captured(self, *, client_time: int, ops, proxies: dict = None)` — `868-894`，风格 B + 回写 Cookie

- `ops` 非 list → `ValueError('captured search-history ops must be a list')`。
- 同 4.30 的接口，body：`{"client_time": <int(client_time)>, "ops": <ops 原样>}`。`ops` 元素形状由调用方提供，⚠️ 未确认。

### 4.32 `search_onebox(self, query: str, *, search_id: str = None, biz_type: str = "web_search_user", request_id: str = None, proxies: dict = None)` — `896-914`，风格 B + 回写 Cookie

- `POST {base_url}/api/sns/web/v1/search/onebox`，body 键序逐字：

```json
{"keyword": "<str(query)>", "search_id": <search_id 或 generate_search_id()>, "biz_type": "<str(biz_type)>", "request_id": <request_id 或 generate_search_request_id()>}
```

- `search_id`/`request_id` 传入为真值则原样用，否则现场生成（生成规则见签名文档：`params.py:148-158`）。

### 4.33 `search_filter(self, keyword: str, search_id: str, proxies: dict = None)` — `916-929`，风格 B + 回写 Cookie

- query 键序：`keyword=<str(keyword)>`, `search_id=<str(search_id)>`。`GET {base_url}/api/sns/web/v1/search/filter?...`。

### 4.34 `search_note(self, query: str, page=1, sort_type_choice=0, note_type=0, note_time=0, note_range=0, pos_distance=0, geo="", search_id=None, proxies: dict = None)` — `938-1009`，风格 A

- 接口：`POST {so_base_url}/api/sns/web/v2/search/notes`（注释：2026-07 浏览器实抓，非 edith v1）。命中 RAP（v2 标记）→ `PC_RAP_POST_HEADER_ORDER`。
- body 键序逐字（`filters` 仅条件追加，见下）：

```json
{"keyword": <query>, "page": <page>, "page_size": 20, "search_id": <search_id 或 generate_search_id()>, "sort": <sort_type>, "note_type": <body_note_type>, "ext_flags": [], "geo": <geo 字符串>, "image_formats": ["jpg", "webp", "avif"], "session_id": <generate_search_session_id()>}
```

- `geo`：为真且不是 `str` 时先 `json.dumps(geo, separators=(',', ':'))`；写入 `"geo": geo or ""`（`964-977`）。
- `session_id` 每次调用新生成（UUIDv4，`params.py:161-166`）。
- 筛选参数取值表（【已确认】`949-963, 981-989`；语义来自 `943-945, 1016-1020` 的 docstring）：

| 参数 | 取值 → 语义 | 进入 body 的方式 |
|---|---|---|
| `sort_type_choice` | 0 综合排序, 1 最新, 2 最多点赞, 3 最多评论, 4 最多收藏 | `sort`：0→`"general"`，1→`"time_descending"`，2→`"popularity_descending"`，3→`"comment_descending"`，4→`"collect_descending"`，其它→`"general"`；且当 `filters` 追加时同一字符串写入第一项 `tags` |
| `note_type` | 0 不限, 1 视频笔记, 2 普通笔记 | `note_type`：0/1/2 原值，其它→0；`filters` 第二项 `tags` 取 `["不限", "视频笔记", "普通笔记"][note_type]`，越界→`"不限"` |
| `note_time` | 0 不限, 1 一天内, 2 一周内, 3 半年内 | 仅 `filters`：`["不限", "一天内", "一周内", "半年内"][note_time]`，越界→`"不限"` |
| `note_range` | 0 不限, 1 已看过, 2 未看过, 3 已关注 | 仅 `filters`：`["不限", "已看过", "未看过", "已关注"][note_range]`，越界→`"不限"` |
| `pos_distance` | 0 不限, 1 同城, 2 附近（docstring：指定非 0 必须同时指定 `geo`） | 仅 `filters`：`["不限", "同城", "附近"][pos_distance]`，越界→`"不限"` |

- `filters` 追加条件：**仅当 `note_time or note_range or pos_distance` 为真**（`982`）。只改 `sort_type_choice`/`note_type` 不追加（这两个直接体现在 `sort`/`note_type` 字段）。追加时固定 5 项、键序 `tags` 在 `type` 之前：

```json
"filters": [
  {"tags": [<sort_type>], "type": "sort_type"},
  {"tags": [<note_type 中文>], "type": "filter_note_type"},
  {"tags": [<note_time 中文>], "type": "filter_note_time"},
  {"tags": [<note_range 中文>], "type": "filter_note_range"},
  {"tags": [<pos_distance 中文>], "type": "filter_pos_distance"}
]
```

- 越界判定用的是 `in (0, 1, 2[, 3])` 成员测试，取值应为 int。
- 响应：读 `success`、`msg`；下游读 `data.items`、`data.has_more`。

### 4.35 `search_some_note(self, query: str, require_num: int, sort_type_choice=0, note_type=0, note_time=0, note_range=0, pos_distance=0, geo="", proxies: dict = None)` — `1011-1045`，风格 C

- 循环前 `root_search_id = generate_search_id()` 一次。循环内 `search_id = generate_search_id(root_search_id)`——传入根 id 时原样返回（`params.py:148-150`），所以**整个翻页过程共用同一个 `search_id`**；`session_id` 则每页新生成（在 4.34 内）。
- 循环：`page` 从 1 起 → 调 4.34 → 失败即抛 → `data` 无 `items` 键则结束 → `extend(items)` → `page += 1` → `len(note_list) >= require_num` 或 `not data["has_more"]` 则结束。每页 20 条，无 sleep。结束后截到前 `require_num` 条。

### 4.36 `search_user(self, query: str, page=1, proxies: dict = None)` — `1047-1074`，风格 A

- `POST {base_url}/api/sns/web/v1/search/usersearch`，body 键序逐字：

```json
{"search_user_request": {"keyword": <query>, "search_id": <generate_search_id()>, "page": <page>, "page_size": 15, "biz_type": "web_search_user", "request_id": <generate_search_request_id()>}}
```

- 不命中 RAP。响应：读 `success`、`msg`；下游读 `data.users`、`data.has_more`。

### 4.37 `search_some_user(self, query: str, require_num: int, proxies: dict = None)` — `1076-1102`，风格 C

- 循环同 4.35，但看 `data.users` 键，每页 `search_id`/`request_id` 都在 4.36 内新生成。每页 15 条，无 sleep。结束后截到前 `require_num` 条。

### 4.38 `risk_qr_verify(...)` — 见 §5。

### 4.39 `get_note_out_comment(self, note_id: str, cursor: str, xsec_token: str, proxies: dict = None)` — `1195-1220`，风格 A

- query 键序：`note_id`, `cursor`, `top_comment_id=""`, `image_formats="jpg,webp,avif"`, `xsec_token`。`GET {base_url}/api/sns/web/v2/comment/page?...`。不命中 RAP。`xsec_token` 无默认值（必填位置参数）。
- 响应：读 `success`、`msg`；下游读 `data.comments`、`data.cursor`、`data.has_more`。

### 4.40 `get_note_all_out_comment(self, note_id: str, xsec_token: str, proxies: dict = None)` — `1222-1249`，风格 C

- 循环：调 4.39 → 失败即抛 → `comments = (data or {}).get("comments") or []`；若 `comments` 为空且 `data.has_more` 不为真 → 结束（不追加）→ `data` 有 `cursor` 键则 `cursor = str(data["cursor"])`，否则结束（本页不追加）→ `extend(comments)` → `len(list) == 0` 或 `not data["has_more"]` 则结束。页大小由服务端决定（请求不带 `num`）。无 sleep。

### 4.41 `get_note_inner_comment(self, comment: dict, cursor: str, xsec_token: str, proxies: dict = None)` — `1251-1278`，风格 A

- query 键序：`note_id=comment['note_id']`, `root_comment_id=comment['id']`, `num="10"`, `cursor=<cursor>`, `image_formats="jpg,webp,avif"`, `top_comment_id=''`, `xsec_token=<xsec_token>`。`GET {base_url}/api/sns/web/v2/comment/sub/page?...`。响应读 `success`、`msg`；下游读 `data.comments`、`data.cursor`、`data.has_more`。

### 4.42 `get_note_all_inner_comment(self, comment: dict, xsec_token: str, proxies: dict = None)` — `1280-1309`，风格 C（返回的是入参）

- `comment['sub_comment_has_more']` 不为真 → 直接 `(True, 'success', comment)`。否则 `cursor = comment['sub_comment_cursor']`，循环同 4.40（调 4.41，每页 10 条，终止条件只有 `not data["has_more"]`），把累计结果 `extend` 进 `comment['sub_comments']`（**原地修改入参**，要求该键已存在）。返回 `(success, msg, comment)`。

### 4.43 `get_note_all_comment(self, url: str, proxies: dict = None)` — `1311-1333`，风格 C

- 从 `url` 取 `note_id`（path 末段）与 `xsec_token`（缺省 `''`）→ 调 4.40 得一级评论列表 → 对每条评论调 4.42（原地补二级评论，返回值丢弃）。任一步失败即抛。返回 `(success, msg, 一级评论列表)`，其中每条的 `sub_comments` 已被填充。

### 4.44 `get_unread_message(self, proxies: dict = None)` — `1335-1350`，风格 A

- `GET {base_url}/api/sns/web/unread_count`。响应读 `success`、`msg`；`data` 形状未读取。

### 4.45 `get_metions(self, cursor: str, proxies: dict = None)` — `1352-1373`，风格 A

- query 键序：`num="20"`, `cursor=<cursor>`。`GET {base_url}/api/sns/web/v1/you/mentions?...`。响应读 `success`、`msg`；下游读 `data.message_list`、`data.cursor`、`data.has_more`。

### 4.46 `get_all_metions(self, proxies: dict = None)` — `1375-1398`，风格 C

- 循环：调 4.45 → 失败即抛 → `data["message_list"]` → 有 `cursor` 键则 `cursor = str(...)`，否则结束（本页不追加）→ `extend` → `not data["has_more"]` 则结束。每页 20 条，无 sleep。

### 4.47 `get_likesAndcollects(self, cursor: str, proxies: dict = None)` — `1400-1421`，风格 A

- query 同 4.45。`GET {base_url}/api/sns/web/v1/you/likes?...`。

### 4.48 `get_all_likesAndcollects(self, proxies: dict = None)` — `1423-1446`，风格 C

- 循环同 4.46（调 4.47）。

### 4.49 `get_new_connections(self, cursor: str, proxies: dict = None)` — `1448-1469`，风格 A

- query 同 4.45。`GET {base_url}/api/sns/web/v1/you/connections?...`。

### 4.50 `get_all_new_connections(self, proxies: dict = None)` — `1471-1494`，风格 C

- 循环同 4.46（调 4.49）。

### 4.51 `get_note_no_water_video(note_id)`（静态） — `1496-1525`

- 无登录、无 Cookie、**无代理参数**（静态方法无法传 `proxies`）的文档请求。新建一个 `PcHttpClient()`，`finally` 中关闭。
- URL：`https://www.xiaohongshu.com/explore/{note_id}`。
- 头：`get_common_headers()`（`params.py:283-305`）后把 `user-agent` 覆盖为 `PC_CURRENT_BROWSER_UA`，再经 `build_pc_navigation_headers`（`params.py:25-30, 405-411`，Cookie 可选、此处不传）。线上顺序：`upgrade-insecure-requests: 1`, `user-agent`, `sec-ch-ua: "Google Chrome";v="155", "Chromium";v="155", "Not(A:Brand";v="24"`, `sec-ch-ua-mobile: ?0`, `sec-ch-ua-platform: "Windows"`, `accept: text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7`, `accept-encoding: gzip, deflate, br, zstd`, `accept-language: zh-CN,zh;q=0.9`, `priority: u=0, i`, `sec-fetch-dest: document`, `sec-fetch-mode: navigate`, `sec-fetch-site: none`, `sec-fetch-user: ?1`。`PC_CURRENT_BROWSER_UA` = `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36`（`params.py:20-23`）。注释里说 `get_common_headers` 保留 Chrome/150，但该提交下它实际已是 155（`params.py:286-290`），覆盖是空操作。
- 提取：对响应**文本**执行 `re.findall(r'<meta name="og:video" content="(.*?)">', res)[0]`（`1521`）。正则原文如上：非贪婪、不跨行、不做 HTML 实体解码。无匹配 → `IndexError` → `(False, <异常文本>, None)`。
- 返回 `(True, '成功', video_addr)` 或 `(False, msg, None)`。

### 4.52 `get_note_no_water_img(img_url)`（静态） — `1528-1558`

- **纯字符串改写，不发请求**。输出恒为 `https://ci.xiaohongshu.com/{token}?imageView2/format/jpeg`。规则表（按判断顺序，命中即止）：

| 顺序 | 条件 | `token` |
|---|---|---|
| 1 | `img_url` 含子串 `notes_pre_post/` | `'notes_pre_post/' +` 第一次出现之后的文本，截到第一个 `!` 之前，再截到第一个 `?` 之前 |
| 2 | `img_url` 含子串 `spectrum` | `'/'.join(按 '/' 切分后的末 2 段)`，截到第一个 `!` 之前，再截到第一个 `?` 之前 |
| 3 | `img_url` 含子串 `.jpg` | `'/'.join(末 3 段)`，同样截断 |
| 4 | 其它 | 末 1 段，同样截断 |

- 切分是对**整个 URL**（含 query）按 `/` 进行的。例（注释原文，`1540-1542`）：`https://sns-webpic-qc.xhscdn.com/<time>/<hash>/notes_pre_post/<img_id>!nd_dft_wlteh_webp_3` → `https://ci.xiaohongshu.com/notes_pre_post/<img_id>?imageView2/format/jpeg`。
- 【推导】规则 3 在路径段数不足 3 时会把空段拼进去（如出现 `//`），属边界行为。
- 返回 `(True, '成功', new_url)` 或 `(False, msg, None)`（后者几乎不可能，仅当 `img_url` 类型不支持 `in`/`split`）。

## 5. `risk_qr_verify(self, verify_uuid, verify_type, verify_biz, proxies: dict = None, show_qrcode=True, timeout=180.0, on_qrcode=None)` — `1104-1193`

调用方只有 4.5。`verify_biz` 传入的是 `str(response.status_code)`，即 `"461"` 或 `"471"`（docstring：461=antiSpider、471=antiSpam；`verifytype` 头实测为 124）。**xhsctl 合规边界（`AGENTS.md` 第 4 条）要求遇 461/471 只暂停交人工、不做验证码自动绕过**，本节仅作上游行为记录，重写时按 `docs/parity.md` 标“不做/暂缓”即可。

流程（【已确认】除标注外）：

1. `deadline = time.time() + timeout`（默认 180 秒，是整个方法的总预算）。
2. `payload_base` 键序逐字：`{"verifyType": str(verify_type), "verifyUuid": str(verify_uuid), "verifyBiz": str(verify_biz), "sourceSite": "/"}`。
3. 重跑安全引导（docstring：`qr/init` 只认刚出炉的引导态，旧态会被 40001 拒；`b1` 未失效，校验的是引导动作时效与页面上下文 `fe-login`）：
   - 新建 `XHSLoginApi(proxies=self._proxies(proxies))`——全新的 `PcDeviceProfile`、全新的 HTTP 会话与空 `HostCookieStore`（`xhs_pc_login_apis.py:56-96`）。
   - `boot_cookies = dict(parse_cookie_kv(str(auth.cookies or '')))`：是 Auth Cookie 的**副本**，后续改动不回写 Auth。
   - 顺序固定为 `va._ensure_profile(boot_cookies)` → `va._initialize_security(boot_cookies)` → `va._activate(boot_cookies)` → `va.ensure_webprofile(boot_cookies)`，然后 `boot_cookies['xsecappid'] = 'fe-login'`（`1136-1140`）。
   - 这四步是登录冷链（honeypot / redcaptcha / sem_sdk / ds scripting / sbtsource / seccallback / `login/activate` / `webprofile`），细节见登录规格文档；此处只列对本方法有影响的副作用：`_initialize_security` 写入 `websectiga`、`sec_poison_id`、新 `_dsl`（`xhs_pc_login_apis.py:407-416`）；`_activate` 调 `/api/sns/web/v1/login/activate`，若响应 `data.session` 非空则**覆盖副本里的 `web_session`**（`451-454`）；`ensure_webprofile` 成功后写入 `gid`（`571-578`）。⚠️ 未确认：已登录 Cookie 下 `activate` 是否返回 `session`——若返回，则后续 redcaptcha 请求是以游客 `web_session` 发出的。
4. 内部闭包 `signed_post(path, payload)`：`va._signed_request_params(boot_cookies, path, dict(payload), sec_domain=True, tier='0201', mns_profile='security_initial')` → `build_pc_login_headers(headers, va._cookies_for_url(va.base_url, boot_cookies), kind='post')` → `va.http.post(va.base_url + path, headers, data=body.encode('utf-8'), proxies=va.proxies, timeout=15)`（`1142-1150`）。即两个 redcaptcha 请求都用 `0201` 档 + `security_initial` profile、登录头顺序表 `PC_SIGNED_POST_HEADER_ORDER`、基址 `https://edith.xiaohongshu.com`。响应 Cookie 经 `_merge_response_cookies` 进 `boot_cookies`（在登录 API 内部各步完成）。
5. 外层循环 `while time.time() < deadline`：
   1. `POST /api/redcaptcha/v2/qr/init`，body = `payload_base`。响应文本以 `{` 开头才解析 JSON 取 `data.rid`；`rid` 为空 → `RuntimeError(resp.text[:120] or 'redcaptcha qr/init 未返回 rid')`（**直接抛出，不重试**）。
   2. 二维码内容：`https://www.xiaohongshu.com/web-login/qrcode-transfer?rid={rid}&verifyUuid={verify_uuid}&verifyType={verify_type}`（`1160-1161`，未做 URL 编码）。
   3. 回调：`on_qrcode` 为真则调用 `on_qrcode(qr_url)`；`show_qrcode` 为真则用 `qrcode` 库（`box_size=1, border=1`）在终端打印 ASCII 二维码（`invert=True`）；否则只 `logger.info(qr_url)`。
   4. 内层轮询 `while time.time() < deadline`：`POST /api/redcaptcha/v2/qr/status/query`，body = `payload_base` 后追加 `rid`（键序 `verifyType, verifyUuid, verifyBiz, sourceSite, rid`）。响应文本以 `{` 开头才解析，否则当空对象。取 `data.status`：

      | `status` | 动作 |
      |---|---|
      | `2` | 日志“已扫码，等待手机确认”，继续轮询 |
      | `4` | 日志“风控验证通过”，**`return True`** |
      | `3` 或 `6` | 日志“验证取消/失败”，跳出内层 → 重新 init 出新码 |
      | `5` | 日志“二维码过期”，跳出内层 → 重新 init 出新码 |
      | 其它/缺失 | 继续轮询 |

      每次未终止的轮询后 `time.sleep(1.5)`（轮询间隔 1.5 秒，`1190`）。
6. 外层循环因超时退出 → `return False`。`finally: va.close()`。
7. 调用方（4.5）拿到 `True` 后重签重发；拿到 `False` 后不重发。Auth 自身的 Cookie/状态**不会**被本方法更新。

## 6. 横向事实表

| 事实 | 内容 | 来源 |
|---|---|---|
| 需要 `xy-direction` | `get_homefeed_recommend`、`get_note_info` | `63-67, 115-118` |
| 带 `x-rap-param` | `get_homefeed_recommend`、`get_note_info`、`get_user_note_info`、`search_note` | `54-62, 104-113` |
| 带 `cache-control`/`pragma` | `get_web_config`、`get_system_config`、`get_user_me` | `157-163` |
| 带 `c_device_id` | `get_celestial_lt` | `769-771` |
| so 域（`so_base_url`） | `get_dqa_recommend`、`sync_search_history`、`sync_search_history_captured`、`search_note` | 各节 |
| `xsec_token`/`xsec_source` | 4.7/4.9/4.11（query，默认都为 `''`；`get_*_all_*` 从 URL 取，`xsec_source` 缺省：notes/collect→`pc_search`，like→`pc_user`）；4.13（body，`xsec_source` 缺省 `pc_search`，`xsec_token` 缺省 `''`）；4.39/4.41（query，只有 `xsec_token`，无默认值） | 各节 |
| 触发 461/471 处理 | 仅 `get_user_info` | `300-309` |
| 回写响应 Cookie | 调用了 `_merge_response_cookies` 的 13 个方法：4.21–4.33（含风格 A 的 4.21、4.22 与风格 B 的 4.23–4.33）；4.15–4.19 及所有风格 A/C 旧方法不回写 | 各节 |
| 空 body POST | `get_web_config` | `691-699` |
| 自定义 `content-type` | `report_history_web`（`application/json`） | `654` |
| 循环方法每页数量 | homefeed 20（`note_index += 20`）；用户笔记/点赞/收藏 30；搜索笔记 20；搜索用户 15；二级评论 10；mentions/likes/connections 20；一级评论由服务端定 | 各节 |
| 翻页间隔 | 所有循环均无 `sleep`；唯二 `sleep` 在 `risk_qr_verify`（1.5s）与 Creator 转码轮询（3s） | 全文 |

## 7. 未确认清单

1. ⚠️ 未确认：所有接口响应 `data` 的完整字段形状——上游只读取文中列出的少数键，其余字段以线上为准。
2. ⚠️ 未确认：curl_cffi 0.15.0（`chrome146`/`v2tls`）的 TLS 与 HTTP/2 指纹是否被服务端纳入风控；Rust 客户端（如 `rquest`）需另行对齐。
3. ⚠️ 未确认：`str` 型 body 由 curl_cffi 编码的具体行为（推测 UTF-8，与 `.encode('utf-8')` 等价）。
4. ⚠️ 未确认：`risk_qr_verify` 中 `login/activate` 在已登录 Cookie 下是否返回并覆盖 `web_session`；以及 redcaptcha 两个接口的完整响应字段（上游只取 `data.rid`、`data.status`）。
5. ⚠️ 未确认：`report_note_metrics`、`report_history_web`、`sync_search_history_captured` 的 payload 内部结构，上游要求调用方提供“浏览器实抓体”，仓库内无样例。
6. ⚠️ 未确认：`generate_x_rap_param` 以子进程调 Node（超时 30 秒），Node 侧算法与指纹模板内容见签名文档，本文未展开。
