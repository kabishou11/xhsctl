# 07 · 创作者接口 `XHS_Creator_Apis` 行为规格

> 上游：cv-cat/Spider_XHS，提交 `7b5a8f35516276fb18ec21e50dab5e081d689ca1`。
> 主文件：`apis/xhs_creator_apis.py`（973 行）、`xhs_utils/xhs_creator_util.py`（307 行）。辅助：`xhs_utils/xhs_creator/params.py`、`xhs_utils/xhs_creator/auth.py`、`xhs_utils/xhs_creator/state.py`、`xhs_utils/xhs_creator/http.py`、`xhs_utils/xhs_creator/js/xhs_creator_signature.js`、`xhs_utils/xhs_creator/js/xhs_creator_sign.js`、`xhs_utils/xhs_core/{auth,http,cookies}.py`。
> 行号格式 `文件:起-止`，均指上述提交。本文只描述行为与数据常量，不含上游源码。

## 0. 标记约定

| 标记 | 含义 |
|---|---|
| 【已确认】 | 直接读自源码，可按行号复核 |
| 【推导】 | 由多处源码逻辑串联得出，未做线上实测 |
| ⚠️ 未确认 | 读不透，或依赖仓库外行为（curl_cffi、OpenCV、服务端），需实测 |

签名算法本体（x-s / x-t / x-s-common / b1 / MNS0101·0201 / DS 程序）与 Creator `generate_request_params` 内部见签名规格文档；本文只写 `XHS_Creator_Apis` 如何调用、传什么、读回什么，以及 body 构造函数的逐字模板。

## 1. 常量、基址、传输

### 1.1 基址

【已确认】`xhs_creator_apis.py:153-166`、`xhs_core/auth.py:71-85`

| 成员 | 来源 role | 值 |
|---|---|---|
| `self.base_url` | `auth.origin('api')` | `https://creator.xiaohongshu.com` |
| `self.upload_url` | `auth.origin('upload')` | `https://ros-upload.xiaohongshu.com` |
| `self.edith_url` | `auth.origin('edith')` | `https://edith.xiaohongshu.com` |
| `self.xhs_web_url` | `auth.origin('public_web')` | `https://www.xiaohongshu.com` |
| （仅 `_request_params` 内）`web_origin` | `auth.origin('web')` | `https://creator.xiaohongshu.com` |

其它成员：`self.auth`、`self.http = auth.http_client`、`self._note_manager_signed = False`（首次笔记管理请求前为 `False`）。

### 1.2 模块常量（逐字）

【已确认】`xhs_creator_apis.py:30-31, 45-99`

```
TRANSCODE_MAX_RETRIES = 20
TRANSCODE_RETRY_DELAY = 3
CREATOR_HOME_REFERER = "https://creator.xiaohongshu.com/new/home"        # 仅出现在被注释掉的旧代码里，当前无调用点
CREATOR_NOTE_MANAGER_REFERER = "https://creator.xiaohongshu.com/new/note-manager"
CREATOR_PUBLISH_REFERER = "https://creator.xiaohongshu.com/publish/publish?source=official&from=tab_switch"
```

```
CREATOR_PUBLISH_COOKIE_ORDER = (
    'abRequestId', 'ets', 'a1', 'webId', 'gid',
    'x-rednote-datactry', 'x-rednote-holderctry', '_gray_did', 'id_token',
    'customer-sso-sid', 'x-user-id-creator.xiaohongshu.com',
    'customerClientId', 'access-token-creator.xiaohongshu.com',
    'galaxy_creator_session_id', 'galaxy.creator.beaker.session.id',
    'web_session', 'unread', 'webBuild', 'xsecappid', 'acw_tc',
    'websectiga', 'sec_poison_id', 'loadts',
)
```

```
CREATOR_NOTE_MANAGER_HEADER_ORDER = (
    "authorization", "referer", "x-xray-traceid", "x-t", "x-b3-traceid", "x-s-common",
    "user-agent", "accept", "x-s", "accept-encoding", "accept-language", "cookie",
    "priority", "sec-fetch-dest", "sec-fetch-mode", "sec-fetch-site",
)
CREATOR_NOTE_MANAGER_USER_INFO_HEADER_ORDER = (
    "authorization", "referer", "x-xray-traceid", "x-t", "x-b3-traceid", "x-s-common",
    "user-agent", "accept", "x-s", "accept-encoding", "accept-language",
    "cache-control", "cookie", "pragma",
    "priority", "sec-fetch-dest", "sec-fetch-mode", "sec-fetch-site",
)
```

Creator 侧相关常量（`xhs_utils/xhs_creator/params.py:22-33, 57-68`、`xhs_utils/xhs_creator/http.py:13-15`）：

```
CREATOR_ACCEPT_LANGUAGE = 'zh-CN,zh;q=0.9'
CREATOR_ACCEPT_ENCODING = 'gzip, deflate, br, zstd'
CREATOR_CURRENT_BROWSER_UA = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36'
CREATOR_SEC_CH_UA = '"Google Chrome";v="155", "Chromium";v="155", "Not(A:Brand";v="24"'
CREATOR_IMPERSONATE = 'chrome150'
CREATOR_HTTP_VERSION = 'v2tls'

CREATOR_SIGNED_GET_HEADER_ORDER = (
    'authorization', 'referer', 'x-xray-traceid', 'x-t', 'x-b3-traceid', 'x-s-common',
    'user-agent', 'accept', 'x-s', 'accept-encoding', 'accept-language', 'cookie',
    'priority', 'sec-fetch-dest', 'sec-fetch-mode', 'sec-fetch-site',
)
CREATOR_SIGNED_POST_HEADER_ORDER = (
    'authorization', 'referer', 'x-xray-traceid', 'x-t', 'x-b3-traceid', 'x-s-common',
    'user-agent', 'accept', 'content-type', 'x-s', 'accept-encoding', 'accept-language',
    'cookie', 'origin', 'priority', 'sec-fetch-dest', 'sec-fetch-mode', 'sec-fetch-site',
)
```

release 档案（`xhs_utils/xhs_creator/js/reference_profile.json` 的 `release`）：`appId = "ugc"`、`platform = "Windows"`、`signVersion = "4.3.6"`、`webProfileSdkVersion = "4.3.6"`、`b1SdkVersion = "3.5.6"`、`webBuild = "1.26.0"`、`userAgent` = Chrome/155（同上 UA）、`secChUa` 同上。

### 1.3 构造与传输

