# 11 · JS 运行时：Python ↔ Node 调用协议

> 参考仓库：`/Users/kabishou11/媒体运营/_ref/Spider_XHS` @ `7b5a8f3`。`路径:行号` 相对仓库根目录。
> 标注约定：**[已确认]** 直接读自源码；**⚠️ 未确认** 推断或需实测。

---

## 1. 概述

所有签名/指纹算法只在 Node.js 里实现（`xhs_utils/xhs_core/js/` 为唯一实现，`xhs_pc/js`、`xhs_creator/js` 只放模板与薄封装）。Python 侧每个「生成一次签名」的动作 = **拼一个 JSON → 启动一个 `node` 子进程 → 解析 stdout 的一行 JSON**。没有常驻进程、没有 IPC、没有 stdin 交互（除 `websectiga_cli.js`）。

三个适配模块：

| 模块 | 职责 | 面向 |
|---|---|---|
| `xhs_utils/xhs_core/runtime.py` | 通用 `run_node_json()`（stdin 喂 JSON）与 core 版 `generate_websectiga()` | 被 Creator `runtime.py` 再导出；`run_node_json` 当前只被本文件的 `generate_websectiga` 调用 |
| `xhs_utils/xhs_pc/runtime.py` | PC 全部 Node 调用：b1、签名、webSsk 握手/解密、websectiga、profileData | `XHSPcAuth` / `XHSLoginApi` / `XHS_Apis` |
| `xhs_utils/xhs_creator/runtime.py` | Creator：b1、签名、profileData；再导出 core 的 `generate_websectiga` | `XHSCreatorAuth` / `XHSCreatorLoginApi` |
| `xhs_utils/xhs_pc/params.py::generate_x_rap_param` | RAP CLI 调用（直接写在 params 里） | `XHS_Apis`、`XHS_Creator_Apis.post_note` |

另有两条**不经 subprocess** 的 JS 调用：PyExecJS（`xhs_utils/xhs_creator_util.py`）。

---

## 2. 输入与输出（Python 函数签名）

### 2.1 `xhs_utils/xhs_core/runtime.py`

| 函数 | 签名 | 返回 | 默认超时 | 行 |
|---|---|---|---|---|
| `run_node_json` | `(argv: list[str], *, stdin_payload=None, timeout: int = 30) -> dict` | stdout 末行 JSON | 30s | :17-51 |
| `generate_websectiga` | `(scripting_code: str, *, profile: Mapping \| None = None) -> str` | 64 位小写 hex | 30s | :54-84 |

### 2.2 `xhs_utils/xhs_pc/runtime.py`

| 函数 | 签名 | 返回 | 默认超时 | 行 |
|---|---|---|---|---|
| `generate_b1` | `(options: Mapping \| None = None, timeout: float = 10.0) -> str` | b1 字符串 | 10s | :39-67 |
| `run_signer` | `(api: str, data: Any = '', *, a1: str, cookie: str, b1: str \| None, dsl_pair: str, tier: str, sign_context: Mapping, timeout: float = 30.0) -> dict \| None` | 结果 dict 或 **`None`** | 30s | :70-161 |
| `_run_web_ssk` | `(payload: Mapping, timeout: float = 10.0) -> dict`（私有） | 结果 dict | 10s | :164-189 |
| `create_web_ssk_handshake` | `(timeout: float = 10.0) -> dict` | `{'private_key_base64', 'client_public_key_base64'}` | 10s | :192-197 |
| `accept_web_ssk` | `(private_key_base64: str, encrypted_ssk_base64: str, timeout: float = 10.0) -> str` | `ssk_base64` | 10s | :200-214 |
| `generate_websectiga` | `(scripting_code: str, *, profile=None, timeout: float = 20.0) -> str` | 64 位 hex（**保留 JS 输出大小写**） | 20s | :217-269 |
| `generate_profile_data` | `(*, fields=None, timestamp_ms=None, ets=None, document_cookie=None, time_origin=None, i12_seed=None, telemetry_fi=None, exact_fields=False, timeout: float = 10.0) -> str` | hex 字符串 | 10s | :272-343 |

### 2.3 `xhs_utils/xhs_creator/runtime.py`

| 函数 | 签名 | 返回 | 默认超时 | 行 |
|---|---|---|---|---|
| `_run_node` | `(argv: list[str], *, timeout: float) -> CompletedProcess`（私有） | 原始进程结果 | — | :36-48 |
| `generate_b1` | `(options=None, timeout: float = 10.0) -> str` | b1 | 10s | :51-65 |
| `run_signer` | `(api, data='', *, cookie, b1, dsl_pair, tier, sign_context, timeout: float = 30.0) -> dict` | 结果 dict（**失败抛异常，不返回 None**） | 30s | :68-158 |
| `generate_profile_data` | `(options: Mapping, timeout: float = 10.0) -> str` | hex | 10s | :161-181 |
| `generate_websectiga` | 从 `xhs_core.runtime` 再导入（:16），签名同 core 版（30s） | | | |

### 2.4 `xhs_utils/xhs_pc/params.py`

| 函数 | 签名 | 返回 | 超时 | 行 |
|---|---|---|---|---|
| `generate_x_rap_param` | `(api, data, app_id=None, fingerprint_hex: str = '') -> str` | `ByQ…` 字符串 | 30s | :250-281 |

---

## 3. 精确规则

### 3.1 子进程通用约定 **[已确认]**

