# 03 会话状态机与登录态对象

> 上游提交 `7b5a8f3`。下文来源路径均相对于参考仓库根目录（`_ref/Spider_XHS/`），行号以该提交为准。
> 覆盖：`xhs_utils/xhs_core/auth.py`、`xhs_utils/xhs_core/cookies.py`、`xhs_utils/xhs_pc/{state,auth,dsl}.py`、`xhs_utils/xhs_creator/{state,auth,dsl}.py`、`xhs_utils/xhs_auth.py`。
> 登录期的 HTTP 流程见 `04-login-pc.md`、`05-login-creator.md`。签名算法本体（MNS / X-s / X-S-Common / b1 / profileData / websectiga）不在本文范围，本文只规定它们从会话状态取到哪些输入。
> 本文全部内容为静态阅读所得，未执行上游代码。
>
> **相关文档**：签名算法本体见 `02a-sign-core.md`（a1/webId、追踪头、X-s、X-S-Common、b1、profileData、webSsk）、`02b-mns.md`（MNS 三档与输出长度门禁）、`02c-ids-and-params.md`（请求参数装配；其 §3 从“哪些字段进签名”的角度描述了同一批状态对象，与本文事实一致）、`02d-rap.md`（x-rap-param）。本文只规定这些算法从会话状态取到哪些输入、何时刷新。

## 1. 概述

| 层 | 组成 | 职责 |
|---|---|---|
| 共享层 | `XHSAuth` 基类、`XHSPlatformConfig`、`HostCookieStore` | 平台身份与命名 origin；登录来源校验；按主机隔离的 Cookie 存储，决定线上 Cookie 头的字段集合与顺序 |
| PC 平台层 | `PcDeviceProfile`（内含 `PcSessionState`、`B1RuntimeState`、`MnsStageMaterial`）→ `XHSPcAuth` | PC Web 站点（appId `xhs-pc-web`）的设备档案、会话计数、签名上下文、DS 锚点缓存 |
| Creator 平台层 | `CreatorDeviceProfile`（内含 `CreatorSessionState`、`CreatorB1RuntimeState`、`CreatorMnsMaterial`）→ `XHSCreatorAuth` | 创作者平台（appId `ugc`）的同构实现，多一个"安全就绪"标志与 DS 程序 |
| 统一入口 | `XHSUnifiedAuth` | 一次 PC 登录；Creator 视图首次使用时由 PC 会话派生 |

被谁调用：

- `apis/xhs_pc_login_apis.py` 的 `XHSLoginApi` 直接构造 `PcDeviceProfile` 并调用其 `next_sign_context / current_b1 / dsl_pair / update_cookies / update_storage / mark_*`。
- `apis/xhs_creator_login_apis.py` 的 `XHSCreatorLoginApi` 对 `CreatorDeviceProfile` 做同样的事。
- `apis/xhs_pc_apis.py:140-146`（业务请求）、`apis/xhs_live.py:899-903`、`xhs_utils/xhs_pugongying_util.py:83` 通过 `XHSPcAuth.next_sign_context / current_b1 / dsl_pair` 取签名材料。
- `XHSUnifiedAuth` 被 `main.py`、`demo.py` 当作唯一用户入口。

## 2. 共享层

### 2.1 `XHSPlatformConfig`（`xhs_utils/xhs_core/auth.py:14-51`）

不可变（frozen dataclass）对象，字段：`name`、`app_id`、`cookie_domain`、`origins`（角色 → origin 的映射）。

构造时规则（`xhs_utils/xhs_core/auth.py:28-39`）：

1. 每个 origin 去掉尾部所有 `/`，键与值都转成 `str`。
2. 必须含 `web` 与 `api` 两个角色，否则 `ValueError('platform origins must contain web and api roles')`。
3. 每个 origin 的 scheme 必须是 `http` 或 `https` 且 netloc 非空，否则 `ValueError(f'invalid {self.name} origin for {role}: {origin}')`。
4. 结果存为只读映射。

方法：`origin(role='api')` 返回对应 origin，角色不存在时抛 `KeyError`，文案 `f'{self.name} platform has no origin role {role!r}; available: {", ".join(sorted(self.origins))}'`；`host(role)` 返回该 origin 的 netloc。

两个预置实例：

| 角色 | `PC_PLATFORM_CONFIG`（`xhs_utils/xhs_core/auth.py:54-68`） | `CREATOR_PLATFORM_CONFIG`（`xhs_utils/xhs_core/auth.py:71-85`） |
|---|---|---|
| `name` / `app_id` | `pc` / `xhs-pc-web` | `creator` / `ugc` |
| `cookie_domain` | `.xiaohongshu.com` | `.xiaohongshu.com` |
| `web` | `https://www.xiaohongshu.com` | `https://creator.xiaohongshu.com` |
| `api` | `https://edith.xiaohongshu.com` | `https://creator.xiaohongshu.com` |
| `search` | `https://so.xiaohongshu.com` | — |
| `live` | `https://live-room.xiaohongshu.com` | — |
| `login` | `https://www.xiaohongshu.com` | `https://customer.xiaohongshu.com` |
| `security` | `https://as.xiaohongshu.com` | `https://as.xiaohongshu.com` |
| `captcha` | `https://edith.xiaohongshu.com` | `https://edith.xiaohongshu.com` |
| `sem` | `https://pages.xiaohongshu.com` | — |
| `edith` | — | `https://edith.xiaohongshu.com` |
| `upload` | — | `https://ros-upload.xiaohongshu.com` |
| `public_web` | — | `https://www.xiaohongshu.com` |

### 2.2 `XHSAuth` 基类接口（`xhs_utils/xhs_core/auth.py:88-122`）

| 成员 | 类型 | 说明 |
|---|---|---|
| `PLATFORM_CONFIG` | 类变量，默认 `None` | 子类必须覆盖 |
| `platform` | 实例字段，默认 `''` | 由 `_bind_platform` 写成 `config.name` |
| `proxies` | 实例字段，默认 `None` | 传给 HTTP 客户端 |
| `config` | property | `PLATFORM_CONFIG` 为 `None` 时抛 `NotImplementedError(f'{type(self).__name__} must define PLATFORM_CONFIG')` |
| `domains` | property | `config.origins`（只读） |
| `origin(role='api')` | 方法 | 转发 `config.origin` |
| `_bind_platform(login_source)` | 方法 | 见下 |

`_bind_platform`（`xhs_utils/xhs_core/auth.py:114-122`）：把 `platform` 设为 `config.name`；`source = str(login_source or 'cookie')`；`source` 不在 `AUTH_LOGIN_SOURCES = {'cookie','qrcode','phone'}`（`xhs_utils/xhs_core/auth.py:11`）内时抛 `ValueError('login_source must be cookie, qrcode, or phone')`；返回 `source`。注意空串与 `None` 都回落到 `cookie`。

### 2.3 `HostCookieStore` 与 `cookies_for_url` 的语义（`xhs_utils/xhs_core/cookies.py:10-171`）

动机（`xhs_utils/xhs_core/cookies.py:46-50`）：Chrome 不会把 `edith` 签发的 `acw_tc` 发给 `as`、`so`、`customer`。把 Cookie 摊平成一个字典会丢失这条主机边界，从而改变网关看到的 Cookie 键集合与顺序。

**数据模型**

- `_values`：`host → {name → value}`，只存"主机级"Cookie。
- `_order`：`(scope, host, name) → 序号`，记录每个 Cookie **首次**被本存储看到时的全局递增序号；`scope` 取 `'shared'`（共享 Cookie，此时 `host` 为空串）或 `'host'`。
- `_next_order`：下一个序号。
- `HOST_ONLY_COOKIE_NAMES = {'acw_tc'}`（`xhs_utils/xhs_core/cookies.py:10`）。

**解析函数 `parse_cookie_kv`（`xhs_utils/xhs_core/cookies.py:13-31`）**

- 入参是映射：返回 `{str(k): str(v)}`，跳过键或值为 `None` 的项，保持键序。
- 入参是字符串：按 `;` 切分、每段 `strip`、空段跳过；以第一个 `=` 切成键值；键 `strip`；**没有 `=` 的段也会入表，值为空串**（只要键非空）。
- 入参 `None`：返回空字典。

**操作**

| 操作 | 规则 | 来源 |
|---|---|---|
| 构造 `HostCookieStore(host_cookies)` | 遍历 `host_cookies`，主机名归一化为小写（能解析出 hostname 就用 hostname，否则用小写原串），空则跳过；把该主机的 Cookie 解析进 `_values`，并按出现顺序 `remember('host', host, name)` | `xhs_utils/xhs_core/cookies.py:52-63` |
| `from_state(state)` | 先按 `state['values']` 构造；若 `state['order']` 非空，则清空 `_order` 与序号后按列表顺序重放每项 `[scope, host, name]`，无法解包成三项的条目跳过 | `xhs_utils/xhs_core/cookies.py:64-78` |
| `remember(scope, host, name, move)` | `move=True` 时先删掉旧序号；若键不存在则赋予新序号（即"移到末尾"） | `xhs_utils/xhs_core/cookies.py:80-86` |
| `extract_host_only(shared, source_url)` | 从 `shared`（会原地修改）里弹出所有主机级名字（`acw_tc`），存入 `source_url` 主机名对应的 `_values`；其余名字 `remember('shared','',name)`。`source_url` 解析不出主机时，被弹出的 Cookie 直接丢弃 | `xhs_utils/xhs_core/cookies.py:115-131` |
| `merge_response(shared, response, append_shared=())` | 见下 | `xhs_utils/xhs_core/cookies.py:147-171` |
| `cookies_for_url(url, shared)` | 见下 | `xhs_utils/xhs_core/cookies.py:133-145` |
| `snapshot()` | `_values` 的拷贝 | `xhs_utils/xhs_core/cookies.py:92-96` |
| `export_state()` | `{'values': snapshot, 'order': [[scope, host, name], ...按序号排序]}` | `xhs_utils/xhs_core/cookies.py:98-103` |

`merge_response` 规则：

1. `host` = 响应最终 URL（`response.url`）的小写主机名。
2. 先对 `shared` 现有全部名字 `remember('shared','',name)`。
3. 逐个处理响应携带的 Cookie（`response.cookies`）：
   - 名字是 `acw_tc`：写入 `_values[host][name]`（`host` 为空则丢弃），`remember('host', host, name)`，不进入 `shared`。
   - 名字在 `append_shared` 里且已存在于 `shared`：从 `shared` 删除后重新插入（字典里移到末尾），并以 `move=True` 重新 `remember`（序号也移到末尾）。
   - 其他：`remember('shared','',name)`（已存在则序号不变），`shared[name] = value`。

`cookies_for_url(url, shared)` 规则：

1. `shared` 解析为有序映射（传入字典则保持字典顺序）。
2. 对其中每个名字 `remember('shared','',name)`。
3. 取 URL 小写主机名对应的 `_values[host]`，其中每个名字 `remember('host', host, name)`。
4. 把两类条目合成列表，**按序号稳定排序**，输出 `{name: value}`（保持该顺序）。

因此线上 Cookie 头（由 `xhs_utils/xhs_core/http.py:21-27` 拼成 `k=v; k=v`）的字段顺序 = 两类 Cookie 按首次出现顺序的归并，与传入字典的顺序无关；唯一会改变顺序的事件是 `append_shared` 触发的"移到末尾"。

**两个 `XHSPcAuth.cookies_for_url(url, cookies=None)`**（`xhs_utils/xhs_pc/auth.py:297-301`，Creator 同形 `xhs_utils/xhs_creator/auth.py:183-187`）：`cookies` 省略时用 `profile.cookie_map` 作为共享集，否则用传入值；其余完全按上面的规则。

⚠️ 未确认：`response.cookies` 与 `response.url` 的具体语义委托给 `curl_cffi==0.15.0`（`requirements.txt`），本机未安装该库，无法核对以下细节——同名多Domain/多Path 的 `Set-Cookie` 如何去重、无 `=` 的 `Set-Cookie` 如何命名、过期/Secure 属性是否参与、`response.url` 在重定向后是否为最终 URL。重写时应实现标准 Cookie Jar（domain/path/secure 规则）并在这一层做对拍。