- 构造 `XHS_Creator_Apis(auth: XHSCreatorAuth)`：类型不符抛 `TypeError`；随后 `auth.validate(require_authenticated=True)`——Cookie 须含 `a1`，且 `customer-sso-sid`、`access-token-creator.xiaohongshu.com`、`galaxy_creator_session_id`、`web_session` 至少一个非空（`xhs_creator/auth.py:52-57, 196-204`）。
- 传输：`CreatorHttpClient`，`impersonate='chrome150'`、`http_version='v2tls'`、`accept_encoding='gzip, deflate, br, zstd'`（`xhs_creator/http.py:13-31`）；上游固定 `curl_cffi==0.15.0`（`requirements.txt:3`）。超时 `REQUEST_TIMEOUT = 15` 秒（`xhs_utils/http_util.py:1`）。代理回落规则同 PC：显式 `proxies` 优先，否则 `auth.proxies`（`xhs_creator_apis.py:168-169`）。
- 【已确认】`BrowserHttpClient.request`（`xhs_core/http.py:109-168`）：`cookies=` 只在 headers 无 `cookie` 时追加；`accept-encoding` 同理；POST 空 body 且无 `content-type` 时把 `content-type` 置 `None` 以抑制 libcurl 合成头。PUT 不做 content-type 处理。
- ⚠️ 未确认：`authorization` 头在本类与 `XHSCreatorAuth` 中**从未被填值**，始终是模板里的空串 `''`（`xhs_creator/params.py:186-187`）。空串经 curl_cffi 是作为“空值头”上线还是被丢弃，属仓库外行为，需抓包确认。

## 2. 通用装配 `_request_params`

【已确认】`xhs_creator_apis.py:171-232`

```
_request_params(self, api, data='', method='POST', *,
                referer=None, sec_fetch_site='same-site', b1_profile=None, b1_value=None,
                mns_profile=None, target_origin=None, order_wire_headers=True)
    -> (headers: dict, wire_cookies: dict, body: str)
```

步骤：

1. `b1_profile` 为 `None` → `'login'`（注释：发布页所有 XHR 共用同一份页面级 b1 快照，避免每次调用产生不同的 x8/x9）。
2. `web_origin = auth.origin('web')`。
3. 调 Creator `generate_request_params(auth, api, data, method, b1_profile=…, b1_value=…, mns_profile=…, origin=web_origin, referer=referer or f'{web_origin}/', sec_fetch_site=…, include_client_hints=False)`（`xhs_creator_apis.py:192-205`）。与本层相关的结论（`xhs_creator/params.py:211-262, 265-330`）：
   - **签名输入 = `api` 字符串原样（GET 类含编码后的 query）+ body 字符串**。
   - body 序列化（`params.py:324-329`）：`''`/`None` → `''`；`str` → 原样；其它 → `json.dumps(data, ensure_ascii=False, separators=(',', ':'))`，即紧凑、键序=插入序、非 ASCII 原样。
   - MNS 档位与 envConst（`state.py:435-441, 443-508`）：`security_ready` 为真 → `'0101'`，否则 `'0201'`（bootstrap 档，envConst 1306，deviceTag `nop`）。`'0101'` 下 envConst 按 `mns_profile` 路由：`publish_user_info`→1337；`publish_mountable`→1341；`publish_permit`/`publish_permit_image`/`publish_permit_video`→1349；`note_manager`/`note_manager_steady`→沿用档案自带 1339；`login_ready`→1350；**其它（含不传）→1351**。deviceTag 为 `a1`。每次调用消耗一个 MNS `seq`（`state.py:550`）。
   - `device_tag != 'nop'` 时先 `auth.ensure_ds_material()`（保证 `_dsl` 与服务端下发的 `_dsf` 程序就绪，`params.py:243-244`）。
   - 请求头模板（无 client hints，`params.py:158-208`）插入序：`user-agent`、`accept: application/json, text/plain, */*`、`accept-language: zh-CN,zh;q=0.9`、`sec-fetch-dest: empty`、`sec-fetch-mode: cors`、`sec-fetch-site: <sec_fetch_site>`、`referer: <referer>`、`priority: u=1, i`、`authorization: ''`、`x-b3-traceid`、`x-xray-traceid`、非 GET 再加 `origin: https://creator.xiaohongshu.com`、非 GET 再加 `content-type: application/json`；最后填入 `x-s`、`x-t`、`x-s-common`。
4. `target = (target_origin or self.base_url) + api`；`wire_cookies = auth.cookies_for_url(target, cookies)`（合并 target 主机专属 `acw_tc`）。
5. 若 `target` 以 `self.base_url` 开头：重排 `wire_cookies`——先按 `CREATOR_PUBLISH_COOKIE_ORDER` 顺序输出其中存在的名字，再按原顺序输出其余名字（注释：`creator.xiaohongshu.com` 的 host-only `acw_tc` 必须夹在页面 release 字段与 `websectiga`/`sec_poison_id` 之间）。
6. `order_wire_headers` 为真：`headers = build_creator_business_headers(headers, wire_cookies, method=method)`（`params.py:131-146`）——headers 里若有 `x-rap-param` 则抛 `RuntimeError('Creator RAP Header order is not verified by this builder')`；否则按 `CREATOR_SIGNED_GET/POST_HEADER_ORDER` 排序，注入 `cookie` 与 `accept-encoding: gzip, deflate, br, zstd`；严格模式，多头/缺头都抛错（`xhs_core/http.py:60-74`）。
7. `headers['user-agent'] = CREATOR_CURRENT_BROWSER_UA`。
8. 返回 `(headers, wire_cookies, body)`。

### 2.1 `splice_str`（Creator 版）

【已确认】`xhs_creator/params.py:149-155`：`api + '?' + urlencode({k: '' if v is None else v}, doseq=True, safe=':')`。与 PC 版唯一差别是 `:` 不编码（注释：Creator CAS 的 query 值里保留 URL scheme 冒号）。

### 2.2 各方法的装配参数一览

【已确认】除 envConst 列为【推导】外

| 方法 | HTTP | target | referer | sec-fetch-site | b1_profile | mns_profile | envConst |
|---|---|---|---|---|---|---|---|
| `get_user_info` | GET | `base_url` | `CREATOR_NOTE_MANAGER_REFERER` | `same-origin` | `login` | `publish_user_info` | 1337 |
| `get_topic` | POST | `edith_url` | 默认 `https://creator.xiaohongshu.com/` | `same-site` | `login` | 不传 | 1351 |
| `get_location_info` | POST | `edith_url` | 默认 | `same-site` | `login` | 不传 | 1351 |
| `get_fileIds` | GET | `base_url` | `CREATOR_PUBLISH_REFERER` | `same-origin` | `login` | `publish_permit_video`（`str(media_type).lower()=='video'`）否则 `publish_permit_image` | 1349 |
| `query_transcode` | GET | `edith_url` | 默认 | `same-site` | `login` | `publish_permit` | 1349 |
| `encryption` | GET | `xhs_web_url` | 默认 | `same-site` | `login` | 不传 | 1351 |
| `post_note` | POST | `edith_url` | `https://creator.xiaohongshu.com/` | `same-site` | `login` | 不传 | 1351 |
| `get_posted_notes_page` | GET | `base_url` | `CREATOR_NOTE_MANAGER_REFERER` | `same-origin` | `note_manager` | 首次 `note_manager`，之后 `note_manager_steady` | 1339 |