| 项 | PC / Creator 适配（`subprocess.run`） | core `run_node_json` | `generate_x_rap_param` |
|---|---|---|---|
| 可执行 | `argv[0] == 'node'`（依赖 `PATH`） | 同 | 同 |
| 脚本 | `argv[1]` 绝对路径 | `argv[1]` | `argv[1]` |
| `cwd` | PC：`_JS_DIR = xhs_utils/xhs_pc/js`（:20, 53, 126, 173, 248, 317）；Creator：`os.path.dirname(argv[1])`（脚本所在目录，:43） | `os.path.dirname(argv[1])`（:32） | `os.path.dirname(_RAP_CLI)`（:274） |
| 输入通道 | argv（`sign.js` 可 `@file`） | **stdin**（`json.dumps(payload, ensure_ascii=False)`，无 `separators` → 带空格） | argv |
| `capture_output` | `True` | `True` | `True` |
| 文本解码 | `text=True, encoding='utf-8', errors='replace'` | 仅 `text=True`（**跟随系统 locale**，未显式 utf-8） | 仅 `text=True`（同上） |
| `input=` | 不传（子进程 stdin 为空） | `input=input_text` | 不传 |
| 环境变量 | 不设置（继承父进程） | 同 | 同 |
| 进程生命周期 | 每次调用一个新进程，无复用 | 同 | 同 |

⚠️ 未确认：Windows 下 `text=True` 且无 `encoding` 的两处（core `run_node_json`、`generate_x_rap_param`）是否因 locale（GBK）导致含非 ASCII 的 argv/stdin/stdout 解码错误；上游注释只针对 argv 长度（见 §3.4），未提及编码。

### 3.2 core `run_node_json`（xhs_utils/xhs_core/runtime.py:17-51）**[已确认]**

```
input_text = None
if stdin_payload is not None: input_text = json.dumps(stdin_payload, ensure_ascii=False)   # 默认分隔符 ", " / ": "
try:
    proc = subprocess.run(argv, input=input_text, capture_output=True, text=True,
                          cwd=dirname(argv[1]) if len(argv) > 1 else None, timeout=timeout)
except (OSError, TimeoutExpired) as exc:
    raise RuntimeError(f'Node runtime failed to start: {exc}')
if proc.returncode != 0:
    message = (proc.stderr or proc.stdout or '').strip()
    lines = message.splitlines()
    if len(lines) > 12: message = '\n'.join(lines[-12:])        # 只留末 12 行（vm 会先打印整条单行 JSVMP 源码）
    raise RuntimeError(f'Node runtime failed: {message[-2000:]}')   # 再截末 2000 字符
output = (proc.stdout or '').strip().splitlines()
if not output: raise RuntimeError('Node runtime returned no output')
try: return json.loads(output[-1])                                  # 取最后一行
except JSONDecodeError as exc:
    raise RuntimeError(f'Node runtime returned invalid JSON: {output[-1][:300]}')
```

### 3.3 core `generate_websectiga`（:54-84）**[已确认]**

- 先检查 `_WEBSECTIGA_CLI`（`xhs_core/js/websectiga_cli.js`）存在，否则 `RuntimeError(f'websectiga runtime missing: {path}')`。
- 调 `run_node_json(['node', _WEBSECTIGA_CLI], stdin_payload={…}, timeout=30)`，payload 键（固定 4 个，插入顺序）：

| 键 | 值 |
|---|---|
| `code` | `str(scripting_code or '')` |
| `userAgent` | `profile.get('userAgent') or ''` |
| `platform` | `profile.get('platform') or 'Win32'` |
| `pageUrl` | `profile.get('pageUrl') or 'https://creator.xiaohongshu.com/login'` |

- 输出门禁：`token = str(result.get('websectiga') or '')`；须 `fullmatch ^[0-9a-f]{64}$`（`re.I`），否则 `RuntimeError('websectiga runtime output invalid')`；返回 `token.lower()`。
- 无「代码长度 ≥ 1000」的 Python 侧检查（JS 侧有，见 §3.9）；无 `timeoutMs`。

### 3.4 参数阈值：argv 还是 `@file` **[已确认]**

| 调用 | 规则 | 阈值 |
|---|---|---|
| PC `run_signer`（xhs_pc/runtime.py:112-119） | `arg = json.dumps(payload, ensure_ascii=False)`；**`len(arg) <= 8000` → 直接作 argv[2]**；否则写临时文件（`tempfile.mkstemp(prefix='xhs_sign_', suffix='.json')`，utf-8），`argv[2] = '@' + path`；`finally` 中 `os.unlink` | **8000 字符**（按 Python `str` 长度，即码点数） |
| Creator `run_signer`（xhs_creator/runtime.py:128-138） | **始终**写临时文件：`tempfile.NamedTemporaryFile(mode='w', encoding='utf-8', suffix='.json', delete=False)`，`json.dump(payload, ensure_ascii=False, separators=(',', ':'))`，`argv[2] = f'@{path}'`；`finally` 中 `os.remove` | 无阈值 |
| PC `generate_b1` / Creator `generate_b1` | 始终 argv：`['node', _B1_JS, '--generate', json.dumps(options, ensure_ascii=False, separators=(',', ':'))]` | 无 |
| PC `generate_profile_data` | 始终 argv：`['node', _PROFILE_JS, json.dumps(payload, ensure_ascii=False, separators=(',', ':'))]` | 无 |
| Creator `generate_profile_data` | 同上 | 无 |
| `_run_web_ssk` | `['node', _WEB_SSK_JS, json.dumps(payload, separators=(',', ':'))]`（**无 `ensure_ascii=False`**） | 无 |
| `generate_x_rap_param` | `['node', _RAP_CLI, api, body]` + 可选第 5、6 参（见 §3.10） | 无 |
| `websectiga_cli.js` | 无参；JSON 走 stdin | — |

