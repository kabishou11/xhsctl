# 02c ID 生成与请求参数装配

> 上游：`_ref/Spider_XHS` @ `7b5a8f3`。本文是重写的唯一依据，不要回看上游源码。
> 约定同 `02a-sign-core.md` 第 0 节。算法本身见 02a / 02b，本文只写**函数签名、数据从哪来、怎么拼、哪些进签名**。

## 1. 概述与文件分工

| 文件 | 职责 |
|---|---|
| `xhs_utils/common_util.py` | `generate_a1`、`generate_web_id`（见 02a §1） |
| `xhs_utils/xhs_core/params.py`（34 行） | 平台无关的三个函数：`generate_x_b3_traceid`、`generate_xray_traceid`、`splice_str`。PC 路径**不用**这份，用的是 `xhs_pc/params.py` 里的同名拷贝 |
| `xhs_utils/xhs_pc/params.py`（598 行） | 常量、档位解析、ID 生成、签名包装（`generate_xs`、`generate_xs_xs_common`）、头模板、`generate_headers`、`generate_request_params`、`splice_str` |
| `xhs_utils/xhs_pc/state.py`（797 行） | 签名上下文的所有状态：`PcDeviceProfile`、`PcSessionState`、`B1RuntimeState`、`MnsStageMaterial` |
| `xhs_utils/xhs_pc/runtime.py` | `run_signer`（调 Node + 门禁）、`generate_b1`、`generate_profile_data`、webSsk 助手 |
| `xhs_utils/xhs_pc/auth.py` | `XHSPcAuth`：把 profile、Cookie 存储、HTTP 客户端粘起来 |
| `apis/xhs_pc_apis.py` | 业务接口的 `_request_params` |
| `apis/xhs_pc_login_apis.py` | 登录链的 `_signed_request_params` |

上游对参数来源的分类（`xhs_utils/xhs_pc/auth.py:21-50`，`PC_PARAMETER_SOURCES`）：

- `local_algorithm`：`a1, webId, ets, loadts, b1, MNS0101/0201/0301, X-s, X-t, X-S-Common, x-b3-traceid, x-xray-traceid, xy-direction, x-rap-param, search_id, request_id, profileData`
- `reverse_alignment_override`（逆向固化、可覆盖）：`b1_state, local_storage, session_storage, xsecappid, webBuild, envConst, envFpTail, rap_fingerprint, web_profile_fields, web_profile_i12_seed, web_profile_fi`
- `managed_lifecycle_state`：`dsllt, mns_seq, last_tiga_update_time, p1, sc, XHS_TAB_DEVICE_ID, XHS_RWP_FINGERPRINT, unread`
- `remote_program_or_anchor`：`_dsl, websectiga_scripting_code, websectiga`
- `server_issued`：`abRequestId, acw_tc, web_session, secure_session, id_token, gid, sec_poison_id, mobile_token*, captcha_challenge, login_token, RWP_LOGIN_TOKEN`

## 2. ID / 参数生成函数一览

| 函数（`xhs_utils/xhs_pc/params.py`） | 签名 | 输出 | 算法 |
|---|---|---|---|
| `generate_x_b3_traceid(len=16)` | `:131-135` | 16 个字符 | 02a §2.3 |
| `generate_xray_traceid()` | `:238-246` | 32 位小写十六进制 | 02a §2.4 |
| `generate_search_id(root_search_id=None)` | `:148-153` | 36 进制字符串 | 02a §9.1 |
| `generate_search_request_id()` | `:155-158` | `"{rnd}-{ts}"` | 02a §9.2 |
| `generate_search_session_id()` | `:161-166` | UUIDv4 字符串 | 02a §9.3 |
| `generate_xy_direction(user_id: str)` | `:306-313` | 1–100 的整数，或 0 | 02a §8 |
| `murmur_hash3_32(key, seed=0)` | `:320-359` | uint32 | 02a §8 |
| `_int_to_base36(value)` | `:139-146` | 小写 36 进制 | 02a §9.1 |
| `splice_str(api, params)` | `:566-570` | `api?query` | §5.1 |
| `resolve_mns_tier(api, fingerprint_ready=True)` | `:114-128` | `'0101'/'0201'/'0301'` | §6.1 |
| `generate_xs(...)` | `:169-198` | `(xs, xt)` | §4.4 |
| `generate_xs_xs_common(...)` | `:200-234` | `(xs, xt, xs_common)` | §4.3 |
| `generate_headers(...)` | `:500-534` | `(headers, data)` | §4.2 |
| `generate_request_params(...)` | `:536-564` | `(headers, cookies, data)` | §4.1 |
| `generate_x_rap_param(api, data, app_id=None, fingerprint_hex='')` | `:250-281` | `ByQ…` 开头的字符串 | **不在本文范围**（RAP 另见其规格）；调用 Node `pc/js/rap_cli.js`，输出必须以 `ByQ` 开头，否则 `RuntimeError('JS x-rap-param 生成失败')` |