### 2.4 共享 HTTP 传输（仅列出影响会话的常量，`xhs_utils/xhs_core/http.py:16-18,109-168`）

- `DEFAULT_IMPERSONATE='chrome146'`、`DEFAULT_ACCEPT_ENCODING='gzip, deflate, br, zstd'`、`DEFAULT_HTTP_VERSION='v2tls'`。
- 会话参数：`default_headers=False`、`discard_cookies=True`（不从响应自动积累 Cookie，全部由 `HostCookieStore` 显式管理）。
- 所有请求头名小写化；键为 `authority` 的头被丢弃（由 libcurl 从 URL 推导）。
- 未显式给 `cookie` 时由 `cookies` 参数拼出；未给 `accept-encoding` 时补默认值。
- 空 POST（无 json、无 multipart、body 为空且未给 content-type）时写入 `content-type: None` 以抑制 libcurl 自动合成的表单类型。登录链中所有 POST 都带 body，不触发。
- `ordered_wire_headers`（`xhs_utils/xhs_core/http.py:34-83`）：按给定顺序模板重排请求头；模板里出现但请求头缺失的头（且不在 `optional` 里）或（`strict=True` 时）多出的头，都抛 `RuntimeError('wire header contract drifted: ' f'missing={missing}, unexpected={unexpected}')`。

⚠️ 未确认：`xhs_utils/xhs_creator/http.py:10-13` 的注释提到 `curl_cffi 0.16.2`，而 `requirements.txt` 固定 `0.15.0`；`chrome146`、`chrome150` 与 `v2tls` 在 0.15.0 中是否可用未核对。值为空串的头（如 `authorization: ''`、`x-login-mode: ''`）是否以空值形式上线，取决于 curl_cffi/libcurl 的处理，未核对。

## 3. PC 侧

### 3.1 常量（`xhs_utils/xhs_pc/state.py:20-31`，数据文件 `xhs_utils/xhs_pc/js/reference_profile.json`）

| 常量 | 值 | 含义 |
|---|---|---|
| `DS_REFRESH_INTERVAL_MS` | `15 * 60 * 1000` = 900000 | `dsllt` 的推进阈值 |
| `TIGA_REFRESH_INTERVAL_MS` | `5 * 60 * 1000` = 300000 | websectiga 是否"该刷新"的判定阈值 |

`REFERENCE_PROFILE['release']` 默认值（`xhs_utils/xhs_pc/state.py:370`）：

| 键 | 值 |
|---|---|
| `appId` | `xhs-pc-web` |
| `platform` | `Windows` |
| `signVersion` | `4.4.3` |
| `b1SdkVersion` | `3.5.6`（Python 侧未读取） |
| `webProfileSdkVersion` | `4.4.3` |
| `webBuild` | `6.57.6` |
| `userAgent` | `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36` |
| `secChUa` | `"Google Chrome";v="155", "Chromium";v="155", "Not(A:Brand";v="24"` |

`mnsStages`（三个档位的默认环境材料；`xhs_utils/xhs_pc/state.py:138-149`）：

| 名称 | `tier` | `envConst` | `envFpTailHex`（14 字节） |
|---|---|---|---|
| `security` | `0201` | 1315 | `f8536767c9b581635e0744fa8415` |
| `coldContent` | `0101` | 1327 | `f9536767c9b581635e0744fa8415` |
| `steadyContent` | `0301` | 1352 | `f9416767c9b581635e0744fa8415` |

`loginMnsProfiles`（登录链专用材料，按名字取用；`xhs_utils/xhs_pc/state.py:569-587`）：

| 名字 | `tier` | `envConst` | `envFpTailHex` |
|---|---|---|---|
| `security_initial` | `0201` | 1322 | `f8536767c9b581635e0744fa8415` |
| `security_callback` | `0101` | 1332 | `f9526767c9b581635e0744fa8415` |
| `activate` | `0101` | 1335 | `f9526767c9b581635e0744fa8415` |
| `qrcode_create` | `0301` | 1350 | `f9416767c9b581635e0744fa8415` |
| `qrcode_poll` | `0301` | 1351 | `f9416767c9b581635e0744fa8415` |
| `webprofile` | `0301` | 1358 | `f9416767c9b581635e0744fa8415` |

`MnsStageMaterial`（`xhs_utils/xhs_pc/state.py:118-135`）：`tier`、`env_const`、`env_fp_tail`（14 个 0-255 整数的元组）、`evidence`（默认空串）。`from_mapping` 取 `envFpTailHex`（十六进制串）或 `envFpTail`（整数序列），两者都缺时 `ValueError('MNS stage requires envFpTailHex or envFpTail')`；长度不是 14 时 `ValueError(f'MNS envFpTail 必须为 14 bytes，当前 {len(raw)}')`（`xhs_utils/xhs_pc/state.py:108-115`）。

### 3.2 `B1RuntimeState`（`xhs_utils/xhs_pc/state.py:152-263`）

生成 b1 的全部显式输入。无默认值的四个字段：`frame_count:int`、`x39_value:int`、`x50_value:str`、`sec_canvas:str`。其余：

| 字段 | 默认 | 含义 |
|---|---|---|
| `generated_at_offset_ms` | `None` | 非 `None` 时 b1 的 `now` = `loadts + 该偏移` |
| `selected_global_names` | `[]` | 注入 `x82` 的全局名列表 |
| `time_origin_ms` | `0.0` | 注入遥测 `x84` 的时间原点 |
| `telemetry_profile` | `'active'` | 遥测档名 |
| `telemetry_template` | `''` | 非空时替换 `x84` 模板中的 `__TIME_ORIGIN__` |
| `mouse` / `keyboard` / `page` / `state` / `features` | `{}` | 遥测分段 |
| `overrides` | `{}` | 直接覆盖 b1 字段 |

`reference(started_at=None, profile_name='')`（`xhs_utils/xhs_pc/state.py:172-214`）：以 `REFERENCE_PROFILE['b1Reference']` 为底，`profile_name` 非空时用 `REFERENCE_PROFILE['b1Profiles'][profile_name]` 覆盖（未知名字抛 `ValueError(f'unknown PC b1 profile {profile_name!r}; available: {available}')`）；`time_origin_ms = float(started_at 或 now_ms()) + (timeOriginOffsetMs 或 0)`；若底表里有 `x37`/`x38`/`x82`，以字符串形式并入 `overrides`。

`b1Reference` 常量：`frameCount=2`、`x39=22`、`x50="131,88,103"`、`secCanvas="__SEC_CAV__1-1-1-1-1|"`、`timeOriginOffsetMs=-2618.8`、`telemetryProfile="active"`、`mouse={"me":1,"mm":15}`、`keyboard={}`、`page={"ulr":0,"ps":1,"f":1}`、`state={"h":0,"f":1,"kr":0}`、`features={"ae":2.5540932739850417,"ak":4.927237887556826,"cdr":0.15566784512304102,"bf":{"ar":1.463768115942029,"fr":3.19351939237125},"fi":732.2000000476837}`、`selectedGlobalNames` 共 14 项：`_BHjFmfUMEtxhI`、`_AUuXfEG27Xa3x`、`__XHS_AGENT_V2`、`__xhsPendingNotePoint25300ReportMap`、`__xhsReportedNotePoint25300RecordMap`、`anti_hp_sign_config`、`__rap_app_id__`、`__rap_report__`、`__rap_last_sign_cost__`、`__rap_last_transform_cost__`、`__rap_hijack_installed__`、`__ed1a7dddf7c818e4bd`、`__hp_xhs_search_input_state__`、`__h`。

`b1Profiles['login']` 常量（覆盖在上面各项之上；未列出的键沿用 `b1Reference`）：`frameCount=2`、`x39="2"`（字符串，构造时 `int()`）、`x50=""`、`generatedAtOffsetMs=1839`、`secCanvas="__SEC_CAV__1-1-1-1-1|"`、`timeOriginOffsetMs=-2618.8`、`telemetryProfile="login"`、`x37="0|0|0|0|0|0|0|0|0|1|0|0|1|0|0|0|0|1|1|0|0|0|0|0"`、`x38="0|0|1|0|1|0|0|0|0|0|1|0|1|0|1|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0"`、`x82="1|_BHjFmfUMEtxhI|_AUuXfEG27Xa3x|__XHS_AGENT_V2|__xhsPendingNotePoint25300ReportMap|__xhsReportedNotePoint25300RecordMap|anti_hp_sign_config|__rap_app_id__|__rap_report__|__rap_last_sign_cost__|__rap_last_transform_cost__|__rap_hijack_installed__|__ed1a7dddf7c818e4bd|__hp_xhs_search_input_state__|__h"`、`telemetryTemplate="{mt:{to:__TIME_ORIGIN__},m:{me:1,mm:15},k:{},p:{ulr:0,ps:1,f:1},st:{h:0,f:1,kr:0},ft:{ae:1.9877733714879842,ak:6.691071021630506,cdr:null,bf:{ar:2.742857142857143,fr:1.8627068671086042},fi:200358.19999980927}}"`。

> 上述常量由只读解析 `xhs_utils/xhs_pc/js/reference_profile.json` 得到（键 `b1Reference`、`b1Profiles.login`），不是手抄。落地前请以该文件为最终依据再核对一遍。模板中只有 `__TIME_ORIGIN__` 一个占位符。

`to_b1_options(timestamp_ms)`（`xhs_utils/xhs_pc/state.py:216-239`）返回：

| 键 | 取值 |
|---|---|
| `now` | `int(timestamp_ms)` |
| `x39` / `x50` / `secCanvas` | 对应字段转整数/字符串 |
| `windowKeys` | `selected_global_names` 的拷贝 |
| `telemetry` | `{profile, timeOrigin, mouse, keyboard, page, state, features}` 的拷贝 |
| `overrides` | `overrides` 拷贝 + `x36 = str(frame_count)`；`telemetry_template` 非空时再加 `x84 = 模板.replace('__TIME_ORIGIN__', str(time_origin_ms))` |

`update_window_state(...)`（`xhs_utils/xhs_pc/state.py:241-263`）：按关键字参数逐个覆盖，`x39_value` 未给但 `global_count` 给了时用后者（兼容旧名）。

### 3.3 `PcSessionState`（`xhs_utils/xhs_pc/state.py:266-358`）

| 字段 | 类型/默认 | 含义 | 推进规则 |
|---|---|---|---|
| `loadts` | int，必填 | 页面加载时刻（毫秒） | 只在 `update_cookies` 收到非空 `loadts` 时改写 |
| `dsllt` | int，必填 | DS 锚点时间戳（`X-S-Common.x12` 的前半） | `ensure_dsllt`：`force` 或 `ts - dsllt >= 900000` 时置为 `ts`；另有 4 处直接赋值，见 3.9 |
| `ets` | int，必填 | Cookie `ets` | 只在 `update_cookies` 收到非空 `ets` 时改写 |
| `mns_seq` | int，0 | MNS 请求序号 | `next_seq()` 先加 1 再返回，首个值是 1 |
| `fingerprint_ready` | bool，False | 指纹是否就绪，决定自动档位 | 见 3.8 |
| `last_tiga_update_time` | int，0 | 最近一次 websectiga 更新时刻 | `mark_tiga_updated(ts=None)` 置为 `ts` 或当前毫秒 |
| `profile_count` | int，0 | webprofile 成功上报次数（快照键 `p1`） | `mark_profile_reported()` 加 1 |
| `sign_count` | int，0 | 签名次数（快照键 `sc`） | `next_sign_count()` 加 1，但仓库内**没有任何调用方**（已 grep 确认），运行期恒为初值 |
| `tab_device_id` | str，`''` | 标签页设备 ID | `ensure_tab_device_id()` 为空时生成 UUIDv4 |
| `rwp_fingerprint` | str，`''` | RWP 指纹 | `ensure_rwp_fingerprint(ts=None)` 为空时置为 `str(ts 或当前毫秒)` |
| `rwp_login_token` | dict，`{}` | RWP 登录令牌 | `set_rwp_login_token` 整体替换；`current_rwp_login_token(user_id, ts)` 在为空、`uid` 不等于 `user_id`、或 `expiredAt <= ts` 时清空并返回 `None` |
| `unread_state` | dict，`{}` | Cookie `unread` 解析出的对象 | 随 `update_cookies` 更新 |