源码注释（xhs_pc/runtime.py:110-111）：Windows `CreateProcess` 命令行约 32K 上限，webprofile 的 `profileData`（36K hex）必须走 `@file`，否则 `WinError 206`。

### 3.5 PC `run_signer`（xhs_utils/xhs_pc/runtime.py:70-161）**[已确认]**

**前置校验（全部返回 `None`，不抛）**：
1. `_SIGN_JS` 不存在、`cookie` 为空、或 `'a1=' not in cookie` → `None`。
2. `tier not in _TIER_GATE` → `None`。`_TIER_GATE`（:30-34，逐字）：

```
'0101': ('mns0101_', 205)
'0201': ('mns0201_', 208)
'0301': ('mns0301_', 200)
```

3. `sign_context` 缺 `('loadts', 'seq', 'envConst', 'envFpTail', 'webBuild')` 任一 → `None`。

**payload 键序**（即 `@file`/argv 中 JSON 的键顺序，:92-108）：

```
api, data, cookie, a1, b1, dslPair, tier,
[now, version, loadts, seq, envConst, envFpTail, webBuild, signVersion, appId, platform, deviceTag, webSsk]  # 仅 context 中存在的键，按此顺序
```

- `b1`: `'' if b1 is None else str(b1)`（注释 :97-98：空串是浏览器冷登录真实状态；`None` 留给未显式提供的调用方）。
- `data`: 原样（通常是已序列化的紧凑 JSON 字符串；`generate_xs_xs_common` 传入的 `data` 来自 `generate_headers` 的返回值）。
- PC 的 `next_sign_context()`（xhs_pc/state.py:559-607）产出 `tier, now, version, loadts, seq, envConst, envFpTail, webBuild, signVersion, appId, platform, userAgent, secChUa[, webSsk]` —— **没有 `deviceTag`**，因此 PC 签名的 `deviceTag` 由 JS 默认为 `'a3'`。`webSsk` 是 `local_storage['webSsk']` 的原字符串（`{"xhs-pc-web":"<44字符base64>"}`）。
- 序列化：`json.dumps(payload, ensure_ascii=False)`，**默认分隔符**（`", "` 与 `": "`，带空格）。

**进程调用**：`subprocess.run(['node', _SIGN_JS, sign_arg], capture_output=True, text=True, timeout=timeout, cwd=_JS_DIR, encoding='utf-8', errors='replace')`。`OSError`/`TimeoutExpired` → **返回 `None`**（:130-131）。

**输出解析**（:138-161）：`returncode != 0` → `None`。把 stdout 按行切开、去空白、去空行，**从最后一行往前**找：以 `{` 开头且含 `"x3"` 的行 → `json.loads`；对第一个这样的行做门禁：
- `result.get('xs')` 非空，且 `x3.startswith(required_prefix)` 且 `len(x3) == required_length`（`_TIER_GATE[tier]`）→ `result['len'] = len(x3)`；`result['prefix'] = x3[:12]`；返回 `result`。
- 否则 **立即返回 `None`**（不再往前找更早的行）。
- 没有这样的行 → `None`。

返回的 dict 键 = JS 输出键 ∪ `{len, prefix}`（JS 已输出同名键，此处覆盖为同值）。

### 3.6 PC `_run_web_ssk` / `create_web_ssk_handshake` / `accept_web_ssk`（:164-214）**[已确认]**

- 文件 `xhs_utils/xhs_pc/js/web_ssk.js`；不存在 → `RuntimeError(f'webSsk helper missing: {path}')`。
- argv：`['node', _WEB_SSK_JS, json.dumps(dict(payload), separators=(',', ':'))]`，`cwd=_JS_DIR`，`encoding='utf-8'`，默认 10s。
- `OSError`/`TimeoutExpired` → `RuntimeError(f'webSsk helper failed to start: {exc}')`。
- `returncode != 0` → `RuntimeError(f'webSsk helper failed: {(stderr or stdout).strip()[:500]}')`。
- `json.loads(stdout.strip())` 失败 → `RuntimeError(f'webSsk helper output invalid: {stdout[:300]}')`；非 dict → `RuntimeError('webSsk helper output must be an object')`。
- `create_web_ssk_handshake()`：payload `{'action': 'create'}`；结果缺 `private_key_base64` 或 `client_public_key_base64` → `RuntimeError('webSsk handshake output is missing key material')`。
- `accept_web_ssk(priv, enc)`：payload `{'action': 'accept', 'private_key_base64': str(priv), 'encrypted_ssk_base64': str(enc)}`；`ssk_base64` 为空 → `RuntimeError('webSsk acceptance returned an empty secret')`。

**与 Python `ssk.py` 的分工**：`_activate` 用 Node 握手（apis/xhs_pc_login_apis.py:423, 460）；二维码最终状态与短信登录用 Python `cryptography` 生成私钥与解密（:669-673, 730-733, 810-815）。两侧常量一致：JS `SERVER_PUBLIC_KEY`（base64 `Kr0iygsCu3inYJNXCL4k4JuzaYQ2afI1xbwc7BH6sm8=`）与 Python `SERVER_PUBLIC_KEY_9_43_1`（hex `2abd22ca…fab26f`）解码后同为 32 字节 `2abd22ca0b02bb78a760935708be24e09bb369843669f235c5bc1cec11fab26f` **[已确认，base64/hex 解码比对]**。两处校验不同：JS 只要求密文 ≥ 28 字节、明文 ≥ 32 字节；Python 要求密文恰 60 字节且 base64 为规范 80 字符（`^[A-Za-z0-9+/]{79}=$`，xhs_core/ssk.py:25, 60-61, 69-72）。