`xhs_utils/xhs_core/params.py` 的对应函数（`:11-13`、`:19-24`、`:27-31`）与上表同名、同算法，但 `generate_xray_traceid` 各自持有独立的 `seq` 状态。

## 3. 签名上下文（`sign_context`）

签名核心需要一组"页面/会话/环境"状态（02a §3.2）。它们全部由 `PcDeviceProfile` 维护。

### 3.1 时间与 Cookie 工具（`xhs_utils/xhs_pc/state.py`）

- `now_ms()`：`int(time.time() * 1000)`（`:34-35`）。
- `normalize_ets_timestamp(ts)`：`ts % 10 == 1` 时加 1（浏览器写 `ets` 时避免末位为 1）（`:38-41`）。
- `parse_cookie_kv(cookies)`：按 `;` 切分、去空白、在**第一个** `=` 处分割，键去空白、值不去；`=` 右侧全部属于值（`:90-101`）。
- `cookie_header(cookies)`：`'; '.join(f'{k}={v}')`，保持字典顺序（`:104-105`）。
- `initial_pc_cookies(a1, web_id, *, ab_request_id, timestamp_ms=None, loadts_ms=None, web_build=None, app_id=None)`：按浏览器顺序返回初始 Cookie 字典 `abRequestId, ets, webBuild, xsecappid, loadts, a1, webId`；`abRequestId` 必须服务端下发，否则 `ValueError('initial_pc_cookies requires server-issued abRequestId')`；`webBuild` 默认 `6.57.6`、`xsecappid` 默认 `xhs-pc-web`（来自 `reference.release`）（`:44-71`）。登录链调用时 `loadts_ms = ts + random.randint(50, 200)`（`apis/xhs_pc_login_apis.py:552-562`）。

### 3.2 `PcDeviceProfile` 构造时的状态推导（`__post_init__`，`state.py:388-445`）

| 状态 | 初值 |
|---|---|
| `session.loadts` | `int(cookie.loadts 或 now_ms())`，记为 `started` |
| `session.dsllt` | `int(localStorage.dsllt 或 started)` |
| `session.ets` | `int(cookie.ets 或 normalize_ets_timestamp(started))` |
| `session.fingerprint_ready` | `bool(cookie.gid)` |
| `session.last_tiga_update_time` | `int(localStorage.last_tiga_update_time 或 0)` |
| `session.profile_count` / `sign_count` | `int(localStorage.p1 / sc 或 0)` |
| `session.mns_seq` | `0`（不从存储恢复） |
| `XHS_TAB_DEVICE_ID` / `XHS_RWP_FINGERPRINT` | `sessionStorage` 里的值；为空则惰性生成（UUIDv4 / 当前毫秒的字符串） |
| `web_build` | `cookie.webBuild 或 release.webBuild`（`6.57.6`） |
| `b1_state` | `B1RuntimeState.reference(started_at=started)` |

`webBuild` 决定发布常量（`_sync_release_for_web_build`，`state.py:447-472`）：

| webBuild | signVersion | webProfileSdkVersion | UA | sec-ch-ua |
|---|---|---|---|---|
| `6.47.2`、`6.57.6` | `4.4.3` | `4.4.3` | Chrome/155 | `"Google Chrome";v="155", "Chromium";v="155", "Not(A:Brand";v="24"` |
| `6.32.2` | `4.3.7` | `4.3.7` | Chrome/150 | `"Not;A=Brand";v="8", "Chromium";v="150", "Google Chrome";v="150"` |