`get_fileIds` 的注释说明：两种 media_type 的 envConst 都是 1349，属页面/会话状态而非媒体类型常量（`xhs_creator_apis.py:356-359`、`state.py:468-472`）。

## 3. 返回风格

| 风格 | 形状 | 异常 | 方法 |
|---|---|---|---|
| A 三元组 | `(success: bool, msg: str, res_json: dict \| None)` | `try` 兜底，异常 → `(False, str(异常), None)` | `get_user_info`、`get_topic`、`get_location_info`、`query_transcode`、`encryption`、`get_posted_notes_page` |
| B 自定义三元组 | 见各方法 | `upload_media` 兜底；`get_fileIds` 兜底但携带 `(last_json, last_xt)` | `get_fileIds`、`upload_media` |
| C 裸上抛 | — | **无兜底**，异常直接抛给调用方 | `post_note`、`get_file_info`、`extract_video_cover_and_metadata` |
| D 聚合 | `(success, msg, notes)` | 每个失败分支显式返回，已累计的 `notes` 一并返回 | `get_all_posted_notes` |

错误信息来自 `_log_api_error`（`xhs_creator_apis.py:114-116`）：`logger.exception(...)` 后返回 `str(error)`。

## 4. 方法逐个规格（按源码顺序）

### 4.1 `bootstrap(self, proxies=None)` — `234-239`

调 `get_user_info(proxies=proxies)`；失败抛 `RuntimeError('Creator bootstrap user/info failed: <msg>')`；成功返回 `self`。不写回任何字段（Creator 侧没有 PC 那种 `user_id` 回写）。

### 4.2 `get_user_info(self, proxies=None)` — `241-280`，风格 A

- `GET {base_url}/api/galaxy/user/info`，无 query/body。装配参数见 §2.2。
- 装配后追加 `cache-control: no-cache`、`pragma: no-cache`（`254-255`），再经 `_creator_note_manager_headers(headers, cookies, user_info=True)`（`119-136`）按 `CREATOR_NOTE_MANAGER_USER_INFO_HEADER_ORDER` 重排，`accept_encoding` 取 `CREATOR_ACCEPT_ENCODING`，Cookie 字符串由该函数注入。
- 发送：`http.get(url, headers=wire_headers, proxies=..., timeout=15)`——**不传 `cookies=`**（Cookie 已在 headers 内）。
- 响应后：`auth.update_cookies(response.cookies, source_url=url)`（`271-274`；注释：发布页导航要从这个响应拿到 `creator.xiaohongshu.com` 的 host-only `acw_tc`，供紧随其后的 permit/upload 使用）。
- 返回：`success = bool(res_json.get('success'))`；`msg = res_json.get('msg') or ('成功' if success else '登录态无效')`。`data` 形状未读取。

### 4.3 `get_topic(self, keyword, proxies=None)` — `282-315`，风格 A

- `POST {edith_url}/web_api/sns/v1/search/topic`，body 键序逐字：

```json
{"keyword": <keyword>, "suggest_topic_request": {"title": "", "desc": "#<keyword>"}, "page": {"page_size": 20, "page": 1}}
```

- `desc` 固定为 `f"#{keyword}"`。发送 `data=body.encode('utf-8')`，并传 `cookies=cookies`（headers 已含 cookie，传输层不会再加）。
- 返回：`success, msg = res_json["success"], res_json["msg"]`（两键都**必需**，缺则 KeyError 被兜底）。下游（`post_note`）读 `data.topic_info_dtos[0]` 的 `id`、`link`、`name`。

### 4.4 `get_location_info(self, keyword, proxies=None)` — `317-340`，风格 A

- `POST {edith_url}/web_api/sns/v1/local/poi/creator/search`，body 来自 `get_loc_data(keyword)`（`xhs_creator_util.py:186-195`，键序逐字）：

```json
{"latitude": 31.161327166987615, "longitude": 121.45301809352632, "keyword": <keyword>, "page": 1, "size": 50, "source": "WEB", "type": 3}
```

- 经纬度是写死的上海值。返回同 4.3。下游读 `data.poi_list[0]` 的 `name`、`full_address`、`poi_id`、`poi_type`。

### 4.5 `get_fileIds(self, media_type, proxies=None)` — `343-448`，风格 B；别名 `get_file_ids(self, media_type, proxies=None)` — `450-452`

- query 来自 `get_fileIds_params(media_type)`（`xhs_creator_util.py:85-92`），键序逐字：`biz_name=spectrum`, `scene=<media_type>`, `file_count=1`, `version=1`, `source=web`。线上：`?biz_name=spectrum&scene=image&file_count=1&version=1&source=web`（video 时 `scene=video`）。
- `GET {base_url}/api/media/v1/upload/creator/permit{query}`。注释（`356-359`）：`media_type` 取值 `image`/`video`（`xhs_creator_apis.py:342`）。
- **重试**：最多 3 次尝试（`354`），**每次重新走 `_request_params`**（新 `x-t`、新 `seq`，注释明确不允许重放），无 sleep。每次：`last_xt = headers.get('x-t')` → GET → `auth.update_cookies(response.cookies, source_url=...)` → `res_json = response.json()`。请求或解析异常 → 立即 `(False, <异常文本>, (last_json, last_xt))`。
- 判定（`420-446`）：`data = res_json.get('data') or {}`；`result = data.get('result') or {}`；`permits = data.get('uploadTempPermits') or []`；`success = bool(res_json.get('success') or result.get('success'))`。`success` 且 `permits` 非空 → `(True, '获取fileIds成功', (res_json, last_xt))`。否则 `code = res_json.get('code', result.get('code'))`，`status = response.status_code`，`retryable = status == 406 or code == -1`；`message = res_json.get('msg') or res_json.get('message') or result.get('msg') or result.get('message')`。`retryable` 且 `attempt < 2` → 记 warning 继续；否则 `message` 为空时补 `获取上传许可失败 (HTTP <status>, code=<code>)`，返回 `(False, str(message), (res_json, last_xt))`。
- 环境变量 `XHS_CREATOR_DEBUG` 为真时额外 `logger.debug` 两条（`375-391, 407-416`），不影响流程。
- 响应字段（下游 `upload_media` 读取）：`data.uploadTempPermits[0]` 的 `uploadAddr`（可选）、`fileIds[0]`、`expireTime`、`token`；`x-t` 以 `last_xt` 回传。

### 4.6 `upload_media(self, path_or_file, media_type, proxies=None)` — `454-518`，风格 B

