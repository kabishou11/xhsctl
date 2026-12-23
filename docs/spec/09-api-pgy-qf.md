# 09 · 蒲公英与千帆（`apis/xhs_pugongying_apis.py`、`apis/xhs_qianfan_apis.py`）

> 参考实现：`Spider_XHS` @ `7b5a8f3`。行号写法：`xhs_pugongying_apis.py:起-止`、`xhs_pugongying_util.py:…`、`xhs_qianfan_apis.py:…`、`xhs_qianfan_util.py:…`；其余依赖写全路径。
> 签名算法本体（`run_signer`）不在本文范围，见签名规格文档。本文只规定“哪些东西被送进签名器、哪些头不签名”。
> 静态阅读，未执行参考代码；推断项标 ⚠️。

---

## 1. 概述

| 类 | 文件 | 基址 | 是否签名 | 用途 |
|---|---|---|---|---|
| `PuGongYingAPI` | `apis/xhs_pugongying_apis.py` | `https://pgy.xiaohongshu.com` | 业务接口带 `x-s`/`x-t`；`user/info` 不签名 | KOL（博主）列表、达人数据、发起合作邀请 |
| `QianFanAPI` | `apis/xhs_qianfan_apis.py` | `https://pgy.xiaohongshu.com`（硬编码在方法内） | **完全不签名**，只带 `x-b3-traceid` | 分销商（买家）列表与详情 |

- 被谁调用：仓库内**没有**任何调用点（`demo.py`、`main.py`、`spider/` 都不用它们），只有 `README.md:144-147` 的功能表提到。它们是独立的手工工具。
- 两个类都是无状态对象：`PuGongYingAPI` 只持有 `profile`（首次调用时按 `cookies` 懒建）；`QianFanAPI` 连 `__init__` 都没有，每个方法都要显式传 `cookies`。
- 这两个模块用的是 **python-requests**（`import requests`），**不是** PC 模块那套 curl_cffi Chrome 伪装传输（`xhs_pugongying_apis.py:2`、`xhs_qianfan_apis.py:2`）。超时统一 `REQUEST_TIMEOUT = 15` 秒（`xhs_utils/http_util.py:1`）。

---

## 2. 输入与输出

### 2.1 输入

| 名称 | 类型 | 说明 |
|---|---|---|
| `cookies` | `dict[str, str]` | 蒲公英登录后的完整 Cookie，**必须是 dict**（蒲公英签名路径用 `cookies['a1']` 取值，且按 dict 迭代顺序拼 Cookie 头）。千帆只是透传给 `requests` |
| `page` / `num` | `int` | 页码从 1 开始；`num` 是想取的条数 |
| `contentTag`（蒲公英） | `list[str]` 或 `None` | 由 `choose_categories` 产生；`None` 表示不限类目 |
| `choice`、`distribution_category`（千帆） | `str`、`list` | 由 `choose_categories` 产生 |
| `user_id` | `str` | 博主/分销商 ID |
| `productName`、`time`、`inviteContent`、`contactInfo` | `str`、长度为 2 的序列、`str`、`str` | 仅 `send_invite` |
| `captured_headers` | `Mapping[str, str]` | 仅 `get_self_info_signed` |

### 2.2 输出

- 绝大多数方法返回 `response.json()` 的原始解析结果，不做成功与否判断。
- 例外（已做字段提取）：
  - 蒲公英 `get_all_categories` → `json["data"]`
  - 蒲公英 `choose_categories` → `(contentTag, distribution_category)`
  - 蒲公英 `get_user_by_page` → `(user_list=json["data"]["kols"], total=json["data"]["total"])`
  - 蒲公英 `get_some_user` → `list`（截断到 `num` 条）
  - 千帆 `get_all_categories` → `json["data"]["distributor_tag_map"]["distribution_category"]`
  - 千帆 `choose_categories` → `(choice, distribution_category)`
  - 千帆 `get_user_by_page` → `(user_list=json["data"]["list"], total=json["data"]["total"])`
  - 千帆 `get_some_user` → `list`（截断到 `num` 条）

⚠️ 未确认：每个接口 `data` 内部的完整字段 schema 源码未给出，上表只列出了源码确实读取的键。

---

## 3. 精确规则