其它 webBuild 保持 `reference.release` 原值（`pc/js/reference_profile.json:4-14`：`appId = xhs-pc-web`、`platform = Windows`、`signVersion = 4.4.3`、`b1SdkVersion = 3.5.6`、`webProfileSdkVersion = 4.4.3`、`webBuild = 6.57.6`）。

### 3.3 `PcSessionState` 的计数器（`state.py:266-358`）

- `next_seq()`：先加 1 再返回 → 会话内第一个 `seq = 1`。
- `ensure_dsllt(ts, force=False)`：`force` 或 `ts - dsllt >= 15 分钟` 时把 `dsllt` 更新为 `ts`；返回 `dsllt`。
- `mark_tiga_updated(ts=None)`：写 `last_tiga_update_time`；`needs_tiga_refresh(ts)`：距上次 ≥ 5 分钟。
- `mark_profile_reported()`：`profile_count += 1` 且 `fingerprint_ready = True`。
- `next_sign_count()`：有定义但**从未被调用**；且适配层不转发 `signCount`，所以 X-S-Common 的 `x10` 在 PC 恒为 0。

### 3.4 `update_cookies`（`state.py:496-513`）

合并新 Cookie 后联动：`webBuild` 变 → 更新 `web_build` 并重算发布常量；`loadts` → `session.loadts`；`ets` → `session.ets`；`unread` → 解析为状态；`websectiga` 变为非空 → `mark_tiga_updated()`；出现 `gid` → `fingerprint_ready = True`。

### 3.5 MNS 阶段材料（`state.py:108-149`、`:528-557`）

- `mns_stages` 默认取 `reference_profile.json` 的 `mnsStages`（键 `security` / `coldContent` / `steadyContent`，对应 tier `0201` / `0101` / `0301`，取值见 02b §3.2）。
- 每份材料：`tier`、`env_const`、`env_fp_tail`（14 字节）、`evidence`。`envFpTailHex`（十六进制串）或 `envFpTail`（数组）都行，解码后必须 14 字节，否则 `ValueError('MNS envFpTail 必须为 14 bytes，当前 {n}')`。
- `set_mns_stage(tier, *, env_const, env_fp_tail, evidence='runtime override')`：整体替换某档材料；tier 不在 `{0101, 0201, 0301}` → `ValueError('unsupported mns tier: {tier}')`。
- `_stage_for_tier(tier)`：材料自带的 `tier` 必须等于请求的 tier，否则 `ValueError('MNS stage {name} tier mismatch: {a} != {b}')`。

### 3.6 `next_sign_context`（`state.py:559-607`）

```
PcDeviceProfile.next_sign_context(api, *, tier=None, mns_profile=None, timestamp_ms=None, version=None) -> dict
```

1. `resolved = resolve_mns_tier(api, tier)`（见 §6.1）。
2. 若给了 `mns_profile`：从 `reference_profile.json` 的 `loginMnsProfiles[name]` 取材料（未知名字 → `ValueError("unknown PC MNS profile {name!r}; available: …")`；材料的 tier 必须等于 `resolved`，否则 `ValueError("PC MNS profile {name!r} tier mismatch: …")`）。否则用 `_stage_for_tier(resolved)`。
3. 返回字典（键序即下表顺序）：

| 键 | 取值 |
|---|---|
| `tier` | `resolved` |
| `now` | `int(timestamp_ms 或 now_ms())` |
| `version` | `int(version 或 secrets.randbits(32))` |
| `loadts` | `session.loadts` |
| `seq` | `session.next_seq()`（**每次调用都自增，即使请求最终没发出**） |
| `envConst` | 材料的 `env_const` |
| `envFpTail` | 材料的 14 字节列表 |
| `webBuild` | `web_build` |
| `signVersion` | `release.signVersion` |
| `appId` | `release.appId`（`xhs-pc-web`） |
| `platform` | `release.platform`（`Windows`） |
| `userAgent` | `release.userAgent` |
| `secChUa` | `release.secChUa` |
| `webSsk`（可选） | `localStorage.webSsk` 为真值时才带 |