### 3.7 PC `generate_websectiga`（:217-269）**[已确认]**

- Python 侧：`len(code) < 1000` → `ValueError('scripting code is empty or truncated')`；CLI 缺失 → `RuntimeError(f'websectiga runtime missing: {path}')`。
- payload 键（固定 5 个，:231-240）：`code`、`userAgent`（缺省 `''`）、`platform`（缺省 `'Win32'`）、`pageUrl`（缺省 `'https://www.xiaohongshu.com/explore?channel_id=homefeed_recommend'`）、`timeoutMs`（`int(max(1000, timeout * 1000 * 0.75))`，默认 20s → **15000**）。
- 调用：`['node', _WEBSECTIGA_CLI]`，`input=json.dumps(payload, ensure_ascii=False, separators=(',', ':'))`，`cwd=_JS_DIR`，`encoding='utf-8'`。
- 错误：启动失败 `RuntimeError(f'websectiga runtime failed to start: {exc}')`；`returncode != 0` → `RuntimeError(f'websectiga runtime failed: {message[:500]}')`（`message = (stderr or stdout or '').strip()`）。
- 成功解析：**从前往后**逐行找以 `{` 开头且能 `json.loads` 的行，取 `websectiga` 字段 `fullmatch ^[0-9a-f]{64}$`（`re.I`）即返回（**不转小写**，与 core 版不同）；都没有 → `RuntimeError(f'websectiga runtime output invalid: {stdout[:300]}')`。
- 调用点：`_initialize_security`（apis/xhs_pc_login_apis.py:407-411）传 `profile={'userAgent': release UA, 'platform': 'Win32', 'pageUrl': home_url}`。

### 3.8 `generate_b1`（PC :39-67；Creator :51-65）**[已确认]**

- PC 先检查文件存在（`RuntimeError(f'b1 algorithm missing: {path}')`）；Creator 不检查（由 `_run_node` 统一处理启动失败）。
- argv：`['node', _B1_JS, '--generate', json.dumps(dict(options or {}), ensure_ascii=False, separators=(',', ':'))]`。**options 的键原样进入 JS**（由 `B1RuntimeState.to_b1_options()` / `CreatorB1RuntimeState.to_b1_options()` 产出，详见 b1 规格）。
- 解析：`value = str(json.loads(stdout.strip())['b1'])`；`JSONDecodeError`/`KeyError`/`TypeError` → `RuntimeError(f'b1 runtime output invalid: {stdout[:300]}')`（Creator 前缀 `'Creator b1 output invalid: '`）。
- 长度门禁：`len(value) < 500 or len(value) % 4` → `RuntimeError(f'b1 length invalid: {len(value)}')`。
- 启动失败：PC `RuntimeError(f'b1 runtime failed to start: {exc}')`；Creator 经 `_run_node` 抛 `RuntimeError(f'Creator Node runtime failed to start: {exc}')`。
- `returncode != 0`：PC `RuntimeError(f'b1 runtime failed: {(stderr or stdout).strip()}')`；Creator `RuntimeError(f'Creator b1 runtime failed: {(stderr or stdout)[:500]}')`（注意 Creator **未 strip 就截断**）。

### 3.9 `generate_profile_data` **[已确认]**

**PC**（xhs_pc/runtime.py:272-343）。Python 入参 → JS payload 键映射（插入顺序即下表顺序）：

| Python 关键字 | JS payload 键 | 转换 | 条件 |
|---|---|---|---|
| `fields` | `fields` | `dict(fields or {})` | 总是 |
| `exact_fields=True` | `exactFields` | `True` | 仅真时 |
| `timestamp_ms` | `timestampMs` | `int()` | 非 None |
| `ets` | `ets` | `int()` | 非 None |
| `document_cookie` | `documentCookie` | `str()` | 非 None |
| `time_origin` | `timeOrigin` | `float()` | 非 None |
| `i12_seed` | `i12Seed` | `int()` | 非 None |
| `telemetry_fi` | `telemetryFi` | `int()` | 非 None |

调用方 `PcDeviceProfile.profile_data_options()`（xhs_pc/state.py:640-657）以**snake_case** 返回 `fields, timestamp_ms, ets, document_cookie, time_origin[, i12_seed][, telemetry_fi]`，经 `generate_profile_data(**options)` 按上表转成 camelCase。`profile_data_from_capture(fields)`（:659-676）则要求字段集合与模板完全一致（否则 `ValueError('captured profile fields schema mismatch: missing=[…]; extra=[…]')`）后以 `exact_fields=True` 调用。