`needs_tiga_refresh(ts)`：`last_tiga_update_time` 为 0，或 `ts - last_tiga_update_time >= 300000` 时为真。⚠️ 已确认：该判定在仓库内没有调用方，不存在自动重取 websectiga 的路径，5 分钟阈值目前只是可查询状态。

`snapshot()`（`xhs_utils/xhs_pc/state.py:344-358`）键序：`loadts`、`dsllt`、`ets`、`mnsSeq`、`fingerprintReady`、`lastTigaUpdateTime`、`p1`、`sc`、`XHS_TAB_DEVICE_ID`、`XHS_RWP_FINGERPRINT`、`RWP_LOGIN_TOKEN`、`unread`。其中两个 `XHS_*` 键取值时会顺带执行 `ensure_*`（可能生成 UUID / 时间戳）。

### 3.4 `PcDeviceProfile`（`xhs_utils/xhs_pc/state.py:361-781`）

**字段**

| 字段 | 默认 | 含义 |
|---|---|---|
| `cookies` | `''` | 初始 Cookie（字符串或映射）。构造时解析进 `_cookie_map`；此后只在 `update_cookies` 里回写成完整 Cookie 头串 |
| `local_storage` | `{}` | 浏览器 localStorage 的字符串映射。用于恢复 `dsllt`、`last_tiga_update_time`、`p1`、`sc`、`RWP_LOGIN_TOKEN`；另承载签名用的 `webSsk` |
| `session_storage` | `{}` | sessionStorage：`XHS_TAB_DEVICE_ID`、`XHS_RWP_FINGERPRINT` |
| `fixed_b1` | `''` | 非空时 `current_b1` 直接返回它 |
| `web_build` | `''` | 为空时取 Cookie `webBuild`，再退到 `release['webBuild']` |
| `release` | 模板浅拷贝 | 发布元数据，按 `web_build` 调整，见 3.5 |
| `b1_state` | `None` | 未指定时用 `B1RuntimeState.reference(started_at=loadts)` |
| `session` | `None` | 未指定时按 Cookie/storage 新建 |
| `mns_stages` | 三档默认材料 | `set_mns_stage` 可逐档覆盖 |
| `rap_fingerprint_hex` | `''` | `x-rap-param` 用的指纹十六进制串 |
| `web_profile_fields` | `{}` | webprofile `x1..x84` 字段覆盖，交给 profile.js 叠加在模板上 |
| `web_profile_i12_seed` | `None` | 构造时校验 `0 <= 值 <= 255`，否则 `ValueError('web_profile_i12_seed must be in [0, 255]')` |
| `web_profile_fi` | `None` | 构造时校验 `>= 0`，否则 `ValueError('web_profile_fi must be >= 0')` |
| `source` | `'reference'` | 来源标签：`auth:cookie` / `auth:qrcode` / `auth:phone` / `pc-login` |
| `browser_exact_inputs` | `False` | 仅声明，仓库内无任何读取 |
| `_cookie_map` / `_named_b1_states` / `_named_b1_values` | 内部 | Cookie 有序映射、具名 b1 状态缓存、具名 b1 值缓存 |

**构造流程 `__post_init__`（`xhs_utils/xhs_pc/state.py:388-445`，严格按序）**

1. `_cookie_map = parse_cookie_kv(cookies)`。注意这里用的是 PC 自己的解析器（`xhs_utils/xhs_pc/state.py:90-101`）：映射直接转字符串字典；字符串按 `;` 切分，**没有 `=` 的段被丢弃**（与 2.3 的共享解析器不同）。
2. `web_profile_fields` 转普通字典；校验并转整数 `web_profile_i12_seed`、`web_profile_fi`。
3. `started = int(cookie['loadts'] 或 now_ms())`。Cookie `loadts` 不是整数字符串时抛 `ValueError`（未捕获）。
4. `session` 为 `None` 时新建 `PcSessionState`（`xhs_utils/xhs_pc/state.py:409-428`）：
   - `loadts = started`；`dsllt = int(local['dsllt'] 或 started)`；`ets = int(cookie['ets'] 或 normalize_ets_timestamp(started))`；
   - `fingerprint_ready = bool(cookie['gid'])`；
   - `last_tiga_update_time = int(local['last_tiga_update_time'] 或 0)`；`profile_count = int(local['p1'] 或 0)`；`sign_count = int(local['sc'] 或 0)`；
   - `tab_device_id = str(tab['XHS_TAB_DEVICE_ID'] 或 '')`；`rwp_fingerprint = str(tab['XHS_RWP_FINGERPRINT'] 或 '')`；
   - `rwp_login_token = _json_object(local['RWP_LOGIN_TOKEN'] 或 {})`（接受映射或 URL 解码后的 JSON 文本，解析失败得 `{}`）；
   - `unread_state = _json_object(cookie['unread'] 或 {})`。
5. `ensure_tab_device_id()`、`ensure_rwp_fingerprint(started)`。
6. 把 `local_storage`、`session_storage` 替换为普通字典并 `_sync_storage_maps()`。
7. `b1_state` 为 `None` 时建 `B1RuntimeState.reference(started_at=started)`。
8. `web_build` 为空时取 Cookie `webBuild`，再退到 `release['webBuild']`。
9. `_sync_release_for_web_build()`。

`normalize_ets_timestamp(ts)`（`xhs_utils/xhs_pc/state.py:38-41`）：末位为 1 的毫秒值加 1，其余不变。

### 3.5 发布元数据随 `web_build` 调整（`xhs_utils/xhs_pc/state.py:447-472`）

| `web_build` | `signVersion` | `webProfileSdkVersion` | `userAgent` | `secChUa` |
|---|---|---|---|---|
| `6.47.2` 或 `6.57.6` | `4.4.3` | `4.4.3` | Chrome/155（同默认） | 同默认 |
| `6.32.2` | `4.3.7` | `4.3.7` | `...Chrome/150.0.0.0 Safari/537.36` | `"Not;A=Brand";v="8", "Chromium";v="150", "Google Chrome";v="150"` |
| 其他 | 不变 | 不变 | 不变 | 不变 |

`update_cookies` 收到非空 `webBuild` 时会重跑此同步。

### 3.6 Cookie 视图与更新

`cookie_map`（`xhs_utils/xhs_pc/state.py:474-476`）：`_cookie_map` 的拷贝。

`document_cookie`（`xhs_utils/xhs_pc/state.py:478-494`）：从 `_cookie_map` 中剔除 `acw_tc`、`web_session`、`secure_session`、`id_token`、`customer-sso-sid`、`access-token-creator.xiaohongshu.com`、`galaxy_creator_session_id` 后按原顺序拼成 Cookie 头串。这是传给签名器的 `cookie` 输入（签名器只用正则从中取 `a1`，`xhs_utils/xhs_core/js/sign.js:115`）。

`update_cookies(cookies)`（`xhs_utils/xhs_pc/state.py:496-513`），按序：

1. 解析入参为 `updates`；记下旧 `websectiga`。
2. 合并进 `_cookie_map`（只增改，不删除；已有键保持原位置）。
3. `updates['webBuild']` 非空 → 改写 `web_build` 并同步发布元数据。
4. `updates['loadts']` 非空 → `session.loadts = int(...)`。
5. `updates['ets']` 非空 → `session.ets = int(...)`。
6. `updates['unread']` 非空 → `session.unread_state` 重新解析。
7. `updates['websectiga']` 非空且与旧值不同 → `session.mark_tiga_updated()`（取当前毫秒）。
8. `updates['gid']` 非空 → `session.fingerprint_ready = True`。

### 3.7 `next_sign_context`（`xhs_utils/xhs_pc/state.py:559-607`）

签名：`next_sign_context(api, *, tier=None, mns_profile=None, timestamp_ms=None, version=None) -> dict`。副作用：`mns_seq` 加 1。每次调用都重新生成（无缓存）。

步骤：

1. `resolved = resolve_mns_tier(api, tier)`（见 3.8）。
2. 选材料：`mns_profile` 非空 → 取 `REFERENCE_PROFILE['loginMnsProfiles'][mns_profile]`，不存在时 `ValueError(f'unknown PC MNS profile {mns_profile!r}; available: {available}')`；其 `tier` 与 `resolved` 不同时 `ValueError(f'PC MNS profile {mns_profile!r} tier mismatch: ' f'{material.tier} != {resolved}')`。`mns_profile` 为空 → 取 `mns_stages[_STAGE_NAME_BY_TIER[resolved]]`（`xhs_utils/xhs_pc/state.py:145-149`：`0201→security`、`0101→coldContent`、`0301→steadyContent`）。
3. `timestamp = int(timestamp_ms 或 now_ms())`。
4. 返回字典，**键序固定如下**：

| 键 | 取值 | 去向 |
|---|---|---|
| `tier` | `resolved` | 签名器 `tier`（决定前缀与长度门禁） |
| `now` | `timestamp` | 签名器 MNS 的 `ts` 与 DS 程序输入 |
| `version` | `int(version)`，未给则 `secrets.randbits(32)` | 签名器 `version` |
| `loadts` | `session.loadts` | 签名器 `loadts` |
| `seq` | `session.next_seq()` | 签名器 `seq` |
| `envConst` | 材料 `env_const` | 签名器 |
| `envFpTail` | 材料 14 字节的列表 | 签名器 |
| `webBuild` | `web_build` | 签名器与 `X-S-Common.x4` |
| `signVersion` | `release['signVersion']` | `X-S-Common.x1`、`X-s` 的 `x0` |
| `appId` | `release['appId']` | `X-S-Common.x3`、`X-s` 的 `x1` |
| `platform` | `release['platform']` | `X-S-Common.x2`、`X-s` 的 `x2` |
| `userAgent` | `release['userAgent']` | 请求头 `user-agent`（不进签名器） |
| `secChUa` | `release['secChUa']` | 请求头 `sec-ch-ua`（不进签名器） |
| `webSsk` | 仅当 `local_storage['webSsk']` 为真时存在，值为其原文 | 签名器；存在时 `X-s` 追加 `x6`/`x7` |

签名器适配层实际转交的键见 `xhs_utils/xhs_pc/runtime.py:103-108`：`now`、`version`、`loadts`、`seq`、`envConst`、`envFpTail`、`webBuild`、`signVersion`、`appId`、`platform`、`deviceTag`（PC 上下文没有此键）、`webSsk`。`X-t` 不由上下文提供，而是签名器在算完 MNS 后再次采样当前毫秒（`xhs_utils/xhs_core/js/sign.js:191`）。

`XHSPcAuth.next_sign_context(api, tier=None, mns_profile=None, timestamp_ms=None)`（`xhs_utils/xhs_pc/auth.py:309-323`）转发上面的调用（不暴露 `version`），随后把 profile 的 storage 快照回写到自身字段。

### 3.8 tier 决策树（PC）

`resolve_mns_tier(api, explicit_tier=None)`（`xhs_utils/xhs_pc/state.py:515-526`）：

```text
explicit_tier 为真?
├─ 是 → tier = str(explicit_tier)
│       ├─ tier ∈ {"0101","0201","0301"} → 返回 tier
│       └─ 否则 → ValueError(f'unsupported mns tier: {tier}')
└─ 否 → session.fingerprint_ready?
        ├─ 是 → "0301"
        └─ 否 → api 字符串含 "/api/sec/v1/" 或 "/api/redcaptcha/" 或 "sem_sdk"?
                ├─ 是 → "0201"
                └─ 否 → "0101"
```

匹配是对传入 `api` 的朴素子串匹配（`api` 可以带查询串）。业务层（`apis/xhs_pc_apis.py:134`）默认不传 `tier`，因此登录后的全部业务请求都走 `fingerprint_ready` 分支。

材料选择树：

```text
mns_profile 为真?
├─ 是 → loginMnsProfiles[mns_profile]            （登录链各步骤显式指定）
│        ├─ 不存在 → ValueError(unknown PC MNS profile ...)
│        └─ tier 不等于已解析档位 → ValueError(PC MNS profile ... tier mismatch ...)
└─ 否 → mns_stages[security|coldContent|steadyContent]   （可被 set_mns_stage 覆盖）
```