PC 上下文**不含** `deviceTag`、`xt`、`b1b1`、`signCount`、`dsProgram`，所以签名核心对这些全用默认值（见 02a §3.2、02b §3.3）。

`XHSPcAuth.next_sign_context`（`xhs_utils/xhs_pc/auth.py:309-323`）只是转发并同步一次存储快照。

### 3.7 `current_b1`（`state.py:609-638`）

- `fixed_b1` 非空 → 原样返回。
- 指定 `profile_name`：按名字缓存，只生成一次；该 profile 设了 `generatedAtOffsetMs` 时时间戳固定为 `loadts + 偏移`。
- 否则**每次调用都重新生成**，时间戳默认当前毫秒。

### 3.8 `dsl_pair` 与 `_dsl`（`state.py:678-689`；`pc/dsl.py:7-28`）

- `dsl_pair(dsl, *, timestamp_ms=None, refreshed=False)`：`dsl` 为空 → `ValueError('_dsl 为空')`；`dsllt = ensure_dsllt(ts, force=refreshed)`；返回 `'{dsllt};{dsl}'`。
- `_dsl` 是**服务端下发的伪时间戳**，来自 `https://as.xiaohongshu.com/api/sec/v1/ds?appId=xhs-pc-web` 返回的混淆 JS 中 `getdss()` 的返回值；响应 `cache-control: max-age=300`。它不是本地算法产物。
- 同一份 JS 里 `window._dsn = "a3"` 是静态字符串——这就是 PC 默认 `deviceTag` 的来源（02b §3.3）。
- 登录冷链（`session.last_tiga_update_time == 0`，即 seccallback 尚未安装 tiga 程序）用字面量 `f'null;{dsl}'`（`apis/xhs_pc_login_apis.py:200-207`）。
- `XHSPcAuth._set_dsl`（`auth.py:533-539`）接受旧式 `"<dsllt>;<dsl>"` 输入：`dsllt` 为纯数字时写回 `session.dsllt`。
- `XHSPcAuth.dsl_pair`（`auth.py:386-398`）：`self.dsl` 为空时先 `get_dsl()`，再 `profile.dsl_pair(value)`。`refresh_dsl()` 强制拉取并把 `dsllt` 设为当前时间。

### 3.9 `document_cookie`（`state.py:478-494`）

签名用的 Cookie 串 = 全部 Cookie 去掉 `{acw_tc, web_session, secure_session, id_token, customer-sso-sid, access-token-creator.xiaohongshu.com, galaxy_creator_session_id}`，按 `'; '` 连接。`XHSPcAuth.sign_cookie` 即此值（`auth.py:293-295`）。

## 4. 请求参数装配

### 4.1 `generate_request_params`（`params.py:536-564`）

```
generate_request_params(cookies_str, api, data='', method='POST', user_id='', b1=None,
    dsl_pair=None, doc_cookie='', with_xy_direction=False, tier=None, sign_context=None,
    include_client_hints=True, include_trace_headers=True) -> (headers, cookies, data)
```

1. `sign_cookie = doc_cookie or cookies_str`；为空或不含 `'a1='` → `ValueError('generate_request_params: cookies 须含 a1（Network Cookie 或 document.cookie）')`。
2. `b1 is None` → `ValueError('generate_request_params: b1 必须显式传入（允许空字符串）')`。
3. `dsl_pair` 为空或不含 `;` → `ValueError('generate_request_params: dsl_pair 必传')`。
4. `with_xy_direction and not user_id` → `ValueError('generate_request_params: 该接口需要 xy-direction，user_id 必传')`。
5. `cookies = trans_cookies(cookies_str)`；无 `a1` → `ValueError('generate_request_params: cookies_str 须含 a1')`。`a1 = cookies['a1']` 只用于校验与占位——签名核心实际用的是 `sign_cookie` 里正则提取的 `a1`（02a §3.3(a)）。
6. `generate_headers(...)`，返回 `(headers, cookies, data)`。

`trans_cookies`（`xhs_utils/cookie_util.py:1-6`）：串里有 `'; '` 就只按 `'; '` 切，否则按 `';'` 切；值里后续的 `=` 保留。