- 文件：PC `xhs_utils/xhs_pc/js/profile.js`；缺失 `RuntimeError(f'profileData algorithm missing: {path}')`。
- argv：`['node', _PROFILE_JS, json.dumps(payload, ensure_ascii=False, separators=(',', ':'))]`，`cwd=_JS_DIR`。
- 错误：启动失败 `RuntimeError(f'profileData runtime failed to start: {exc}')`；`returncode != 0` → `RuntimeError(f'profileData runtime failed: {message[:500]}')`。
- 成功解析：**从最后一行往前**找以 `{` 开头且可解析的行，门禁四项同时成立才返回 `profileData`：`sdkVersion == '4.4.3'`、`int(length) == len(value)`、`algorithm == 'base64-des-ecb-zero-padding-hex'`、`value` 匹配 `^[0-9a-f]{10000,200000}$`（`_PROFILE_DATA_RE`，:36）。否则 `RuntimeError(f'profileData runtime output invalid: {stdout[:300]}')`。

**Creator**（xhs_creator/runtime.py:161-181）：`options` 原样 `json.dumps(dict(options), ensure_ascii=False, separators=(',', ':'))` 作 argv[2]；`returncode != 0` → `RuntimeError(f'Creator profileData runtime failed: {message[:500]}')`；解析 `stdout.strip().splitlines()[-1]`（`JSONDecodeError`/`IndexError` → `RuntimeError(f'Creator profileData output invalid: {stdout[:300]}')`）；门禁：`sdkVersion == '4.3.6'`、`int(length) == len(value)`、`^[0-9a-f]{5000,20000}$`，不满足 → `RuntimeError('Creator profileData output gate failed')`。Creator 的 options 键由 `CreatorDeviceProfile.profile_data_options()`（xhs_creator/state.py:603-618）产出，含 `documentCookie`（camelCase，直接对应 JS）。

### 3.10 `generate_x_rap_param`（xhs_utils/xhs_pc/params.py:250-281）**[已确认]**

```
body = data if isinstance(data, str) else json.dumps(data or {}, ensure_ascii=False)   # 非 str 时用默认分隔符（带空格）
argv = ['node', _RAP_CLI, api, body]
if app_id:            argv.append(app_id)
elif fingerprint_hex: argv.append('')            # 占位：让 fingerprint 落在第 6 参
if fingerprint_hex:   argv.append(fingerprint_hex)
subprocess.run(argv, capture_output=True, text=True, cwd=dirname(_RAP_CLI), timeout=30)
out = (stdout or '').strip()
if out.startswith('ByQ'): return out
OSError / TimeoutExpired → 吞掉
最终 raise RuntimeError('JS x-rap-param 生成失败')
```

- `api` 是**路径（含 query）**，不含 origin；`body` 是签名用的同一份字符串（`XHS_Apis` 传 `body or ""`，Creator `post_note` 传 `body`）。
- 参数位置：`argv[2]=api`、`argv[3]=body`、`argv[4]=appId`、`argv[5]=fingerprintHex`。
- Creator 调用（apis/xhs_creator_apis.py:728-732）不传 `app_id`，只传 `fingerprint_hex` → `argv[4]` 为 `''`。

### 3.11 JS 入口的 argv / stdin 约定 **[已确认]**

**`xhs_core/js/sign.js`**（:212-219，`main()`）
- `argv[2]`：以 `@` 开头 → 读该路径文件（utf-8）；否则就是 JSON 字符串本身。`JSON.parse` 失败即未捕获异常 → 非零退出。
- stdout：**单行** `JSON.stringify(signFull(input)) + '\n'`。
- 输出键（:192, 200-207）：`x3, xs, xt, len, prefix, tier, pure:true`，以及当 `dslPair`（或旧名 `dsl_pair`）非空时的 `xs_common`。
- 输入键（`signFull` 读取）：`api, data, cookie, b1, dslPair|dsl_pair, tier, now, version, loadts, seq, envConst, envFpTail, signVersion, appId, platform, deviceTag|dsn, webSsk, b1b1, signCount, webBuild, xt, dsSigBytes, dsfProgram|dsProgram, dsfTimeoutMs, sskRandom, sskTimestamp`。
  - `a1` 从 `cookie` 正则 `/a1=([^;]*)/` 取，**不读 `input.a1`**。
  - 硬性抛错（:109-125）：无 `cookie` → `cookie required (must be passed via CLI JSON)`；无 `a1` → `cookie a1 required`；`loadts` 非有限数 → `loadts required (input.loadts or cookie loadts)`；无 `seq` → `seq required from PcDeviceProfile session state`；无 `envConst` → `envConst required from PcDeviceProfile stage state`；`envFpTail` 非 14 元素数组 → `envFpTail required from PcDeviceProfile stage state (14 bytes)`；`dslPair` 非空且无 `webBuild`（入参或 cookie）→ `webBuild required (input.webBuild or cookie webBuild)`。
  - `tier` 缺省 `'0301'`；`deviceTag` 缺省 `'a3'`；`x5/x6/x7` 仅 `appId === 'xhs-pc-web'` 时输出。
- 模块导出：`signFull, encodeXs, encodeUtf8, b64XS, runDsfProgram, parseWebSsk, buildEncSskSign, main`。

**`xhs_core/js/b1.js`**（:173-192，`main(argv = process.argv)`）

| `argv[2]` | `argv[3]` | stdout |
|---|---|---|
| `'--generate'` | JSON 选项（缺省 `{}`） | `JSON.stringify({b1, mini}) + '\n'` |
| `'--decode'` | b1 字符串 | `JSON.stringify(decodeB1(b1), null, 2) + '\n'` |
| 缺省 | — | 同 `--generate`（空选项） |
| `@path` 或 JSON | — | mini 字段对象；输出 **`encodeB1FromMini(input) + '\n'`（纯字符串，非 JSON）** |