`set_mns_stage(tier, *, env_const, env_fp_tail, evidence='runtime override')`（`xhs_utils/xhs_pc/state.py:528-550`）只替换三档默认材料，不影响 `loginMnsProfiles`。档位不在 `{0201,0101,0301}` 时 `ValueError(f'unsupported mns tier: {tier}')`。

**`fingerprint_ready` 的全部置位条件**

| # | 条件 | 来源 |
|---|---|---|
| 1 | 构造 profile 时 Cookie 里有（真值的）`gid` | `xhs_utils/xhs_pc/state.py:408-416` |
| 2 | `update_cookies` 的入参里有非空 `gid` | `xhs_utils/xhs_pc/state.py:512-513` |
| 3 | `mark_profile_reported()`：webprofile 上报成功后调用，同时 `profile_count` 加 1 | `xhs_utils/xhs_pc/state.py:308-311`、`apis/xhs_pc_login_apis.py:515` |
| 4 | `mark_fingerprint_ready(True)`：`_activate` 成功后无条件调用 | `xhs_utils/xhs_pc/state.py:691-693`、`apis/xhs_pc_login_apis.py:468` |

复位只有显式 `mark_fingerprint_ready(False)`，仓库内无调用方。`xhs_utils/xhs_pc/state.py:405-407` 的注释称"成功的 webprofile 上报是进入稳态档位的唯一迁移"，但 `_activate` 成功就已经置位，注释与实现不一致，**以实现为准**。

### 3.9 刷新规则与时间阈值（PC）

| 字段 | 初值来源 | 推进事件 | 阈值 |
|---|---|---|---|
| `loadts` | Cookie `loadts`，否则构造时毫秒 | `update_cookies` 收到非空 `loadts` | — |
| `ets` | Cookie `ets`，否则 `normalize_ets_timestamp(started)` | `update_cookies` 收到非空 `ets` | — |
| `dsllt` | `local['dsllt']`，否则 `started` | ① `ensure_dsllt`（`dsl_pair` 内调用）；② `XHSPcAuth.refresh_dsl()` 置为当前毫秒；③ `_set_dsl` 收到 `"dsllt;dsl"` 旧格式且前缀全数字；④ 登录链 seccallback 成功后置为 `last_tiga_update_time` 同一毫秒（`apis/xhs_pc_login_apis.py:415-416`）；⑤ `update_storage` 收到非空 `dsllt` | 900000 ms |
| `mns_seq` | 0 | 每次 `next_sign_context` 加 1 | — |
| `last_tiga_update_time` | `local['last_tiga_update_time']`，否则 0 | ① seccallback 成功；② `update_cookies` 发现 `websectiga` 变化；③ `update_storage` 收到非空值 | 300000 ms（仅判定，无调用方） |
| `profile_count` | `local['p1']`，否则 0 | webprofile 上报成功加 1 | — |
| `sign_count` | `local['sc']`，否则 0 | 无（`next_sign_count` 无调用方） | — |
| `_dsl` | 进程级缓存（见 3.10） | 首次用到时取；缓存满 300 秒后下次取值时重取；`refresh_dsl()` 强制重取 | 300 s |
| `webBuild` | Cookie `webBuild` 或 `6.57.6` | `update_cookies` 收到非空 `webBuild` | — |
| `webSsk` | `local_storage['webSsk']` | `_activate` 成功写入；见 `04-login-pc.md` 的二维码分支说明 | — |

`ensure_dsllt(ts, force=False)`（`xhs_utils/xhs_pc/state.py:289-293`）：`force` 或 `ts - dsllt >= 900000` 时 `dsllt = ts`；返回 `dsllt`。

`dsl_pair(dsl, *, timestamp_ms=None, refreshed=False)`（`xhs_utils/xhs_pc/state.py:678-689`）：`dsl` 为空抛 `ValueError('_dsl 为空')`；`dsllt = ensure_dsllt(ts, force=refreshed)`；返回 `"{dsllt};{dsl}"`。

### 3.10 PC 的 DS 锚点缓存（`xhs_utils/xhs_pc/dsl.py:50-186`）

- URL：`https://as.xiaohongshu.com/api/sec/v1/ds?appId=xhs-pc-web`（`xhs_utils/xhs_pc/dsl.py:51`）。
- 请求：GET，超时 8 秒，请求头 `User-Agent` 为 Chrome/155 默认串、`Referer: https://www.xiaohongshu.com/`、`Accept: */*`（`xhs_utils/xhs_pc/dsl.py:123-129`）。未提供 HTTP 客户端时临时新建一个 `PcHttpClient` 并在结束后关闭。
- 解析：正则 `function\s+getdss\s*\(\s*\)\s*\{\s*return\s+'(\d+)'` 取第一处匹配的数字串作为 `_dsl`；无匹配抛 `ValueError('ds 响应未匹配 getdss() 模式')`。
- 缓存：**模块级单例**（`xhs_utils/xhs_pc/dsl.py:162`），进程内所有 `XHSPcAuth` 共享一份；命中条件是"有值且距上次成功取值不足 300 秒"（`xhs_utils/xhs_pc/dsl.py:92-94`）。过期判定用的是取值**之前**采样的时间。
- 并发：取锁后双重检查；`_fetched_at` 写的是进锁后、发请求前的时间。
- 失败降级：取值异常且已有旧值时返回旧值；没有旧值抛 `RuntimeError(f'ds 接口首次 fetch 失败：{e}')`。
- `DSN_STATIC = 'a3'`（`xhs_utils/xhs_pc/dsl.py:186`）：签名器在上下文没有 `deviceTag` 时使用的默认设备标签（`xhs_utils/xhs_core/js/sign.js:137`），PC 上下文从不携带 `deviceTag`。

### 3.11 `current_b1`（PC，`xhs_utils/xhs_pc/state.py:609-638`）

签名：`current_b1(timestamp_ms=None, profile_name=None) -> str`。

```text
fixed_b1 非空? ── 是 → 恒返回 fixed_b1（不生成）
└─ 否 → profile_name 非空?
        ├─ 是 → 查 _named_b1_values[name]
        │       ├─ 命中 → 返回（永不过期、永不重算）
        │       └─ 未命中 → 取 _named_b1_states[name]，没有则用
        │                  B1RuntimeState.reference(started_at=session.loadts, profile_name=name) 新建并缓存
        │                  ts = int(session.loadts + generated_at_offset_ms)（偏移为 None 时用传入 timestamp_ms）
        │                  value = generate_b1(state.to_b1_options(ts))；写入 _named_b1_values[name]；返回
        └─ 否 → generate_b1(b1_state.to_b1_options(int(timestamp_ms 或 now_ms())))
                —— 每次调用都重新生成，无任何缓存
```

`XHSPcAuth.current_b1(timestamp_ms=None)`（`xhs_utils/xhs_pc/auth.py:306-307`）不传 `profile_name`，因此**登录后的每个业务请求都重新生成一枚 b1**（`apis/xhs_pc_apis.py:141`、`apis/xhs_live.py:900`），而登录链使用按名缓存的 `login` 档（见 `04-login-pc.md`）。

`generate_b1` 的输出门禁（`xhs_utils/xhs_pc/runtime.py:39-67`）：子进程超时 10 秒；返回码非 0 抛 `RuntimeError(f'b1 runtime failed: {(proc.stderr or proc.stdout).strip()}')`；取 stdout JSON 的 `b1` 字段；长度 `< 500` 或不是 4 的倍数抛 `RuntimeError(f'b1 length invalid: {len(value)}')`。

### 3.12 storage 回写与快照

`_sync_storage_maps()`（`xhs_utils/xhs_pc/state.py:709-731`）把下列值以**字符串**写回 `local_storage`：`dsllt`、`last_tiga_update_time`、`p1`、`sc`；`rwp_login_token` 非空时写 `RWP_LOGIN_TOKEN` 为紧凑 JSON（分隔符 `(',', ':')`，非 ASCII 原样），否则若该键已存在则写空串。再向 `session_storage` 写 `XHS_TAB_DEVICE_ID`、`XHS_RWP_FINGERPRINT`（取值时可能顺带生成）。

`update_storage(local_storage=None, session_storage=None)`（`xhs_utils/xhs_pc/state.py:738-773`）：非 `None` 的一侧与现有 storage 合并（后者覆盖前者）。随后**只看本次传入的键**：`dsllt`、`last_tiga_update_time` 非空 → 写会话；`p1`、`sc` 键存在（即使为空串）→ `int(...)`（非数字会抛错）；`RWP_LOGIN_TOKEN` 键存在 → 重新解析令牌；`XHS_TAB_DEVICE_ID`、`XHS_RWP_FINGERPRINT` 非空 → 写会话。最后回写。

`browser_storage_snapshot()`（`xhs_utils/xhs_pc/state.py:733-736`）：先回写再返回两个字典的拷贝。

`state_snapshot()`（`xhs_utils/xhs_pc/state.py:775-781`）：`session.snapshot()` 加 `webBuild`（`web_build`）、`xsecappid`（`release['appId']`）。

### 3.13 `XHSPcAuth`（`xhs_utils/xhs_pc/auth.py:56-541`）

**构造守卫**：`__post_init__` 首先校验私有令牌，不匹配抛 `TypeError('XHSPcAuth cannot be constructed directly; use XHSPcAuth.from_cookie(), from_qrcode_login(), or from_phone_login()')`（`xhs_utils/xhs_pc/auth.py:193-199`）。

**字段**（`xhs_utils/xhs_pc/auth.py:166-191`）：`platform='pc'`、`login_source='cookie'`、`cookies=''`、`b1=''`、`dsl=''`、`user_id=''`、`local_storage={}`、`session_storage={}`、`b1_state=None`、`web_build=''`、`mns_env={}`、`rap_fingerprint_hex=''`、`web_profile_fields={}`、`web_profile_i12_seed=None`、`web_profile_fi=None`、`host_cookies={}`、`host_cookie_state={}`、`cookie_source_url=''`、`profile=None`、`http_client=None`，以及内部 `_cookie_store`、`_user_id_ready`。

**`__post_init__` 步骤**（`xhs_utils/xhs_pc/auth.py:193-262`，严格按序）

1. `login_source = _bind_platform(login_source)`。
2. `http_client` 为 `None` 时新建 `PcHttpClient(proxies=proxies)`（`chrome146` / `v2tls`，`xhs_utils/xhs_pc/http.py:10-29`）。
3. `cookie_map = parse_cookie_kv(cookies)`（PC 解析器）。
4. Cookie 存储：`host_cookie_state` 为真值 → `HostCookieStore.from_state(...)`，否则 `HostCookieStore(host_cookies)`。
5. `extract_host_only(cookie_map, cookie_source_url 或 api origin)`：把 `acw_tc` 从共享集挪到该主机的专属集合。**结果是 profile 与 `cookies` 字符串里都不会有 `acw_tc`。**
6. `host_cookies = 存储快照`；`cookies = cookie_header(cookie_map)`。
7. `profile` 为 `None` → 新建 `PcDeviceProfile(cookies=cookie_map, local_storage, session_storage, fixed_b1=b1, web_build, b1_state, rap_fingerprint_hex, web_profile_fields, web_profile_i12_seed, web_profile_fi, source=f'auth:{self.login_source}')`；否则（仅登录工厂会走到）`update_cookies` + `update_storage(local_storage, session_storage)`，再按"非空才覆盖"的规则合并 `b1`、`b1_state`、`web_build`、`rap_fingerprint_hex`、`web_profile_fields`、两个对齐值。
8. 应用 `mns_env`：对每个 `{tier: {envConst, envFpTailHex|envFpTail, evidence?}}` 调 `set_mns_stage`，`evidence` 缺省为 `'XHSPcAuth override'`。
9. `_set_dsl(dsl)`。
10. `web_build = str(profile.web_build)`。
11. `_user_id_ready = bool(user_id)`。
12. 从 profile 同步 storage。
13. `validate()`。

**工厂方法**