### 4.2 `generate_headers`（`params.py:500-534`）

```
generate_headers(a1, api, data='', method='POST', user_id='', cookie='', b1=None, dsl_pair=None,
    with_xy_direction=False, tier=None, sign_context=None, include_client_hints=True,
    include_trace_headers=True) -> (headers, data)
```

按顺序执行（随机量的消耗顺序也如此）：

1. `xs, xt, xs_common = generate_xs_xs_common(a1, api, data, ...)`——**此时 `data` 还是原始类型**（dict 或 str）。
2. `x_b3_traceid = generate_x_b3_traceid()`。
3. `headers = get_request_headers_template(sign_context, method, has_body = data not in ('', None), ...)`——模板内部生成 `x-xray-traceid`（见 §4.5）。
4. 写入 `x-s`、`x-t`（`str(xt)`）、`x-s-common`、`x-b3-traceid`。
5. `with_xy_direction` 时要求 `user_id`（否则 `ValueError('generate_headers: 该接口需要 xy-direction，user_id 必传')`），写 `xy-direction = str(generate_xy_direction(user_id))`。
6. 请求体序列化：`''`/`None` → `''`；`str` → 原样；其它 → `json.dumps(data, separators=(',', ':'), ensure_ascii=False)`。**返回的 `data` 就是上线 body**。

### 4.3 `generate_xs_xs_common`（`params.py:200-234`）

```
generate_xs_xs_common(a1, api, data='', method='POST', b1=None, dsl_pair=None, cookie='', tier=None,
    sign_context=None) -> (xs, xt, xs_common)
```

- `cookie` 不含 `'a1='` → `ValueError('generate_xs_xs_common: cookie(document.cookie 含 a1) 必传')`。
- `b1 is None` → `ValueError('generate_xs_xs_common: b1 必须显式传入（允许空字符串）')`（`''` 合法）。
- `dsl_pair` 不含 `;` → `ValueError('generate_xs_xs_common: dsl_pair 必传，格式 dsllt;_dsl')`。
- `sign_context` 为空 → `ValueError('generate_xs_xs_common: sign_context 必传（PcDeviceProfile 会话状态）')`。
- `tier = tier or sign_context.get('tier') or resolve_mns_tier(api)`。
- `run_signer(...)`；无 `xs` → `RuntimeError('JS mnsv2 签名失败或未达到硬门禁（档位 mns{tier}_，无短签/静态兜底）')`。
- 无 `xs_common` → `RuntimeError('JS X-S-Common 生成失败（缺 b1/dsl_pair 或运行时异常）')`。
- `method` 不使用。

### 4.4 `generate_xs`（`params.py:169-198`）

给不带 X-S-Common 的接口（蒲公英等）用：`b1=''`、`dsl_pair=''` 调 `run_signer`，只取 `xs` 与 `xt`。错误文案：`'generate_xs: cookie 须含 a1'`、`'generate_xs: sign_context 必传'`、`'JS X-s 生成失败（档位 mns{tier}_）'`。

### 4.5 `get_request_headers_template`（`params.py:362-402`）

只列与签名相关的部分（完整头序属 HTTP 层规格）：基础键序 `referer, x-t, x-s-common, user-agent, accept, x-s, accept-language, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`；`include_trace_headers` 时追加 `x-xray-traceid`（**在此处生成**）与 `x-b3-traceid`（空串，稍后覆盖）；`include_client_hints` 时追加 `sec-ch-ua-platform`、`sec-ch-ua`（`context.secChUa`）、`sec-ch-ua-mobile`；`has_body`（默认 `method != 'GET'`）时加 `content-type: application/json;charset=UTF-8`。`user-agent` 取 `context.userAgent`。

### 4.6 `run_signer`（`xhs_utils/xhs_pc/runtime.py:70-161`）

```
run_signer(api, data='', *, a1, cookie, b1, dsl_pair, tier, sign_context, timeout=30.0) -> dict | None
```