- `generateB1(options)` 读取的选项键：`now, windowKeys | x82, frameCount, x39, sdkVersion, canvasFingerprint, secCanvas, webdriver, x48, x49, x50 | globalCount, x51, x52, x84, telemetry, overrides, profile, timeOrigin, sessionAgeMs, firstInteraction, mouse, keyboard, page, state, features`。
- 导出：`B1_RC4_KEY, B1_BASE64_ALPHABET, MINI_FIELD_KEYS, orderedMiniFields, rc4BinaryString, customBase64, customBase64Decode, encodeB1FromMini, decodeB1, formatTelemetry, buildMiniFields, generateB1, main`。

**`xhs_pc/js/rap_cli.js`**（:1-30）
- `argv[2]=api`（缺失 → stderr `usage: rap_cli.js <api> [data] [appId]\n`，`exit 2`）、`argv[3]=data`（缺省 `''`）、`argv[4]=appId`（缺省 `undefined`）、`argv[5]=fingerprintHex`（缺省 `''`）。
- 指纹：`fingerprintHex` 为空则读同目录 `rap_fingerprint_template.json` 的 `bodyUnmaskedHex`；`Buffer.from(hex, 'hex')` 为空 → stderr `rap gen failed: fingerprint is empty\n`，`exit 2`。
- 成功：stdout 写 `buildRapPure({api, data, fingerprint})` 的返回值，**无换行**。异常：stderr `rap gen failed: <message>\n`，`exit 1`。

**`xhs_core/js/websectiga_cli.js`**（:10-18, :193-217）
- 输入：`fs.readFileSync(0, 'utf8')` 整个 stdin → `JSON.parse(text || '{}')`。
- 键：`code`（必填）、`userAgent`（缺省 Chrome/150 UA 字符串）、`platform`（缺省 `'Win32'`）、`pageUrl`（缺省 `https://www.xiaohongshu.com/explore?channel_id=homefeed_recommend`）、`timeoutMs`（缺省 10000）。
- 门禁：`code.length < 1000` 或不匹配 `/\w+\(\)\(window,\{/` → 抛 `invalid scripting JSVMP code`（未捕获 → 非零退出）。
- 执行：`vm.runInThisContext(sourceCode, {filename: 'xhs-scripting-response.js', timeout: Number(timeoutMs)})`；程序调用 `window.seccallback(value)` 时记录结果。
- stdout：单行 `JSON.stringify({websectiga, length, hex: /^[0-9a-f]{64}$/i.test(result), sha256Prefix: sha256(result).hex.slice(0,16)}) + '\n'`。

**`xhs_pc/js/web_ssk.js`**（:59-72）
- `argv[2]`：JSON（缺省 `'{}'`）。`action==='create'` → `{private_key_base64, client_public_key_base64}`；`action==='accept'` → `{ssk_base64}`；其他 → 抛 `action must be create or accept`。均单行 + `\n`。
- `acceptSsk` 抛错文案：`X25519 private key must be 32 bytes`、`X25519 public key must be 32 bytes`、`encrypted SSK is truncated`、`decrypted SSK is too short`。

**`xhs_pc/js/profile.js`**（:121-135）
- `argv[2]`：JSON（缺省 `{}`）。stdout 单行 `{profileData, length, sdkVersion: reference.release.webProfileSdkVersion, algorithm: 'base64-des-ecb-zero-padding-hex'}`。异常 → stderr 打印 stack，`exit 1`。
- JS 内抛错文案：`integer option must be in [min, max]`、`exactFields requires captured fields`、`exactFields schema mismatch; missing=…; extra=…`、`unsupported webProfile field: <key>`、`webProfile reference fields are missing`、`profile fields must be an object`。

**`xhs_creator/js/profile.js`**（:89-107）
- 同上结构；`algorithm` 取 `reference.webProfile.algorithm`；无 `try/catch` 包裹之外的差异：`timestampMs must be a positive safe integer`、`documentCookie is required for Creator profileData`、`unsupported Creator webProfile field: <key>`。

**薄封装**（`xhs_pc/js/{b1,sign,mns,xs_common}.js`）：`require` core 同名文件并转发；`b1.js` 调 `impl.main()`（无参 → 默认 `process.argv`），`sign.js` 调 `impl.main()`，CLI 契约与 core 完全一致。当前 Python 适配层**直接指向 core 路径**（`_B1_JS`、`_SIGN_JS` 均在 `xhs_core/js`，xhs_pc/runtime.py:21-25），薄封装只是兼容旧路径。

### 3.12 PyExecJS 的使用 **[已确认]**

- 唯一使用点：`xhs_utils/xhs_creator_util.py:4`（`import execjs`）与 :14-40。`_compile_static_js(filename)` 读取 `xhs_utils/xhs_creator/js/<filename>` 全文 → `execjs.compile(...)`；`LazyStaticJS` 懒编译并按文件名缓存（`_JS_CACHE`）。
- 两个实例：`signature_js = LazyStaticJS('xhs_creator_signature.js')`、`sign_js = LazyStaticJS('xhs_creator_sign.js')`（:39-40）。
- 调用：
  - `signature_js.call('getSignature', message, file_ids, file_size, upload_host)`（apis/xhs_creator_apis.py:488-494）→ ROS 上传 `authorization` 的 `q-signature`。`message` 形如 `"{xt[:10]};{expireTime[:10]}"`（:474-475）。
  - `sign_js.call('urlSing', file_id)`（:565）→ `/web_api/sns/v5/creator/file/encryption` 的 `sign` 参数（`md5("hIJXulBFYcGRQjrz" + value + dec2hex(秒级时间戳))`，`xhs_creator_sign.js:18-25`；不传 `timestampMs` 故用 `Date.now()`）。