### 3.1 传输层共性

- 全部用 `requests.get/post(url, headers=…, cookies=…, timeout=15)`；POST 的 body 以 `data=<str>` 传入，即原始 JSON 字符串，UTF-8。
- body 一律 `json.dumps(obj, separators=(',', ':'))` —— **紧凑**，但**没有** `ensure_ascii=False`，所以非 ASCII 字符会被转义成 `\uXXXX`。这与 PC 模块（`ensure_ascii=False`）不同，Rust 需要特殊的序列化配置。
- `None` → `null`，`False` → `false`，按 Python `json` 规则。
- 头部字典按源码给出的顺序构造；`authority` 作为普通头原样发送（python-requests 走 HTTP/1.1，`authority` 不会被当作伪头）。⚠️ 未确认：python-requests 自动补的 `Accept-Encoding`、`Connection` 等默认头的精确值取决于安装环境，源码未规定。

### 3.2 蒲公英：签名头的构造

`generate_pugongying_headers(cookies, api, data='', profile=None)`（`xhs_pugongying_util.py:80-97`）：

1. `profile = profile or PcDeviceProfile(cookies=cookies)`；`profile.update_cookies(cookies)`。
2. `sign_context = profile.next_sign_context(api)` —— 每次调用都会使会话的 MNS 序号 `+1`，并解析档位 `tier`（`xhs_utils/xhs_pc/state.py:559-607`）。
3. `xs, xt = generate_xs(cookies['a1'], api, data, cookie=cookie_header(cookies), tier=sign_context['tier'], sign_context=sign_context)`。
   - `generate_xs` 是“只签 `x-s`/`x-t`”的轻量路径：`b1=''`、`dsl_pair=''`，**不产出 `x-s-common`**（`xhs_utils/xhs_pc/params.py:169-198`）。
   - 签名输入四项：`a1` 的值、`api` 字符串（见 §3.3 的列）、`data` 字符串、完整 Cookie 头（`k=v; k=v`，按 dict 顺序）。
   - `xt` 缺失时回退为当前毫秒时间戳的字符串。
   - 前置校验：Cookie 头必须含 `a1=`；`sign_context` 必传。
4. `x_b3_traceid = generate_x_b3_traceid()`。
5. 取头部模板，覆盖 `x-s`、`x-t`（转字符串）、`x-b3-traceid`。

`PuGongYingAPI._signed_headers(cookies, api, data='')`（`xhs_pugongying_apis.py:20-27`）：首次调用用当前 `cookies` 建 `profile`，之后只 `update_cookies`，再调 `generate_pugongying_headers`。即**同一个实例复用一个签名会话**。

**哪些头参与签名、哪些不参与**：

| 头 | 性质 |
|---|---|
| `x-s`、`x-t` | 签名**输出** |
| `cookie`（含 `a1`） | 签名**输入**（经 `cookie_header(cookies)`） |
| `x-b3-traceid` | **不签名**，签名之后才生成；16 个字符，每个从字母表 `abcdef0123456789` 等概率随机取（`math.floor(16 * random.random())`，`params.py:131-135`） |
| 其余所有头 | 静态模板值，不签名 |

**蒲公英业务请求头模板**（键顺序即发送顺序，`xhs_pugongying_util.py:57-78`）：

| 键 | 值 |
|---|---|
| `authority` | `pgy.xiaohongshu.com` |
| `accept` | `application/json, text/plain, */*` |
| `accept-language` | `zh-CN,zh;q=0.9,en;q=0.8,en-GB;q=0.7,en-US;q=0.6` |
| `authorization` | `""`（空值头照发） |
| `cache-control` | `no-cache` |
| `content-type` | `application/json;charset=UTF-8`（**GET 请求也带**） |
| `origin` | `https://pgy.xiaohongshu.com` |
| `pragma` | `no-cache` |
| `referer` | `https://pgy.xiaohongshu.com/solar/pre-trade/kol` |
| `sec-ch-ua` | `"Chromium";v="122", "Not(A:Brand";v="24", "Microsoft Edge";v="122"` |
| `sec-ch-ua-mobile` | `?0` |
| `sec-ch-ua-platform` | `"Windows"` |
| `sec-fetch-dest` | `empty` |
| `sec-fetch-mode` | `cors` |
| `sec-fetch-site` | `same-origin` |
| `user-agent` | `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36 Edg/122.0.0.0` |
| `x-b3-traceid` | 动态 |
| `x-s` | 签名 |
| `x-t` | 签名 |