- **返回 `None`（不抛异常）的条件**：签名脚本文件不存在；`cookie` 为空或不含 `'a1='`；`tier` 不在 `{'0101','0201','0301'}`；上下文缺少 `('loadts', 'seq', 'envConst', 'envFpTail', 'webBuild')` 中任一键；Node 启动失败/超时；退出码非 0；输出未过门禁。
- 载荷：`{api, data, cookie, a1, b1: ('' if b1 is None else str(b1)), dslPair, tier}` 加上上下文中存在的 `now, version, loadts, seq, envConst, envFpTail, webBuild, signVersion, appId, platform, deviceTag, webSsk`。
- `arg = json.dumps(payload, ensure_ascii=False)`（默认分隔符）；`len(arg) <= 8000` 直接作命令行参数，否则写临时文件并传 `'@' + 路径`。
- 门禁规则见 02b §9。

### 4.7 业务接口 `XHS_Apis._request_params`（`apis/xhs_pc_apis.py:120-185`）

```
_request_params(self, api, data='', method='POST', tier=None, *, target_origin=None) -> (headers, wire_cookies, body)
```

1. `auth.validate(require_user_id=False)`：Cookie 必须有 `a1` 与 `web_session`。
2. 接口需要 `xy-direction`（路径 `api/sns/web/v1/homefeed`、`api/sns/web/v1/feed`，按去 query、去首尾 `/` 后精确匹配，`:63-67`、`:115-118`）且没有 `user_id` → 先 `bootstrap()`（调 user/me 取 `user_id`）。
3. `sign_context = auth.next_sign_context(api, tier=tier)`。
4. `b1 = auth.current_b1(sign_context['now'])`。
5. `generate_request_params(auth.cookies, api, data, method, user_id=…, b1=b1, dsl_pair=auth.dsl_pair, doc_cookie=auth.sign_cookie, with_xy_direction=…, tier=sign_context['tier'], sign_context=sign_context, include_client_hints=False)`。
6. 弹出 `x-mns`（浏览器不带）。
7. 路径属于 `{/api/sns/web/v1/config, /api/sns/web/v1/system/config, /api/sns/web/v2/user/me}` 时加 `cache-control: no-cache`、`pragma: no-cache`。
8. 需要 RAP 的接口（`_RAP_PATH_MARKERS`，`:55-62`）加 `x-rap-param = generate_x_rap_param(api, body or '', ...)`；否则移除。
9. 线上 URL = `(target_origin or base_url) + api`；按 URL 选 Cookie；按头序重排。
10. `user-agent` 覆盖为 `sign_context.userAgent`。

### 4.8 登录链 `_signed_request_params`（`apis/xhs_pc_login_apis.py:164-224`）

与业务接口的差异：

- `sign_context = profile.next_sign_context(api, tier=tier, mns_profile=mns_profile)`，可按阶段切换材料。
- `b1`：`include_b1` 默认 `bool(登录b1 或 已上报webprofile)`；首次需要时用 `profile_name='login'` 生成并缓存；否则 `''`（冷链）。
- `dsl_pair`：`last_tiga_update_time` 为 0 时 `f'null;{dsl}'`，否则 `profile.dsl_pair(dsl, timestamp_ms=now)`。
- `accept-language` 固定为登录值；`sec_domain=True` 时只保留签名头并重组安全域头。

## 5. 签名用字符串的确切构造

### 5.1 URL 字符串

- 签名的 `api` **不含 scheme 与 host**，就是业务代码传入的路径串。GET 请求先 `splice_str`：
  `api + '?' + urlencode({k: ('' if v is None else v)}, doseq=True)`。
- 查询串**不排序、不去重**，按字典插入顺序；`urlencode` 默认 `quote_plus`（空格 → `+`，非 ASCII 按 UTF-8 百分号编码，`/` → `%2F`）。关键词等非 ASCII 值**不要预先 quote**，否则会双重编码（`apis/xhs_pc_apis.py:675` 注释）。
- `params` 为空时结果仍带 `?`（`'api?'`）。
- `api` 同时参与 `md5(api)`、`md5(api + body)`、`fullLen`，并与拼接 host 后的线上 URL 逐字符相同。
- 是否只取 path：**不是**。query 参与签名；path 不做规范化（大小写、尾斜杠原样）。

### 5.2 请求体字符串

