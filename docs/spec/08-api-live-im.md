# 08 · 直播与私信（`apis/xhs_live.py`）

> 参考实现：`Spider_XHS` @ `7b5a8f3`，文件 `apis/xhs_live.py`（1526 行）。
> 行号一律写作 `xhs_live.py:起-止`；依赖文件的行号写全路径，例如 `xhs_utils/xhs_pc/params.py:536-564`。
> 签名算法（`X-s` / `X-t` / `X-S-Common` / `b1` / MNS）不在本文范围，见签名规格文档；本文只规定本模块**传给签名器的字符串是什么**以及**最终头部布局**。
> 本文只做静态阅读，未执行任何参考代码。凡属推断均标 ⚠️。

---

## 1. 概述

本模块包含两个相互独立的部分：

| 部分 | 类 | 作用 | 传输 |
|---|---|---|---|
| 推送通道 | `XHSWebSocket` | 连接小红书 RWP 推送网关（WebSocket），完成握手、注册业务、加入直播间；发送私信帧与直播间弹幕帧；持续产出事件 | `aiohttp` WebSocket，文本帧 |
| HTTP 接口 | `XHSLiveAPI` | 直播间相关 HTTP 接口（签名）+ 私信/消息页 HTTP 接口（签名）+ HTTP 私信兜底（RSA） | `XHSPcAuth.http_client`（curl_cffi，Chrome 伪装） |

- 被谁调用：`demo.py:189-208`（`XHSLiveAPI(auth.pc)` → `connect_push_from_storage` → `events()` / `send_private_message`）；`apis/__init__.py:1-17` 再导出；`xhs_live.py:1501-1521` 的 `_run_demo`。仓库内没有其他调用点。
- 构造约束：`XHSLiveAPI(auth)` 要求 `isinstance(auth, XHSPcAuth)`，否则 `TypeError`（`xhs_live.py:888-894`）。
- 三个基址（`xhs_live.py:30-31`、`888-894`）：
  - 直播域 `LIVE_ORIGIN = "https://live-room.xiaohongshu.com"` → `self.base_url`
  - 消息域 `self.edith_url = auth.origin("api") = "https://edith.xiaohongshu.com"`（`xhs_utils/xhs_core/auth.py:60`）
  - 推送网关 `PUSH_URL = "wss://apppush-rws.xiaohongshu.com/rwp"`（**没有任何 query 参数**）

---

## 2. 输入与输出

### 2.1 输入

| 名称 | 类型 | 来源 / 说明 |
|---|---|---|
| `auth` | `XHSPcAuth` | 提供 `user_id`、`cookies`、`local_storage`、`session_storage`、`profile`、`http_client`、`proxies`、签名能力 |
| `room_id` | `str` | 直播间 ID（demo 中是 18 位十进制串，`demo.py:30`） |
| `receiver` | `str` | 私信接收方 `user_id`（demo 中是 24 位十六进制串，`demo.py:33`） |
| `content` | `str` | 文本正文 |
| `content_type` | `int`，默认 `1` | 见 §3.9 |
| `sid` / `device_id` / `fingerprint` | `str` | RWP 登录令牌中的 `aLt`、标签页设备 ID、RWP 指纹；`connect_push` 显式传入，`connect_push_from_storage` 从 Auth 状态读取 |
| `captured` 帧或参数 | `str` / `Mapping` | 若干“回放抓包”方法要求调用方原样提供 |

### 2.2 输出

- 所有 HTTP 方法：返回 `response.json()` 解析后的对象（`dict` / `list` / 标量，取决于服务端），**不检查** `success`/`code`，不做任何字段筛选（`xhs_live.py:939`）。
- `connect_push*`：返回已连接的 `XHSWebSocket`。
- `events()`：异步迭代，每项是 `dict`，形状见 §3.5.9。
- `send_private_message`：`{"mid": <uuid4 字符串>, "frame": <发出的文本帧原文>}`（`xhs_live.py:755`）。
- `send_room_text` / `send_captured_*_frame`：`{"frame": <发出的文本帧原文>}`（`xhs_live.py:696, 718, 811`）。

---

## 3. 精确规则

### 3.1 常量与通用小函数

| 常量 | 值 / 性质 | 来源 |
|---|---|---|
| `LIVE_ORIGIN` | `"https://live-room.xiaohongshu.com"` | `xhs_live.py:30` |
| `PUSH_URL` | `"wss://apppush-rws.xiaohongshu.com/rwp"` | `:31` |
| `BROWSER_UA` | `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36` | `:32-35` |
| `RSA_N` | **模数**。小写十六进制字符串，共 **256 个 hex 字符**（1024 bit = 128 字节），以 `int(…, 16)` 读入；源码由 4 段相邻字面量隐式拼接（长度 64/65/63/64） | `:37-43` |
| `RSA_E` | 指数，十进制整数 `65537` | `:44` |
| `RSA_BYTES` | `128`（模数字节数） | `:45` |
| `RSA_CHUNK_BYTES` | `RSA_BYTES - 11 = 117` | `:46` |
| `REQUEST_TIMEOUT` | `15` 秒 | `xhs_utils/http_util.py:1` |

通用函数（`xhs_live.py:49-78`、`365-380`）：

- `_compact(v)`：`json.dumps(ensure_ascii=False, separators=(",", ":"))` —— 紧凑、键按插入顺序、非 ASCII 原样输出。Rust 对应 `serde_json::to_string`（对象需用能保序的 Map，如 `IndexMap` 或手写序列化）。
- `_b64(v)`：`str` 先按 UTF-8 编码；标准 Base64（带 `=` 填充）。
- `_require_value(v, name)`：`v is None` 或 `str(v) == ""` 时抛 `ValueError`，否则返回 `str(v)`。
- `_insert_after(headers, key, value, after)`：删除已有的 `key`（大小写不敏感比较），把 `key=value` 插到名为 `after` 的条目**紧后面**；找不到 `after` 则追加到末尾。其余条目相对顺序不变。

### 3.2 手写 protobuf：线格式原语

不依赖 protobuf 运行时，全部手写（`xhs_live.py:81-152`）。

| 函数 | 规则 |
|---|---|
| `_pb_varint(n)` | 标准 LEB128 无符号 varint。`n < 0` 抛 `ValueError`；`n == 0` 输出单字节 `0x00` |
| `_pb_field(num, wt, payload)` | `varint((num << 3) \| wt) + payload` |
| `_pb_string(num, s)` | `tag(wt=2) + varint(len(utf8(s))) + utf8(s)`；**空串也输出** `tag + 0x00` |
| `_pb_bool(num, b)` | `tag(wt=0) + varint(1 if b else 0)`；**False 也输出** `tag + 0x00` |
| `_pb_uint(num, n)` | `tag(wt=0) + varint(int(n))`；**0 也输出** |
| `_pb_message(num, bytes)` | `tag(wt=2) + varint(len) + bytes` |
| `_pb_read_varint(data, off)` | 返回 `(值, 新偏移)`；移位 ≥ 64 抛 `ValueError`；越界（截断）抛 `ValueError` |
| `_pb_read_fields(data)` | 只支持线型 0 与 2；其他线型抛 `ValueError`；长度越界抛 `ValueError`。返回 `{字段号: [(线型, 值), …]}`，线型 0 的值是 `int`，线型 2 的值是 `bytes` |
| `_pb_text(b)` | UTF-8 解码 |

