# 05 Creator 登录链（`apis/xhs_creator_login_apis.py`）

> 上游提交 `7b5a8f3`。来源路径相对参考仓库根目录（`_ref/Spider_XHS/`），行号以该提交为准。
> 行号前未写文件名的 `:行号` 一律指 `apis/xhs_creator_login_apis.py`。
> 会话状态对象（`CreatorDeviceProfile`、`XHSCreatorAuth`、`from_pc_auth`、Cookie 存储语义、材料路由表）见 `03-session-state.md`；签名算法本体不在本文范围。
> 本文全部内容为静态阅读所得，未执行上游代码，也未向任何接口发请求。服务端的实际响应内容一律视为未确认。
>
> **相关文档**：MNS 三档与 Creator 的输出长度门禁（`0201` 长 200、`0101` 长 196/197/198）见 `02b-mns.md` §9；b1 字段与编码见 `02a-sign-core.md` §5。

## 1. 概述

`XHSCreatorLoginApi` 是创作者平台（appId `ugc`，前端 build `1.26.0`）的纯 HTTP 登录客户端（`apis/xhs_creator_login_apis.py:89-1278`）。它负责匿名设备初始化、安全引导（DS / redcaptcha / sbtsource / seccallback / webprofile）、CAS 会话探测、二维码与短信两种登录、以及用 `user/info` 验收。

被谁调用：

- `XHSCreatorAuth.from_qrcode_login()`（`xhs_utils/xhs_creator/auth.py:470-503`）→ `qrcode_login(show_in_terminal)`。
- `XHSCreatorAuth.from_phone_login()`（`xhs_utils/xhs_creator/auth.py:505-536`）→ `phone_login()`。
- `XHSCreatorAuth.from_pc_auth()`（`xhs_utils/xhs_creator/auth.py:323-468`）→ 依次调用 `bootstrap_publish_navigation()`、`_finish_security_bootstrap(activate=...)`、`get_user_info(...)`、`_activate_security()`、`_require_security_cookies()`、`_complete_security()`。

**常量**（`apis/xhs_creator_login_apis.py:34-86`）

| 常量 | 值 |
|---|---|
| `CREATOR_WEB_BUILD` | `1.26.0` |
| `CREATOR_WEBPROFILE_SDK` | `4.3.6` |
| `CREATOR_LOGIN_ACCEPT_LANGUAGE` | `zh-CN,zh;q=0.9` |
| `CREATOR_USER_AGENT` | `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36` |
| `CREATOR_SEC_CH_UA` | `"Google Chrome";v="155", "Chromium";v="155", "Not(A:Brand";v="24"`（`xhs_utils/xhs_creator/params.py:22-25`） |
| `_SECURITY_COOKIE_LENGTHS` | `websectiga: 64`、`sec_poison_id: 36`、`gid: 72` |
| `LOGIN_SESSION_MAX_ATTEMPTS` | 16 |
| `REQUEST_TIMEOUT` | 15 秒（`xhs_utils/http_util.py:1`） |

**命名 origin**（`:116-120`）：`customer_url = https://customer.xiaohongshu.com`；`creator_url = https://creator.xiaohongshu.com`；`as_url = https://as.xiaohongshu.com`；`edith_url = https://edith.xiaohongshu.com`。传输为 `CreatorHttpClient`（impersonate `chrome150`、`v2tls`，`xhs_utils/xhs_creator/http.py:13-31`）。

**二维码状态码**（`:69-80`）

| 值 | 常量 | 文案 | 轮询时的处理 |
|---|---|---|---|
| 0 | `QR_STATUS_ERROR` | `二维码状态异常` | 记错误，返回 `None` |
| 1 | `QR_STATUS_SUCCESS` | `验证成功` | 跳出轮询，进入验收 |
| 2 | `QR_STATUS_WAIT_SCAN` | `请扫描二维码` | 继续 |
| 3 | `QR_STATUS_WAIT_CONFIRM` | `请在手机上确认登录` | 继续 |
| 4 | `QR_STATUS_EXPIRED` | `二维码已过期` | 记错误，返回 `None` |
| 其他 | — | `f'未知状态: {status}'` | 记错误，返回 `None` |
| 缺失 | — | `_response_message(..., '二维码状态响应缺少 status')` | 记错误，返回 `None` |

**构造函数**（`:109-129`）：仅关键字参数 `profile=None`、`proxies=None`、`http_client=None`。`profile` 缺省为 `CreatorDeviceProfile()`；`http` 缺省为 `CreatorHttpClient(proxies)`。运行期标志：`_security_started=False`、`_security_bootstrapped=False`、`_security_completed=False`、`_pending_dsl=''`、`_pending_ds_program=''`、`_cookie_store=HostCookieStore()`。`close()` 关闭 HTTP 客户端。

**方法清单**

| 方法 | 可见性 | 用途 |
|---|---|---|
| `generate_init_cookies(*, complete_security=True)` | 公共 | 导航 + 本地 Cookie + honeypot；`complete_security` 为真时再跑完整安全引导 |
| `bootstrap_publish_navigation(*, path='/publish/publish?source=official')` | 公共 | 登录态下加载发布页文档，换取 Creator 自己的 HttpOnly Cookie |
| `generate_qrcode(cookies=None, old_qr_id=None)` | 公共 | 创建二维码 |
| `get_zone_list(cookies=None)` / `query_session(cookies=None)` / `check_session(cookies=None)` | 公共 | 区号列表 / `type=tgt` 会话探测 / 其布尔包装 |
| `query_qrcode_status(qr_id, cookies=None)` / `check_qrcode_status(qr_id, cookies=None)` | 公共 | 二维码状态完整详情 / 其三元组包装 |
| `get_user_info(...)` | 公共 | `user/info`，兼作登录验收 |
| `send_phone_code(phone, cookies=None, zone='86')` / `login_by_phone(phone, code, cookies=None, zone='86')` | 公共 | 短信验证码发送 / 校验并换票 |
| `qrcode_login(show_in_terminal=True)` / `phone_login()` | 公共 | 两条编排流程 |
| `host_cookies_snapshot()` / `host_cookie_state()` | 公共 | 导出主机 Cookie 存储 |
| 其余 `_` 前缀方法 | 内部 | 见各节 |