| 场景 | 传给签名的 `data` | `dataStr` | X-S `x4` |
|---|---|---|---|
| GET / 空 POST | `''` | `''` | `''` |
| POST，`dict`/`list` | 原始对象（经 JSON 传给 JS） | `JSON.stringify(data)` | `'object'` |
| POST，已是字符串 | 原字符串 | 原样 | `'string'` |

- JSON 序列化：签名侧 `JSON.stringify`（紧凑、`ensure_ascii=False` 等价）；上线 body `json.dumps(data, separators=(',', ':'), ensure_ascii=False)`。两者一致性风险见 02a §3.5。
- 空 body 时 `md5(api + '') = md5(api)`，`fullLen` = `api` 的 UTF-8 字节数。

## 6. 档位与版本门禁

### 6.1 `tier` 的决定

优先级：显式 `tier` 参数 > `sign_context['tier']` > 按 `api` 与状态自动解析。

自动解析规则（两份实现一致：`params.py:114-128` 与 `state.py:515-526`）：

1. `session.fingerprint_ready`（Cookie 出现过 `gid`，或 webprofile 已上报/SSK 已激活）→ `'0301'`。
2. 否则 `api` 含 `'/api/sec/v1/'`、`'/api/redcaptcha/'` 或 `'sem_sdk'` → `'0201'`。
3. 否则 → `'0101'`。

显式 `tier` 不在 `{0101, 0201, 0301}` → `ValueError('unsupported mns tier: {tier}')`。`_request_params` 先把显式 `tier` 解析进上下文，再以 `sign_context['tier']` 回传，所以二者恒一致。

### 6.2 版本相关门禁

| 项 | 规则 | 来源 |
|---|---|---|
| profileData `sdkVersion` | 输出的 `sdkVersion` 必须等于 `'4.4.3'`（JS 侧固定输出 `reference.release.webProfileSdkVersion`） | `pc/runtime.py:337` |
| b1 `x42` | JS 里的字面量默认 `'3.5.6'`（与 `release.b1SdkVersion` 相同，但 JS 不读 release），**无门禁** | `core/js/b1.js:151` |
| X-S `x0` / X-S-Common `x1`（`signVersion`） | 由 `webBuild` 决定（§3.2），无门禁 | |
| X-S-Common `x4`（`webBuild`） | 上下文或 Cookie 都没有时回退 `'6.47.2'` | `core/js/xs_common.js:53` |
| X-S-Common `x9` | 无门禁 | |
| MNS 输出 | 按档位精确长度 205 / 208 / 200 | 02b §9 |

注意：`webBuild = 6.32.2` 时 `state.py` 把 `release.webProfileSdkVersion` 改成 `4.3.7`，但 JS 输出的 `sdkVersion` 仍是 `4.4.3`，Python 门禁仍按 `4.4.3` 比对——两者不影响结果（JS 侧不读 state 的 release）。

## 7. 哪些字段进签名

| 进签名 | 不进签名 |
|---|---|
| `api`（路径 + query）、`dataStr`（请求体字符串） | HTTP 方法 |
| `a1`（从签名 Cookie 串正则提取） | Cookie 中的其它键（`webBuild`/`loadts` 仅作回退来源） |
| `now`、`version`、`loadts`、`seq`、`envConst`、`envFpTail`、`appId`、`deviceTag` | 其它请求头（含 `x-b3-traceid`、`x-xray-traceid`、`xy-direction`） |
| `b1`（只进 X-S-Common `x8`/`x9`）、`dslPair`（只进 `x12`） | host、scheme |
| `signVersion`、`platform`、`webBuild`（只进 X-S / X-S-Common 的 JSON） | |
| `webSsk`（只影响 X-S 的 `x6`/`x7`） | |

## 8. 重写注意