- 结果初值（键序）：`{"fileIds": "", "width": "", "height": "", "video_id": ""}`。
- `_load_media_bytes(path_or_file)`（`34-43`）：`bytes/bytearray/memoryview` → `bytes()`；`str`/`os.PathLike` → 读本地文件；其它 → `TypeError`。注释：先读文件再申请许可，路径错误不浪费许可额度。
- `get_fileIds(media_type)` 失败 → `RuntimeError(msg)`。取 `permit = data['data']['uploadTempPermits'][0]`：
  - `upload_host = permit.get('uploadAddr') or self.upload_url.replace('https://', '')`，即缺省 `ros-upload.xiaohongshu.com`。
  - `upload_url = upload_host if upload_host.startswith('http') else f"https://{upload_host}"`。
  - `file_ids = permit['fileIds'][0].split('/')[-1]`（末段）。
  - `expire_time = permit['expireTime']`；`token = permit['token']`；`res['fileIds'] = file_ids`。
  - `xt, expire_time = str(xt)[:10], str(expire_time)[:10]`（毫秒时间戳截前 10 位 = 秒）；`message = f"{xt};{expire_time}"`。
- 图片：`get_file_info(bytes, "image")` → `(width, height, file, file_size)`，写入 `res['width']`、`res['height']`、`res['file_size']`、`res['mime_type'] = "image/png"`（固定值，不探测）。视频：`get_file_info(bytes, "video")` → `(file, file_size)`，只写 `res['file_size']`。
- 签名：`signature = getSignature(message, file_ids, file_size, upload_host)`，算法见 §5.1。
- 请求头：`get_upload_media_headers(message, signature, token, user_agent=auth.profile.release['userAgent'], upload_host=upload_host)`，见 §5.2。
- **PUT**：`http.put(upload_url + "/spectrum/{file_ids}", headers=headers, data=file, proxies=..., timeout=15)`，**不传 Cookie**（注释：ROS 上传域收不到 creator 的登录 Cookie）。随后 `response.raise_for_status()`。
- 视频：`res['video_id'] = response.headers.get('X-Ros-Video-Id')`；缺失 → `ValueError('upload response missing X-Ros-Video-Id')`。
- 异常 → `(False, <异常文本>, None)`；成功 → `(True, "上传成功", res)`。
- 【推导】若服务端 `uploadAddr` 自带 scheme，`upload_host` 会含 `https://` 并原样进入签名的 `host=` 字段；仓库未对该情形做归一化，⚠️ 未确认线上 `uploadAddr` 的实际形态。

### 4.7 `query_transcode(self, video_id, proxies=None)` — `520-554`，风格 A

- query 键序：`video_id=<str(video_id)>`, `need_transcode=false`, `resource_type=0`。`GET {edith_url}/web_api/sns/capa/postgw/query_transcode{query}`。注释（`531-532`）：沿用发布许可页的 0101/a1 档位；另需 www 侧 `web_session`（PC 登录签发），否则 401 无登录信息。
- 返回：`success = res_json["success"]`（必需键）；`msg` 仅当响应含 `msg` 键时取之，否则 `''`。下游读 `data` 的 `hasFirstFrame` / `has_first_frame` / `firstFrameFileId` / `first_frame_file_id` / `status`（见 §4.9 步骤 2）。

### 4.8 `encryption(self, file_id, proxies=None)` — `556-585`，风格 A（**仓库内无调用点**）

- query 键序：`file_id=<file_id>`, `type=image`, `ts=<str(int(time.time()*1000))>`, `sign=<urlSing(file_id)>`。`GET {xhs_web_url}/web_api/sns/v5/creator/file/encryption{query}`。
- 返回：`success, msg = res_json["success"], res_json["msg"]`（都必需）。
- 【已确认】全文检索：`encryption(` 除定义外没有任何调用，`post_note` 流程里**没有**这一步。`type` 固定 `image`，`sign` 算法见 §5.3。

### 4.9 `post_note(self, noteInfo, proxies=None)` — `587-757`，风格 C

**`noteInfo` 键表**（【已确认】`587-596, 617-618, 670-672, 696`）

| 键 | 类型 | 默认 | 必填性 | 用途 |
|---|---|---|---|---|
| `title` | str | `''` | 可选 | `common.title` |
| `desc` | str | `''` | 可选 | `common.desc`；追加话题时会在末尾续写 |
| `postTime` | str/int | `None` | 可选 | 非 `None` → 定时发布形态（`bizType=13`，`postTime` 以字符串写入） |
| `location` | str | `None` | 可选 | 非 `None` → 先 `get_location_info` 查 POI |
| `type` | int | `1` | 可选 | `privacy_info.type`：`0`=公开，`1`=仅自己可见，`2`=仅互关好友可见（注释 `xhs_creator_util.py:166-168`；旧取值已失效，`2` 且 `user_ids` 为空会被 `-9059` 打回）。**默认值 1 即“仅自己可见”**，demo 显式传 `1`（`demo.py:173`） |
| `media_type` | str | `'image'` | 可选 | `'video'` 走视频分支；其它任何值都走图文分支 |
| `video` | bytes/路径 | — | 视频分支必填 | 为假值 → `ValueError('video media requires noteInfo["video"]')` |
| `images` | list[bytes/路径] | `[]` | 图文分支必填且非空 | 空 → `ValueError('image media requires noteInfo["images"]')` |
| `topics` | list[str] | `[]` | 可选 | 逐个查话题并写入 `hash_tag` 与 `desc` |

**步骤**（按执行顺序）：

1. 取值（§键表）。`location is not None` → `get_location_info(location)`，失败抛 `RuntimeError(msg)`；`poi_list = (location_info.get('data') or {}).get('poi_list') or []`，为空抛 `RuntimeError('未找到该地点')`；取第一条构造 `post_loc = {"name": poi['name'], "subname": poi['full_address'], "poi_id": poi['poi_id'], "poi_type": poi['poi_type']}`（键序逐字）。`location` 为 `None` → `post_loc = {}`（`597-615`）。
2. **视频分支**（`617-667`）：
   1. `video = _load_media_bytes(noteInfo['video'])`。
   2. `cover, metadata = self.extract_video_cover_and_metadata(video)`（§4.11）。
   3. `fileInfo = upload_media(video, media_type)`，失败抛 `RuntimeError(msg)`。
   4. `coverInfo = upload_media(cover, 'image')`，失败抛。
   5. 转码轮询：`for _ in range(20)`：`query_transcode(fileInfo['video_id'])`；**`success` 为假 → 记 warning“转码查询不可用，跳过等待直接发布”，置 `transcode_ready = True` 并跳出**（注释：2026-07-25 实证 Creator 登录只发 creator 系 Cookie，`query_transcode` 会 401，服务端异步转码，等待仅为封面建议）。`success` 为真时看 `data_info = res.get('data') or {}`，满足任一即就绪：`hasFirstFrame is True`、`has_first_frame is True`、`firstFrameFileId` 真值、`first_frame_file_id` 真值、`status in (2, 'success', 'SUCCESS')`、`data_info` 为空。未就绪 → `time.sleep(3)`。注意第 20 次未就绪也会先 `sleep(3)` 再退出循环，所以最坏情况是 20 次查询 + 20×3 秒。循环结束仍未就绪 → `TimeoutError('video transcode not ready after polling')`。
   6. `data = get_post_note_video_data(title, desc, postTime, post_loc, privacy_type, fileInfo, coverInfo, metadata)`（§5.6.3）。