**不签名的 `user/info` 引导请求头**（`get_pugongying_user_info_headers`，`xhs_pugongying_util.py:14-26`）：`x-b3-traceid`（动态）、`referer: https://pgy.xiaohongshu.com/role-introduce?needLogout=needLogout`、`user-agent: PC_CURRENT_BROWSER_UA`、`accept: application/json, text/plain, */*`。源码 docstring 强调此路由不带 `x-s`/`x-t`/`authorization`。

`PC_CURRENT_BROWSER_UA`（`:8-11`）：`Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/152.0.0.0 Safari/537.36`。

注意本模块同时出现三个 UA：模板是 Edge/122，`user/info` 是 Chrome/152，而签名上下文（`profile.release`）默认是 Chrome/155（`xhs_utils/xhs_pc/js/reference_profile.json` 的 `release.userAgent`）。源码并未统一它们。

### 3.3 蒲公英方法清单

“签名 api”即送进签名器的字符串；它与请求 URL 的路径部分相同，**不含 query**（GET 接口的 query 由 `requests` 的 `params=` 另行拼接，不参与签名）。

| 方法 | HTTP | 路径 / query | body（键顺序） | 签名 api / data | 来源 |
|---|---|---|---|---|---|
| `get_all_categories(cookies)` | GET | `/api/solar/cooperator/content/tag_tree` | — | api=路径，data=`''` | `xhs_pugongying_apis.py:29-34` |
| `choose_categories(cookies)` | — | 交互式，见 §3.4 | — | — | `:36-44` |
| `get_track(data, cookies)` | POST | `/api/solar/cooperator/blogger/track` | 调用方传入的 `data` 紧凑 JSON | api=路径，**data=body 字符串** | `:46-51` |
| `get_user_by_page(page, cookies, contentTag=None)` | 见 §3.5 | | | | `:53-67` |
| `get_some_user(num, cookies, contentTag=None)` | — | 分页循环，见 §3.5 | — | — | `:69-80` |
| `get_user_detail(user_id, cookies)` | GET | `/api/solar/kol/dataV3/dataSummary` | — | api=路径；query `userId=<user_id>&business=0` | `:82-90` |
| `get_user_fans_detail(user_id, cookies)` | GET | `/api/solar/kol/dataV3/fansSummary` | — | query `userId=<user_id>` | `:92-99` |
| `get_user_fans_history(user_id, cookies)` | GET | `/api/solar/kol/data/<user_id>/fans_overall_new_history` | — | api=含 `user_id` 的完整路径；query `dateType=1&increaseType=1` | `:101-109` |
| `get_user_notes_detail(user_id, cookies)` | GET | `/api/solar/kol/dataV3/notesRate` | — | query `userId=&business=0&noteType=3&dateType=1&advertiseSwitch=1` | `:111-122` |
| `get_self_info(cookies)` | GET | `https://pgy.xiaohongshu.com/api/solar/user/info` | — | **不签名**，用引导头 | `:124-128` |
| `get_self_info_signed(cookies, *, captured_headers)` | GET | 同上 | — | **回放抓包**，见 §3.6 | `:130-153` |
| `send_invite(user_id, cookies, productName, time, inviteContent, contactInfo)` | POST | `/api/solar/invite/initiate_invite` | 见 §3.7 | api=路径，**data=`''`**（不签 body） | `:155-176` |

### 3.4 蒲公英类目选择（交互式）

`choose_categories`（`xhs_pugongying_apis.py:36-44`）：