## 2. 公共构件

### 2.1 签名请求组装 `_signed`（`:184-226`）

签名：`_signed(api, data='', method='POST', *, origin=None, referer=None, sec_fetch_site='same-site', include_trace_headers=False, include_authorization=True, include_origin=None, tier=None, mns_profile=None, b1_profile=None, b1_value=None, dsl_pair_value=None) -> (headers, cookie_map, body)`。

1. 调 `generate_profile_request_params(self.profile, ...)`（`xhs_utils/xhs_creator/params.py:265-330`）：
   - `profile.cookie_map` 必须有 `a1`，否则 `ValueError('Creator profile Cookie must contain a1')`。
   - `context = profile.next_sign_context(tier=tier, mns_profile=mns_profile)`（`mns_seq` 加 1；材料解析见 `03-session-state.md` 4.4）。
   - `b1`：`b1_value` 给了就用它；否则 `profile.current_b1(context['now'], profile_name=b1_profile)`。登录链一律传 `b1_profile='login'`，因此**整个会话所有签名请求共用同一枚 b1**（按名缓存）。
   - `dsl_pair`：`dsl_pair_value` 给了就用它；否则 `profile.dsl_pair(context['now'])`，即 `"{dsllt};{dsl 或 'undefined'}"`。
   - 签名 Cookie 串 = **完整** `cookie_map`（含 `web_session` 等 HttpOnly 值）按 `k=v; ` 拼接——与 PC 不同（PC 用剔除敏感项的 `document_cookie`）。
   - 签名器门禁（`xhs_utils/xhs_creator/runtime.py:26-33,68-158`）：`0201` → `x3` 以 `mns0201_` 开头且长 200；`0101` → `mns0101_` 开头且长 196/197/198。上下文必须含 `now, version, loadts, seq, envConst, envFpTail, deviceTag, webBuild, signVersion, appId, platform`；`0101` 且 `deviceTag != 'nop'` 时必须带 `dsProgram`。不达标抛 `RuntimeError(f'Creator signer gate failed: tier={tier}, prefix={x3 前 12 位}, len={len(x3)}')`。
2. 请求头来自 `get_request_headers_template(context, ...)`（`params.py:158-208`），**固定 `include_client_hints=False`**（Chrome 只在导航请求里发 `sec-ch-ua*`，任何 fetch/XHR 都不带，`:210-213`）。
3. 写入 `x-s`、`x-t`、`x-s-common`。
4. Body：`''`/`None` → 空；字符串原样；字典 → `json.dumps(data, ensure_ascii=False, separators=(',', ':'))`。签名输入串 = `api + JSON.stringify(data)`（`xhs_utils/xhs_core/js/sign.js:128-130`），`api` 含查询串。
5. `headers['accept-language'] = 'zh-CN,zh;q=0.9'`。

**请求头取值模板**（签名请求通用）

| 头 | 取值 | 出现条件 |
|---|---|---|
| `user-agent` | `context['userAgent']`（模板 Chrome/155） | 总是 |
| `accept` | `application/json, text/plain, */*` | 总是 |
| `accept-language` | `zh-CN,zh;q=0.9` | 总是 |
| `sec-fetch-dest` / `sec-fetch-mode` | `empty` / `cors` | 总是 |
| `sec-fetch-site` | 参数，默认 `same-site` | 总是 |
| `referer` | 参数，默认 `https://creator.xiaohongshu.com/` | 总是 |
| `priority` | `u=1, i` | 总是 |
| `authorization` | **空串** | `include_authorization`（默认真） |
| `x-b3-traceid`、`x-xray-traceid` | 16 位 / 32 位十六进制 | `include_trace_headers`（默认假） |
| `origin` | `https://creator.xiaohongshu.com`（参数默认） | `include_origin`；未给时为"非 GET" |
| `content-type` | `application/json` | 非 GET；部分方法再显式写一次 |
| `x-t` / `x-s-common` / `x-s` | 签名输出 | 总是 |

### 2.2 线上请求头顺序（`xhs_utils/xhs_creator/params.py:34-97,100-128`）

`build_creator_login_headers(headers, cookies, kind)` 按下表重排并拼入 Cookie。导航顺序里 `cookie` 可缺省；其余顺序表没有"可选"项，多出或缺少都会抛 `RuntimeError('wire header contract drifted: ' f'missing={missing}, unexpected={unexpected}')`。