| 工厂 | 流程 | 来源 |
|---|---|---|
| `from_cookie(cookies, **auth_kwargs)` | 强制 `login_source='cookie'` → 构造 → `XHS_Apis(auth).bootstrap()`（请求 `/api/sns/web/v2/user/me` 并 `set_user_id`） → 返回 | `xhs_utils/xhs_pc/auth.py:437-456` |
| `from_qrcode_login(*, show_in_terminal=True, proxies=None, http_client=None)` | 复用或新建 `PcHttpClient` → `XHSLoginApi(proxies, http_client).qrcode_login(show_in_terminal)` → 结果为假时关闭客户端并抛 `RuntimeError('XHS QR login did not return an authenticated Cookie')` → 以 `cookies`、`login_source='qrcode'`、`host_cookies`、`host_cookie_state`、`cookie_source_url=api origin`、`profile=login.profile`、同一个 `http_client` 构造 → `bootstrap()` | `xhs_utils/xhs_pc/auth.py:458-497` |
| `from_phone_login(*, proxies=None, http_client=None)` | 同上，改调 `phone_login()`，失败文案 `'XHS phone login did not return an authenticated Cookie'`，`login_source='phone'` | `xhs_utils/xhs_pc/auth.py:499-531` |

`bootstrap()`（`apis/xhs_pc_apis.py:90-99`）：`get_user_me` 失败抛 `RuntimeError(f'bootstrap user/me failed: {msg}')`；无 `user_id` 抛 `RuntimeError('bootstrap: user/me 未返回 user_id')`；成功后 `auth.set_user_id(uid)`。因此三个工厂返回的对象都已具备 `user_id`。

**`validate(require_user_id=False)`**（`xhs_utils/xhs_pc/auth.py:269-282`），按序：

1. `profile.cookie_map['a1']` 为空 → `ValueError('XHSPcAuth.cookies must contain a1; use a saved local login Cookie or XHSPcAuth.from_qrcode_login()/from_phone_login()')`。
2. `web_session` 为空 → `ValueError('XHSPcAuth.cookies must contain server-issued web_session; use qrcode/phone login when no saved session is available')`。
3. `require_user_id` 为真且 `user_id` 为空 → `ValueError('user_id is missing; call XHS_Apis(auth).bootstrap() first')`。

**其余方法**

| 成员 | 行为 | 来源 |
|---|---|---|
| `parameter_sources()` | 返回 `PC_PARAMETER_SOURCES` 的拷贝（6 类参数归属表，见下） | `xhs_utils/xhs_pc/auth.py:21-50,284-287` |
| `a1` | `profile.cookie_map['a1']` | `xhs_utils/xhs_pc/auth.py:289-291` |
| `sign_cookie` | `profile.document_cookie` | `xhs_utils/xhs_pc/auth.py:293-295` |
| `host_cookies_snapshot()` | Cookie 存储里主机级部分的快照 | `xhs_utils/xhs_pc/auth.py:303-304` |
| `update_cookies(cookies, *, source_url='')` | 入参里的 `acw_tc` 按 `source_url`（默认 api origin）归入主机集合 → 合并进 profile → 回写 `cookies`、`host_cookies` → 同步 storage。只能增改，不能删除 | `xhs_utils/xhs_pc/auth.py:325-336` |
| `update_runtime_state(*, b1, dsl, user_id, local_storage, session_storage, web_profile_fields, web_profile_i12_seed, web_profile_fi)` | 全部可选；`b1` 设 `fixed_b1`；`dsl` 走 `_set_dsl`；`user_id` 走 `set_user_id`（空串抛错）；`web_profile_fields` 整体替换后再并入 profile；两个 storage 先并入自身字段再把**原始入参**交给 `profile.update_storage`；返回 `self` | `xhs_utils/xhs_pc/auth.py:338-377` |
| `update_browser_state(**kwargs)` | 上者的别名 | `xhs_utils/xhs_pc/auth.py:379-384` |
| `dsl_pair`（**property**） | `self.dsl` 为空时先 `get_dsl(proxies, http_client)`；再 `profile.dsl_pair(值)`；同步 storage | `xhs_utils/xhs_pc/auth.py:386-398` |
| `refresh_dsl()` | `self.dsl = get_dsl(force=True)`；`session.dsllt = now_ms()`；返回 `dsl_pair` | `xhs_utils/xhs_pc/auth.py:400-410` |
| `needs_tiga_refresh(ts=None)` | 转发 profile；无调用方 | `xhs_utils/xhs_pc/auth.py:412-413` |
| `state_snapshot(include_tokens=False)` | profile 快照 + `loginSource`、`transport={backend:'curl_cffi', impersonate:'chrome146', httpVersion:'v2tls', defaultHeaders:False, cookieJarPersistence:False}`、`hostCookieKeys={host: [名字...]}`；`include_tokens` 为假时 `RWP_LOGIN_TOKEN` 置空字典 | `xhs_utils/xhs_pc/auth.py:415-425` |
| `close()` | 关闭 HTTP 客户端 | `xhs_utils/xhs_pc/auth.py:427-428` |
| `set_user_id(user_id)` | 空值抛 `ValueError('user_id is empty')`；否则写入并置 `_user_id_ready=True`；返回 `self` | `xhs_utils/xhs_pc/auth.py:430-435` |
| `_set_dsl(value)` | 含 `;` 时在第一个 `;` 处切成两段，前段全数字则 `session.dsllt = int(前段)`；`dsl` 取后段 | `xhs_utils/xhs_pc/auth.py:533-539` |

`PC_PARAMETER_SOURCES`（`xhs_utils/xhs_pc/auth.py:21-50`）：

| 类别 | 成员 |
|---|---|
| `local_algorithm` | `a1`、`webId`、`ets`、`loadts`、`b1`、`MNS0101`、`MNS0201`、`MNS0301`、`X-s`、`X-t`、`X-S-Common`、`x-b3-traceid`、`x-xray-traceid`、`xy-direction`、`x-rap-param`、`search_id`、`request_id`、`profileData` |
| `reverse_alignment_override` | `b1_state`、`local_storage`、`session_storage`、`xsecappid`、`webBuild`、`envConst`、`envFpTail`、`rap_fingerprint`、`web_profile_fields`、`web_profile_i12_seed`、`web_profile_fi` |
| `managed_lifecycle_state` | `dsllt`、`mns_seq`、`last_tiga_update_time`、`p1`、`sc`、`XHS_TAB_DEVICE_ID`、`XHS_RWP_FINGERPRINT`、`unread` |
| `remote_program_or_anchor` | `_dsl`、`websectiga_scripting_code`、`websectiga` |
| `server_issued` | `abRequestId`、`host-scoped acw_tc`、`visitor_web_session`、`web_session`、`secure_session`、`id_token`、`gid`、`sec_poison_id`、`mobile_token`、`mobile_token_security`、`captcha_challenge`、`login_token`、`RWP_LOGIN_TOKEN` |
| `user_interaction` | `complete_cookie_for_cookie_login`、`qr_scan_and_confirmation`、`phone_number`、`sms_code` |

### 3.14 PC 状态迁移表

| 编号 | 触发 | 守卫 | 写入的状态 | 对自动档位的影响 | 来源 |
|---|---|---|---|---|---|
| P0 | `PcDeviceProfile` 构造 | — | `loadts/dsllt/ets` 取自 Cookie 或 storage；`fingerprint_ready=bool(gid)`；生成 `XHS_TAB_DEVICE_ID`、`XHS_RWP_FINGERPRINT`；storage 回写 | 取决于是否带 `gid` | `xhs_utils/xhs_pc/state.py:388-445` |
| P1 | 登录链冷启动新建 profile | `XHSLoginApi.generate_init_cookies` | `seq=0`、`fingerprint_ready=False`、`last_tiga_update_time=0`、`dsllt=loadts` | 自动档位：安全域 `0201`、其余 `0101` | `apis/xhs_pc_login_apis.py:563-566` |
| P2 | 每次签名 | — | `mns_seq += 1`；`version` 新随机 uint32 | — | `xhs_utils/xhs_pc/state.py:589-603` |
| P3 | `dsl_pair` 被访问 | `now - dsllt >= 900000` | `dsllt = now` | — | `xhs_utils/xhs_pc/state.py:289-293,678-689` |
| P4 | `_dsl` 缓存过期 | 距上次成功取值 `>= 300 s` | 下次取值时重取；失败沿用旧值 | — | `xhs_utils/xhs_pc/dsl.py:92-113` |
| P5 | seccallback 成功 | 已拿到 `secPoisonId` 与程序 | 写入 `websectiga`、`sec_poison_id`；`last_tiga_update_time = now`；`dsllt = 同一毫秒` | 不变（仍 `False`） | `apis/xhs_pc_login_apis.py:412-416` |
| P6 | `_activate` 成功 | 响应含 `session` 与 `ssk` | 写入访客 `web_session`；`local_storage['webSsk']`；`fingerprint_ready=True` | 自动档位全部变 `0301` | `apis/xhs_pc_login_apis.py:451-468` |
| P7 | webprofile 上报成功 | 响应成功且拿到 `gid` | `gid`；`profile_count += 1`；`fingerprint_ready=True` | 已是 `0301` | `apis/xhs_pc_login_apis.py:511-517` |
| P8 | 扫码/短信登录成功 | 响应含正式 `session` | `web_session` 替换为正式值 | — | `apis/xhs_pc_login_apis.py:713-722,843-848` |
| P9 | `update_cookies` 收到变化的 `websectiga` | 新值非空且不同 | `last_tiga_update_time = now` | — | `xhs_utils/xhs_pc/state.py:510-511` |
| P10 | `XHSPcAuth` 构造完成并 `bootstrap` | `validate()` 通过、`user/me` 返回 `user_id` | `user_id`、`_user_id_ready=True` | — | `xhs_utils/xhs_pc/auth.py:262`、`apis/xhs_pc_apis.py:90-99` |

## 4. Creator 侧

### 4.1 常量（`xhs_utils/xhs_creator/state.py:17-24`，数据文件 `xhs_utils/xhs_creator/js/reference_profile.json`）

- `DS_REFRESH_INTERVAL_MS = 900000`。
- `_DOCUMENT_COOKIE_ORDER`（`xhs_utils/xhs_creator/state.py:21-24`）：`ets`、`a1`、`webId`、`gid`、`abRequestId`、`webBuild`、`xsecappid`、`websectiga`、`sec_poison_id`、`loadts`。

`REFERENCE_PROFILE['release']` 默认值：`appId='ugc'`、`platform='Windows'`、`signVersion='4.3.6'`、`b1SdkVersion='3.5.6'`、`webProfileSdkVersion='4.3.6'`、`webBuild='1.26.0'`、`userAgent` 与 `secChUa` 同 PC 默认。

`mnsStages`：

| 键 | `tier` | `deviceTag` | `envConst` | `envFpTailHex` |
|---|---|---|---|---|
| `bootstrap` | `0201` | `nop` | 1306 | `f8536767c9b581635e0744fa8415` |
| `ready` | `0101` | `a1` | 1341 | `f9536767c9b581635e0744fa8415` |

`mnsProfiles`（全部 `tier=0101`、`deviceTag=a1`、`envFpTailHex=f9536767c9b581635e0744fa8415`）：

| 名字 | `envConst` |
|---|---|
| `login_early` | 1325 |
| `login_callback` | 1327 |
| `login_ready` | 1350 |
| `publish_user_info` | 1337 |
| `note_manager` | 1339 |
| `note_manager_steady` | 1339 |
| `publish_mountable` | 1341 |
| `publish_permit` / `publish_permit_image` / `publish_permit_video` | 1349 |

`CreatorMnsMaterial`（`xhs_utils/xhs_creator/state.py:99-117`）：`tier`、`device_tag`、`env_const`、`env_fp_tail`（14 字节）、`evidence`。尾部长度错误文案：`ValueError(f'Creator MNS envFpTail must be 14 bytes, got {len(raw)}')`（`xhs_utils/xhs_creator/state.py:72-79`）。

### 4.2 `CreatorB1RuntimeState`（`xhs_utils/xhs_creator/state.py:134-303`）

必填字段：`frame_count`、`x39_value`、`x50_value`、`x51_value`、`generated_at_offset_ms`、`sec_canvas`、`x37_value`、`x38_value`；默认字段：`selected_global_names=[]`、`time_origin_ms=0.0`、`mouse/keyboard/page/state/features/overrides={}`。