### 3.3 手写 protobuf：消息定义

消息名取自源码 docstring 自述的“浏览器 bundle 命名”。线型 0 = varint，2 = length-delimited。

**(a) `ChatCommand`** —— 编码器 `encode_im_chat_command`（`:155-168`）

| 字段号 | 线型 | 类型 | 字段名 | tag 字节 |
|---|---|---|---|---|
| 1 | 0 | uint | `type` | `0x08` |
| 2 | 0 | bool | `useStrategy` | `0x10` |
| 3 | 0 | uint | `strategy` | `0x18` |
| 4 | 2 | string | `info` | `0x22` |

- 入参必须是含 `type`/`useStrategy`/`strategy`/`info` 四个键的映射，缺任一键抛 `ValueError`（`:157-160`）。
- 输出顺序固定为字段号 1→2→3→4，与调用方传入的键顺序无关（`:161-168`）。

**(b) `ChatSendMessage`**（发送子消息）—— 编码器 `encode_im_chat_message` 的内层（`:171-192`）

| 字段号 | 线型 | 类型 | 字段名 | tag 字节 | 备注 |
|---|---|---|---|---|---|
| 1 | 2 | string | `mid` | `0x0A` | |
| 2 | 0 | uint | `ts` | `0x10` | 毫秒时间戳 |
| 3 | 2 | string | `token` | `0x1A` | |
| 4 | 2 | string | `sender` | `0x22` | |
| 5 | 2 | string | `receiver` | `0x2A` | |
| 6 | 2 | string | `content` | `0x32` | |
| 7 | 0 | uint | `content_type` | `0x38` | |
| 8 | 2 | string | `nickname` | `0x42` | |
| 9 | 0 | bool | `group_chat` | `0x48` | |
| 10 | 2 | message `ChatCommand` | `command` | `0x52` | **仅当 `command is not None` 时输出** |
| 11 | 2 | string | `ref_id` | `0x5A` | |
| 12 | 0 | uint | `trigger_source` | `0x60` | |

**(c) `ChatOneMessage`**（外层）—— `encode_im_chat_message` 的最后一行（`:193`）及三个解码器

| 字段号 | 线型 | 类型 | 字段名 | tag 字节 | 方向 |
|---|---|---|---|---|---|
| 1 | 0 | uint，**常量 1** | （源码未给名字） | `0x08` | 双向，编码时固定写 `0x08 0x01` |
| 4 | 2 | message `ChatMessage` | `chatMessage` | `0x22` | 入站（收私信） |
| 5 | 2 | message `ChatACK` | `chatACK` | `0x2A` | 入站（回执） |
| 9 | 2 | message `ChatSendMessage` | （发送子消息） | `0x4A` | 出站 |

**(d) `ChatMessage`**（入站私信）—— `decode_im_chat_message`（`:222-256`）

| 字段号 | 线型 | 类型 | 字段名 | tag 字节 |
|---|---|---|---|---|
| 1 | 2 | string | `mid` | `0x0A` |
| 2 | 2 | string | `messageid` | `0x12` |
| 3 | 0 | uint | `ts` | `0x18` |
| 4 | 2 | string | `token` | `0x22` |
| 5 | 2 | string（JSON 文本） | `payload` | `0x2A` |

**(e) `ChatACK`**（入站回执）—— `decode_im_chat_ack`（`:196-219`）

| 字段号 | 线型 | 类型 | 字段名 | tag 字节 |
|---|---|---|---|---|
| 1 | 2 | string | `mid` | `0x0A` |
| 2 | 2 | string | `messageid` | `0x12` |
| 3 | 0 | uint | `ts` | `0x18` |
| 4 | 2 | string | `token` | `0x22` |
| 5 | 0 | uint | `code` | `0x28` |
| 6 | 2 | string | `msg` | `0x32` |
| 7 | 0 | uint | `storeid` | `0x38` |

### 3.4 编码函数与消息的对应

**`encode_im_chat_message(*, mid, ts, token, sender, receiver, content, nickname, group_chat, command, ref_id, trigger_source)`**（`:171-193`）

- 所有参数都是**仅限关键字**且必填（包括空串与显式的 `command=None`）。
- 输出 = `_pb_uint(1, 1)` + `_pb_message(9, send)`，其中 `send` 是 §3.3(b) 按字段号 1→12 顺序拼接。
- **重要：源码对字段 1-9、11、12 无条件输出**——空字符串输出 `tag + 0x00`，`0`/`False` 输出 `tag + 0x00`。docstring 声称“默认值字段会被 protobuf 线格式省略”（`:181-182`），但代码并没有做省略；**以代码为准**。唯一条件输出的是字段 10。
- `command` 为 `None` 时字段 10 整体不写；非 `None` 时先调用 `encode_im_chat_command` 得到子消息字节，再包成字段 10。

**三个解码器**（入参 `bytes | bytearray | memoryview`）：

| 函数 | 取哪个字段 | 重复字段时 | 缺失时 | 返回键 |
|---|---|---|---|---|
| `decode_im_chat_ack` | 外层字段 **5** 的**最后一个** | 取最后一个 | 抛 `ValueError`（“does not contain ChatACK field 5”） | `mid, messageid, ts, token, code, msg, storeid`；缺省：串为 `""`、数为 `0` |
| `decode_im_chat_message` | 外层字段 **4** 的最后一个 | 取最后一个 | 抛 `ValueError`（“does not contain ChatMessage field 4”） | `mid, messageid, ts, token, payload`，外加可选 `payload_json`（`payload` 能被 `json.loads` 解析时才加） |
| `decode_im_one_message` | 外层 4 与 5 **都看** | — | 两者都没有时抛 `ValueError`（“no supported ChatOneMessage branch”） | `{"chatMessage": …}` 和/或 `{"chatACK": …}`；两者同时存在时两个键都有 |

### 3.5 RWP 信封与 `XHSWebSocket`

#### 3.5.1 信封 `envelope`（`:459-467`）

键顺序固定为 `v, t, m, b`，紧凑 JSON：

```
{"v":1,"t":<transport_type>[,"m":<message_id>][,"b":<body>]}
```

- `message_id is None` → 不写 `m`；`body is None` → 不写 `b`。
- 本模块用到的 `t` 值：`0`（传输心跳）、`2`（握手/注册/进房/状态同步，带 `b.d`）、`3`（业务帧，带 `b.d`）；服务端推送使用 `t=4`（见 §3.5.9）、应答使用 `t=2`。

#### 3.5.2 `message_id()`（`:455-457`）

`uuid4().hex 的前 14 个字符` + `"-"` + `当前毫秒时间戳的小写十六进制表示的最后 11 个字符`。
当前纪元下毫秒时间戳的十六进制恰好是 11 位，所以实际是完整的时间戳 hex；Rust 用 `format!("{:x}", ms)` 后取末 11 位即可。

#### 3.5.3 各类出站帧（全部为**文本帧**，内容为 `_compact` 后的字符串）

所有 `s` 取值：握手 `s=0`、注册 `s=1`、状态同步 `s=6`、进房 `s=8`。