| `kind` | 顺序 |
|---|---|
| 导航 | `upgrade-insecure-requests, user-agent, sec-ch-ua, sec-ch-ua-mobile, sec-ch-ua-platform, accept, accept-encoding, accept-language, cookie, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site, sec-fetch-user` |
| `honeypot` | `referer, user-agent, accept, content-type, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `redcaptcha` | `referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `security` | `authorization, referer, x-t, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `cas-get` | `authorization, referer, x-t, x-s-common, user-agent, accept, x-ratelimit-meta, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `cas-post` | `authorization, referer, x-t, x-s-common, user-agent, accept, x-ratelimit-meta, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `cas-get-no-rate` | `authorization, referer, x-t, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `cas-post-no-rate` | `authorization, referer, x-t, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |
| `login-user-info` | `authorization, referer, x-xray-traceid, x-t, x-b3-traceid, x-s-common, user-agent, accept, content-type, x-s, accept-encoding, accept-language, cookie, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site` |

导航请求头取值：`upgrade-insecure-requests: 1`；`user-agent: CREATOR_USER_AGENT`；`sec-ch-ua: CREATOR_SEC_CH_UA`；`sec-ch-ua-mobile: ?0`；`sec-ch-ua-platform: "Windows"`；`accept: text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7`；`accept-language: zh-CN,zh;q=0.9`；`priority: u=0, i`；`sec-fetch-dest: document`；`sec-fetch-mode: navigate`；`sec-fetch-site: none`（登录页）或 `same-site`（发布页）；`sec-fetch-user: ?1`。

`x-ratelimit-meta` 的值恒为 `host=creator.xiaohongshu.com`（`:228-229`）。

### 2.3 Cookie 顺序变换与合并

- `_cookies_for_url(url, cookies=None)`（`:163-176`）：先按 `HostCookieStore.cookies_for_url` 归并；**仅当** URL 主机是 `customer.xiaohongshu.com` 且结果里同时有 `gid` 与 `websectiga` 时，把 `loadts` 移到末尾（`_order_creator_login_cookies`，`:62-67`），其余保持到达顺序。匿名早期请求（无 gid/websectiga）不做变换。
- `_merge_response_cookies(response)`（`:178-182`）：以 `profile.cookie_map` 为共享集调 `merge_response`（**不使用** `append_shared`），再 `update_cookies` 写回 profile。
- 模块注释（`:49-59`）记录了浏览器里 `loadts` 位置并不稳定，服务端不校验字段次序；该变换只为复现 2026-07-25 一次成功登录的形态。

### 2.4 调试输出（`:231-266`）

仅当环境变量 `XHS_CREATOR_DEBUG` 非空时，以 debug 级别打印 `x-ratelimit-meta`、`x-t`、`x-s`、`x-s-common`、`origin`、`referer`、`cookie`、请求体、状态码、`Set-Cookie` 键名、响应体前 800 字符。标签：`'qr-code (POST, 0101/a1)'`、`'zones (GET, 0101/a1)'`、`'service-ticket type=tgt (POST, 0101/a1)'`、`'verify-code (POST, 0101/a1)'`。

`_response_message(response, result, default)`（`:268-276`）：优先取 `result['msg']` 或 `result['message']`；否则有 `code` 时 `f'{default} (HTTP {response.status_code}, code={code})'`，没有则 `f'{default} (HTTP {response.status_code})'`。

### 2.5 查询串编码

Creator 的 `splice_str`（`xhs_utils/xhs_creator/params.py:149-155`）用 `urlencode(..., safe=':')`——**冒号不转义**，斜杠照常转义。因此 `service=https://creator.xiaohongshu.com` 编码为 `service=https:%2F%2Fcreator.xiaohongshu.com`（已用标准库核对）。PC 侧没有这个 `safe`，二者不同。

## 3. 公共初始化（逐步规格）

入口 `_prepare_login_session()`（`:1107-1132`），二维码与短信两条流程共用。下表的 `seq` 从每次新建 `CreatorDeviceProfile` 后的 0 开始计。

| # | 动作 | 请求 | `seq` | 档位 / 材料（`envConst`） | `dsl_pair` | 请求头 `kind` | 请求级 406 重试 |
|---|---|---|---|---|---|---|---|
| 1 | 导航登录页 | GET `https://creator.xiaohongshu.com/login` | — | 不签名 | — | 导航 | — |
| 2 | 写入本地 Cookie | 无 | — | — | — | — | — |
| 3 | honeypot | POST `https://as.xiaohongshu.com/api/p/pj` | — | 不签名 | — | `honeypot` | — |
| 4 | redcaptcha | POST `https://edith.xiaohongshu.com/api/redcaptcha/v2/getconfig` | 1 | `0201` / `bootstrap`（`nop`，1306） | `{loadts};undefined` | `redcaptcha` | 有（≤5 次） |
| 5 | DS scripting | POST `https://as.xiaohongshu.com/api/sec/v1/scripting` | 2 | `0201` / `bootstrap`（1306） | `{loadts};undefined` | `security` | 无 |
| 6 | sbtsource | POST `https://as.xiaohongshu.com/api/sec/v1/sbtsource` | 3 | `0201` / `bootstrap`（1306） | `{loadts};undefined` | `security` | 有（≤5 次） |
| 7 | 安装 DS | 无（可能回退一次 DS GET） | — | — | — | — | — |
| 8 | 构建 zones 请求 | — | 4 | `0101` / `login_early`（`a1`，1325） | 自动 | `cas-get` | — |
| 9 | 构建 `service-ticket` 请求 | — | 5 | `0101` / `login_early`（1325） | 自动 | `cas-post` | — |
| 10 | 发送 zones | GET `https://customer.xiaohongshu.com/api/cas/customer/web/zones?service=...` | （4） | 同上 | — | `cas-get` | 有（≤5 次） |
| 11 | 发送会话探测 | POST `https://customer.xiaohongshu.com/api/cas/customer/web/service-ticket` | （5） | 同上 | — | `cas-post` | 有（≤5 次） |
| 12 | 完成安全引导 | seccallback + webprofile + 长度校验 | 6、7 | `0101` / `login_callback`（1327）、`login_ready`（1350） | 自动 | `security` | 无 |

⚠️ 已确认（注释与实现不一致）：类文档串（`:89-107`）与 `_prepare_login_session` 的文档串（`:1110-1117`）描述的是旧顺序（"DS 在前、redcaptcha/sbtsource/zones 为 `0101/a1 login_early`"）。当前代码把 redcaptcha、DS、sbtsource 三步都显式签名在 `0201`（`nop`）上，且 redcaptcha 在 DS 之前。**以代码为准。**

### 步骤 1：导航（`:282-307`）

GET `https://creator.xiaohongshu.com/login`，导航请求头，不带 Cookie，`allow_redirects=False`，超时 15 秒。合并响应 Cookie（含主机级 `acw_tc`）。不检查状态码。

### 步骤 2：本地 Cookie（`:308-319`）

`ts = now_ms`；`a1 = generate_a1()`；`web_id = generate_web_id(a1)`（算法同 PC，见 `04-login-pc.md` 2.1）。`profile.update_cookies({...})`，**键序固定**：

| 键 | 取值 |
|---|---|
| `ets` | `str(ts)`（**不做**末位加一） |
| `webBuild` | `1.26.0` |
| `xsecappid` | `ugc` |
| `loadts` | `str(ts + randint(50, 200))` |
| `a1` | 生成的 `a1` |
| `webId` | MD5 |

与 PC 的差异：没有 `abRequestId`；本地 Cookie 排在导航响应 Cookie **之后**进入映射。

### 步骤 3：honeypot（`_fetch_honeypot`，`:381-411`）