`reference(started_at=None, profile_name='login')`（`xhs_utils/xhs_creator/state.py:159-210`）：`profile_name` 属于 `{'', 'login', 'default'}` 时只用 `b1Reference`，否则再到 `b1Profiles` 里查（未知名抛 `ValueError(f'unknown Creator b1 profile {profile_name!r}; ' f'available: {available}')`）。`time_origin_ms = started_at（或 now_ms()） + timeOriginOffsetMs`。

⚠️ 已确认（代码事实，但与注释相悖）：`_jitter`（`xhs_utils/xhs_creator/state.py:212-240`，注释称对 `frame_count`、`x39`、`time_origin`、`page` 键序做逐会话抖动以规避 406 聚类）只在 `started_at is None` 时执行（`xhs_utils/xhs_creator/state.py:208-209`），而仓库内三处构造调用全部传入了 `started_at`（`xhs_utils/xhs_creator/state.py:394`、`xhs_utils/xhs_creator/state.py:583-586`），**现有路径下抖动从不发生**。

`b1Reference` 常量：`frameCount=2`、`x39=16`、`x50=""`、`x51=""`、`generatedAtOffsetMs=1895`、`secCanvas="__SEC_CAV__1-1-1-1-1|__SEC_UD__|"`、`timeOriginOffsetMs=-870.4`、`x37="0|0|0|0|0|0|0|0|0|1|0|0|1|0|0|0|0|1|1|0|0|0|0|0"`、`x38="0|0|1|0|1|0|0|0|0|0|1|0|1|0|1|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0"`、`page={"ulr":5,"rs":1,"ps":1}`、`state={"h":0,"f":1,"kr":0}`、`features` 五键全为 `null`、`selectedGlobalNames` 共 14 项：`_AUuXfEG27Xa3x`、`CUSTOMER_SSO_LOGIN_GLOBAL_EMITTER`、`anti_hp_sign_config`、`__rap_app_id__`、`__rap_report__`、`__rap_last_sign_cost__`、`__rap_last_transform_cost__`、`__rap_hijack_installed__`、`_BHjFmfUMEtxhI`、`__USE_CUSTOM_TIMING__`、`__CUSTOM_FMP_ELEMENTS__`、`__COLLECTED_FMP_ELEMENTS__`、`__CUSTOM_TTI_ELEMENTS__`、`__setVerifyMsgBase64__`。

`b1Profiles['note_manager']` 常量：`frameCount=7`、`x39=2`、`x50="1,1"`、`x51="3,4,2,3,4"`、`x37` 同上、`generatedAtOffsetMs=-5816`、`timeOriginOffsetMs=-901.0`、`secCanvas="__SEC_CAV__1-1-1-1-1|"`、`mouse={"me":12,"mm":13,"md":2,"mu":2,"c":3}`、`keyboard={}`、`page={"ulr":0,"rs":1,"ps":1,"f":3,"b":3,"sc":1}`、`state={"h":0,"f":1,"kr":0}`、`features={"ae":2.3685225277282065,"ak":8.852066735430391,"cdr":null,"bf":{"ar":1.5658119658119658,"fr":2.396839300881843},"fi":49296.90000009537}`、`selectedGlobalNames` 前 13 项同 `b1Reference`，第 14 项为 `__setVerifyMs`。

`telemetry()`（`xhs_utils/xhs_creator/state.py:242-260`）：把遥测序列化成 `x84` 文本，形如 `{mt:{to:T},m:{..},k:{..},p:{..},st:{..},ft:{ae:..,ak:..,cdr:..,bf:{ar:..,fr:..},fi:..}}`。规则：各分段按键序输出 `键:值` 对；`None→null`、`True→true`、`False→false`、整数值的浮点数输出成整数字符串（如 `-870.0`→`-870`）、其余 `str()`；`ft` 的五个键固定顺序 `ae,ak,cdr,bf,fi`，以传入 `features` 覆盖默认 `None`；`bf` 为 `None` 时输出 `bf:null`。`to` 取 `time_origin_ms`。

`to_b1_options(ts)`（`xhs_utils/xhs_creator/state.py:262-280`）：`overrides = {x36: str(frame_count), x37, x38, x82: '|'.join(selected_global_names)[:300], x84: telemetry(), **overrides}`；返回 `{now, x39, x50, x51, secCanvas, overrides}`。

### 4.3 `CreatorSessionState`（`xhs_utils/xhs_creator/state.py:306-335`）

| 字段 | 默认 | 含义 |
|---|---|---|
| `loadts` / `dsllt` / `ets` | 必填 | 同 PC |
| `mns_seq` | 0 | `next_seq()` 先加 1 再返回 |
| `security_ready` | `False` | DS 程序是否已安装；决定自动档位 |
| `profile_count` | 0 | webprofile 成功次数（快照 `p1`） |
| `sign_count` | 0 | 签名次数（快照 `sc`，并进入签名上下文 `signCount`）；没有递增方法，恒为初值 |

`ensure_dsllt` 与 PC 同规则（`xhs_utils/xhs_creator/state.py:320-324`）。`snapshot()` 键序：`loadts`、`dsllt`、`ets`、`mnsSeq`、`securityReady`、`p1`、`sc`。

### 4.4 `CreatorDeviceProfile`（`xhs_utils/xhs_creator/state.py:338-631`）

**字段**：`cookies=''`、`local_storage={}`、`session_storage={}`、`fixed_b1=''`、`dsl=''`、`ds_program=''`、`release`（模板浅拷贝）、`b1_state=None`、`session=None`、`mns_stages`（`bootstrap`/`ready`）、`mns_profiles`（10 个）、`web_profile_fields={}`、`source='reference'`，以及内部 `_cookie_map`、`_named_b1_states`、`_named_b1_values`、`_b1_state_explicit`、`_mns_stage_overrides`（集合）。

**构造 `__post_init__`（`xhs_utils/xhs_creator/state.py:373-397`）**

1. `_cookie_map = parse_cookie_kv(cookies)`（共享解析器语义：无 `=` 的段以空值入表）。
2. `started = int(cookie['loadts'] 或 now_ms())`。
3. `session` 为 `None` 时新建：`loadts=started`；`dsllt=int(local['dsllt'] 或 started)`；`ets=int(cookie['ets'] 或 started)`；`mns_seq=int(local['mns_seq'] 或 0)`；`security_ready=bool(cookie['websectiga'] 或 cookie['gid'] 或 self.dsl)`；`profile_count=int(local['p1'] 或 0)`；`sign_count=int(tab['sc'] 或 local['sc'] 或 0)`。
4. 记录 `b1_state` 是否由调用方显式提供；为 `None` 时建 `CreatorB1RuntimeState.reference(started_at=started)`（即 `login` 档）。
5. `web_profile_fields` 转普通字典。

`document_cookie`（`xhs_utils/xhs_creator/state.py:403-405,57-69`）：按 `_DOCUMENT_COOKIE_ORDER` 的固定顺序，只输出其中存在于 `_cookie_map` 的键。这是 profile 字段 `x57` 的来源，也是刻意排除 HttpOnly 登录令牌的白名单。

`update_cookies`（`xhs_utils/xhs_creator/state.py:407-416`）：合并（只增改）；回写 `cookies` 串；非空 `loadts`/`ets` 改写会话；`websectiga` 或 `gid` 非空 → `security_ready=True`。

`activate_security(dsl, ds_program='', *, timestamp_ms=None)`（`xhs_utils/xhs_creator/state.py:418-433`）：写入 `dsl`；`ds_program` 非空才覆盖；`dsllt = int(时间戳)`；`security_ready=True`。

**tier 决策树（Creator）**，`resolve_mns_tier(explicit_tier=None)`（`xhs_utils/xhs_creator/state.py:435-441`）：

```text
explicit_tier is not None?
├─ 是 → tier = str(explicit_tier)
│       ├─ tier ∈ {"0101","0201"} → 返回 tier
│       └─ 否则 → ValueError(f'unsupported Creator MNS tier: {tier}')
└─ 否 → session.security_ready? ── 是 → "0101"
                              └ 否 → "0201"
```

与 PC 的差异：用 `is not None` 判定（空串会报错而不是回落到自动），没有基于路径的规则，没有 `0301`。

**材料解析 `resolve_mns_material(*, tier=None, mns_profile=None)`**（`xhs_utils/xhs_creator/state.py:443-508`），不推进 `seq`：

1. `resolved` 由上面的树决定；`stage_key = 'bootstrap'`（`0201`）或 `'ready'`（`0101`）；`material = mns_stages[stage_key]`。
2. `mns_profile` 非空且该 stage 未被用户覆盖：查 `mns_profiles`，未知名 `ValueError(f'unknown Creator MNS profile {mns_profile!r}; ' f'available: {available}')`；候选的 `tier` 不等于 `resolved` 时 `ValueError(f'Creator MNS profile {mns_profile!r} uses ' f'{candidate.tier}, request resolved to {resolved}')`；否则 `material = 候选`。
3. 若 `resolved == '0101'`、stage 未被覆盖、且 `mns_profile` 不是 `login_early` / `login_callback`：按 `profile_key = mns_profile 或 ''` 重写 `envConst`——

| `profile_key` | `envConst` |
|---|---|
| `publish_user_info` | 1337 |
| `publish_mountable` | 1341 |
| `publish_permit` / `publish_permit_image` / `publish_permit_video` | 1349 |
| `note_manager` / `note_manager_steady` | 保持候选值（1339） |
| `login_ready` | 1350 |
| 其他（含 `None`，即稳态默认） | 1351 |

`material.envConst` 与目标不同时，复制一份材料替换 `envConst`，`evidence` 追加 `f'{material.evidence}; route profile={profile_key or "default"}'`。因此**稳态默认请求用 1351，而不是 stage 表里的 1341**；只有用户通过 `mns_env` 覆盖过 `ready` stage 时才跳过重写。

`set_mns_stage(name_or_tier, *, env_const, env_fp_tail, device_tag=None, evidence='runtime override')`（`xhs_utils/xhs_creator/state.py:510-528`）：`'0201'` 对应 `bootstrap`，其余一律对应 `ready`（不校验取值）；保留原 `tier`，`device_tag` 缺省沿用原值；把该 stage 记入 `_mns_stage_overrides`。

**`next_sign_context(*, tier=None, mns_profile=None, timestamp_ms=None, version=None)`**（`xhs_utils/xhs_creator/state.py:530-563`），键序固定：

| 键 | 取值 |
|---|---|
| `tier` | `resolved` |
| `now` | `int(timestamp_ms 或 now_ms())` |
| `version` | `int(version)` 或 `secrets.randbits(32)` |
| `loadts` | `session.loadts` |
| `seq` | `session.next_seq()` |
| `envConst` / `envFpTail` | 材料的常量 / 14 字节列表 |
| `deviceTag` | 材料的 `device_tag`（`nop` 或 `a1`） |
| `b1b1` | `str(local_storage['b1b1'] 或 '1')` |
| `signCount` | `session.sign_count` |
| `webBuild` / `signVersion` / `appId` / `platform` / `userAgent` / `secChUa` | `release` 对应键 |
| `dsProgram` | `str(ds_program 或 '')` |

`XHSCreatorAuth.next_sign_context(api, *, tier, mns_profile, timestamp_ms, version)`（`xhs_utils/xhs_creator/auth.py:213-228`）忽略 `api`，直接转发。

签名器适配层转交的键（`xhs_utils/xhs_creator/runtime.py:113-126`）：`now`、`version`、`loadts`、`seq`、`envConst`、`envFpTail`、`deviceTag`、`b1b1`、`signCount`、`webBuild`、`signVersion`、`appId`、`platform`、`dsProgram`、`xt`，并把 `dsProgram` 再复制一份为 `dsfProgram`。调用前校验（`xhs_utils/xhs_creator/runtime.py:79-103`）：档位合法；Cookie 含 `a1=`，否则 `ValueError('Creator signer cookie must contain a1')`；`b1` 不是 `None`；`dsl_pair` 含 `;`；上下文不缺 `now, version, loadts, seq, envConst, envFpTail, deviceTag, webBuild, signVersion, appId, platform`，否则 `ValueError(f'Creator sign_context missing: {", ".join(missing)}')`；`tier == '0101'` 且 `deviceTag != 'nop'` 且无 `dsProgram` 时 `ValueError('Creator mns0101 requires the server-issued DS program for exact _dsf')`。