- PyExecJS 的外部运行时选择、编译产物缓存位置与调用方式由该库决定；⚠️ 未确认：其默认 runtime（通常是 Node）在本项目的具体行为，上游未配置 `EXECJS_RUNTIME`。
- 这两个脚本依赖 `crypto-js`（`xhs_creator_signature.js:1`），而 PyExecJS 是在**整个文件**编译后调用：`xhs_creator_signature.js` 没有 `module.exports`；`xhs_creator_sign.js` 的 `module.exports` 被 `if (typeof module !== 'undefined')` 守卫（:27-28）。`require('crypto-js')` 在 PyExecJS 运行时里是否可用取决于该库的模块加载方式（⚠️ 未确认；上游未配置 `EXECJS_RUNTIME`，也未在 README 说明）。

### 3.13 `crypto-js` 的使用点 **[已确认]**

| 文件 | 行 | 用途 |
|---|---|---|
| `xhs_utils/xhs_pc/js/profile.js` | :3 | `CryptoJS.DES.encrypt(..., {mode: ECB, padding: ZeroPadding})`（profileData） |
| `xhs_utils/xhs_creator/js/profile.js` | :3 | 同上 |
| `xhs_utils/xhs_creator/js/xhs_creator_signature.js` | :1 | `HmacSHA1`、`SHA1`、`enc.Hex`（上传签名） |

其余全部用 Node 内置 `crypto`（md5/sha1/sha256、X25519、AES-GCM、随机字节）、`zlib`、`vm`。`sign.js`、`b1.js`、`mns.js`、`xs_common.js`、`rap*.js`、`web_ssk.js`、`websectiga_cli.js` **不需要** `crypto-js`。

---

## 4. 边界与异常（错误如何冒泡）

| 调用 | 失败形态 | 文案（逐字） | 上游如何处理 |
|---|---|---|---|
| `run_node_json` | `RuntimeError` | `Node runtime failed to start: {exc}` / `Node runtime failed: {msg}` / `Node runtime returned no output` / `Node runtime returned invalid JSON: {line}` | core `generate_websectiga` 直接上抛 |
| core `generate_websectiga` | `RuntimeError` | `websectiga runtime missing: {path}` / `websectiga runtime output invalid` | Creator 登录链 `_fetch_websectiga`（apis/xhs_creator_login_apis.py:623-678）把任何异常包成 `RuntimeError(f'Creator websectiga local execution failed: {error}')`；传入 `profile={'userAgent': CREATOR_USER_AGENT, 'platform': 'Win32', 'pageUrl': creator_url + '/login'}` |
| PC `run_signer` | **返回 `None`** | — | `generate_xs` → `RuntimeError(f'JS X-s 生成失败（档位 mns{tier}_）')`；`generate_xs_xs_common` → `RuntimeError('JS mnsv2 签名失败或未达到硬门禁（档位 mns{tier}_，无短签/静态兜底）')`（xhs_pc/params.py:196-197, 225-228） |
| PC `generate_xs_xs_common` | `RuntimeError` | `JS X-S-Common 生成失败（缺 b1/dsl_pair 或运行时异常）`（`xs_common` 缺时） | 形态 A 方法吞为 `success=False`；形态 B 上抛 |
| Creator `run_signer` | `ValueError`（入参）/ `RuntimeError`（运行） | `unsupported Creator MNS tier: {tier}` / `Creator signer cookie must contain a1` / `Creator signer b1 must be explicit (empty string is valid)` / `Creator signer dsl_pair must be dsllt;_dsl` / `Creator sign_context missing: {k1, k2}` / `Creator mns0101 requires the server-issued DS program for exact _dsf` / `Creator Node runtime failed to start: {exc}` / `Creator signer failed: {msg[:500]}` / `Creator signer output invalid: {stdout[:300]}` / `Creator signer gate failed: tier={tier}, prefix={x3[:12]}, len={len(x3)}` | `XHS_Creator_Apis` 形态 A 吞；登录链按 406/`code=-1` 重试 |
| Creator `_TIER_GATE`（:26-32） | — | `'0201': ('mns0201_', (200,))`；`'0101': ('mns0101_', (196, 197, 198))` —— 长度是**集合**（Base58 长度随幅值变化） | 与 PC 的「精确长度」不同 |
| PC/Creator `generate_b1` | `RuntimeError` | 见 §3.8 | `current_b1()` 调用点（构造/登录链）上抛 |
| `_run_web_ssk` 系列 | `RuntimeError` | 见 §3.6 | `_activate` 上抛 → `qrcode_login` 捕获后 `logger.error` + 返回 `None` |
| PC `generate_websectiga` | `ValueError` / `RuntimeError` | 见 §3.7 | `_initialize_security` 上抛 → 同上 |
| `generate_profile_data` | `RuntimeError` | 见 §3.9 | `_fetch_gid` 用 `try/except Exception` 捕获并 `logger.debug`，返回 `None`（apis/xhs_pc_login_apis.py:501-521）→ `ensure_webprofile` 抛 `RuntimeError('webprofile succeeded without issuing gid')` |
| `generate_x_rap_param` | `RuntimeError` | `JS x-rap-param 生成失败` | `XHS_Apis._request_params` 上抛 → 形态 A 吞 / 形态 B 上抛；`post_note` 上抛 |
| 子进程被超时杀死 | `subprocess.TimeoutExpired` | 被上述各分支捕获并转 `RuntimeError` 或 `None` | — |
| `node` 不在 PATH | `OSError`（`FileNotFoundError`） | 同上 | — |