1. 调 `get_all_categories` 得到一级类目列表，每项含 `taxonomy1Tag`（字符串）与 `taxonomy2Tags`（字符串列表）。
2. 用 `loguru.logger.info` 打印 `一级下标: 名称`，再对每个二级类目打印 `---- 二级下标: 名称`。
3. **`input()` 阻塞等待**（`:42`），提示语大意：输入 `-1` 为全部类目；`1-2-4` 表示第 1、2、4 个一级类目整体；`1(1,3,4)-2` 表示第 1 个一级类目下的第 1、3、4 个二级类目，加上第 2 个一级类目整体。
4. `generate_pugongying_data(choice, distribution_category)`（`xhs_pugongying_util.py:134-149`）解析：
   - `choice == "-1"` → 返回 `None`。
   - 否则按 `-` 切段；每段按 `(` 切：含 `(` 时取括号后内容去掉末尾一个字符（即 `)`）再按 `,` 切成下标，逐个取 `distribution_category[一级下标]["taxonomy2Tags"][二级下标]` 追加；不含 `(` 时追加 `distribution_category[一级下标]["taxonomy1Tag"]`。
   - 结果是字符串列表（一级名与二级名混在同一个列表里，保持输入顺序）。

**Rust 版需要去掉 `input()`**：把第 3、4 步替换为一个纯函数 `parse_choice(choice: &str, categories: &[Category]) -> Result<Option<Vec<String>>>`，并保留第 1-2 步的“列出类目”为一个独立方法。⚠️ 源码对非法下标没有做任何处理，`IndexError`/`ValueError` 会直接抛出；Rust 版建议返回错误而不是 panic。

### 3.5 蒲公英博主列表：三步请求

`get_user_by_page`（`xhs_pugongying_apis.py:53-67`）依次发出 **3 个 HTTP 请求**：

1. `get_self_info(cookies)` → `brandUserId = json["data"]["userId"]`。（**每一页都会重新请求一次**，源码注释里另有备选取值 `cookies['x-user-id-ark.xiaohongshu.com']` 但被注释掉。）
2. `data = get_pugongying_bozhu_data(page, brandUserId, contentTag)`，先以这份 `data` 调 `get_track`（body = 其紧凑 JSON），取 `json["data"]["trackId"]`。
3. 在 `data` **末尾**追加键 `trackId`（若存在 `contentTag`，则排在 `contentTag` 之后），重新紧凑序列化，用 api=`/api/solar/cooperator/blogger/v2` 与这份 body 字符串签名，POST 到 `base_url + api`。读取 `data.total` 与 `data.kols`。

`get_pugongying_bozhu_data(page, brandUserId, contentTag=None)` 的键顺序与取值（`xhs_pugongying_util.py:99-132`）：

| 键 | 值 |
|---|---|
| `searchType` | `1` |
| `column` | `"comprehensiverank"` |
| `sort` | `"desc"` |
| `pageNum` | `page` |
| `pageSize` | `20` |
| `brandUserId` | `brandUserId` |
| `personalTags` | `[]` |
| `featureTags` | `[]` |
| `estimatePicReadPrice` | `[]` |
| `estimateVideoReadPrice` | `[]` |
| `fansNumberLower` | `null` |
| `fansNumberUpper` | `null` |
| `noteType` | `0` |
| `gender` | `null` |
| `location` | `null` |
| `tradeType` | `"不限"`（中文原值） |
| `fansAge` | `0` |
| `fansGender` | `0` |
| `fansNumUp` | `0` |
| `cpc` | `false` |
| `excludeLowActive` | `false` |
| `newHighQuality` | `0` |
| `efficiencyValid` | `0` |
| `clothingIndustry` | `0` |
| `firstIndustry` | `""` |
| `secondIndustry` | `""` |
| `activityCodes` | `[]` |
| `contentTag` | 仅当参数不为 `None` 时追加（列表） |

`get_some_user(num, cookies, contentTag=None)` 的分页规则（`:69-80`）：`page` 从 1 开始；循环 `len(user_list) < num` 时取一页并 `extend`，`page += 1`；**自增后**若 `page > total / 20 + 1`（浮点除法）则停止；最后若超出 `num` 则截断到前 `num` 条。按此逻辑，当 `total` 恰为 20 的倍数时会多取一个空页（例如 `total=100`：取完第 5 页后 `page=6`，`6 > 6` 不成立，继续取第 6 页）。

### 3.6 `get_self_info_signed` 的 `captured_headers` 回放

`get_self_info_signed(cookies, *, captured_headers)`（`xhs_pugongying_apis.py:130-153`；头构造在 `xhs_pugongying_util.py:29-55`）：