**`current_b1(timestamp_ms=None, profile_name=None)`**（`xhs_utils/xhs_creator/state.py:565-596`）：与 PC 相同，唯一差异是具名分支多一个条件 `not self._b1_state_explicit`——调用方显式提供了 `b1_state` 时，忽略 `profile_name`，始终用该 `b1_state` 按传入时间戳现算。

**`dsl_pair(timestamp_ms=None)`**（方法，`xhs_utils/xhs_creator/state.py:598-601`）：`"{ensure_dsllt(ts)};{dsl 或 'undefined'}"`。`dsl` 为空时 `x12` 的后半是字面量 `undefined`。

**`profile_data_options(*, timestamp_ms=None, location='https://creator.xiaohongshu.com/login', referer=同左)`**（`xhs_utils/xhs_creator/state.py:603-618`）返回 `{timestampMs, timeOrigin: b1_state.time_origin_ms, documentCookie, location, referer, fields}`。

**`state_snapshot()`**（`xhs_utils/xhs_creator/state.py:620-631`）：`session.snapshot()` 加 `webBuild`、`xsecappid`、`deviceTag`（`security_ready` 为真取 `ready` 的，否则取 `bootstrap` 的）。

### 4.5 `XHSCreatorAuth`（`xhs_utils/xhs_creator/auth.py:60-550`）

构造守卫文案：`TypeError('XHSCreatorAuth cannot be constructed directly; use from_cookie(), from_qrcode_login(), from_phone_login(), or from_pc_auth()')`（`xhs_utils/xhs_creator/auth.py:110-116`）。

字段（`xhs_utils/xhs_creator/auth.py:90-108`）是 PC 字段的子集：`platform='creator'`、`login_source='cookie'`、`cookies`、`b1`、`dsl`、`local_storage`、`session_storage`、`b1_state`、`mns_env`、`web_profile_fields`、`host_cookies`、`host_cookie_state`、`cookie_source_url`、`profile`、`http_client`。没有 `user_id`、`web_build`、`rap_fingerprint_hex`、两个 profile 对齐值。

**`__post_init__`（`xhs_utils/xhs_creator/auth.py:110-166`）**：令牌校验 → 绑定平台 → 新建 `CreatorHttpClient`（`chrome150` / `v2tls`，`xhs_utils/xhs_creator/http.py:13-31`）→ Cookie 存储与 `acw_tc` 抽离（同 PC）→ `profile` 为 `None` 时新建 `CreatorDeviceProfile(cookies, local_storage, session_storage, fixed_b1=b1, dsl=dsl, b1_state, web_profile_fields, source=f'auth:{self.login_source}')`，否则 `update_cookies` 后按非空覆盖 `fixed_b1`、`b1_state`、`web_profile_fields` → 应用 `mns_env`（`evidence` 缺省 `'XHSCreatorAuth override'`，可带 `deviceTag`）→ 以 profile 的 storage 覆盖自身字段 → `_set_dsl(self.dsl 或 profile.dsl)` → `validate(require_authenticated=True)`。

**`validate(require_authenticated=True)`**（`xhs_utils/xhs_creator/auth.py:196-204`）：无 `a1` → `ValueError('Creator Cookie must contain a1')`；需要鉴权且 `_AUTH_COOKIE_KEYS`（`customer-sso-sid`、`access-token-creator.xiaohongshu.com`、`galaxy_creator_session_id`、`web_session`，`xhs_utils/xhs_creator/auth.py:52-57`）全缺 → `ValueError('Creator Cookie is not authenticated; pass the complete Cookie or use QR/phone login')`。

**`_set_dsl`**（`xhs_utils/xhs_creator/auth.py:538-547`）：拆 `;` 的规则同 PC，但同时写 `self.dsl` 与 `profile.dsl`；文本非空且不等于 `'undefined'` 时 `security_ready=True`。

**DS 材料刷新 `ensure_ds_material(force=False)`**（`xhs_utils/xhs_creator/auth.py:234-261`）

```text
session.security_ready 为假 → 直接返回（不做任何事）
stale = now_ms() - dsllt >= 900000
not force 且 not stale 且 profile.dsl 与 profile.ds_program 都非空 → 返回
force = force 或 stale
(dsl, program) = DsFetcher('ugc').get_bundle(proxies, force=force, http_client)
force 或 profile.dsl 为空 → profile.dsl = dsl
profile.ds_program = program
force → session.dsllt = now_ms()
```

调用方：`dsl_pair(ts)`（方法，`xhs_utils/xhs_creator/auth.py:230-232`，先 `ensure_ds_material()` 再 `profile.dsl_pair(ts)`）、`refresh_dsl()`（强制刷新后返回 `profile.dsl_pair()`）、`generate_request_params`（`xhs_utils/xhs_creator/params.py:243-244`，仅当材料的 `deviceTag != 'nop'`）。登录链用的 `generate_profile_request_params` 不调用它。

**Creator 的 DS 缓存**（`xhs_utils/xhs_creator/dsl.py:6-30` 与 `xhs_utils/xhs_core/dsl.py:11-120`）：模块级单例 `DsFetcher('ugc', referer='https://creator.xiaohongshu.com/')`；URL `https://as.xiaohongshu.com/api/sec/v1/ds?appId=ugc`；GET 超时 8 秒；请求头 `User-Agent` Chrome/155 默认串、`Referer` 上述值、`Accept: */*`；TTL 300 秒；返回 `(getdss 值, 响应全文)`。响应全文必须含 `_dsf` 或 `__$c`，否则 `ValueError('ds response does not contain the DS runtime program')`；无 `getdss` 匹配 `ValueError('ds response does not contain getdss()')`。失败且有旧值时返回旧值，否则 `RuntimeError(f'ds fetch failed for appId={self.app_id}: {exc}')`。常量 `DSN_READY='a1'`、`DSN_BOOTSTRAP='nop'`（`xhs_utils/xhs_creator/dsl.py:33-34`）。

**工厂**

| 工厂 | 流程 | 来源 |
|---|---|---|
| `from_cookie(cookies, **auth_kwargs)` | 强制 `login_source='cookie'` → 构造 → 返回。**不调用 `bootstrap`，不发任何请求** | `xhs_utils/xhs_creator/auth.py:313-321` |
| `from_qrcode_login(*, show_in_terminal=True, proxies=None, http_client=None)` | `CreatorDeviceProfile(cookies='', source='auth:qrcode')` → `XHSCreatorLoginApi(profile, proxies, http_client).qrcode_login(show_in_terminal)` → 为假时 `login.close()` 并抛 `RuntimeError('Creator QR login did not return an authenticated Cookie')` → 以 `cookies`、`login_source='qrcode'`、`profile=login.profile`、`http_client=login.http`（会话级重试可能已换过传输实例）、主机 Cookie、`cookie_source_url=api origin` 构造 | `xhs_utils/xhs_creator/auth.py:470-503` |
| `from_phone_login(*, proxies=None, http_client=None)` | 同上，`source='auth:phone'`、`phone_login()`，失败文案 `'Creator phone login did not return an authenticated Cookie'` | `xhs_utils/xhs_creator/auth.py:505-536` |
| `from_pc_auth(pc_auth, *, proxies=None, http_client=None)` | 见下 | `xhs_utils/xhs_creator/auth.py:323-468` |

**`from_pc_auth` 如何从 PC 会话派生**（`xhs_utils/xhs_creator/auth.py:323-468`），严格按序：

1. `pc_auth` 必须是 `XHSPcAuth` 实例，否则 `TypeError('pc_auth must be an authenticated XHSPcAuth instance')`。
2. 从 `pc_auth.profile.cookie_map` 中**按 PC 的键序**挑出共享名且值非空的项。共享名集合：`abRequestId`、`ets`、`a1`、`webId`、`unread`、`gid`、`web_session`、`id_token`、`x-rednote-datactry`、`x-rednote-holderctry`、`websectiga`、`sec_poison_id`、`_gray_did`、`customer-sso-sid`、`x-user-id-creator.xiaohongshu.com`、`customerClientId`、`access-token-creator.xiaohongshu.com`、`galaxy_creator_session_id`、`galaxy.creator.beaker.session.id`。PC 的 `webBuild`、`xsecappid`、`loadts` **不带过去**。
3. 补 `_gray_did`（缺失时 UUIDv4）；强制 `webBuild='1.26.0'`、`xsecappid='ugc'`、`loadts=str(now_ms())`（放在末尾）。
4. 新建 `CreatorDeviceProfile(cookies=上述, source='auth:shared-pc-session')`，随后**强制** `session.security_ready=False`、`dsl=''`、`ds_program=''`——即使 Cookie 里带着 PC 的 `websectiga`/`gid`，Creator 也视为"安全上下文尚未初始化"。
5. 新建 `CreatorHttpClient`（代理取入参，否则取 `pc_auth.proxies`）；构造 `XHSCreatorLoginApi(profile, proxies, http_client)`；若 `pc_auth.host_cookies` 非空，把登录端的主机 Cookie 存储整体替换为 `HostCookieStore(pc_auth.host_cookies)`（带上 `edith` 的 `acw_tc`）。
6. `login.bootstrap_publish_navigation()`：GET 发布页文档以换取 Creator 自己的 HttpOnly Cookie。
7. `shared_session = bool(profile.cookie_map['web_session'])`；`login._finish_security_bootstrap(activate=not shared_session)`。
8. 若 `shared_session`：`get_user_info(mns_profile=None, b1_profile='login', tier='0201', dsl_pair_value=f'{loadts};undefined', referer=发布页 URL)`，失败抛 `RuntimeError('Creator user/info rejected the shared PC login session')`；然后 `login._activate_security()`。否则：`query_session()`（异常吞掉）后 `get_user_info(mns_profile='publish_user_info', b1_profile='login')`。
9. 再判一次 `success`，失败抛同样文案。
10. `_require_security_cookies()` 通过 → `_security_completed=True`；抛 `RuntimeError` → 改跑 `_complete_security()`。
11. 以 `login.profile.cookie_map`、`login_source='cookie'`、`profile=login.profile`、`http_client=login.http`、主机 Cookie、`cookie_source_url=Creator 的 api origin` 构造并返回。
12. 上述任一步抛异常：`login.close()` 后原样重抛。

派生后的 Creator 视图 `login_source` 恒为 `'cookie'`。

**其余方法**：`parameter_sources()`（`xhs_utils/xhs_creator/auth.py:168-173`）、`cookie_map`、`sign_cookie`、`cookies_for_url`、`host_cookies_snapshot`、`a1`、`current_b1(ts, profile_name)`、`refresh_dsl()`、`update_cookies(cookies, *, source_url='')`（不回写 storage）、`update_runtime_state(*, b1, dsl, b1_state, web_profile_fields)`（`xhs_utils/xhs_creator/auth.py:279-298`）、`state_snapshot()`（比 PC 少 `include_tokens` 与 `RWP_LOGIN_TOKEN` 置空逻辑）、`close()`。

`CREATOR_PARAMETER_SOURCES`（`xhs_utils/xhs_creator/auth.py:23-49`）：

| 类别 | 成员 |
|---|---|
| `local_algorithm` | `a1`、`webId`、`ets`、`loadts`、`b1`、`MNS0101`、`MNS0201`、`X-s`、`X-t`、`X-S-Common`、`x-b3-traceid`、`x-xray-traceid`、`profileData` |
| `browser_derived_profile_data` | `b1_state`、`web_profile_fields`、`MNS envConst/envFpTail`、`release appId/platform/webBuild/signVersion`、`optional post-login abRequestId` |
| `managed_lifecycle_state` | `dsllt`、`MNS seq`、`b1b1`、`sc`、`security_ready` |
| `remote_program_or_anchor` | `_dsl`、`_dsf DS program`、`scripting program`、`websectiga` |
| `server_issued` | `gid`、`sec_poison_id`、`host-scoped acw_tc`、`customer-sso-sid`、`access-token-creator.xiaohongshu.com`、`galaxy_creator_session_id`、`web_session`、`id_token`、`QR id/url`、`service ticket` |
| `user_interaction` | `complete_cookie_for_cookie_login`、`QR scan and confirmation`、`phone number`、`SMS code` |