| 帧 | 方法 | 结构（`b` 的内容） | 来源 |
|---|---|---|---|
| 握手 | `handshake()` | `{"d":{"a":1,"s":0,"b":P}}`，`P` 见下 | `:469-488` |
| 注册业务 | `register(biz, ser)` | `{"d":{"a":1,"s":1,"b":{"bizInfo":{"bizName":<biz>,"serializeType":<ser>},"register":true}}}` | `:490-495` |
| 进房 | `join_room(room_id)` | `{"d":{"a":1,"s":8,"b":{"info":{"bizName":"room","roomId":<str>,"roomType":"LIVE"}}}}` | `:497-502` |
| 状态同步 | `state_sync()` | `{"d":{"a":1,"s":6,"b":{}}}` —— `b` 必须是**空对象** | `:504-516` |
| 传输心跳 | `transport_heartbeat()` | 整帧就是 `{"v":1,"t":0}`，无 `m`、无 `b` | `:518-521` |
| 观众心跳 | `heartbeat(room_id, *, profile)` | 见下 | `:523-537` |
| 业务帧 | `business_frame(biz, payload, *, command, service_id="rrmp.o.l", action=0)` | `{"d":{"a":<action>,"c":<command>,"biz":<biz>,"b":<base64(payload)>,"e":{},"s":<service_id>}}`，键序 `a,c,biz,b,e,s` | `:539-546` |

握手体 `P` 的键序与取值（`:470-486`）：

```
{"appId":"xhs-pc",
 "authInfo":{"authType":"generic","sid":<sid>,"uid":<uid>,"domain":"red"},
 "deviceInfo":{"deviceId":<device_id>,"fingerprint":<fingerprint>,"platform":"browser",
               "os":"web","osVersion":"10.15","deviceName":"Chrome","appVersion":"131.0.0.0",
               "userAgent":<BROWSER_UA>},
 "serviceTag":"",
 "bizInfos":[{"bizName":"dqa_chatsearch","serializeType":"protobuf"},
             {"bizName":"xhs_dots_pc","serializeType":"protobuf"},
             {"bizName":"push","serializeType":"json"}],
 "roomInfo":[],"roomInfos":[],"tagInfo":[],"extInfo":{},"state":1}
```

观众心跳帧（`t=3`）：`b = {"d":{"a":0,"c":"liveHeartBeat","biz":"room","b":<base64(D)>,"e":{},"s":"rrmp.o.l"}}`，其中 `D` 是紧凑 JSON：
`{"roomId":<str>,"roomType":"LIVE","command":1,"customData":<紧凑 JSON 字符串>}`；
`customData` 的内容为 `{"type":"viewer_heart","priority":0,"profile":<profile>,"source":"web_live","desc":""}`。
`profile` 必须含 `nickname/avatar/user_id/role` 四键（缺则 `ValueError`），输出时这四键按此顺序排在前面，其余键按原顺序跟在后面（`:524-530`）。

#### 3.5.4 构造与状态来源

`XHSWebSocket(auth, *, uid=None, device_id=None, fingerprint=None, sid=None, websocket_url=PUSH_URL)`（`:386-398`）：

- `uid = str(uid or auth.user_id or "")`；其余三个为 `str(x or "")`。
- 内部状态：`ws=None`；`_pending_texts=[]`（等待握手应答期间收到的无关帧，稍后由 `events()` 回放）。

`from_auth_storage(auth, *, websocket_url=PUSH_URL)`（`:407-453`）——按顺序：

1. 读 `auth.local_storage["RWP_LOGIN_TOKEN"]`。若是字符串则 `json.loads`（失败视为 `{}`）。
2. 若 token 是映射且 `expiredAt` 不为 `None`：当 `int(expiredAt) <= now_ms`（转换失败也视为过期）时，令 token = `{}`，并把 Auth 的 localStorage 该键置为 `""`，同时 `profile.session.set_rwp_login_token({})`。
3. `sid = token["aLt"]`，`uid = token["uid"]`。若 token 有 `uid` 且 `auth.user_id` 非空而两者字符串不等 → `ValueError`（“uid does not match”）。
4. 若 `sid` 仍为空且 `auth.profile.session` 存在 → `sid = session.rwp_login_token["aLt"]`。
5. `device_id` ← `auth.session_storage["XHS_TAB_DEVICE_ID"]`，`fingerprint` ← `auth.session_storage["XHS_RWP_FINGERPRINT"]`；为空时分别回退到 `session.tab_device_id` / `session.rwp_fingerprint`。取值规则：值为 `dict`/`list` 视为 `""`，否则 `str(value or "")`（`:400-405`）。
6. 以 `uid=str(uid or auth.user_id or "")` 等构造实例。

这两个 storage 值在 Auth 侧的来源（供 Rust 对照）：`PcDeviceProfile` 初始化时若无值则本地生成——`XHS_TAB_DEVICE_ID = uuid4()` 字符串，`XHS_RWP_FINGERPRINT = str(int(loadts cookie 或当前毫秒))`，并同步写回 sessionStorage（`xhs_utils/xhs_pc/state.py:313-323, 429-433, 725-729`）。也就是说这两个值不是服务端签发的。

#### 3.5.5 连接与握手顺序（`connect(*, room_id=None)`，`:615-641`）

1. `uid / sid / device_id / fingerprint` 任一为空 → `ValueError`（“not ready in Auth state”）。
2. `cookie_url = websocket_url` 把首个 `wss://` 换成 `https://`、首个 `ws://` 换成 `http://`（默认即 `https://apppush-rws.xiaohongshu.com/rwp`）。
3. 新建 `aiohttp.ClientSession`：`cookies = auth.cookies_for_url(cookie_url)`（共享 Cookie + 该主机专属 Cookie，按记录顺序），默认头只有 `User-Agent: BROWSER_UA`。**不使用** `auth.proxies`（源码未传 proxy）。
4. `ws_connect(PUSH_URL, heartbeat=None, origin="https://www.xiaohongshu.com")`。`heartbeat=None` 表示 aiohttp 不自动发协议级 ping。aiohttp 默认 `autoping=True`，会对服务端的协议级 ping 自动回 pong。
5. 发送 **握手帧**（§3.5.3），取其 `m`。
6. **等待握手应答**（§3.5.6），`operation="handshake"`，超时 10 秒。
7. 发送 `register("im", "protobuf")` —— **不等待应答**。
8. 若 `room_id is not None`：发送 `register("room", "json")`，再发送 `join_room(room_id)` —— **都不等待应答**。
9. 返回 `self`。

源码注释明确：必须在握手应答（`c=0`）之后才发 register/join，否则后续帧会被服务端以 `3100001 Account has not privilege` 拒绝（`:630-633`）。

#### 3.5.6 `_wait_transport_ack(message_id, *, operation, timeout=10.0)`（`:583-613`）

循环直到截止时间：

- 剩余时间 ≤ 0 → `TimeoutError`（`"<operation> ack not received within <timeout>s"`）。
- `receive()`：若消息类型名不是 `TEXT`（即 CLOSED/CLOSING/ERROR/BINARY/PING/PONG）→ `ConnectionError`。
- 文本 `json.loads` 失败，或不是 `dict`，或 `frame["m"] != message_id` → 把**原始文本**追加到 `_pending_texts`，继续等。
- 匹配后：`ack = (frame["b"] or {}).get("a") or {}`；`ack["c"] != 0` → `ConnectionError`（`"<operation> rejected: c=… m=…"`）；否则返回整个 `frame`。
- 应答中的其他字段（注释提到的 `socketId`）本模块不读取。