- 从 `captured_headers` 读取 `x-s`、`x-t`、`x-s-common`、`x-b3-traceid` 四个键；**任一为 `None` 或空串即抛 `ValueError`**（消息列出缺失键）。`referer` 可选，默认 `https://pgy.xiaohongshu.com/role-introduce?needLogout=needLogout`。
- 组装头部（键顺序）：`authorization: ""`、`referer`、`x-t`、`x-b3-traceid`、`x-s-common`、`user-agent: PC_CURRENT_BROWSER_UA`、`accept`、`x-s`。
- GET `https://pgy.xiaohongshu.com/api/solar/user/info`，带 `cookies`，返回原始 JSON。
- 机制本质：**不做任何签名计算**，原样回放从浏览器 DevTools 抓到的四个签名头。源码 docstring 说明原因是“蒲公英会话使用的应用身份与普通 PC 签名器不同”（`:131-137`）。

⚠️ 未确认：抓到的签名头能回放多久有效（`x-t` 是时间戳，服务端是否校验时效、是否绑定 Cookie/IP），源码没有说明。Rust 版应把它实现为“可选的外部输入”，而不是依赖项；没有抓包时只能用不签名的 `get_self_info`。

### 3.7 `send_invite` 的 body

`send_invite(user_id, cookies, productName, time, inviteContent, contactInfo)`（`xhs_pugongying_apis.py:155-176`）：

1. 先调 `get_self_info(cookies)`，取 `cooperateBrandId = json["data"]["userId"]`、`cooperateBrandName = json["data"]["nickName"]`。
2. body 键顺序与来源：

| 键 | 值 | 来源 |
|---|---|---|
| `kolId` | `user_id` | 参数 |
| `cooperateBrandId` | `json["data"]["userId"]` | `get_self_info` |
| `cooperateBrandName` | `json["data"]["nickName"]` | `get_self_info` |
| `inviteType` | `1` | 常量 |
| `productName` | `productName` | 参数 |
| `expectedPublishTimeStart` | `time[0]` | 参数 |
| `expectedPublishTimeEnd` | `time[1]` | 参数 |
| `inviteContent` | `inviteContent` | 参数 |
| `contactInfo` | `contactInfo` | 参数 |
| `contactType` | `1` | 常量 |
| `brandUserId` | `cooperateBrandId`（与第 2 键相同） | `get_self_info` |

3. 紧凑 JSON；调用 `_signed_headers(cookies, api)`，**没有传 `data`**，所以签名用的是 `data=''` 而不是实际 body（`:174`）。这是一个值得注意的事实：该接口的 `x-s` 不覆盖 body。
4. POST，返回原始 JSON。

⚠️ 未确认：`time` 两个元素的具体格式（毫秒时间戳还是日期字符串）源码未说明。

### 3.8 千帆：无签名请求头

`get_qianfan_headers_template()`（`xhs_qianfan_util.py:4-20`）——用于列表接口：

| 键 | 值 |
|---|---|
| `authority` | `pgy.xiaohongshu.com` |
| `accept` | `application/json, text/plain, */*` |
| `accept-language` | `zh-CN,zh;q=0.9` |
| `cache-control` | `no-cache` |
| `pragma` | `no-cache` |
| `referer` | `https://pgy.xiaohongshu.com/microapp/distribution/live-broadcast/kol` |
| `sec-ch-ua` | `"Chromium";v="122", "Not(A:Brand";v="24", "Google Chrome";v="122"` |
| `sec-ch-ua-mobile` | `?0` |
| `sec-ch-ua-platform` | `"Windows"` |
| `sec-fetch-dest` | `empty` |
| `sec-fetch-mode` | `cors` |
| `sec-fetch-site` | `same-origin` |
| `user-agent` | `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36` |
| `x-b3-traceid` | 动态（同 §3.2 的生成方式） |

**这个模板没有 `content-type`、没有 `origin`**，但它被用于带 JSON body 的 POST（`distributors`）。python-requests 对字符串 body 不会自动补 `Content-Type`，所以该 POST **不带 Content-Type** 发出。

`get_qianfan_userDetail_headers_template(user_id)`（`:22-40`）——用于详情接口，键顺序：