3. **图文分支**（`668-689`）：`images` 为空抛 `ValueError`；逐张 `upload_media(image, media_type)`，失败抛；汇总 `fileInfos` 后 `data = get_post_note_image_data(title, desc, postTime, post_loc, privacy_type, fileInfos)`（§5.6.2）。
4. **`post_loc` 处理**（`693-694`）：`post_loc` 为空（未选地点）→ 从 `data['common']` **删除** `post_loc` 键。注释：发空对象 `{}` 会被服务端以参数错误 `result=-9059` 打回。
5. **话题**（`696-711`）：对每个 `topic`：`get_topic(topic)` 失败抛；`res_json['data']['topic_info_dtos']` 为空抛 `RuntimeError('未找到话题<topic>')`；取 `[0]`，`insert_topic = {"id": t['id'], "link": t['link'], "name": t['name'], "type": 'topic'}`（键序逐字，`type` 固定 `'topic'`），`data['common']['hash_tag'].append(insert_topic)`，`data['common']['desc'] += f" #{t['name']}[话题]# "`。
6. **发布请求**（`716-732`）：`_request_params("/web_api/sns/v2/note", data, 'POST', referer=f'{self.base_url}/', target_origin=self.edith_url, order_wire_headers=False)`。注释：referer 是站点根路径而非发布页 URL；`order_wire_headers=False` 是因为 `build_creator_business_headers` 遇到 `x-rap-param` 会抛错。随后 `headers['x-rap-param'] = generate_x_rap_param(post_api, body, fingerprint_hex=load_creator_rap_fingerprint_hex())`（不传 `app_id`）。
   - 【推导】线上头顺序 = 模板插入序 + 末尾追加 `x-rap-param`，再由传输层在最后追加 `cookie`、`accept-encoding`：`user-agent, accept, accept-language, sec-fetch-dest, sec-fetch-mode, sec-fetch-site, referer, priority, authorization, x-b3-traceid, x-xray-traceid, origin, content-type, x-s, x-t, x-s-common, x-rap-param, cookie, accept-encoding`。
   - `x-rap-param` 入参：`api` = `/web_api/sns/v2/note`（无 query）；`body` = 与签名相同的紧凑 JSON 字符串；指纹 = §5.5。子进程 argv 形如 `node rap_cli.js <api> <body> '' <fingerprintHex>`（第 5 位空串占位，因 `app_id` 为空而 `fingerprint_hex` 非空，`xhs_pc/params.py:264-270`），CLI 侧 `appId` 为 `undefined`（`rap_cli.js:11`）。
   - 注释：Creator 模板（436B）与 PC homefeed 模板（219B）不同，用 PC 模板会被 `-9059` 打回。
7. **重试**（`736-751`）：`for attempt in range(3)`：`POST {edith_url}/web_api/sns/v2/note`，`data=body.encode('utf-8')`，`cookies=cookies`。响应 `success` 为真 → 跳出；`res_json.get("code") != -1` → 跳出；否则记 warning“发布被边缘拒绝（code=-1），重发 (n/3)”再发。**三次用的是同一份已签名 headers 与同一份 body（不重新签名），无 sleep**；只有 `code == -1` 才重试，业务错误（如 `-9059`）不重试。
8. 返回：`success = bool(res_json.get("success"))`；`msg = res_json.get("msg") or res_json.get("message") or ("成功" if success else "发布失败")`。注释：成功响应形如 `{"result":0,"success":true,"msg":"",...}`，部分响应缺 `msg`。

写操作：xhsctl `AGENTS.md` 第 4 条要求写操作单次、人工确认、进审计日志——上游的 `code=-1` 自动重发与“转码不可用直接发布”在重写时需按合规边界取舍。

### 4.10 `get_file_info(self, file, media_type="image")` — `759-771`

- `file_size = len(file)`。
- `media_type == "image"`：`cv2.imdecode(np.frombuffer(file, np.uint8), cv2.IMREAD_COLOR)`；返回 `None` → `ValueError('image decode failed')`。`shape` 为 `(h, w, channels)`，`width, height = shape[1], shape[0]`。**若 `width > 2 * height` 则 `height = int(width / 2)`**（过宽图把高按 2:1 截断，只改上报值不改像素）。返回 `(width, height, file, file_size)`。
- 其它（视频）：返回 `(file, file_size)`。
- 依赖：`cv2`、`numpy`（`_load_opencv`，`102-111`，缺则 `RuntimeError`）。
- ⚠️ 未确认：`cv2.imdecode` 是否按 EXIF 方向旋转（随 OpenCV 版本而异），直接影响上报的宽高；Rust 侧需选定并验证。

### 4.11 `extract_video_cover_and_metadata(self, video)` — `773-823`

- 把字节写到 `tempfile.NamedTemporaryFile(delete=False, suffix=".mp4")`，`finally` 删除。
- `cv2.VideoCapture(path)`；未打开 → `ValueError("video decode failed")`。
- `fps = cap.get(CAP_PROP_FPS) or 0`；`frame_count = cap.get(CAP_PROP_FRAME_COUNT) or 0`；`width = int(cap.get(CAP_PROP_FRAME_WIDTH) or 0)`；`height = int(cap.get(CAP_PROP_FRAME_HEIGHT) or 0)`；`duration_ms = int(frame_count / fps * 1000) if fps else 0`（向零截断）。
- `success, frame = cap.read()` 读**第一帧**，随即 `cap.release()`；失败 → `ValueError("video cover frame decode failed")`。
- `cv2.imencode(".jpg", frame)`；失败 → `ValueError("video cover encode failed")`。封面字节 = `encoded.tobytes()`（OpenCV 默认 JPEG 参数）。
- 返回 `(cover_jpeg_bytes, metadata)`，`metadata` 键序逐字（【已确认】`799-819`；这就是 body 里 `composite_metadata` 与 `segments.items[0].original_metadata` 的内容，**采样率 48000、双声道、BT.709 全部写在这里，再由 §5.6.3 原样嵌入 body**）：

```json
{"video": {"bitrate": null, "colour_primaries": "BT.709", "duration": <duration_ms>, "format": "AVC", "frame_rate": <round(fps,3)，fps 为 0 时 0>, "height": <height>, "matrix_coefficients": "BT.709", "rotation": 0, "transfer_characteristics": "BT.709", "width": <width>}, "audio": {"bitrate": null, "channels": 2, "duration": <duration_ms>, "format": "AAC", "sampling_rate": 48000}}
```