POST `https://as.xiaohongshu.com/api/p/pj`，Body `{"callFrom":"ugc"}`。请求头：`referer https://creator.xiaohongshu.com/`、`user-agent` 模板 UA、`accept`、`content-type application/json`、`sec-fetch-dest empty`、`sec-fetch-mode cors`、`sec-fetch-site same-site`、`priority u=1, i`、`origin https://creator.xiaohongshu.com`；无 `authorization`、无追踪头、无客户端提示头。Cookie 取 `as` 主机视角。不签名、不检查响应。返回的程序**不执行**（文档串说明抓包与验收都未发现下游签名依赖）。`_bootstrap_security` 随后置 `_security_started=True`（`:413-426`，幂等）。

### 步骤 4：redcaptcha（`_finish_security_bootstrap` 前半，`:520-549`）

- POST `https://edith.xiaohongshu.com/api/redcaptcha/v2/getconfig`，Body `{}`。
- 签名参数：`include_trace_headers=True`、`include_authorization=False`、`tier='0201'`、`mns_profile=None`、`b1_profile='login'`、`dsl_pair_value=f'{self.profile.session.loadts};undefined'`。因此请求头里有 `x-xray-traceid`、`x-b3-traceid`、`origin`、`content-type`，没有 `authorization`。
- `redcaptcha` 顺序；Cookie 取 `edith` 主机视角。
- 经 `_send_with_gate_retry` 发送（最多 5 次），对**最终**响应合并 Cookie。不解析响应体。

### 步骤 5：DS scripting（`_bootstrap_dsl_program`，`:428-483`）

- 幂等：`_pending_dsl` 与 `_pending_ds_program` 都非空则直接返回。
- POST `https://as.xiaohongshu.com/api/sec/v1/scripting`，Body 键序：`callFrom: "creator-platform"`、`callback: ""`、`type: "ds"`、`appId: "ugc"`。
- 签名参数：`tier='0201'`、`mns_profile=None`、`b1_profile='login'`、`dsl_pair_value=f'{loadts};undefined'`；`include_authorization` 默认真（带空 `authorization`）。
- `headers['content-type'] = 'application/json'`；`security` 顺序；Cookie 取 `as` 主机视角。**没有**请求级重试。
- 解析：取 `res['data']['data']`，用 `_GETDSS_RE` 取 `getdss()` 值；JSON 或属性异常被吞掉。
- 回退：`dsl` 或 `ds_code` 任一为空 → `get_ds_bundle(proxies, http_client=self.http)`（GET `https://as.xiaohongshu.com/api/sec/v1/ds?appId=ugc`，未强制刷新）补齐缺失的那一半。
- 保存 `_pending_dsl`、`_pending_ds_program`。响应程序**不在浏览器语义里求值**，只作为 `_dsf` 交给签名器。

### 步骤 6：sbtsource（`:556-581`）

- POST `https://as.xiaohongshu.com/api/sec/v1/sbtsource`，Body `{"callFrom":"creator-platform","appId":"ugc"}`。
- 签名参数：`tier='0201'`、`mns_profile=None`、`b1_profile='login'`、`dsl_pair_value=f'{loadts};undefined'`。
- `security` 顺序；Cookie 取 `as` 主机视角。经 `_send_with_gate_retry`（≤5 次）。
- 完成后 `_security_bootstrapped=True`；`activate` 为真时立即执行步骤 7（`_prepare_login_session` 用默认值 `True`）。

### 步骤 7：安装 DS（`_activate_security`，`:485-511`）

- 同时满足 `session.security_ready`、`profile.dsl`、`profile.ds_program` 时直接返回。
- 待用材料缺失时再调一次 `get_ds_bundle`（未强制）补齐。
- `profile.activate_security(_pending_dsl, ds_program=_pending_ds_program, timestamp_ms=now_ms)`：写 `dsl`、`ds_program`，**`dsllt = now_ms`**，`security_ready=True`。自此自动档位由 `0201` 变为 `0101`。

### 步骤 8、9：并发构建两条 CAS 请求（`:1124-1125`）

两条请求都**先签名、后发送**，所以 `seq`（4、5）与请求头在 zones 响应到达之前就已确定，Cookie 里不含 zones 边缘新发的 `acw_tc`。

zones（`_build_zone_request`，`:780-801`）：

- `api = splice_str('/api/cas/customer/web/zones', {'service': creator_url})` → `/api/cas/customer/web/zones?service=https:%2F%2Fcreator.xiaohongshu.com`。
- `_signed(api, '', 'GET', include_origin=True, tier='0101', mns_profile='login_early', b1_profile='login')`——GET 但带 `origin`；`dsl_pair` 自动为 `{dsllt};{dsl}`。
- 追加 `x-ratelimit-meta: host=creator.xiaohongshu.com`；`cas-get` 顺序；Cookie 取 `customer` 主机视角。

会话探测（`_build_session_request`，`:838-857`）：

- `api = '/api/cas/customer/web/service-ticket'`，Body 键序 `service`、`source`（空串）、`type`（`tgt`）。
- `_signed(..., 'POST', tier='0101', mns_profile='login_early', b1_profile='login')`；追加 `x-ratelimit-meta`；`cas-post` 顺序；Cookie 取 `customer` 主机视角。

### 步骤 10：发送 zones（`_send_zone_request`，`:818-832`）

GET `https://customer.xiaohongshu.com` + 上述路径，经 `_send_with_gate_retry(label='zones')`。合并 Cookie 后返回 `(result.get('success', False), result.get('data') or [], values)`。调用方把任何异常吞掉并记 debug 日志 `'Creator 区号列表加载失败，继续使用默认区号: {error}'`（浏览器会退回内置区号表）。

### 步骤 11：探测已有会话（`_send_session_request`，`:859-888`）

POST `https://customer.xiaohongshu.com/api/cas/customer/web/service-ticket`，经 `_send_with_gate_retry(label='service-ticket')`。合并 Cookie后返回：

| 键 | 取值 |
|---|---|
| `active` | `bool(ticket 或 type == 'at')`——`ticket` 取 `data.ticket`，`type` 取 `data.type` |
| `ticket` / `type` | 字符串 |
| `cookies` | 合并后的 `profile.cookie_map` |
| `res_json` | 完整响应 |

`query_session()` 与 `check_session()` 是它的公共包装（`:890-898`），仓库内无其他调用方。

### 步骤 12：完成安全引导（`_complete_security`，`:589-606`）