#### 3.5.7 发送方法

| 方法 | 行为 | 来源 |
|---|---|---|
| `send_transport_heartbeat()` / `send_state_sync()` | 发送对应帧；未连接抛 `RuntimeError` | `:643-653` |
| `send_heartbeat(room_id, *, profile)` | 发送观众心跳帧 | `:655-658` |
| `send_im(payload, *, command)` | `im_frame(payload, command=command)` 后发送 | `:660-663` |
| `send_room(payload, *, command)` | `command` 必须等于 `"sendMessage"`，否则 `ValueError` | `:786-791` |
| `send_captured_im_frame(frame)` / `send_captured_room_frame(frame)` | 回放整帧，见 §3.5.11 | `:687-718` |

帧封装函数：

- `im_frame(payload, *, command)` = `business_frame("im", payload, command=command, service_id="rrmp.b.i", action=2)`（`:548-559`）。`action=2` 是客户端发出 IM 帧的固定值。
- `room_frame(payload, *, command)`：`command` 必须为 `"sendMessage"`；= `business_frame("room", payload, command=command)`，即 `service_id="rrmp.o.l"`、`action=0`（`:561-570`）。
- `business_frame` 在 `biz` 或 `command` 为空时抛 `ValueError`。

#### 3.5.8 `send_private_message(receiver, content, *, content_type=1)`（`:757-784`）

校验顺序：`receiver` 为空 → `ValueError`；`content is None` → `ValueError`（**空串允许**）；`auth.user_id` 为空 → `ValueError`。

然后调用 `send_chat_message(...)`，参数固定为：

| 参数 | 取值 |
|---|---|
| `mid` | `str(uuid.uuid4())`（带连字符的标准 36 字符形式） |
| `ts` | 当前毫秒时间戳 |
| `token` | `""` |
| `sender` | `str(auth.user_id)` |
| `receiver` | `str(receiver)` |
| `content` | `str(content)` |
| `content_type` | `int(content_type)` |
| `nickname` | `""` |
| `group_chat` | `False` |
| `command` | `None` |
| `ref_id` | `""` |
| `trigger_source` | `1` |

`send_chat_message`（`:734-755`）→ `im_chat_frame`（`:720-732`）：`payload = encode_im_chat_message(…)`；`frame = im_frame(payload, command="sendMessage")`；发送；返回 `{"mid": mid, "frame": frame}`。**不等待回执**，回执通过 `events()` 以 `chatACK` 形式到达。

最终帧：

```
{"v":1,"t":3,"m":<mid>,"b":{"d":{"a":2,"c":"sendMessage","biz":"im","b":<base64(protobuf)>,"e":{},"s":"rrmp.b.i"}}}
```

注意信封的 `m` 与 protobuf 字段 1 `mid` 是**同一个值**（uuid4 字符串），而不是 §3.5.2 的 `message_id()` 格式。

#### 3.5.9 `send_room_text` 与直播间文本载荷

`encode_room_text_payload(*, room_id, room_type, command, nickname, avatar, user_id, content, priority, role)`（`:336-362`）——输出是 **UTF-8 的紧凑 JSON**（不是 protobuf）：

```
{"roomId":<str>,"roomType":<str>,"command":<int>,"customData":<紧凑 JSON 字符串>}
```

`customData` 字符串的内容（键序固定）：
`{"type":"text","priority":<int>,"profile":{"nickname":<str>,"avatar":<str>,"user_id":<str>,"role":<int>},"desc":<content>}`。

`send_room_text(*, room_id, room_type, command, nickname, avatar, user_id, content, priority, role)`（`:793-811`）：未连接抛 `RuntimeError`；构造 `room_text_frame` 并发送；返回 `{"frame": …}`。**不等待应答**。

最终帧：

```
{"v":1,"t":3,"m":<message_id()>,"b":{"d":{"a":0,"c":"sendMessage","biz":"room","b":<base64(JSON UTF-8)>,"e":{},"s":"rrmp.o.l"}}}
```

`command` 的数值含义源码未说明（⚠️ 未确认：应为数字常量，调用方需自行取得；`heartbeat` 中发 `sendMessage` 时使用 `command=1` 是观众心跳，不可类推）。

#### 3.5.10 事件流 `events()` 与解析（`:813-876`）

- 未连接抛 `RuntimeError`。
- 先把 `_pending_texts` 按 FIFO（`pop(0)`）逐条解码产出，再进入 `async for message in ws`。
- 文本消息 → `_decode_text_frame(data)`；非文本消息 → `{"type": <消息类型名>, "data": <原始数据>}`。
- **没有内置任何定时器或自动心跳**（见 §3.5.12）。

`_decode_text_frame(data)`（`:813-865`）返回原始帧 `dict`，并在能解出内容时附加 `frame["decoded"]`：

1. `json.loads` 失败 → 直接返回 `{"raw": data}`。
2. **IM 分支**：若 `frame.b.d.biz == "im"`：
   - `frame.b.d.b` 是非空字符串 → `decoded["im"] = decode_im_one_message(base64 解码)`。
   - `frame.b.d.b` 是列表 → 对每个 `d` 为字符串的元素解 base64 再解码；失败项记为 `{"decode_error": <异常文本>, "envelope": <该元素>}`；`d` 不是字符串的元素记为 `{"decode_error": "item.d is not base64 text", "envelope": …}`。列表非空才写 `decoded["im"]`（此时是列表）。
   - 该分支任何异常 → `decoded["im_error"] = str(异常)`，帧原样保留。
3. **回执兜底**（仅当上一步没有产出 `im`）：若 `frame.b.a.b` 是非空字符串 → `decoded["im"] = decode_im_one_message(base64 解码)`；失败静默忽略。已发送 IM 帧的应答（`t=3`，应答体在 `b.a.b`）就走这里，得到 `{"chatACK": …}`。
4. **直播间分支**：`decode_room_push(frame)` 非空 → `decoded["room"] = [...]`。
5. `decoded` 非空才挂到帧上。

`decode_room_push(frame)`（`:273-333`）：

- 不是映射或 `frame.t != 4` → `[]`；`frame.b.d` 不是映射或 `biz != "room"` → `[]`；`frame.b.d.b` 不是列表 → `[]`。
- 对每个元素：
  - 不是映射 → `{"payload": None, "decode_error": "item is not an object", "envelope": {"raw": <元素>}}`。
  - `d` 不是字符串 → `{"payload": None, "decode_error": "item.d is not base64 text", "envelope": <元素拷贝>}`。
  - base64 → UTF-8 → `json.loads` 任一步失败 → `{"payload": None, "decode_error": <异常文本>, "envelope": …}`。
  - 解出的不是对象 → `{"payload": <原值>, "decode_error": "decoded payload is not an object", "envelope": …}`。
  - 正常：若 `payload.customData` 是字符串则尝试 `json.loads` 就地替换（失败保留原字符串）；返回 `{"payload": <对象>, "event_type": <customData.type；customData 不是映射时取 payload.command>, "envelope": <元素拷贝>}`。