1. **先序列化再签名**：把 body 先转成最终字符串，用同一字符串算 `md5`/`fullLen` 和发送，避免 Python/JS 两套序列化的差异。
2. `next_sign_context` 有副作用（`seq` 自增）。重写时若复用上下文发重试请求，`seq` 语义要与浏览器一致：浏览器每次调用签名都自增。
3. `a1` 在签名里以 Cookie 正则提取为准；重写应按 Cookie 名精确取 `a1`，并保证"签名用的 Cookie 串"与"实际发送的 Cookie"中的 `a1` 相同。
4. 冷链（无 `gid`）默认档位是 `0101`/`0201`，但 `_TIER_GATE` 对 `0101` 要求 205 长度，这依赖 a1 恰为 52 字符且 `deviceTag = 'a3'`。
5. `webBuild` 变化会连带改 `signVersion`、UA、`sec-ch-ua`，三者要同步。
6. `x-xray-traceid` 在头模板里生成，`x-b3-traceid` 在其后生成；两者都不影响签名，但重写时保持"先签名、后追踪头"的顺序有助于与上游随机流对照。
7. 所有时间戳都是**毫秒整数**（`now`、`loadts`、`ts`、`dsllt`、`x-t`）；没有秒级。
8. `envConst`/`envFpTail` 是固化材料，不是算出来的；重写应作为可配置常量，并保留按阶段切换的能力。

## 9. 来源索引

| 主题 | 来源 |
|---|---|
| 平台无关 id 函数 | `xhs_utils/xhs_core/params.py:11-31` |
| PC 常量（UA、accept-language、sec-ch-ua） | `xhs_utils/xhs_pc/params.py:13-23` |
| 头序常量 | `xhs_utils/xhs_pc/params.py:25-111` |
| `resolve_mns_tier` | `xhs_utils/xhs_pc/params.py:114-128` |
| x-b3 / base36 / search_id / request_id / session_id | `xhs_utils/xhs_pc/params.py:131-166` |
| `generate_xs` / `generate_xs_xs_common` | `xhs_utils/xhs_pc/params.py:169-234` |
| xray | `xhs_utils/xhs_pc/params.py:236-246` |
| `generate_x_rap_param`（范围外） | `xhs_utils/xhs_pc/params.py:248-281` |
| `get_common_headers` | `xhs_utils/xhs_pc/params.py:283-305` |
| `generate_xy_direction` / `murmur_hash3_32` | `xhs_utils/xhs_pc/params.py:306-359` |
| `get_request_headers_template` | `xhs_utils/xhs_pc/params.py:362-402` |
| `generate_headers` | `xhs_utils/xhs_pc/params.py:500-534` |
| `generate_request_params` / `splice_str` | `xhs_utils/xhs_pc/params.py:536-570` |
| `trans_cookies` | `xhs_utils/cookie_util.py:1-6` |
| `run_signer` | `xhs_utils/xhs_pc/runtime.py:70-161` |
| profileData 门禁 | `xhs_utils/xhs_pc/runtime.py:272-343` |
| 时间/Cookie 工具、`initial_pc_cookies` | `xhs_utils/xhs_pc/state.py:34-105` |
| `MnsStageMaterial` | `xhs_utils/xhs_pc/state.py:108-149` |
| `PcSessionState` | `xhs_utils/xhs_pc/state.py:266-358` |
| `PcDeviceProfile.__post_init__` / 发布常量 | `xhs_utils/xhs_pc/state.py:388-472` |
| `document_cookie` / `update_cookies` | `xhs_utils/xhs_pc/state.py:478-513` |
| `resolve_mns_tier` / `set_mns_stage` | `xhs_utils/xhs_pc/state.py:515-557` |
| `next_sign_context` | `xhs_utils/xhs_pc/state.py:559-607` |
| `current_b1` / `profile_data_options` / `dsl_pair` | `xhs_utils/xhs_pc/state.py:609-689` |
| `B1RuntimeState` | `xhs_utils/xhs_pc/state.py:152-263` |
| 发布常量 | `xhs_utils/xhs_pc/js/reference_profile.json:4-14` |
| `PC_PARAMETER_SOURCES` | `xhs_utils/xhs_pc/auth.py:21-50` |
| `sign_cookie` / `next_sign_context` / `dsl_pair` / `_set_dsl` | `xhs_utils/xhs_pc/auth.py:286-323`、`:386-410`、`:533-539` |
| 业务接口装配 | `apis/xhs_pc_apis.py:54-67`、`:101-185` |
| 登录链装配 | `apis/xhs_pc_login_apis.py:164-224`、`:548-569` |
| `_dsl` 来源 | `xhs_utils/xhs_pc/dsl.py:7-32` |