幂等（`_security_completed`）。按需补跑步骤 3、步骤 4–6；再调一次步骤 7；若仍未就绪抛 `RuntimeError('Creator DS program was not activated after bootstrap')`。随后：

**12a. seccallback**（`_fetch_websectiga`，`:623-678`）

- POST `https://as.xiaohongshu.com/api/sec/v1/scripting`，Body `{"callFrom":"creator-platform","callback":"seccallback"}`。
- 签名参数：`tier='0101'`、`mns_profile='login_callback'`（1327）、`b1_profile='login'`；`dsl_pair` 自动。`headers['content-type'] = 'application/json'`；`security` 顺序；Cookie 取 `as` 主机视角。**没有**请求级重试。
- 响应非 JSON → `RuntimeError(f'Creator scripting response is not JSON (HTTP {response.status_code})')`。
- `sec_poison_id = data.secPoisonId or data.sec_poison_id`，为空 → `RuntimeError('Creator scripting response missing sec_poison_id')`。
- `code = str(data.data or '')`，为空 → `RuntimeError('Creator scripting response missing JSVMP program')`。
- `websectiga = generate_websectiga(code, profile={'userAgent': CREATOR_USER_AGENT, 'platform': 'Win32', 'pageUrl': 'https://creator.xiaohongshu.com/login'})`（`xhs_utils/xhs_core/runtime.py:54-84`）：Node 子进程输入 `{code, userAgent, platform, pageUrl}`，超时 30 秒；输出须匹配 `^[0-9a-f]{64}$`（忽略大小写），**返回小写**（PC 侧不转小写）；不合法抛 `RuntimeError('websectiga runtime output invalid')`。任何异常被包装为 `RuntimeError(f'Creator websectiga local execution failed: {error}')`。
- `profile.update_cookies({'websectiga': websectiga, 'sec_poison_id': str(sec_poison_id)})`。

**12b. 校验前两项**：`_require_security_cookies(('websectiga', 'sec_poison_id'))`。

**12c. webprofile**（`_fetch_gid`，`:680-726`）

- 已有 `gid` 且长度恰为 72 → 直接返回，**不发请求**（同站导航带来的共享 `gid` 场景）。
- POST `https://as.xiaohongshu.com/api/sec/v1/shield/webprofile`，Body 键序 `platform`（`"Windows"`）、`sdkVersion`（`"4.3.6"`）、`svn`（`"2"`）、`profileData`。
- `profileData` 每次现算：`generate_profile_data(profile.profile_data_options(location=creator_url + '/login', referer=creator_url + '/login'))`；门禁（`xhs_utils/xhs_creator/runtime.py:161-181`）：`sdkVersion == '4.3.6'`、`length` 一致、值匹配 `^[0-9a-f]{5000,20000}$`；超时 10 秒；不达标抛 `RuntimeError('Creator profileData output gate failed')`。
- 签名参数：`tier='0101'`、`mns_profile='login_ready'`（1350）、`b1_profile='login'`；`security` 顺序；Cookie 取 `as` 主机视角。**没有**请求级重试。
- 合并 Cookie；拿到 `gid` 则 `profile.session.profile_count += 1`；返回 `gid`。

**12d. 校验三项**：`_require_security_cookies()`；通过后 `_security_completed=True`。

`_require_security_cookies(names=None)`（`:608-621`）：对每个名字取 `str(cookie_map.get(name) or '')`，长度必须**恰好等于** `_SECURITY_COOKIE_LENGTHS[name]`；不满足的收集为 `f'{name}(length={len}, expected={expected})`，以 `RuntimeError('Creator security bootstrap incomplete: ' + ', '.join(invalid))` 抛出。只校验长度，不校验字符集。

`generate_init_cookies(complete_security=True)`（`:278-323`）把步骤 1–3 串起来，`complete_security` 为真时再接步骤 12（内部会按需补跑 4–7）。仓库内唯一调用方传的是 `False`（`:1118`）。

## 4. 406 处理

### 4.1 请求级重试 `_send_with_gate_retry(send_once, *, attempts=5, label='')`（`:803-816`）

```text
for attempt in 1..attempts:
    response = send_once()
    if response.status_code != 406: return response
    logger.debug(f'{label} 406 概率拒绝，同会话重发 ({attempt}/{attempts})')
return response          # 仍是 406
```

- 最多发送 5 次，中间没有退避或休眠。
- 使用它的请求：`redcaptcha`、`sbtsource`、`zones`、`service-ticket`（tgt）。
- **不使用**它的请求：DS scripting、seccallback、webprofile、`qr-code`、二维码轮询、`verify-code`、手机号 `service-ticket`、`user/info`。

⚠️ 已确认（文档串与实现不一致）：该方法的文档串写"同会话换新签名重发"，但所有调用点都是**先算好 `headers` 与 `body`，再用闭包重复发送同一对值**（例如 `:523-548`、`:557-580`、`:796-828`、`:852-870`）。因此 5 次重发的请求头（含 `x-t`、`x-s`、`x-s-common`、`seq`）与请求体**逐字节相同**，不会重新签名，`mns_seq` 也不增加。重写时不要"优化"成每次重签。

### 4.2 会话级重试（`qrcode_login` 与 `phone_login`，`:1170-1200,1232-1264`）

- 循环 `attempt` 从 1 到 `LOGIN_SESSION_MAX_ATTEMPTS`（16）。
- 每轮：`_prepare_login_session()` → 若 `session['active']` 走"复用会话"分支 → 否则 `_complete_security()` → 取二维码（或发验证码）。
- 取二维码/发验证码**只要 `success` 为假**（不限于 406）就记 `logger.warning(f'当前设备会话被边缘拒绝（{message}），重建匿名设备重试 ({attempt}/{LOGIN_SESSION_MAX_ATTEMPTS})')` 并调 `_reset_anonymous_session()` 后进入下一轮。
- 16 轮全失败：二维码记 `logger.error(f'获取二维码失败: {message}')`；短信记 `logger.error(f'发送失败: {message}')`；都返回 `None`。
- 模块注释（`:82-85`）记录：customer 域登录动作的 406 是按设备会话标记的概率闸门，同会话重发无效，必须整包重建；实测通过率约 0%–50%。

**`_reset_anonymous_session()` 重建的内容**（`:134-155`）