- 音频元数据不是探测值，全部写死：`channels=2`、`sampling_rate=48000`、`format="AAC"`、`bitrate=null`，`duration` 复用视频时长。视频的色彩三件套写死 `BT.709`、`format="AVC"`、`rotation=0`。
- `frame_rate` 是浮点（如 `29.97`、整数值时也是 `30.0`）。
- ⚠️ 未确认：OpenCV 解码器（FFMPEG/其他后端）给出的 `FPS`/`FRAME_COUNT` 与第一帧像素随版本与后端略有差异；封面 JPEG 字节不必逐字节一致（是用户内容），但 `width/height/duration/frame_rate` 参与签名 body。

### 4.12 `get_posted_notes_page(self, page=0, tab=0, proxies=None)` — `878-929`，风格 A

- query 键序：`tab=<str(int(tab))>`, `page=<str(int(page if page is not None else 0))>`。`GET {base_url}/api/galaxy/v2/creator/note/user/posted?tab=0&page=0`。
- `mns_profile`：`self._note_manager_signed` 为假 → `'note_manager'`，否则 `'note_manager_steady'`；请求发出前置 `_note_manager_signed = True`（`892-906`）。
- 头：`_creator_note_manager_headers(headers, self.auth.cookies_for_url(self.base_url + splice_api, cookies))`（`user_info=False` → `CREATOR_NOTE_MANAGER_HEADER_ORDER`）。【推导】这里的 `cookies` 已是 `_request_params` 按 `CREATOR_PUBLISH_COOKIE_ORDER` 重排过的结果，再过一次 `cookies_for_url` 只是合并 host cookie，顺序不变。
- 发送不传 `cookies=`。返回：`success = bool(res_json.get('success'))`；成功 → `msg = res_json.get('msg') or '成功'`；失败 → `msg = res_json.get('msg') or res_json.get('message') or f'获取作品列表失败 (HTTP {status}, code={code})'`（`code = res_json.get('code', 'unknown')`，`status = response.status_code or 'unknown'`）。
- 响应：下游读 `data.notes`（列表）与 `data.page`（**下一页游标**，`-1` 表示结束）。

### 4.13 `get_publish_note_info(self, page=0, proxies=None)` — `931-933`

兼容别名：`get_posted_notes_page(page=page, proxies=proxies)`（`tab` 取默认 0）。源码 `825-876` 另有一段被注释掉的旧实现（`/api/galaxy/creator/data/note_stats/new`），不是活代码。

### 4.14 `get_all_posted_notes(self, tab=0, proxies=None)` — `935-963`，风格 D

- `page = 0`，`notes = []`，`seen_pages = set()`。循环：
  1. `page in seen_pages` → `(False, f'作品列表返回重复分页游标: {page}', notes)`；否则加入。
  2. `get_posted_notes_page(page=page, tab=tab)`；失败 → `(False, msg, notes)`。
  3. `data = (res_json or {}).get('data') or {}`；`page_notes = data.get('notes') or []`；非 list → `(False, '作品列表 data.notes 不是数组', notes)`；`notes.extend(page_notes)`。
  4. `next_page = data.get('page', -1)`；`page = int(next_page)`，`TypeError/ValueError` → `(False, f'作品列表分页游标无效: {next_page!r}', notes)`；`page == -1` → 结束。
- 结束返回 `(True, '成功', notes)`。无 sleep，无页大小参数（由服务端定）。多次调用之间共享 `_note_manager_signed`，第二次起走 `note_manager_steady`。

### 4.15 `get_all_publish_note_info(self, proxies=None)` — `965-967`

兼容别名：`get_all_posted_notes(proxies=proxies)`（`tab=0`）。

### 4.16 模块尾部 — `970-973`

`XHSCreatorApis = XHS_Creator_Apis`；`__all__ = ['XHS_Creator_Apis', 'XHSCreatorApis']`。

## 5. `xhs_utils/xhs_creator_util.py` 构造函数与算法

### 5.1 上传签名 `getSignature(message, fileId, contentLength, host)` — `xhs_creator_signature.js:3-18`

【已确认】算法（用文字描述，常量逐字）：

1. `key = 'null'`（字面字符串 `null` 作为 HMAC 密钥）。
2. `key2 = hex(HMAC-SHA1(key_utf8("null"), message))`，40 个小写十六进制字符。
3. 待签串 `S1`（模板逐字）：`"put\n"` + `"/spectrum/" + fileId + "\n"` + `"\n"` + `"content-length=" + contentLength + "&host=" + host + "\n"`。
4. `params = hex(SHA1(S1))`。
5. 待签串 `S2`：`"sha1\n" + message + "\n" + params + "\n"`。
6. 返回 `hex(HMAC-SHA1(key2, S2))`（小写十六进制）。
7. 【推导】第 6 步的密钥是 `key2` 这 40 个字符的 **ASCII 字节**（CryptoJS 对字符串 key 一律按 UTF-8 处理，不会把十六进制串解码成 20 字节）；Rust 侧若先 hex-decode 再 HMAC 会得到不同结果。此点属 CryptoJS 库语义，建议用上游注释里的样例做一次向量核对。

调用点传参（`xhs_creator_apis.py:488-494`）：`message = f"{xt[:10]};{expire_time[:10]}"`、`fileId = file_ids`、`contentLength = file_size`（字节数）、`host = upload_host`。文件内注释样例：`message="1709905283;1709912483"`、`fileId='UcaECZ-40xa7Uir1V8msV4XAq3bF6E8m16IT5eoR6Z12spg'`、`contentLength=13975`（`xhs_creator_signature.js:19-22`）。JS 侧 `host` 缺省 `'ros-upload.xiaohongshu.com'`，但 Python 恒传。

### 5.2 上传请求头 `get_upload_media_headers(message, signature, token, *, user_agent, upload_host='')` — `xhs_creator_util.py:94-115`

【已确认】返回 dict，键序逐字：

```
accept: */*
accept-encoding: gzip, deflate, br, zstd
accept-language: zh-CN,zh;q=0.9,en;q=0.8,zh-TW;q=0.7,ja;q=0.6
authorization: q-sign-algorithm=sha1&q-ak=null&q-sign-time=<message>&q-key-time=<message>&q-header-list=content-length;host&q-url-param-list=&q-signature=<signature>
cache-control: ""            # 空串
content-type: ""             # 空串
origin: https://creator.xiaohongshu.com
referer: https://creator.xiaohongshu.com/
sec-fetch-dest: empty
sec-fetch-mode: cors
sec-fetch-site: <'cross-site' 若 str(upload_host) 含 'xhscdn.com'，否则 'same-site'>
user-agent: <user_agent>
x-cos-security-token: <token>
```