`authority`、`accept`、`accept-language`（`zh-CN,zh;q=0.9`）、`cache-control`、`content-type: application/json;charset=UTF-8`、`origin: https://pgy.xiaohongshu.com`、`pragma`、`referer: https://pgy.xiaohongshu.com/microapp/distribution/live-blogger-info/<user_id>`、`sec-ch-ua`（同上，Google Chrome 122）、`sec-ch-ua-mobile`、`sec-ch-ua-platform`、`sec-fetch-dest`、`sec-fetch-mode`、`sec-fetch-site`、`user-agent`（Chrome/122）、`x-b3-traceid`。

千帆**只带 `x-b3-traceid` 这一个动态头**，没有 `x-s`/`x-t`/`x-s-common`，也不需要 `PcDeviceProfile`。身份完全靠 `cookies`。

### 3.9 千帆方法清单

| 方法 | HTTP | URL | query / body（键顺序） | 头 | 来源 |
|---|---|---|---|---|---|
| `get_all_categories(cookies)` | GET | `https://pgy.xiaohongshu.com/api/draco/distributor-square/distributors-tags` | query `types=content_category,distribution_category,user_design_tag,content_tag` | 列表头 | `xhs_qianfan_apis.py:8-16` |
| `choose_categories(cookies)` | — | 交互式 | — | — | `:18-26` |
| `get_user_by_page(choice, distribution_category, page, cookies)` | POST | `…/api/draco/distributor-square/distributors` | body = `generate_qianfan_data(...)` 紧凑 JSON | 列表头（无 Content-Type） | `:28-37` |
| `get_some_user(choice, distribution_category, num, cookies)` | — | 分页循环 | — | — | `:39-50` |
| `get_user_detail(user_id, cookies)` | POST | `…/api/draco/distributor-square/distributor/detail/overview/v2` | `{"buyer_id":<user_id>,"date_type":2}` | 详情头 | `:52-61` |
| `get_user_cooperation(user_id, cookies)` | POST | `…/api/draco/distributor-square/distributor/cooperative/category/v2` | `{"buyer_id":<user_id>,"first_live_category":"","second_live_category":"","date_type":2,"page":1,"size":10}` | 详情头 | `:63-76` |
| `get_user_shop(user_id, cookies)` | POST | `…/api/draco/distributor-square/distributor/cooperative/shop/v2` | 同上 | 详情头 | `:78-91` |
| `get_user_item(user_id, cookies)` | POST | `…/api/draco/distributor-square/distributor/cooperative/item/v2` | 同上 | 详情头 | `:93-106` |
| `get_user_fans(user_id, cookies)` | GET | `…/api/draco/distributor-square/distribuitor/detail/fans` | query `distributor_id=<user_id>&date_type=2`（`date_type` 是字符串 `"2"`） | 详情头 | `:108-116` |

`…` 均为 `https://pgy.xiaohongshu.com`。**`get_user_fans` 路径中的 `distribuitor` 是源码原有拼写（多一个 `i`），必须原样保留。**

`choose_categories`（`:18-26`）：调 `get_all_categories`，打印一级 `first_category` 与其下 `second_category` 列表，然后 **`input()`**（`:24-25`，提示语与蒲公英相同），返回 `(choice, distribution_category)`。类目解析延后到 `generate_qianfan_data`。

`generate_qianfan_data(choice, distribution_category, page)`（`xhs_qianfan_util.py:42-75`）：

- `choice == "-1"` → `{"buyer_activity":[],"live_plan_range":[],"seed":<1000-9999 随机整数>,"page":<page>,"limit":20}`。
- 否则按 `-`、`(` 切分（规则同 §3.4），分别收集 `live_first_category`（一级名）与 `live_second_category`（二级名；一段不含 `(` 时把该一级类目下的**全部**二级类目都并入），body 键顺序：`buyer_activity, live_plan_range, live_first_category, live_second_category, seed, page, limit`。

`get_some_user` 的分页循环与蒲公英完全相同（§3.5）。

### 3.10 交互式 `input()` 的位置（Rust 版必须去掉）