- 任何事件都不丢弃，解码失败也保留在结果里。

事件类型名是服务端数据（`customData.type`），本模块不定义枚举。demo 的展示代码里出现过这些名字及其中文标签（仅作参考，**非协议保证**，`demo.py:41-46`）：`text` 弹幕、`praise` 点赞、`light` 点亮、`gift` 礼物、`come`/`enter`/`enter_room` 进场、`follow` 关注、`share` 分享、`viewer_heart` 心跳、`audience_num` 人气、`room_notify` 通知。

demo 还揭示了入站私信 `payload_json` 的大致形状：含 `sender`，正文在多层嵌套的 `content` 里（可能是 JSON 字符串再包一层，最多剥 6 层，`demo.py:91-109`）。⚠️ 未确认：完整 schema 源码未给出。

#### 3.5.11 抓包回放帧的校验（`_captured_wire_frame`，`:665-685`）

对传入的整帧字符串：非空且是 JSON 对象；`v == 1`；含 `t`、`b`；`b` 是对象且 `b.d` 是对象；`b.d` 含 `a,c,biz,b,e,s` 六键；`b.d.b` 是非空字符串。否则 `ValueError`。通过后**原样发送该字符串（不重新序列化）**。附加约束：IM 帧 `biz == "im"`；直播间帧 `biz == "room"`、`c == "sendMessage"`，且 base64 解出的 JSON 的 `customData.type == "text"`。

#### 3.5.12 心跳

源码提供三个一次性发送方法：`send_transport_heartbeat()`（`{"v":1,"t":0}`）、`send_state_sync()`（`t=2,s=6,b={}`）、`send_heartbeat(room_id, profile=…)`（观众心跳，`t=3`）。

**⚠️ 未确认：心跳周期。** 源码中没有任何自动定时发送逻辑；`connect` 明确 `heartbeat=None`；demo 与 `_run_demo` 也都没有调用这三个方法。`state_sync` 的 docstring 只说“Chrome 在注册房间后周期性发送”（`:506-510`），没有给出间隔。Rust 版必须自行确定周期（建议做成可配置，并用真实连接验证服务端空闲超时）。

#### 3.5.13 `close()`（`:878-882`）

`ws` 非空则关闭 WebSocket；`_session` 存在则关闭会话。两者任一为空都跳过，不抛错。

### 3.6 `XHSLiveAPI._request` —— 签名请求与头部布局（`:896-939`）

签名：`_request(origin, api, *, method="GET", data="", referer="https://www.xiaohongshu.com/", extra_headers=None)`。所有方法都使用默认 `referer`。步骤：

1. `context = auth.next_sign_context(api)`；`b1 = auth.current_b1(context["now"])`。
2. 调签名模块的 `generate_request_params(cookies, api, data, method, user_id, b1, dsl_pair, doc_cookie, tier=context["tier"], sign_context=context, include_client_hints=False, include_trace_headers=(origin != base_url))`，得到 `(headers, cookies, body)`。
   - **参与签名的 `api` 字符串就是 URL 的 path[?query] 部分**，`data` 就是最终发送的 body 字符串（见 §3.7 的“签名 api”列）。
   - body 序列化规则（`xhs_utils/xhs_pc/params.py:528-533`）：`""`/`None` → `""`；`str` → 原样；其他 → 紧凑 JSON（`ensure_ascii=False`）。
   - `include_client_hints=False` 对所有请求生效 → **不发** `sec-ch-ua*` 三个头。
3. `headers["referer"] = referer`；`headers["user-agent"] = BROWSER_UA`。
4. 直播域：在 `referer` 之后插入 `xy-common-params: platform=web`。
5. `extra_headers` 逐个插入：键为 `c_device_id` 时锚点是 `x-xray-traceid`，否则锚点是 `x-s-common`（同名旧头被替换）。
6. `wire_cookies = auth.cookies_for_url(target, cookies)`。
7. 直播域用 `build_pc_live_headers`，消息域用 `build_pc_business_headers` —— 二者都按固定顺序重排头部并做**严格校验**（顺序里没有的键 → `RuntimeError`“wire header contract drift”；缺必需键也报错），并注入 `accept-encoding: gzip, deflate, br, zstd` 与 `cookie: k=v; k=v`（`xhs_utils/xhs_core/http.py:34-83`）。
8. `GET` → 无 body 发送；否则 `POST`，body 为 UTF-8 字节。
9. 把响应的 Set-Cookie 并回 Auth（`update_cookies(updates, source_url=target)`，保留主机专属的 `acw_tc`）。
10. 返回 `response.json()`。

头部最终顺序（传输层 `curl_cffi`，`impersonate=chrome146`，`http_version=v2tls`，`default_headers=False`；`xhs_utils/xhs_pc/http.py:10-29`）：

**直播域 GET**（`xhs_utils/xhs_pc/params.py:87-92`）：
`referer, xy-common-params, x-t, x-s-common, [x-ratelimit-meta], accept, x-s, user-agent, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`

**直播域 POST**（`:81-86`）：同上，但在 `x-ratelimit-meta` 之后多一个 `content-type`。

**消息域 GET**（`:69-74`；带 `c_device_id` 时用 `:75-80`）：
`referer, x-xray-traceid, [c_device_id], x-t, x-b3-traceid, x-s-common, user-agent, accept, x-s, accept-encoding, accept-language, cookie, origin, priority, sec-fetch-dest, sec-fetch-mode, sec-fetch-site`

**消息域 POST**（`:63-68`）：同 GET，但 `content-type` 位于 `accept` 与 `x-s` 之间；无 body 的 POST（`get_web_config`）没有 `content-type`，传输层显式抑制 libcurl 的默认 Content-Type（`xhs_core/http.py:140-154`）。

固定取值（`params.py:13-14, 377-402`）：`accept: application/json, text/plain, */*`；`accept-language: zh-CN,zh;q=0.9,en;q=0.8,zh-TW;q=0.7,ja;q=0.6`；`accept-encoding: gzip, deflate, br, zstd`；`origin: https://www.xiaohongshu.com`；`priority: u=1, i`；`sec-fetch-dest: empty`；`sec-fetch-mode: cors`；`sec-fetch-site: same-site`；`content-type: application/json;charset=UTF-8`（除非被 `extra_headers` 覆盖）。

> **⚠️ 静态分析发现（未执行验证）：按当前提交源码，所有直播域 HTTP 请求会在第 7 步抛 `RuntimeError`。**
> 原因链：`generate_headers` 无条件写入 `headers['x-b3-traceid']`（`xhs_utils/xhs_pc/params.py:522`），即使 `include_trace_headers=False`；而 `PC_LIVE_GET/POST_HEADER_ORDER` 不含 `x-b3-traceid`，`build_pc_live_headers` 的 `optional` 也不含它（`params.py:483-498`）→ 严格校验把它判为 `unexpected`。`build_pc_live_headers` 的 docstring 与顺序表都表明**意图是直播域不发任何 trace 头**（`params.py:484-489`）。
> Rust 版建议按**意图**实现（直播域不带 `x-b3-traceid` / `x-xray-traceid`），但这是一个需要人工确认的决策点。