| 项 | 重建后 |
|---|---|
| `profile` | 新的 `CreatorDeviceProfile(cookies='', local_storage=旧值的拷贝, session_storage=旧值的拷贝, source=f'{旧 source}:retry')`——空 Cookie，下一轮重新生成 `a1`/`webId`/`loadts`，`mns_seq` 归零，`security_ready=False` |
| `_cookie_store` | 空的 `HostCookieStore()`（丢弃各主机的 `acw_tc`） |
| `_security_started` / `_security_bootstrapped` / `_security_completed` | 全部 `False` |
| `_pending_dsl` / `_pending_ds_program` | 空串 |
| `http` | 关闭旧客户端，新建 `CreatorHttpClient(proxies=self.proxies)`（新连接） |

短信流程里手机号只在第 1 轮询问一次（`if attempt == 1`），后续轮次复用——可能向同一号码重复发送验证码。

## 5. 二维码登录

### 5.1 `generate_qrcode(cookies=None, old_qr_id=None)`（`:728-778`）

1. `cookies` 非空则 `profile.update_cookies(cookies)`；`_require_security_cookies()`（三项长度校验，不过直接抛错）。
2. POST `https://customer.xiaohongshu.com/api/cas/customer/web/qr-code`，Body `{"service":"https://creator.xiaohongshu.com"}`；给了 `old_qr_id` 时追加 `"old_qr_id": str(old_qr_id)`。
3. 签名参数：`tier='0101'`、`mns_profile='login_ready'`（1350）、`b1_profile='login'`；`headers['content-type'] = 'application/json'`；`cas-post-no-rate` 顺序；Cookie 取 `customer` 主机视角（此时含 `gid`/`websectiga`，会做 `loadts` 置尾变换）。
4. 不检查 HTTP 状态，**没有**请求级重试。
5. `result.get('success')` 为假 → `(False, _response_message(response, result, '获取二维码失败'), None)`。
6. `result['data']` 缺 `id` 或 `url` → `(False, result.get('msg', '二维码响应缺少必要字段'), {'cookies': values, 'res_json': result})`。
7. 成功 → `(True, '成功', {'cookies': values, 'qr_id': data['id'], 'qr_url': data['url'], 'support_channels': data.get('support_qr_code_channel_infos', [])})`。

### 5.2 `query_qrcode_status(qr_id, cookies=None)`（`:900-950`）

1. `api = '/api/cas/customer/web/qr-code'`；`signed_api = splice_str(api, {'service': creator_url, 'qr_code_id': qr_id, 'source': ''})` → `/api/cas/customer/web/qr-code?service=https:%2F%2Fcreator.xiaohongshu.com&qr_code_id=...&source=`。
2. 签名参数：GET、`include_origin=True`（GET 带 `origin`）、`tier='0101'`、`mns_profile='login_ready'`、`b1_profile='login'`；无 `x-ratelimit-meta`；`cas-get-no-rate` 顺序；Cookie 取 `customer` 主机视角。
3. GET `https://customer.xiaohongshu.com` + `signed_api`；合并 Cookie；**没有**请求级重试。
4. `status = result['data'].get('status')`；`message` 取状态表或 `f'未知状态: {status}'`；`status` 为 `None` 时改用 `_response_message(response, result, '二维码状态响应缺少 status')`。
5. 返回 `{'success': bool(result.get('success') and status == 1), 'message', 'status', 'ticket': str(data.ticket 或 ''), 'type': str(data.type 或 ''), 'avatar': str(data.avatar 或 ''), 'cookies': values, 'res_json': result}`。

`check_qrcode_status(qr_id, cookies=None)` 返回其 `(success, message, cookies)` 三元组。

### 5.3 `qrcode_login(show_in_terminal=True)`（`:1167-1228`）

```text
for attempt in 1..16:
    '[1/5] 正在初始化 Creator 4.3.6 匿名设备...'
    cookies, session = _prepare_login_session()                 # 第 3 节步骤 1-11
    '[2/5] 正在检查已有 Creator 会话...'
    if session['active']:
        '检测到可复用的 Creator 会话，跳过二维码'
        accepted = _accept_session(cookies)                      # user/info（此时 0101）
        _complete_security()
        return accepted ? cookies_to_str(_cookies_for_url(creator_url)) : None
    _complete_security()                                        # 步骤 12
    cookies = profile.cookie_map
    '[3/5] 正在获取二维码...'
    success, message, qr_data = generate_qrcode(cookies)
    if success: break
    warning；_reset_anonymous_session()
else: '获取二维码失败: {message}'；return None
'请使用小红书APP扫描以下二维码:'；渲染二维码
'[4/5] 等待扫码和手机确认...'
last_status = None
while True:
    time.sleep(1)
    detail = query_qrcode_status(qr_data['qr_id'])
    if detail['status'] != last_status: 记录 detail['message']；last_status = detail['status']
    if detail['success']: break
    if status in {0, 4, None}: 记错误；return None
    if status not in {2, 3}: 记错误；return None
'[5/5] 验证正式 Creator 会话...'
return _accept_session(detail['cookies'])
```

轮询规则（`:1207-1225`）：

- **上一轮请求完成后睡 1 秒再发下一轮**（对齐生产 BeerLogin 的调度）。
- **没有总超时**：状态一直是 2 或 3 就会无限轮询下去。
- 轮询异常（网络、JSON 解析等）不捕获，直接抛出 `qrcode_login`。
- 每轮都消耗一个 `mns_seq`。

⚠️ 重写提示：`xhsctl/AGENTS.md` 第 4 条禁止无人值守循环。上游此处无界，移植时应加显式上限（属有意偏离，需在 `docs/parity.md` 标注）。

### 5.4 终端二维码（`:1149-1165`）

与 PC 完全相同：Python `qrcode` 库；终端 `QRCode(box_size=1, border=1)` + `make(fit=True)` + `print_ascii(invert=True)`；图片 `QRCode(box_size=10, border=4)` + `make_image(fill_color='black', back_color='white')` + `show()`。

## 6. 手机号登录

### 6.1 `send_phone_code(phone, cookies=None, zone='86')`（`:1000-1051`）