| 位置 | 文件:行 | 作用 | Rust 替代 |
|---|---|---|---|
| 蒲公英 `choose_categories` | `xhs_pugongying_apis.py:42` | 读取类目选择串 | 纯函数 `parse_choice` |
| 千帆 `choose_categories` | `xhs_qianfan_apis.py:24-25` | 读取类目选择串 | 直接把 `choice` 作为参数传入 |

两个模块里只有这两处交互；其余方法都是纯 HTTP 调用。

---

## 4. 边界与异常

| 场景 | 行为 |
|---|---|
| `cookies` 不是 dict 或缺 `a1` | 蒲公英：`cookies['a1']` 抛 `KeyError`，或 `generate_xs` 抛 `ValueError`（“cookie 须含 a1”） |
| 签名器失败 / 无 `xs` | `RuntimeError`（“JS X-s 生成失败”） |
| `captured_headers` 四键任一为空 | `ValueError` |
| 类目下标越界、格式错误 | 蒲公英：`IndexError`/`ValueError` 直接抛出；千帆：同样 |
| 响应缺少 `data` / `total` / `kols` / `list` | `KeyError` 直接抛出 |
| HTTP 错误码 | **不检查**，直接 `response.json()`（非 JSON 会抛解析异常） |
| 超时 | 15 秒 |
| `total` 恰为 20 的倍数 | 多取一个空页（见 §3.5） |
| `num` ≤ 0 | 不进入循环，返回空列表 |

---

## 5. 重写注意

1. **JSON 序列化与 PC 模块不同**：这里是默认 `ensure_ascii=True`（中文 → `\uXXXX`），且签名覆盖的是序列化后的字符串。`serde_json` 默认不转义非 ASCII，必须自定义（例如对序列化结果再做一遍“非 ASCII 与控制字符转义”，或使用支持 `ensure_ascii` 的封装）。
2. **签名 api 不含 query**，与 PC/直播模块“签 path+query”的规则相反。
3. **`send_invite` 签的是空 data**，不要“修正”成签 body，除非已验证服务端接受。
4. **`get_user_by_page` 每页 3 个请求**（`user/info` → `track` → `blogger/v2`），其中 `user/info` 结果可缓存，但 `track` 每页都要重新请求拿新的 `trackId`。
5. **三个 UA 并存**是源码现状（Edge/122、Chrome/152、Chrome/155）；Rust 版若统一 UA 需先实测。
6. 千帆列表 POST 无 `Content-Type`、蒲公英 GET 带 `Content-Type: application/json`，都是源码现状，是否沿用需实测。
7. `authority` 头在 HTTP/1.1 下是普通头；若 Rust 版改用 HTTP/2 客户端，注意不要把它当伪头，也不要重复设置 `Host`。
8. 两个类在仓库里没有调用点，没有 demo 可作为集成测试依据；只能按 §3.3 / §3.9 的清单逐个方法验证。

---

## 6. 来源索引

| 主题 | 来源 |
|---|---|
| 蒲公英类与基址 | `apis/xhs_pugongying_apis.py:15-18` |
| `_signed_headers` | `xhs_pugongying_apis.py:20-27` |
| 蒲公英方法 | `xhs_pugongying_apis.py:29-176` |
| 千帆方法 | `apis/xhs_qianfan_apis.py:7-116` |
| 蒲公英头模板与签名头构造 | `xhs_utils/xhs_pugongying_util.py:8-97` |
| 博主列表 body 模板 | `xhs_utils/xhs_pugongying_util.py:99-132` |
| 类目解析（蒲公英） | `xhs_utils/xhs_pugongying_util.py:134-149` |
| 千帆头模板 | `xhs_utils/xhs_qianfan_util.py:4-40` |
| 千帆 body 构造 | `xhs_utils/xhs_qianfan_util.py:42-75` |
| `generate_xs` / `generate_x_b3_traceid` | `xhs_utils/xhs_pc/params.py:131-135, 169-198` |
| `next_sign_context` | `xhs_utils/xhs_pc/state.py:515-527, 559-607` |
| `cookie_header` | `xhs_utils/xhs_pc/state.py:104-105` |
| release UA | `xhs_utils/xhs_pc/js/reference_profile.json`（`release.userAgent`） |
| 超时 | `xhs_utils/http_util.py:1` |
| 功能表声明 | `README.md:144-147` |