**超时值汇总**：10s = b1、webSsk、profileData；20s = PC websectiga（内部 JS 沙箱 15s）；30s = 签名、RAP、core websectiga。所有超时都是**整次子进程**的墙钟上限（`subprocess.run(timeout=)`），超时即 kill。

---

## 5. 重写注意

1. **每次签名一个子进程**是上游实现细节，不是协议要求。Rust 重写应把算法做成库内函数；但若要「逐字节对齐」做测试向量，需要按本文的 payload 键序与 `@file` 规则与上游 Node 脚本对拍。
2. **PC 与 Creator 的 `run_signer` 失败语义相反**：PC 返回 `None`（调用方再抛业务文案），Creator 直接抛。做 parity 时异常文案要分别对齐。
3. **三处 JSON 序列化分隔符不同**：PC `run_signer` 用默认分隔符（带空格）；Creator `run_signer`、`generate_b1`、`profileData`、websectiga 用紧凑分隔符；`_run_web_ssk` 紧凑但 `ensure_ascii` 默认（非 ASCII 转 `\u`）。这影响 `@file` 文件内容与 argv 长度阈值判断，不影响算法结果。
4. **`generate_x_rap_param` 的 `argv[4]` 占位**：Creator 路径必须传空串占位，否则 `fingerprintHex` 会被 JS 当成 `appId`。
5. **websectiga 两版差异**：PC 版多传 `timeoutMs`、代码长度检查在 Python 侧、返回不转小写；core 版不传 `timeoutMs`、返回转小写、`pageUrl` 缺省是 creator 登录页。Creator 登录链实际用 core 版（`xhs_creator/runtime.py:16` 再导出）。
6. **`sign.js` 从 cookie 取 `a1`**，`payload.a1` 只是 Python 侧方便阅读的字段；JS 输出的 `xt` 是「签名完成后再采样一次 `Date.now()`」，除非 `payload.xt` 已给出（Creator 会在重试时传固定 `xt`）。
7. **`b1.js` 的第四种模式**（直接传 mini 字段）输出纯字符串而非 JSON，Python 适配层未使用。
8. **PyExecJS 只在 Creator 上传链用到**；若 Rust 不打算复刻 PyExecJS 的运行时选择，直接实现 `getSignature` 与 `urlSing` 两个函数即可（算法见对应规格）。
9. 上游所有 `subprocess` 都不设 `env`、不设 `shell`，Node 版本由运行环境决定（README 要求 20+）。`sign.js` 用到 `BigInt`、`Buffer.subarray`、`vm.runInNewContext` 等特性，Node 20 足够。

---

## 6. 来源索引

| 主题 | 来源 |
|---|---|
| core 运行时 | xhs_utils/xhs_core/runtime.py:12-14, 17-51, 54-84 |
| PC 运行时 | xhs_utils/xhs_pc/runtime.py:20-36, 39-67, 70-161, 164-189, 192-214, 217-269, 272-343 |
| Creator 运行时 | xhs_utils/xhs_creator/runtime.py:16, 19-33, 36-48, 51-65, 68-158, 161-181 |
| RAP CLI 调用 | xhs_utils/xhs_pc/params.py:248-281；调用点 apis/xhs_pc_apis.py:164-170；apis/xhs_creator_apis.py:728-732 |
| 签名上下文键 | xhs_utils/xhs_pc/state.py:559-607；xhs_utils/xhs_creator/state.py:530-563 |
| profileData 入参 | xhs_utils/xhs_pc/state.py:640-676；xhs_utils/xhs_creator/state.py:603-618 |
| sign.js CLI | xhs_utils/xhs_core/js/sign.js:106-125, 192-219 |
| b1.js CLI | xhs_utils/xhs_core/js/b1.js:132-192 |
| rap_cli.js | xhs_utils/xhs_pc/js/rap_cli.js:1-30 |
| websectiga_cli.js | xhs_utils/xhs_core/js/websectiga_cli.js:10-18, 193-217 |
| web_ssk.js | xhs_utils/xhs_pc/js/web_ssk.js:5-10, 32-72 |
| profile.js（PC / Creator） | xhs_utils/xhs_pc/js/profile.js:121-135；xhs_utils/xhs_creator/js/profile.js:89-107 |
| 薄封装 | xhs_utils/xhs_pc/js/b1.js:1-9；sign.js:1-6；mns.js:1-4；xs_common.js:1-4 |
| PyExecJS | xhs_utils/xhs_creator_util.py:4, 14-40；apis/xhs_creator_apis.py:488-494, 565 |
| crypto-js | xhs_utils/xhs_pc/js/profile.js:3；xhs_utils/xhs_creator/js/profile.js:3；xhs_utils/xhs_creator/js/xhs_creator_signature.js:1 |
| SSK 常量比对 | xhs_utils/xhs_pc/js/web_ssk.js:7-10；xhs_utils/xhs_core/ssk.py:21-25, 58-75 |
| 错误文案 | 各适配函数；xhs_utils/xhs_pc/params.py:196-197, 225-233, 281 |
| 调用点 | apis/xhs_pc_login_apis.py:407-411, 423, 460, 669-673, 730-733, 810-815, 501-521 |