- 注释：2026-07-25 实抓 `ros-upload-d4` PUT：`accept-encoding` 含 `zstd`、`accept-language` 为长列表、无 `pragma`；`sec-fetch-site` 随上传域与 creator 站点关系变化（`xhscdn.com` → `cross-site`）。
- ⚠️ 未确认：`cache-control`/`content-type` 是空串而非 `None`，在 curl_cffi 0.15.0 中是作为空值头发送还是被丢弃，需抓包确认。
- 这些头**不经** `ordered_wire_headers`，直接交给 `http.put`；传输层按 dict 顺序发送，PUT 不做 content-type 处理。

### 5.3 `urlSing(value, timestampMs)` — `xhs_creator_sign.js:18-25`

【已确认】`now = Date.now()`（Python 调用未传 `timestampMs`）；`secondsHex = dec2hex(now / 1000)`——秒数的十六进制、**小写、无前导零、无填充**（`dec2hex` 逐个半字节转字符，`xhs_creator_sign.js:5-16`）；返回 `md5_hex("hIJXulBFYcGRQjrz" + value + secondsHex)`。前缀 `hIJXulBFYcGRQjrz` 逐字。

【推导】`encryption` 的 query 里 `ts`（毫秒，Python `int(time.time()*1000)`）与 `sign` 内的秒（JS `Date.now()`）是两次独立取时，跨界秒时二者不对应，上游未做对齐。

### 5.4 `get_fileIds_params(scene)` 与 `get_loc_data(keyword)`

见 §4.5、§4.4 的逐字模板（`xhs_creator_util.py:85-92, 186-195`）。

### 5.5 `load_creator_rap_fingerprint_hex()` — `xhs_creator_util.py:42-60`

- 模板文件 `xhs_utils/xhs_creator/js/rap_fingerprint_creator.json`，取键 `bodyUnmaskedHex`（872 个十六进制字符 = 436 字节；文件 `note` 字段长 193 字符，未使用）。
- 校验 `raw[:6].hex() == '03ea00000010'`，否则 `RuntimeError('creator rap fingerprint template 03ea Uuid section not found')`。
- `raw[6:22]`（16 字节）替换为 16 个随机字符，字符集 `_ALPHABET36 = '0123456789abcdefghijklmnopqrstuvwxyz'`（逐字），ASCII 编码；注释：`03ea` 段是会话 Uuid，每次随机以免静态指纹聚类；`03eb` 槽位由生成侧按 url+body 现算覆写。
- 返回全部 436 字节的小写十六进制字符串。每次 `post_note` 调用一次（随机 Uuid 每次不同）。
- 模板正文（872 字符）不在此搬运，重写时按合规流程从 `docs/compliance.md` 许可到位后的来源取用。

### 5.6 发布 body 构造：`get_post_note_image_data` / `get_post_note_video_data`（`xhs_creator_util.py:117-184, 198-307`）

#### 5.6.1 公共片段

- `business_binds`（字符串，不是对象）两种形态：
  - `postTime is None`（立即发布）：
    - 图文：`{"version":1,"noteId":0,"bizType":0,"noteOrderBind":{},"notePostTiming":{},"noteCollectionBind":{"id":""},"noteSketchCollectionBind":{"id":""},"noteCopyBind":{"copyable":false},"interactionPermissionBind":{"commentPermission":0},"optionRelationList":[]}`
    - 视频：同上，仅 `"noteCopyBind":{"copyable":true}`。
  - `postTime` 非 `None`（定时）：`{"version":1,"noteId":0,"bizType":13,"noteOrderBind":{},"notePostTiming":{"postTime":"<postTime>"},"noteCollectionBind":{"id":""}}`——注意**没有** `noteSketchCollectionBind`/`noteCopyBind`/`interactionPermissionBind`/`optionRelationList` 四键；`postTime` 经 f-string 写成字符串（传 int 也是字符串）。
- `source`（字符串）的 Python 值：`{"type":"web","ids":"","extraInfo":"{\"subType\":\"official\",\"systemId\":\"web\"}"}`；进 body 后线上形态为 `"source":"{\"type\":\"web\",\"ids\":\"\",\"extraInfo\":\"{\\\"subType\\\":\\\"official\\\",\\\"systemId\\\":\\\"web\\\"}\"}"`（两层转义）。
- `contextJson`（字符串）的 Python 值：`{"recommend_title":{"recommend_title_id":"","is_use":3,"used_index":-1},"recommendTitle":[],"recommend_topics":{"used":[]}}`。
- `privacy_info`：`{"op_type": 1, "type": <privacy_type>, "user_ids": []}`（`op_type` 恒 1）。
- `common` 的键序（图文与视频相同）：`type, title, note_id, desc, source, business_binds, ats, hash_tag, post_loc, privacy_info, goods_info, biz_relations, capa_trace_info`。`note_id` 恒 `""`；`ats`、`biz_relations` 恒 `[]`；`goods_info` 恒 `{}`；`capa_trace_info` 恒为 `{"contextJson": <字符串>}`（视频分支是内容相同的硬编码字符串）。`post_loc` 可能在构造后被 `post_note` 删除（§4.9 步骤 4）。
- 顶层键序：`common, image_info, video_info`。

#### 5.6.2 图文 body：`get_post_note_image_data(title, desc, postTime, post_loc, privacy_type, fileInfos)`

```json
{"common": {"type": "normal", "title": <title>, "note_id": "", "desc": <desc>, "source": <source 字符串>, "business_binds": <business_binds 字符串>, "ats": [], "hash_tag": [], "post_loc": <post_loc>, "privacy_info": {"op_type": 1, "type": <privacy_type>, "user_ids": []}, "goods_info": {}, "biz_relations": [], "capa_trace_info": {"contextJson": <contextJson 字符串>}}, "image_info": {"images": [<image>, ...]}, "video_info": null}
```

每个 `image`（按 `fileInfos` 顺序，键序逐字）：

```json
{"file_id": "spectrum/<fileInfo.fileIds>", "width": <fileInfo.width>, "height": <fileInfo.height>, "metadata": {"source": -1}, "extra_info_json": <字符串>}
```

`extra_info_json` 的 Python 值：`{"mimeType":"<fileInfo.mime_type，缺省 image/png>","image_metadata":{"bg_color":"","origin_size":<fileInfo.file_size，缺省 0> / 1024}}`。`origin_size` 是**真除法浮点**（Python `int / int` 得 float，如 `1.0`、`13.6474609375`），序列化用 Python 的最短往返十进制表示。

#### 5.6.3 视频 body：`get_post_note_video_data(title, desc, postTime, post_loc, privacy_type, fileInfo, coverInfo, metadata=None)`