1. `cookies` 非空则合并；`_require_security_cookies()`。
2. POST `https://customer.xiaohongshu.com/api/cas/customer/web/verify-code`，Body 键序 `service`、`phone`、`zone`（BeerLogin 的插入序，注释强调该顺序同时是签名输入）。
3. 签名参数：`tier='0101'`、`mns_profile='login_ready'`、`b1_profile='login'`；`headers['content-type'] = 'application/json'`；追加 `x-ratelimit-meta`；`cas-post` 顺序；Cookie 取 `customer` 主机视角（含置尾变换）。
4. **没有**请求级重试；不检查 HTTP 状态。
5. `success = bool(result.get('success'))`；`message = result.get('msg') or result.get('message')`；为空时成功记 `'成功'`，失败记 `_response_message(response, result, '发送验证码失败')`。
6. 返回 `(success, str(message), result)`。

### 6.2 `login_by_phone(phone, code, cookies=None, zone='86')`（`:1053-1101`）

1. `cookies` 非空则合并；`_require_security_cookies()`。
2. POST `https://customer.xiaohongshu.com/api/cas/customer/web/service-ticket`，Body 键序 `zone`、`phone`、`verify_code`、`service`、`source`（空串）、`type`（`phoneVerifyCode`）。
3. 其余签名参数、顺序、限流头与 6.1 相同；**没有**请求级重试。
4. `message` 规则同 6.1，失败默认文案 `'手机号登录失败'`。
5. 返回 `(success, str(message), {'cookies': values, 'res_json': result})`。

### 6.3 `phone_login()`（`:1230-1275`）

```text
for attempt in 1..16:
    '[1/5] 正在初始化 Creator 4.3.6 匿名设备...'
    cookies, session = _prepare_login_session()
    '[2/5] 正在检查已有 Creator 会话...'
    if session['active']:
        '检测到可复用的 Creator 会话，跳过短信验证'
        accepted = _accept_session(cookies)；_complete_security()
        return accepted ? cookies_to_str(_cookies_for_url(creator_url)) : None
    _complete_security()；cookies = profile.cookie_map
    if attempt == 1: phone = input('请输入手机号: ')
    '[3/5] 正在发送验证码...'
    success, message, result = send_phone_code(phone, cookies)
    if success: break
    warning；_reset_anonymous_session()
else: '发送失败: {message}'；return None
'验证码已发送'
code = input('请输入验证码: ')
'[4/5] 正在验证...'
success, message, result = login_by_phone(phone, code)
if not success: '验证失败: {message}'；return None
'[5/5] 验证正式 Creator 会话...'
return _accept_session(result['cookies'])
```

这里的 `login_by_phone(phone, code)` 不传 `cookies`，用的是 `profile.cookie_map`。

## 7. 验收：`get_user_info` 与 `_accept_session`

`get_user_info(cookies=None, *, mns_profile='login_ready', b1_profile='login', b1_value=None, tier='0101', dsl_pair_value=None, referer=None)`（`:956-998`）：

- `cookies` 非空则合并。
- GET `https://creator.xiaohongshu.com/api/galaxy/user/info`。
- 签名参数：`referer`（默认 `https://creator.xiaohongshu.com/login`）、`sec_fetch_site='same-origin'`、`include_trace_headers=True`、`include_origin=False`、其余取形参。
- **手动追加 `headers['content-type'] = 'application/json;charset=UTF-8'`——这是一个 GET 请求**，线上会带 `content-type`。
- `login-user-info` 顺序（无 `origin`）；Cookie 取 `creator` 主机视角。
- 返回 `(result.get('success', False), result.get('data') or {}, values)`。

`_accept_session(cookies=None)`（`:1134-1147`）：调 `get_user_info(cookies)`；`success` 为假 → `logger.error('Creator 用户信息验收失败，不能判定为登录成功')` → `None`；否则记 `f'用户: {userName 或 "未知"} (RedID: {redId 或 "未知"})'` 与 `'Creator 登录成功，Cookie 已通过返回值交给调用方'`，返回 `cookies_to_str(_cookies_for_url(self.creator_url, values))`。

Creator 的验收**只看 `success`**，没有 PC 那种 `guest is False` 的检查。

`cookies_to_str(cookies)`（`:1103-1105`）：`cookie_header`，即 `k=v; k=v`（解析规则见 `03-session-state.md` 2.3）。

## 8. 登录态桥接：`bootstrap_publish_navigation`（`:325-379`）

- 默认 `path='/publish/publish?source=official'`。
- 导航请求头，但 `sec-fetch-site: same-site`；Cookie 取 `creator` 主机视角（`_cookies_for_url(self.creator_url, self.profile.cookie_map)`）。
- GET `https://creator.xiaohongshu.com` + `path`，**`allow_redirects=True`**，超时 15 秒。
- 合并响应 Cookie（由此得到 `customer-sso-sid`、`access-token-creator.xiaohongshu.com`、`galaxy_creator_session_id` 等 HttpOnly 值）。响应体忽略。
- 状态码 `>= 400` → `RuntimeError(f'Creator publish navigation failed (HTTP {response.status_code})')`。
- 返回 `profile.cookie_map`。
- 仅 `from_pc_auth` 调用；完整派生流程见 `03-session-state.md` 4.5。

## 9. 边界与异常汇总