### 3.7 直播域方法清单（`origin = https://live-room.xiaohongshu.com`）

“签名 api”即传给签名器并拼在 origin 后的字符串。`splice_str` 总是输出 `path + "?" + urlencode(params)`，**即使 params 为空也带 `?`**（`params.py:566-570`）。

| 方法 | HTTP | 路径 / 查询（按此顺序） | 签名 api | 附加头 | 默认参数 | 来源 |
|---|---|---|---|---|---|---|
| `list_categories()` | GET | `/api/sns/red/live/web/feed/category?` | 同左 | — | — | `:941-945` |
| `square_feed(*, source=13, category="", pre_source="", size=27, image_formats=("jpg","webp","avif"))` | GET | `/api/sns/red/live/web/feed/v1/squarefeed?source=&category=&pre_source=&extra_info=&size=` | 同左 | — | `category`、`pre_source` 用 `quote(safe="")`（`/` 也编码）；`extra_info` = 紧凑 JSON `{"image_formats":[…]}` 再 `quote(safe=":,")`（保留 `:` `,`，编码 `/` `{` `}` `"` `[` `]`） | `:947-957` |
| `current_room_info(room_id, *, request_user_id=None, source="web_live", client_type=1)` | GET | `/api/sns/red/live/web/v1/room/current_room_info?room_id=&request_user_id=&source=&client_type=` | 同左 | `x-ratelimit-meta: roomId=<room_id>` | `request_user_id` 为 `None` 时取 `auth.user_id`；两者都必填非空 | `:959-971` |
| `join_room(room_id, *, view_session_id=None, host_id="", source="web_live", pre_source="pc_web", client_type=1, app_id=1)` | POST | `/api/sns/red/live/web/v1/center/room/join/room` | 同左 | `x-ratelimit-meta: roomId=<room_id>[&hostId=<host_id>]`（`host_id` 非空才加） | body 键序 `room_id, source, pre_source, client_type, app_id, view_session_id`；`view_session_id` 为空时合成 `<user_id>-<毫秒>`（连字符） | `:973-988` |
| `viewer_heart(room_id, host_id, heart_duration, view_session_id=None, *, source="web_feed", pre_source="")` | POST | `/api/sns/red/live/v1/web/room_user/viewer_heart` | 同左 | — | body 键序 `room_id, host_id, heart_duration(int), source, pre_source, view_session_id`；合成值是 `<user_id>_<毫秒>`（**下划线**，与 join 不同） | `:990-1024` |
| `join_business_base_info(room_id, *, host_id="", source="web_live")` | GET | `/api/sns/red/live/web/v1/room/join_business_base_info?room_id=&source=` | 同左 | `x-ratelimit-meta`（同 join 的格式） | | `:1026-1030` |
| `user_card(user_id, room_id, *, query_room_id=None, force_host_view=True, source="web_live")` | GET | `/api/sns/red/live/web/<room_id>/user_card?user_id=&room_id=&force_host_view=&source=` | 同左 | — | `room_id` 直接嵌在路径段（不编码）；查询里的 `room_id` 取 `query_room_id or room_id`；`force_host_view` 输出 `"true"/"false"` | `:1032-1036` |
| `join_comment_info(room_id, *, source="web_live", pre_source="pc_web", track_id="", client_type=1, host_id="")` | GET | `/api/sns/red/live/web/v1/room/join_comment_info?room_id=&source=&pre_source=&track_id=&client_type=` | 同左 | `x-ratelimit-meta` | | `:1038-1045` |
| `aggregate_business_info(room_id, host_id, *, client_type=1)` | GET | `/api/sns/red/live/web/v1/room/aggregate_business_info?room_id=&host_id=&client_type=` | 同左 | `x-ratelimit-meta: roomId=<room_id>&hostId=<host_id>` | | `:1047-1050` |
| `resource_by_id(source_id)` | GET | `/api/sns/red/live/web/resource_by_id?source_id=` | 同左 | — | 必填非空 | `:1052-1065` |
| `gift_panel(host_id, room_id, *, scene="web_gift_panel")` | GET | `/api/sns/red/live/web/gift/v1/gift_panel?host_id=&room_id=&scene=` | 同左 | — | `host_id`、`room_id` 必填非空。只读目录，不发礼物 | `:1067-1080` |
| `charge_panel(*, biz_scene="web_charge_panel")` | GET | `/api/sns/red/live/web/pay/v1/charge_panel?biz_scene=` | 同左 | — | 必填非空。只读 | `:1082-1094` |
| `user_violation()` | GET | `/api/sns/red/live/web/comment/v1/user_violation`（**无 `?`**） | 同左 | — | | `:1096-1102` |
| `send_comment(room_id, comment, *, host_id, source="web_live", client_type=1)` | POST | `/api/sns/v1/live/web/interaction/send_comment` | 同左 | `x-ratelimit-meta: roomId=<room_id>&hostId=<host_id>` | body 键序 `room_id, comment, source, client_type`；三者必填（`comment` 仅拒 `None`） | `:1104-1127` |
| `mic_relation(room_id, user_ids, *, sequence, client_type=1, app_id=1, source="web_live")` | POST | `/api/sns/red/live/web/v1/line/mic_relation` | 同左 | — | body 键序 `room_id, user_ids[str…], client_type, app_id, source, sequence`；`user_ids` 不能为空 | `:1129-1161` |

URL 编码说明：`urlencode`（`quote_plus`）空格→`+`、`/`→`%2F`、非 ASCII→UTF-8 百分号大写；非字符串值用 `str()`。POST body 均为紧凑 JSON（`ensure_ascii=False`）。

### 3.8 消息域方法清单（`origin = https://edith.xiaohongshu.com`）