### 4.6 Creator 状态迁移表

| 编号 | 触发 | 守卫 | 写入的状态 | 对自动档位的影响 | 来源 |
|---|---|---|---|---|---|
| C0 | `CreatorDeviceProfile` 构造 | — | `loadts/dsllt/ets/seq` 取自 Cookie/storage；`security_ready=bool(websectiga 或 gid 或 dsl)`；`b1_state` 取 `login` 档 | 就绪→`0101`，否则 `0201` | `xhs_utils/xhs_creator/state.py:373-397` |
| C1 | `_bootstrap_security` | `_security_started` 为假 | honeypot 发出；`_security_started=True`（仅登录端标志） | 不变 | `apis/xhs_creator_login_apis.py:413-426` |
| C2 | `_finish_security_bootstrap` | `_security_bootstrapped` 为假 | redcaptcha / DS / sbtsource 发出；`_security_bootstrapped=True` | 不变 | `apis/xhs_creator_login_apis.py:513-582` |
| C3 | `_activate_security` | 就绪标志、`dsl`、`ds_program` 三者不同时具备 | `profile.dsl`、`ds_program`、`dsllt=now`、`security_ready=True` | 自动档位 `0201`→`0101` | `apis/xhs_creator_login_apis.py:485-511`、`xhs_utils/xhs_creator/state.py:418-433` |
| C4 | `_complete_security` | `_security_completed` 为假 | `websectiga`、`sec_poison_id`（经长度校验）→ webprofile 得 `gid`（有则 `profile_count += 1`）→ 三项长度校验 → `_security_completed=True` | — | `apis/xhs_creator_login_apis.py:589-606` |
| C5 | `_reset_anonymous_session` | 取二维码/发验证码失败 | 全新 profile（空 Cookie、沿用旧 storage、`source` 加 `:retry`）、空 Cookie 存储、三个标志复位、待用 DS 材料清空、关闭并新建 HTTP 客户端 | 回到 C0（且 `security_ready=False`） | `apis/xhs_creator_login_apis.py:134-155` |
| C6 | `ensure_ds_material` | `security_ready` 为真且 `now - dsllt >= 900000`（或强制） | 重取 DS 捆绑包；`dsllt=now` | — | `xhs_utils/xhs_creator/auth.py:234-261` |
| C7 | `update_cookies` 收到 `websectiga` 或 `gid` | 值非空 | `security_ready=True` | `0201`→`0101` | `xhs_utils/xhs_creator/state.py:415-416` |
| C8 | `_set_dsl` 收到非空且非 `undefined` 的值 | — | `dsl`、`security_ready=True` | 同上 | `xhs_utils/xhs_creator/auth.py:538-547` |
| C9 | `from_pc_auth` 开头 | — | 强制 `security_ready=False`、`dsl=''`、`ds_program=''` | 回到 `0201`，由 C3 再进入 `0101` | `xhs_utils/xhs_creator/auth.py:384-386` |

## 5. `XHSUnifiedAuth`（`xhs_utils/xhs_auth.py:35-135`）

数据类，唯一构造参数 `pc_auth: XHSPcAuth`；另有两个不参与构造的私有字段 `_creator_auth=None`、`_creator_proxies=None`。

| 成员 | 行为 | 来源 |
|---|---|---|
| `pc` | `pc_auth` 的别名 | `xhs_utils/xhs_auth.py:58-61` |
| `creator` / `creator_auth` | **懒加载**：`_creator_auth` 为 `None` 时调用 `XHSCreatorAuth.from_pc_auth(self.pc_auth, proxies=self._creator_proxies)` 并缓存。不传 `http_client`，因此 Creator 永远新建自己的传输。派生失败时异常上抛，`_creator_auth` 保持 `None`，下次访问会重新派生 | `xhs_utils/xhs_auth.py:63-76` |
| `from_qrcode_login(*, show_in_terminal=True, proxies=None)` | `XHSPcAuth.from_qrcode_login(...)` → 包装 → 记住 `proxies` 供日后派生 Creator 使用 | `xhs_utils/xhs_auth.py:78-93` |
| `from_phone_login(*, proxies=None)` | `XHSPcAuth.from_phone_login(proxies=proxies)` → 包装 → 记住代理 | `xhs_utils/xhs_auth.py:95-105` |
| `from_cookie(cookies, *, proxies=None)` | `XHSPcAuth.from_cookie(cookies, proxies=proxies)`（内部会跑 `bootstrap`）→ 包装 → 记住代理 | `xhs_utils/xhs_auth.py:107-118` |
| `close()` | 先关 Creator（若已创建）再关 PC，但两者是同一个客户端对象时只关一次。重复调用不幂等（会重复关闭底层会话） | `xhs_utils/xhs_auth.py:120-129` |
| `__enter__` / `__exit__` | 返回自身 / 调用 `close()` | `xhs_utils/xhs_auth.py:131-135` |

三个 `from_*` 都不预先创建 Creator 视图；Creator 只在首次访问 `.creator` 时才跑 `05-login-creator.md` 的派生流程。

## 6. 重写注意

1. **两套 `parse_cookie_kv` 行为不同**：共享层（`xhs_utils/xhs_core/cookies.py:13-31`、Creator `xhs_utils/xhs_creator/state.py:31-48`）保留无 `=` 的段（值为空串）；PC `xhs_utils/xhs_pc/state.py:90-101` 丢弃这种段；`xhs_utils/cookie_util.py:1-6` 的 `trans_cookies` 优先按 `'; '` 切分。三处都在登录链上被用到。
2. **`a1` 之外没有 Cookie 内容参与签名**：签名器只用正则从 `cookie` 串里取 `a1`（`xhs_utils/xhs_core/js/sign.js:115`）。线上 Cookie 头（`cookies_for_url` 的顺序）与签名用 Cookie 串（PC 是 `document_cookie`，Creator 是完整 `cookie_map`）是两个不同的串，顺序也不同。
3. **`X-t` 与 `now` 不是同一个值**：`now` 进 MNS；`X-t` 是签名器在 MNS 算完后再次采样的毫秒（`xhs_utils/xhs_core/js/sign.js:191`）。上游因 Node 进程启动有延迟，两者通常相差数十毫秒以上。重写时不要求复现这个差值，但应保证 `X-t` 取签名时刻的毫秒，且 `X-S-Common` 内不嵌入 `X-t`（`xhs_utils/xhs_core/js/xs_common.js:58-74` 中 `x6`、`x7` 恒为空串）。
4. **`X-S-Common.x8` 在无 b1 时是 JSON `null`**（不是空串），`x9` 是对字符串 `"null"` 求变体 CRC（`xhs_utils/xhs_core/js/xs_common.js:57-70`）。PC 冷链里 `b1=''` 就落到这一分支。
5. **`sign_count` 永不递增**：PC 的 `next_sign_count` 没有调用方，Creator 没有递增方法，所以 `X-S-Common.x10` 在实践中恒为 0（除非用户从 storage 恢复）。
6. **`_dsl` 缓存是进程级的**：多个 Auth 共用同一份 300 秒缓存。`dsllt` 却是每个 profile 自己的。
7. **Creator 稳态默认 `envConst` 是 1351**，不是 stage 表的 1341；`note_manager*` 保留 1339。这是 4.4 第 3 步路由表的结果。
8. **Creator 的 `dsl_pair` 是方法，PC 的是 property**；Creator `dsl` 为空时 `x12` 后半是 `undefined` 字面量，PC 在冷链里则是 `null;{dsl}`（见 `04-login-pc.md`）。
9. **`acw_tc` 永不进入 profile 的 Cookie 映射**：三个 `__post_init__` / 工厂入口都会先把它抽到主机集合。
10. **`browser_exact_inputs`（PC）是死字段**；`needs_tiga_refresh`、`refresh_dsl`、`profile_data_from_capture` 在仓库内没有调用方。移植时可保留为可查询接口，但不要依赖它们驱动任何自动行为。
11. **存储里的数值都是字符串**（`_sync_storage_maps` 写回 `'0'`、`'1792...'` 这类），从 storage 恢复时再 `int()`。

## 7. 未确认清单

| 编号 | 事项 | 原因 |
|---|---|---|
| U1 | `curl_cffi` 响应 Cookie 与 URL 的精确语义（同名去重、无 `=` 的 Cookie、属性过滤、重定向后的 URL） | 库未安装，未执行 |
| U2 | `chrome146`、`chrome150`、`v2tls` 在 `curl_cffi==0.15.0` 中是否可用 | 同上；且注释提到的版本号与依赖固定版本不一致 |
| U3 | 空值请求头（`authorization: ''`、`x-login-mode: ''`）的上线形态 | 取决于 curl_cffi/libcurl |
| U4 | 各 DS / scripting / 登录接口的服务端响应形状与 `Set-Cookie` 内容 | 只能从代码读取消费方式，无法验证服务端实际返回 |
| U5 | `REFERENCE_PROFILE` 中浮点常量的精确十进制文本 | 属于数据文件，本文要求直接读文件而非抄录 |

## 8. 来源索引

| 文件 | 本文引用的行段 | 内容 |
|---|---|---|
| `xhs_utils/xhs_core/auth.py` | 11、14-51、54-68、71-85、88-122 | `AUTH_LOGIN_SOURCES`、平台配置、基类 |
| `xhs_utils/xhs_core/cookies.py` | 10、13-31、40-41、44-171 | `HostCookieStore` |
| `xhs_utils/xhs_core/http.py` | 16-18、21-27、34-83、86-189 | 传输层常量、Cookie 头拼接、顺序校验 |
| `xhs_utils/xhs_core/dsl.py` | 11-12、15-120 | 共享 `DsFetcher`（Creator 使用） |
| `xhs_utils/xhs_pc/state.py` | 20-31、34-41、44-71、90-115、118-149、152-263、266-358、361-781 | PC 状态与设备档案 |
| `xhs_utils/xhs_pc/auth.py` | 21-50、56-541 | `XHSPcAuth` |
| `xhs_utils/xhs_pc/dsl.py` | 50-52、55-186 | PC DS 缓存 |
| `xhs_utils/xhs_pc/http.py` | 10-29 | PC 传输默认值 |
| `xhs_utils/xhs_pc/runtime.py` | 39-67、103-108 | b1 输出门禁、签名器入参 |
| `xhs_utils/xhs_pc/js/reference_profile.json` | 全文件 | PC 模板常量 |
| `xhs_utils/xhs_creator/state.py` | 17-24、27-97、99-131、134-303、306-335、338-631 | Creator 状态与设备档案 |
| `xhs_utils/xhs_creator/auth.py` | 23-57、60-550 | `XHSCreatorAuth` |
| `xhs_utils/xhs_creator/dsl.py` | 1-37 | Creator DS 入口 |
| `xhs_utils/xhs_creator/http.py` | 10-31 | Creator 传输默认值 |
| `xhs_utils/xhs_creator/params.py` | 211-262 | `generate_request_params` 中触发 DS 刷新 |
| `xhs_utils/xhs_creator/runtime.py` | 26-33、68-158 | 签名门禁与入参 |
| `xhs_utils/xhs_creator/js/reference_profile.json` | 全文件 | Creator 模板常量 |
| `xhs_utils/xhs_auth.py` | 35-135 | `XHSUnifiedAuth` |
| `apis/xhs_pc_login_apis.py` | 412-416、451-468、511-517、563-566、713-722、843-848 | PC 登录链对状态的写入点 |
| `apis/xhs_creator_login_apis.py` | 134-155、413-426、485-511、513-606 | Creator 登录链对状态的写入点 |
| `apis/xhs_pc_apis.py` | 90-99、134、140-146 | `bootstrap` 与业务层取签名材料的方式 |
| `apis/xhs_live.py` | 899-903 | 直播域取签名材料 |
| `xhs_utils/xhs_core/js/sign.js` | 115、137、191 | `a1` 提取、默认设备标签、`X-t` 采样 |
| `xhs_utils/xhs_core/js/xs_common.js` | 44-76 | `X-S-Common` 字段布局与 `x8` 的 `null` 规则 |