| 文案 | 类型 | 触发 | 来源 |
|---|---|---|---|
| `Creator security bootstrap incomplete: {name}(length={len}, expected={expected})[, ...]` | `RuntimeError` | 安全 Cookie 长度不等于 64 / 36 / 72 | `apis/xhs_creator_login_apis.py:608-621` |
| `Creator scripting response is not JSON (HTTP {status})` | `RuntimeError` | seccallback 响应非 JSON | `:650-653` |
| `Creator scripting response missing sec_poison_id` | `RuntimeError` | 两种键名都取不到 | `:656-657` |
| `Creator scripting response missing JSVMP program` | `RuntimeError` | `data.data` 为空 | `:659-660` |
| `Creator websectiga local execution failed: {error}` | `RuntimeError` | websectiga 生成异常 | `:670-673` |
| `Creator DS program was not activated after bootstrap` | `RuntimeError` | 安装 DS 后仍未就绪 | `:600-601` |
| `Creator publish navigation failed (HTTP {status})` | `RuntimeError` | 发布页导航 4xx/5xx | `:375-378` |
| `获取二维码失败` | 返回文案（经 `_response_message`） | `qr-code` 的 `success` 为假 | `:765-766` |
| `二维码响应缺少必要字段` | 返回文案 | 缺 `id` 或 `url` | `:768-772` |
| `二维码状态响应缺少 status` | 返回文案 | 轮询响应缺 `status` | `:935-940` |
| `Creator 用户信息验收失败，不能判定为登录成功` | 错误日志后返回 `None` | `user/info` 的 `success` 为假 | `:1137-1139` |
| `当前设备会话被边缘拒绝（{message}），重建匿名设备重试 ({attempt}/16)` | 告警日志 | 取二维码/发验证码失败 | `:1193-1196,1257-1260` |
| `获取二维码失败: {message}` / `发送失败: {message}` | 错误日志后返回 `None` | 16 轮全败 | `:1199-1200,1263-1264` |
| `验证失败: {message}` | 错误日志后返回 `None` | `login_by_phone` 失败 | `:1270-1272` |
| `发送验证码失败` / `手机号登录失败` | 返回文案（经 `_response_message`） | 对应接口失败且无 `msg` | `:1042-1046,1093-1097` |
| `Creator 区号列表加载失败，继续使用默认区号: {error}` | 仅 debug 日志 | zones 抛异常 | `:1128-1130` |
| `Creator signer gate failed: tier=..., prefix=..., len=...` | `RuntimeError` | 签名器输出不达标 | `xhs_utils/xhs_creator/runtime.py:147-157` |
| `Creator mns0101 requires the server-issued DS program for exact _dsf` | `ValueError` | `0101/a1` 请求缺 DS 程序 | `xhs_utils/xhs_creator/runtime.py:96-103` |
| `Creator QR login did not return an authenticated Cookie` / `Creator phone login did not return an authenticated Cookie` | `RuntimeError` | 登录返回 `None` | `xhs_utils/xhs_creator/auth.py:489-491,523-525` |
| `Creator user/info rejected the shared PC login session` | `RuntimeError` | `from_pc_auth` 的 `user/info` 失败 | `xhs_utils/xhs_creator/auth.py:426-429,442-445` |

超时：HTTP 15 秒；DS GET 8 秒；Node 子进程签名 30 秒、b1 10 秒、websectiga 30 秒、profileData 10 秒；二维码轮询间隔 1 秒、无总上限；会话级重试 16 轮、请求级重试 5 次、均无退避。

## 10. 重写注意

1. **redcaptcha / DS / sbtsource 三步都在 `0201/nop`**，`dsl_pair` 的前半是 `loadts`、后半是字面量 `undefined`。别照着类文档串写成 `0101`。
2. **请求级重试不重签**：5 次重发逐字节相同。别改成每次重新签名。
3. **zones 与 tgt 先并发构建再顺序发送**：`seq` 与 Cookie 快照在构建时就固定。
4. **`websectiga` 在 Creator 侧被转成小写**，PC 侧不转。
5. **`user/info` 是 GET 却带 `content-type: application/json;charset=UTF-8`**；zones 与二维码轮询是 GET 却带 `origin`。
6. **所有签名请求都不带 `sec-ch-ua*`**（与 PC 相反）；除 redcaptcha 与 honeypot 外都带空值 `authorization`。
7. **`_require_security_cookies` 只比长度**：64 / 36 / 72。
8. **会话级重试会重建传输层**：新连接 + 空 Cookie 存储 + 新 `a1`/`webId`；`source` 标签累积 `:retry`。
9. **二维码轮询无总超时**——上游现状，移植需按本项目约定加上限。
10. **已有会话分支先验收再补安全引导**（`_accept_session` 在 `_complete_security` 之前），此时 `user/info` 签在 `0101`、材料 `login_ready`。
11. **`loadts` 置尾变换只在 customer 域且 `gid`、`websectiga` 都在时生效**。
12. 调试输出受 `XHS_CREATOR_DEBUG` 控制，会把 `cookie`、`x-s` 等写进日志；MCP stdio 模式下日志只能进 stderr。

## 11. 未确认清单

| 编号 | 事项 | 原因 |
|---|---|---|
| U1 | 各接口真实响应字段（`data.id`/`url`、`status` 取值、`ticket`/`type`、`secPoisonId`）与 `Set-Cookie` | 仅能从消费方式反推 |
| U2 | 登录页导航实际下发哪些 Cookie | 同上 |
| U3 | 406 的真实触发概率与"会话级标记"结论 | 来自上游注释自述的实测，未复核 |
| U4 | `curl_cffi` 响应 Cookie 语义、空值 `authorization` 头的上线形态 | 见 `03-session-state.md` U1/U3 |
| U5 | `qrcode` 库渲染细节 | 未固定版本，未执行 |
| U6 | DS scripting 响应缺 `getdss()` 时回退到 DS GET 是否与服务端预期一致 | 代码路径存在，但触发条件依赖服务端 |

## 12. 来源索引

| 文件 | 行段 | 内容 |
|---|---|---|
| `apis/xhs_creator_login_apis.py` | 34-86、89-1278 | 本文主体 |
| `xhs_utils/xhs_creator/params.py` | 22-25、34-128、149-155、158-208、265-330 | 常量、请求头顺序、查询串编码、签名请求组装 |
| `xhs_utils/xhs_creator/runtime.py` | 26-33、51-65、68-158、161-181 | 签名与 profileData 门禁 |
| `xhs_utils/xhs_core/runtime.py` | 17-84 | `run_node_json`、`generate_websectiga` |
| `xhs_utils/xhs_creator/state.py` | 306-335、373-433、443-601 | 会话状态、材料解析、`dsl_pair` |
| `xhs_utils/xhs_creator/auth.py` | 323-536 | 四个工厂 |
| `xhs_utils/xhs_creator/http.py` | 13-31 | 传输默认值 |
| `xhs_utils/xhs_creator/dsl.py` | 6-34 | DS 入口与常量 |
| `xhs_utils/xhs_core/js/sign.js` | 128-134、191 | 签名输入、`X-t` |
| `xhs_utils/http_util.py` | 1 | `REQUEST_TIMEOUT` |