| 方法 | HTTP | 路径 / 查询 | body / 附加头 | 来源 |
|---|---|---|---|---|
| `get_chats(*, limit=100, complete=True, page=0, source="pc")` | GET | `/api/im/web/v3/chats?limit=&complete=&page=&source=`（`complete` 为 `"true"/"false"`） | | `:1191-1193` |
| `get_group_chats(…同上)` | GET | `/api/im/web/chats/group?limit=&complete=&page=&source=` | | `:1195-1197` |
| `get_chat_info(chat_user_ids)` | GET | `/api/im/web/v3/chats/info?chat_user_ids=a,b`（列表用 `,` 连接） | | `:1199-1201` |
| `get_message_history(chat_user_id, *, last_id=0, start_id=0, limit=30)` | GET | `/api/im/web/messages/history?chat_user_id=&last_id=&start_id=&limit=` | | `:1203-1205` |
| `get_following(*, page=1, size=200)` | GET | `/api/im/web/users/following/all?page=&size=` | | `:1207-1208` |
| `get_unread()` | GET | `/api/im/web/chat/get_unread` | | `:1210-1211` |
| `get_unread_count()` | GET | `/api/sns/web/unread_count` | | `:1213-1220` |
| `get_web_config()` | POST | `/api/sns/web/v1/config` | 空 body，无 `content-type` | `:1222-1224` |
| `get_system_config()` | GET | `/api/sns/web/v1/system/config` | | `:1226-1228` |
| `get_user_me()` | GET | `/api/sns/web/v2/user/me` | | `:1230-1232` |
| `get_recent_chats()` | GET | `/api/sns/v1/im/web/get_recent_chats` | | `:1234-1236` |
| `get_emoji_config()` | GET | `/api/im/web/emoji/config` | | `:1238-1239` |
| `get_redmoji_version()` | GET | `/api/im/redmoji/version` | | `:1241-1243` |
| `get_message_config(*, register_time)` | GET | `/api/sns/v2/message/config?register_time=` | | `:1254-1260` |
| `voice_convert(params)` | GET | `/api/im/web/voice_convert?` + `urlencode(params)` | | `:1262-1269` |
| `get_all_offline_messages(params)` | GET | `/api/im/web/v2/messages/offline?` + `urlencode(params)` | | `:1271-1277` |
| `report_offline_message_ack(params)` | POST | `/api/im/web/v2/messages/ack` | JSON；`content-type: application/json; charset=utf-8` | `:1279-1287` |
| `get_group_message_history(params)` | GET | `/api/im/web/red/group/messages/history?` + `urlencode(params)` | | `:1289-1295` |
| `revoke_message(params)` | POST | `/api/im/web/messages/revoke` | JSON | `:1297-1301` |
| `revoke_group_all_message(params)` | POST | `/api/im/web/v1/group/remove_all_message` | JSON | `:1303-1307` |
| `report_total_unread(params)` | POST | `/api/im/web/v2/messages/total_unread` | JSON；`content-type: application/json; charset=utf-8` | `:1309-1317` |
| `get_message_location_list(params)` | GET | `/api/im/web/v2/messages/location/list?` + `urlencode(params)` | | `:1319-1325` |
| `report_message_location_read(params)` | POST | `/api/im/web/v2/messages/location/read` | JSON；`content-type: application/json; charset=utf-8` | `:1327-1335` |
| `add_personal_emoji(params)` | POST | `/api/im/web/v1/smiles/add` | body 为 `urlencode(params, doseq=True)` 字符串；`content-type: application/x-www-form-urlencoded; charset=utf-8` | `:1337-1347` |
| `delete_personal_emoji(params)` | POST | `/api/im/web/v1/smiles/delete` | JSON；`content-type: application/json` | `:1349-1354` |
| `get_smile_file_id()` | GET | `/api/im/web/v1/smiles/file_id` | | `:1356-1357` |
| `get_stick_top_messages(params)` | GET | `/api/im/web/v1/group/stick_top/messages?` + `urlencode(params)` | | `:1359-1365` |
| `delete_message(params)` | GET | `/api/sns/v6/message/web/delete_msg?` + `urlencode(params)` | | `:1367-1373` |
| `send_captured_short_link_message(message)` | POST | `/api/im/web/short_link/send_message` | body `{"message":<message>}`；`message` 必须是非空字符串 | `:1375-1386` |
| `send_short_link_message(receiver, content, *, content_type=1)` | POST | 同上 | 见 §3.9 | `:1388-1417` |
| `get_celestial_lt()` | GET | `/api/sns/web/v1/celestial/lt` | `c_device_id: <设备 ID>`（插在 `x-xray-traceid` 后） | `:1419-1460` |
| `detect_message_policy(*, source="discovery")` | GET | `/api/sns/v6/message/web/detect?source=` | | `:1462-1463` |
| `mark_messages_read(chat_list, *, chat_total_unread_count=0, mute_chat_total_unread_count=0, stranger_total_unread_count=0)` | POST | `/api/im/web/v2/messages/read` | `content-type: application/json; charset=UTF-8`；body 键序 `chat_list, chat_total_unread_count, mute_chat_total_unread_count, stranger_total_unread_count` | `:1465-1490` |

`params` 型入参的规则（`_captured_params`，`:1245-1252`）：必须是非空映射，原样拷贝（保持调用方的键顺序，因为它决定 query/body 字节）。

`mark_messages_read` 的 `chat_list` 每项必须含 `chat_id, read_store_id, unread_count, type, need_rm_offline` 五键，缺则 `ValueError`；输出时这五键按此顺序排前，其余键跟后。

### 3.9 HTTP 私信兜底：`send_short_link_message`（RSA PKCS#1 v1.5）

1. 校验与 `send_private_message` 相同（`receiver` 非空、`content` 非 `None`、`auth.user_id` 非空）。
2. 明文 = `encode_im_chat_message(…)`，参数与 §3.5.8 的表**完全相同**（`mid=uuid4`、`ts=毫秒`、`token=""`、`sender=auth.user_id`、`receiver`、`content`、`content_type=int(content_type)`、`nickname=""`、`group_chat=False`、`command=None`、`ref_id=""`、`trigger_source=1`）（`:1402-1415`）。
3. `rsa_encrypt_short_link_payload(payload)`（`:58-71`）—— RSAES-PKCS1-v1_5：
   - 按 117 字节切片：`for offset in range(0, len, 117)`，`chunk = raw[offset:offset+117]`。
   - 每片：`padding_length = 128 - len(chunk) - 3`；`PS` = 密码学随机**非零**字节（`secrets.token_bytes` 反复取直到凑够，丢弃 0x00）恰好 `padding_length` 个。
   - `EM = 0x00 || 0x02 || PS || 0x00 || chunk`（128 字节）。
   - `c = int(EM, big) ^ 65537 mod N`；输出 `c` 的 128 字节大端表示。
   - 所有片的输出直接拼接。
4. `encrypted.decode("latin-1")` → 每个密文字节变成码点相同的字符（U+0000..U+00FF）。
5. body = 紧凑 JSON（`ensure_ascii=False`）`{"message": <上一步的字符串>}`，再 **UTF-8 编码**发出。注意：线上的 body 不是原始密文字节，而是“每字节 → 同码点字符 → UTF-8”的膨胀编码（0x80-0xFF 各占 2 字节；`"` 与 `\` 被 JSON 转义为 `\"`、`\\`；码点 < 0x20 的控制字符按 Python `json` 规则转义——`\n \r \t \b \f` 用短转义，其余用 `\u00xx` 小写十六进制；0x7F 不转义）。Rust 写法：`cipher.iter().map(|&b| b as char).collect::<String>()` 后交给 JSON 序列化器（`serde_json` 对这一字符集的转义规则与 Python 一致）。
6. 签名的 `data` 就是这个 JSON 字符串。`content-type: application/json;charset=UTF-8`。

**`content_type` 的限制**：源码中**没有**对 `content_type` 做任何白名单或范围校验，任意整数都会被编码为字段 7 的 varint；默认值 `1`。README 声明“发送端仅支持文本消息，不会发送礼物”（`README.md:375`），代码层面的体现是：只构造 `content_type=1` 的文本消息、`command=None`，没有图片/表情等类型的构造路径。⚠️ 未确认：`content_type` 其他取值的服务端含义在源码中没有任何说明。

### 3.10 RWP 令牌刷新与一键连接

`get_celestial_lt()`（`:1419-1460`）：