```json
{"common": {"type": "video", "title": <title>, "note_id": "", "desc": <desc>, "source": <source 字符串>, "business_binds": <business_binds 字符串>, "ats": [], "hash_tag": [], "post_loc": <post_loc>, "privacy_info": {"op_type": 1, "type": <privacy_type>, "user_ids": []}, "goods_info": {}, "biz_relations": [], "capa_trace_info": {"contextJson": <contextJson 字符串>}}, "image_info": null, "video_info": {"fileid": "spectrum/<fileInfo.fileIds>", "file_id": "spectrum/<fileInfo.fileIds>", "format_width": <int>, "format_height": <int>, "video_preview_type": "", "composite_metadata": {"video": <video_meta>, "audio": <audio_meta>}, "timelines": [], "cover": {"fileid": "spectrum/<coverInfo.fileIds>", "file_id": "spectrum/<coverInfo.fileIds>", "height": <int>, "width": <int>, "frame": {"ts": 0, "is_user_select": false, "is_upload": false}, "stickers": {"version": 2, "neptune": []}, "fonts": [], "extra_info_json": "{\"cover_recommend\":{\"isUseRecommend\":false,\"isAiCover\":false}}"}, "chapters": [], "summary": "", "chapter_sync_text": false, "segments": {"count": 1, "need_slice": false, "items": [{"mute": 0, "speed": 1, "start": 0, "duration": <duration_seconds>, "transcoded": 0, "media_source": 1, "original_metadata": {"video": <video_meta>, "audio": <audio_meta>}}]}, "entrance": "web", "pk_cover_biz_relations": []}}
```

取值规则（`xhs_creator_util.py:204-227, 255-306`）：

- `video_meta`：`metadata` 含 `"video"` 则原样用，否则缺省 `{"bitrate": null, "colour_primaries": "BT.709", "duration": 0, "format": "AVC", "frame_rate": 0, "height": <fileInfo.height 或 0>, "matrix_coefficients": "BT.709", "rotation": 0, "transfer_characteristics": "BT.709", "width": <fileInfo.width 或 0>}`。`post_note` 实际总会传入 §4.11 的 `metadata`。
- `audio_meta`：`metadata` 含 `"audio"` 则原样用，否则缺省 `{"bitrate": null, "channels": 2, "duration": <video_meta.duration 或 0>, "format": "AAC", "sampling_rate": 48000}`。
- `format_width = video_meta.width 或 fileInfo.width 或 0`；`format_height` 同理（真值回落）。
- `cover.height = coverInfo.height 或 video_meta.height 或 0`；`cover.width` 同理。
- `duration_seconds = round(video_meta.duration 或 0 除以 1000, 3)`；若结果 `is_integer()` 则转 `int`（注释：浏览器整秒输出 `3` 而非 `3.0`），否则保留浮点（如 `1.234`）。
- `video_meta`/`audio_meta` 同一对象在 `composite_metadata` 与 `original_metadata` 两处各序列化一次，内容相同。
- `speed: 1`、`ts: 0`、`start: 0`、`mute: 0`、`transcoded: 0`、`media_source: 1`、`count: 1` 是数字；`is_user_select`/`is_upload`/`need_slice`/`chapter_sync_text` 是布尔 `false`。

### 5.7 字节级一致性注意点（【推导】，供 Rust 实现对照）

1. JSON 序列化：`ensure_ascii=False` + `separators=(',', ':')`。Python 对控制字符转义为 `\n \r \t \b \f` 或 `\u00XX`，`"` 与 `\` 转义，`/` 与 U+2028/2029 不转义。serde_json 的默认行为与此一致，但需关闭任何空格格式化。
2. 浮点表示：`origin_size`、`frame_rate`、非整 `duration_seconds` 走 Python `float.__repr__`（最短往返）。整值浮点必须带 `.0`（`1.0`、`30.0`），serde_json 对 f64 同样输出 `30.0`；指数形式（Python `1e-05` 与 serde_json 不同）在 `origin_size < 1e-4` 时才会出现，实际文件大小不会触发。
3. `round(x, 3)`：Python 对二进制浮点做“舍入到偶数”（banker's rounding），Rust 的 `f64::round` 是“远离零”。`frame_rate = round(fps, 3)` 可能受影响；`duration_seconds` 因输入是毫秒整数、本身至多三位小数，等价于原值。需要逐字节对齐时用 Python 语义实现。
4. `int(x)`：向零截断（`int(frame_count / fps * 1000)`、`int(width / 2)`）。
5. `str(xt)[:10]`：`x-t` 是毫秒时间戳字符串，取前 10 位得秒。若上游签名器返回的 `x-t` 不足 10 位（不会发生），结果会变短。

### 5.8 `xhs_creator_util.py` 中未被 `XHS_Creator_Apis` 使用的符号

【已确认】`xhs_creator_apis.py:17-26` 只从该模块导入 `get_fileIds_params`、`get_loc_data`、`get_post_note_image_data`、`get_post_note_video_data`、`get_upload_media_headers`、`load_creator_rap_fingerprint_hex`、`sign_js`、`signature_js`（均已在前文覆盖）。其余符号：

- `LazyStaticJS` / `signature_js` / `sign_js`（`xhs_creator_util.py:14-40`）：对 `xhs_utils/xhs_creator/js/` 下两个 JS 文件的惰性编译缓存（PyExecJS），只暴露 `call`/`eval`；算法本身见 §5.1、§5.3。
- `_require_auth`、`generate_xs`、`generate_xs_xs_common`、`generate_xsc`（`62-82`）：对 Creator `generate_request_params` 的薄封装，供外部脚本取签名用，API 类不调用；`_require_auth` 要求 `XHSCreatorAuth` 实例，否则 `TypeError`。

## 6. 未确认清单

1. ⚠️ 未确认：`authorization` 空串头、上传头里 `cache-control: ""`/`content-type: ""` 在 curl_cffi 0.15.0 中是否作为空值头发送。
2. ⚠️ 未确认：`cv2.imdecode` 的 EXIF 方向处理，以及 OpenCV 解码后端对 `FPS`/`FRAME_COUNT`/第一帧的影响。
3. ⚠️ 未确认：服务端 `uploadAddr` 是否自带 scheme（影响签名 `host=` 字段）。
4. ⚠️ 未确认：`query_transcode` 在纯 Creator Cookie 下是否稳定 401（注释称 2026-07-25 实证），以及 `data.status` 的完整取值域。
5. ⚠️ 未确认：各接口响应 `data` 的完整字段（上游只读文中列出的键）。
6. ⚠️ 未确认：`rap_fingerprint_creator.json` 模板正文与 `x-rap-param` 生成算法（见签名文档）；本文只写了 Uuid 随机化规则。
7. ⚠️ 未确认：Creator `chrome150` 指纹与真实浏览器 Chrome 152 的差异是否被服务端区分。