1. `device_id` ← `auth.session_storage["XHS_TAB_DEVICE_ID"]`，为空回退 `auth.profile.session.tab_device_id`；仍为空 → `ValueError`。
2. GET `/api/sns/web/v1/celestial/lt`（消息域），附加头 `c_device_id`。
3. `data = (result or {}).get("data") or {}`。
4. `ttl = data.get("expiredTime", data.get("expired_time"))`；存在则 `expires = now_ms + (int(ttl) * 1000) // 2`（**只取 TTL 的一半**，转换失败则 `None`）。
5. `token = {"aLt": data.get("aLt", data.get("a_lt", "")), "rLt": data.get("rLt", data.get("r_lt", "")), "expiredAt": expires, "uid": auth.user_id}`，键序 `aLt, rLt, expiredAt, uid`。
6. `aLt` 非空时，把 `token` 写成紧凑 JSON 字符串存入 `auth.local_storage["RWP_LOGIN_TOKEN"]`（经 `update_runtime_state`，会同步到 `profile.session.rwp_login_token`）。
7. 返回原始响应对象。

⚠️ 未确认：服务端实际返回的键名是驼峰还是下划线，源码两者都兼容；`ttl` 的单位按“秒”处理，未在源码中注明。

`connect_push_from_storage(*, room_id=None)`（`:1175-1188`）：`from_auth_storage` → 若 `sid` 为空则调用 `get_celestial_lt()` 再重新 `from_auth_storage` → `connect(room_id)`。

`connect_push(*, sid, room_id=None, device_id="", fingerprint="")`（`:1163-1173`）：用显式参数构造（`uid=auth.user_id`）并 `connect`。

---

## 4. 边界与异常

| 场景 | 行为 |
|---|---|
| `connect` 时四个状态值任一为空 | `ValueError` |
| 握手 10 秒内无匹配应答 | `TimeoutError` |
| 握手期间收到非文本帧 | `ConnectionError` |
| 握手应答 `c != 0` | `ConnectionError`（含 `c`、`m`） |
| 等待应答时收到的无关帧 | 缓冲，稍后由 `events()` 先产出 |
| 未连接就发送 / `events()` | `RuntimeError` |
| protobuf 解码：线型非 0/2、varint 超 64 位、截断 | `ValueError` |
| IM 帧不含外层字段 4/5 | `decode_im_one_message` 抛 `ValueError`；`_decode_text_frame` 在列表分支把它记成 `decode_error` 项，在字符串分支记成 `im_error` |
| 直播间推送里某条解码失败 | 不丢，返回 `payload=None + decode_error + envelope` |
| `room_frame`/`send_room` 的 `command != "sendMessage"` | `ValueError`（源码刻意只开放文本弹幕） |
| 直播域头部契约（见 §3.6 警告框） | `RuntimeError` |
| HTTP 层 | 超时 15 秒；`response.json()` 解析失败直接抛出；不重试 |
| `RWP_LOGIN_TOKEN.uid` 与 `auth.user_id` 不一致 | `ValueError` |
| `XHSLiveAPI(auth)` 的 `auth` 不是 `XHSPcAuth` | `TypeError` |

---

## 5. 重写注意

1. **保序 JSON 是硬性要求**：信封、握手体、业务帧 `b.d`、HTTP body 的键顺序都参与签名或作为线上字节。不要用默认 `HashMap`。
2. **protobuf 必须手写且“不省略默认值”**：所有字段无条件输出，与 docstring 相反。
3. **两种消息 ID**：RWP 信封 `m` 用 `message_id()`（14 hex + `-` + 11 hex）；私信 protobuf `mid` 用完整 uuid4。二者在私信帧里是同一个 uuid4。
4. **握手必须串行等待应答**，再发 register/join；register/join 不等待。
5. **WebSocket 传输层与 HTTP 不同**：WS 用 aiohttp（Python 默认 TLS 栈，非 Chrome 指纹；不走 `auth.proxies`）。Rust 用 `tokio-tungstenite` 时需显式设置 `Origin: https://www.xiaohongshu.com` 与 `User-Agent`，并保持对协议级 ping 的自动 pong。⚠️ 未确认：握手 HTTP 请求头的顺序与 aiohttp 自动附加的默认头（如 `Accept`、`Accept-Encoding`）由库决定，源码未规定。
6. **心跳周期需自定**（§3.5.12），建议 `transport heartbeat`、`state sync`、`viewer heartbeat` 三者都做成可配置定时任务。
7. **直播域 `x-b3-traceid` 决策**（§3.6 警告框）：实现前先定夺“按意图省略”还是“复刻故障”。
8. **UA 一致性**：本模块把 `user-agent` 强制为 `BROWSER_UA`（Chrome/155），而 `X-S-Common` 内的 UA 取自 release 配置；仅当 webBuild 为 `6.32.2` 时二者不一致（`state.py:447-472`）。默认配置下一致。
9. `splice_str` 的尾随 `?`、`quote` 的 `safe` 差异、`urlencode` 的 `+`，都要逐字节对齐。
10. HTTP 空字符串 body 的 POST 不能带 `Content-Type`。
11. RSA：1024 位模数、`e=65537`、PKCS#1 v1.5 type 2 填充、PS 非零随机；密文以 latin-1→UTF-8 方式进 JSON。
12. 签名 `data` 对 GET 是 `""`；对 POST 是最终 body 字符串（含表单字符串）。

---

## 6. 来源索引

| 主题 | 来源 |
|---|---|
| 常量、UA、RSA 常量 | `apis/xhs_live.py:30-46` |
| 通用函数 | `xhs_live.py:49-78, 365-380` |
| protobuf 原语 | `xhs_live.py:81-152` |
| 消息编码器 | `xhs_live.py:155-193, 336-362` |
| 消息解码器 | `xhs_live.py:196-270` |
| 直播间推送解码 | `xhs_live.py:273-333` |
| `XHSWebSocket` 全部 | `xhs_live.py:383-882`（握手 `:469-488`，连接 `:615-641`，应答等待 `:583-613`，事件 `:813-876`，关闭 `:878-882`） |
| `XHSLiveAPI._request` | `xhs_live.py:896-939` |
| 直播域方法 | `xhs_live.py:941-1188` |
| 消息域方法 | `xhs_live.py:1191-1490` |
| RSA 兜底 | `xhs_live.py:58-71, 1375-1417` |
| 令牌刷新 | `xhs_live.py:1419-1460` |
| 演示 | `xhs_live.py:1501-1526`；`demo.py:41-153, 182-215` |
| 平台 origin | `xhs_utils/xhs_core/auth.py:54-68` |
| 头部模板、顺序表、`splice_str`、body 序列化 | `xhs_utils/xhs_pc/params.py:13-14, 63-92, 362-402, 434-498, 519-533, 566-570` |
| 头部严格校验与注入 | `xhs_utils/xhs_core/http.py:21-83` |
| 传输默认值 | `xhs_utils/xhs_pc/http.py:10-29`；`xhs_utils/xhs_core/http.py:16-18, 136-168` |
| storage 值的生成 | `xhs_utils/xhs_pc/state.py:313-323, 429-433, 709-731` |
| Auth 侧存储合并 | `xhs_utils/xhs_pc/auth.py:264-267, 338-377` |
| 主机专属 Cookie | `xhs_utils/xhs_core/cookies.py:10, 115-145` |
| 超时 | `xhs_utils/http_util.py:1` |
| 文本限制声明 | `README.md:375` |
