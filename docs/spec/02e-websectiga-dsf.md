# 02e `websectiga` 与 DS 签名程序（`_dsl` / `_dsf`）

> 参考实现：`Spider_XHS` @ `7b5a8f3`，目录前缀 `R = /Users/kabishou11/媒体运营/_ref/Spider_XHS/`。
> 行号以该提交为准。「已确认」= 直接读代码得出；「⚠️ 未确认」= 需执行代码、访问服务端或参考实现没有交代。
> 本文没有执行参考仓库的任何代码。

## 0. 与任务假设不符之处（先读）

| 任务假设 | 事实 | 来源 |
|---|---|---|
| PC 侧 `xhs_utils/xhs_pc/js/` 下有对应的 websectiga 文件 | **不存在**。`xhs_pc/js/` 里没有任何 websectiga 文件；PC 复用 `xhs_core/js/websectiga_cli.js` 与 `websectiga_env.js`，只是 Python 适配层有两份（`xhs_core/runtime.py` 与 `xhs_pc/runtime.py`） | `R/xhs_utils/xhs_pc/runtime.py:20-26`；`ls xhs_utils/xhs_pc/js/` |
| websectiga 是本地纯算 | 它是**服务端下发程序的执行结果**：程序文本来自 `/api/sec/v1/scripting` 响应，本地只负责提供一个伪装的浏览器宿主并运行它 | `R/xhs_utils/xhs_core/runtime.py:54-64` |
| PC 也执行服务端 `_dsf` 程序 | **只有 Creator 执行**。PC 的 `deviceTag` 恒为 `a3` 且从不传 `dsProgram`，走的是 `mns.js` 里本地静态还原的 `dsf()` | `R/xhs_utils/xhs_pc/runtime.py:103-108`；`R/xhs_utils/xhs_core/js/mns.js:167-175` |

---

## 1. 概述

本文覆盖两条彼此独立、但都属于“服务端下发程序在本地执行”的链路：

- **A. websectiga**：向 `/api/sec/v1/scripting`（`callback=seccallback`）请求一段 JSVMP 程序，在本地伪装的浏览器宿主里运行；程序回调 `window.seccallback(值)`，得到 64 位 hex 的 Cookie `websectiga`。同一响应还给出 `secPoisonId`。
- **B. DS 锚点与 `_dsf`**：从 `https://as.xiaohongshu.com/api/sec/v1/ds?appId=…` 取一段 JS，用正则抠出 `getdss()` 返回的 13 位时间戳作为 `_dsl`（进 `X-S-Common.x12`），并（仅 Creator）在隔离 VM 中调用该 JS 导出的 `_dsf(null, 24 字节输入)` 得到 16 字节设备签名，进 MNS 包尾。

---

## 2. A 部分：websectiga

### 2.1 输入从哪里来（已确认）

**请求**

| 平台 | 接口 | 请求体 | 签名档位 | 来源 |
|---|---|---|---|---|
| PC | `POST https://as.xiaohongshu.com/api/sec/v1/scripting` | `{"callFrom": "web", "callback": "seccallback"}` | tier `0101`，profile `security_callback`，请求头 `kind='security'` | `R/apis/xhs_pc_login_apis.py:234-262`, `:395-399` |
| Creator | 同 URL（`origin('security')` = `https://as.xiaohongshu.com`） | `{"callFrom": "creator-platform", "callback": "seccallback"}` | tier `0101`，profile `login_callback`，`b1_profile='login'`，`content-type: application/json`，请求头 `kind='security'` | `R/apis/xhs_creator_login_apis.py:623-644`；`R/xhs_utils/xhs_core/auth.py:79` |

**响应字段**（两者一致）：`data.secPoisonId`（Creator 也接受 `data.sec_poison_id`）→ Cookie `sec_poison_id`；`data.data` → 程序文本。

**传给 CLI 的 stdin JSON**

```
{ "code": <程序文本>, "userAgent": <UA>, "platform": "Win32", "pageUrl": <页面 URL>, "timeoutMs"?: <int> }
```

| 字段 | PC（`xhs_utils/xhs_pc/runtime.py:217-269`） | Creator（`xhs_utils/xhs_core/runtime.py:54-84`） |
|---|---|---|
| `code` | 程序文本 | 程序文本 |
| `userAgent` | `REFERENCE_PROFILE['release']['userAgent']`（Chrome/155） | `CREATOR_USER_AGENT`（Chrome/155） |
| `platform` | `'Win32'` | `'Win32'` |
| `pageUrl` | `home_url` = `https://www.xiaohongshu.com/explore` | `https://creator.xiaohongshu.com/login` |
| `timeoutMs` | `int(max(1000, 20 * 1000 * 0.75))` = **15000** | 不传 → CLI 取 **10000** |
| 子进程超时 | 20 s | 30 s |
| JSON 序列化 | 紧凑（`separators=(',', ':')`），无换行 | `json.dumps(ensure_ascii=False)`（**带空格**），无换行 |
| `cwd` | `xhs_utils/xhs_pc/js` | `xhs_utils/xhs_core/js` |
| 调用点 | `R/apis/xhs_pc_login_apis.py:407-411` | `R/apis/xhs_creator_login_apis.py:662-669` |

调用点对响应的前置门禁：PC 要求 `sec_poison_id` 非空且 `len(code) >= 1000`（`xhs_pc_login_apis.py:402-405`）；Creator 要求 `sec_poison_id` 非空、`code` 非空（`xhs_creator_login_apis.py:655-660`）。

### 2.2 CLI 的流程与门禁（`R/xhs_utils/xhs_core/js/websectiga_cli.js`）

1. 从 **stdin 整体**读 UTF-8 文本，`JSON.parse(text || '{}')`（`:10-11`）。
2. `sourceCode = String(input.code || '')`；门禁：`sourceCode.length < 1000` 或不匹配正则 `/\w+\(\)\(window,\{/` → 抛 `Error('invalid scripting JSVMP code')`（`:12-15`）。正则不带锚点，即程序文本中必须含有 `xxx()(window,{` 形态的片段（obfuscator.io 风格的立即调用，首参为 `window`）。
3. 默认值：UA 缺省为 Chrome/**150** 字符串（`:16`）、`platform` 缺省 `'Win32'`（`:17`）、`pageUrl` 缺省 `https://www.xiaohongshu.com/explore?channel_id=homefeed_recommend`（`:18`）。两个调用方都显式传了 UA，所以缺省值在生产路径不生效。
4. 构建伪装宿主（见 2.4），`env.init(...)`。
5. `vm.runInThisContext(sourceCode, { filename: 'xhs-scripting-response.js', timeout: Number(input.timeoutMs || 10000) })`（`:205-208`）。
6. 程序运行期间对 `seccallback` 的**最后一次**调用决定结果：`result = String(value || '')`（`:193-196`）。
7. 输出一行 JSON 到 stdout（`:210-217`）：

```
{ "websectiga": <result>, "length": <result.length>, "hex": /^[0-9a-f]{64}$/i.test(result), "sha256Prefix": sha256(result) 的前 16 个 hex 字符 }
```

8. 末尾把 `console.log` 置为空函数（`:218-220`），用于压制 `websectiga_env.js:490` 注册的退出时诊断报告。

### 2.3 Node `vm` 的两种用法

| 用法 | 位置 | 语境 | 可见全局 |
|---|---|---|---|
| `vm.runInThisContext(code, { filename, timeout })` | `websectiga_cli.js:205-208` | **CLI 自身所在的 V8 上下文**。程序看到的 `Array/Object/Math/JSON/setTimeout/console` 等都是 Node 宿主的真实内建；`window/self/top/parent/globalThis/document/navigator/location` 是 `env.init` 改写到真实全局对象上的伪装对象 | 宿主全局（被改写过） |
| `vm.runInNewContext(code, sandbox, { timeout })` | `R/xhs_utils/xhs_core/js/sign.js:90-92`（`runDsfProgram`） | **全新 V8 上下文**，内建对象全新。`sandbox = {}` 且 `sandbox.global = sandbox` 后传入；沙箱里只有 `global` 一个自定义名字，没有 `window/document` | 仅 `global`（= sandbox 自身） |

两者都只用 `timeout` 选项（同步执行的毫秒上限，超时抛 `Error: Script execution timed out`）。没有使用 `runInContext`/`Script`/`SourceTextModule`。

### 2.4 环境伪装逐项（Rust 嵌入 JS 引擎时需逐项复现）

通用工具在 `R/xhs_utils/xhs_core/js/websectiga_env.js`（IIFE `__env__`），CLI 只用了其中三个导出：`getNativeProto`、`setFuncNative`、`init`（`websectiga_cli.js:20-31`, `:198-203`）。

| # | 手段 | 精确行为 | 目的 | 来源 |
|---|---|---|---|---|
| 1 | **改写 `Function.prototype.toString`** | 保存原函数为 `_origToString`；定义 `nativeToString`：若 `this` 属于集合 `_nativeNames`（一个 `Set`，存函数对象）→ 返回 `` `function ${this.name \|\| ''}() { [native code] }` ``；否则调用原版。把 `nativeToString` 自身命名为 `'toString'` 并加入集合；然后**直接赋值** `Function.prototype.toString = nativeToString`（全局生效，包括 Node 自带函数之外的任何函数） | 让伪装函数的 `toString()` 显示 `[native code]` | `websectiga_env.js:31-43`, `:69` |
| 2 | **函数三件套 `setFuncNative(fn, name, len)`** | `name` 若是数字则视作 `len`；`name` 为字符串 → `defineProperty(fn,'name',{value,configurable:true})`；`len` 为数字 → `defineProperty(fn,'length',{value,configurable:true})`；加入 `_nativeNames`；在函数自身定义自有属性 `toString = nativeToString`（不可枚举、可配置、可写）。`fn` 为假值时返回 `undefined` | `fn.name`/`fn.length`/`fn.toString()` 三者都像原生 | `:51-66` |
| 3 | **对象两件套 `setObjNative(obj, name)`** | 自有 `toString` 返回 `` `[object ${name}]` ``（不可枚举、可配置、可写）；自有 `Symbol.toStringTag = name`（可配置、不可枚举、不可写） | `Object.prototype.toString.call(obj)` 与 `obj.toString()` 显示宿主类型 | `:79-89` |
| 4 | **原型链工厂 `getNativeProto(ctorName, attrs)`** | 构造函数 = 永远抛 `TypeError('Illegal constructor')` 的函数，伪装名 `ctorName`、`length 0`；`instance = Object.create(ctor.prototype)`；对实例做第 3 项；`Object.assign(instance, attrs)`；返回 `[ctor, instance]` | `x instanceof Ctor`、`Object.getPrototypeOf(x) === Ctor.prototype` 成立；`new Ctor()` 抛异常与浏览器一致 | `:100-109` |
| 5 | CLI 的 `nativeInstance(name)` 再加工 | 调 `getNativeProto(name, {})`；**删除**实例自有的 `toString` 与 `Symbol.toStringTag`；改在 **`Ctor.prototype`** 上定义 `Symbol.toStringTag = name`（可配置）。效果：`Object.getOwnPropertyNames(instance)` 为空，品牌通过原型暴露 | Navigator/Document 这类宿主对象的自有属性为空 | `websectiga_cli.js:20-31` |
| 6 | 原型上的只读访问器 `defineReadonly(proto, values)` | 每个键定义为 getter `function get() { return value; }`，伪装名 `` `get ${key}` ``、`length 0`；属性 `enumerable: true, configurable: true`，无 setter | `navigator.userAgent` 等在原型上且可枚举，像真实 IDL 属性 | `websectiga_cli.js:33-41` |
| 7 | **Node 泄露阻断** | 对 `'process'、'Buffer'、'__dirname'、'__filename'` 逐个：若 `feat in global`，则 `defineProperty(global, feat, { value: undefined, writable: false, enumerable: false, configurable: true })`。名字仍存在（`'process' in globalThis === true`、`typeof process === 'undefined'`），但值为 `undefined` 且不可写 | 隐藏 Node 特征 | `websectiga_env.js:410-420` |
| 8 | **全局引用挂载** | `window` → 同时把 `self/top/parent/globalThis` 都指向它；再挂 `document/navigator/location`。每个都用 `defineProperty(global, k, { value, writable: true, configurable: true, enumerable: true })`。注意 `globalThis` 也被替换成假 window | 让程序里的裸标识符 `window/self/top/parent/globalThis/document/navigator/location` 解析到伪装对象 | `:422-439` |
| 9 | 方法包装 `wrapFunc(obj, method, cb)` | 用 `(orig, ...args) => …` 包装并 `setFuncNative` | 通用工具 | `:120-128`；**CLI 未调用** |
| 10 | 定向监控 `monitor(target, name, config)` | 带日志/断点/回调的 Proxy（get/set + 可展开的其他 trap） | 逆向诊断工具 | `:222-250`；**CLI 未调用** |
| 11 | **递归 Proxy `createProxy(target, name, depth)`** | 8 个 trap（get/set/has/deleteProperty/getOwnPropertyDescriptor/defineProperty/ownKeys/getPrototypeOf，函数目标再加 apply/construct）；get 时记录 undefined 命中与成功命中，函数值包一层记录调用，返回值若是可代理对象则递归（深度 > 8 停止）；`SKIP` 集合中的属性与所有 Symbol 直接放行；`NO_RECURSE_CTORS` 中的内建类型不递归；`WeakMap` 缓存 | 逆向诊断工具 | `:261-394`；**CLI 未调用** |
| 12 | 退出时诊断报告 | `process.on('exit', report)`：统计错误/未定义命中/调用次数并 `console.log` | 逆向诊断 | `:444-490`；CLI 末尾用空 `console.log` 压制 |

**CLI 实际构建的宿主对象**（`websectiga_cli.js:43-196`，按构造顺序）：

| 对象 | 构造方式 | 成员 |
|---|---|---|
| `Window` / `fakeWindow` | `nativeInstance('Window')` | 之后用 `Object.assign` 挂上宿主真实内建：`Array Boolean Date Function Image JSON Location Math Navigator Number Object RegExp String Window`、`atob btoa console document escape external history location navigator screen encodeURIComponent setTimeout clearTimeout`、`frames: null`；再设 `window/self/top/parent = fakeWindow`、`frames = [fakeWindow]` |
| `Navigator` / `fakeNavigator` | `nativeInstance` + `defineReadonly` | `appCodeName 'Mozilla'`、`appName 'Netscape'`、`appVersion = UA.slice(8)`、`cookieEnabled true`、`hardwareConcurrency 8`、`language 'zh-CN'`、`languages Object.freeze(['zh-CN','zh','en'])`、`maxTouchPoints 0`、`platform = PLATFORM`、`product 'Gecko'`、`productSub '20030107'`、`userAgent = UA`、`vendor 'Google Inc.'`、`webdriver false` |
| `Location` / `fakeLocation` | `nativeInstance` + `defineReadonly`；`p = new URL(PAGE_URL)` | `href = PAGE_URL`，`protocol/host/hostname/port/pathname/search/hash/origin` 取自 `p`；`Location.prototype.toString()` 返回 `PAGE_URL`（名 `'toString'`，`length 0`） |
| `HTMLDivElement` | `nativeInstance` | `getAttribute()` → `null`（length 1）；`setAttribute()` 空操作（length 2）；`appendChild(child)`：计数、若 `child === this` 再计数、然后**抛 `TypeError('Illegal invocation')`**（length 1）；`style` getter 每次返回新 `{}`（不可枚举、可配置） |
| `HTMLHtmlElement` / `fakeDocumentElement` | `nativeInstance` | `getAttribute()` → `null` |
| `HTMLBodyElement` / `fakeBody` | `nativeInstance` | `appendChild(child)` → 返回 `child` |
| `HTMLDocument` / `fakeDocument` | `nativeInstance` | `createElement(tag)` → 任意标签都返回 `Object.create(HTMLDivElement.prototype)`（length 1）；`addEventListener/removeEventListener` 空操作（length 2）；只读：`body = fakeBody`、`documentElement = fakeDocumentElement`、`domain 'xiaohongshu.com'`、`hidden false`、`referrer ''`、`title ''`、`URL = PAGE_URL`、`visibilityState 'visible'` |
| `External` / `fakeExternal` | `nativeInstance` | `toString()` → `'[object External]'` |
| `HTMLImageElement` | `nativeInstance` | 访问器（get → `''`，set 空操作；可配置、可枚举）：`alt src srcset sizes crossOrigin useMap isMap width height naturalWidth naturalHeight complete currentSrc referrerPolicy` |
| `Image` | `setFuncNative(function Image(){ return Object.create(HTMLImageElement.prototype) }, 'Image', 0)`；`Image.prototype = HTMLImageElement.prototype` | 可 `new Image()` |
| `Screen` / `fakeScreen` | `nativeInstance` + `defineReadonly` | `width 1920`、`height 1080`、`availWidth 1920`、`availHeight 1040`、`colorDepth 24`、`pixelDepth 24` |
| `History` / `fakeHistory` | `nativeInstance` + `defineReadonly` | `length 1`、`state null` |
| `atob` / `btoa` | `setFuncNative`（length 1） | `atob(v) = Buffer.from(String(v),'base64').toString('binary')`；`btoa(v) = Buffer.from(String(v),'binary').toString('base64')` |
| `seccallback` | `setFuncNative(function seccallback(value){ result = String(value \|\| '') }, 'seccallback', 1)`，定义为 `fakeWindow` 的属性 | 结果回调 |

### 2.5 输出与门禁文案

| 层 | 门禁 | 文案 |
|---|---|---|
| CLI | 代码长度/形态 | `invalid scripting JSVMP code` |
| CLI | 输出字段 | `hex` 仅是布尔报告，**CLI 不因结果不是 64 hex 而失败** |
| Python 核心（Creator 用） | 文件缺失 | `websectiga runtime missing: <路径>` |
| | 启动失败/超时 | `Node runtime failed to start: <exc>` |
| | 非零退出 | `Node runtime failed: <stderr/stdout 末 12 行，再取末 2000 字符>` |
| | 无输出 / 非 JSON | `Node runtime returned no output` / `Node runtime returned invalid JSON: <前 300 字符>` |
| | 结果不是 64 hex（`^[0-9a-f]{64}$`，忽略大小写） | `websectiga runtime output invalid`；通过后返回 **`token.lower()`** |
| Python PC | 代码长度 < 1000 | `scripting code is empty or truncated`（`ValueError`） |
| | 启动失败 / 非零退出 / 无有效行 | `websectiga runtime failed to start: <exc>` / `websectiga runtime failed: <前 500 字符>` / `websectiga runtime output invalid: <stdout 前 300 字符>`；通过后**原样返回（不转小写）** |
| Creator 登录 API | 响应解析 | `Creator scripting response is not JSON (HTTP <status>)`、`Creator scripting response missing sec_poison_id`、`Creator scripting response missing JSVMP program`、`Creator websectiga local execution failed: <error>` |
| | Cookie 长度 | `_SECURITY_COOKIE_LENGTHS = {websectiga: 64, sec_poison_id: 36, gid: 72}`，不符时 `Creator security bootstrap incomplete: websectiga(length=…, expected=64), …` |
| PC 登录 API | 响应 | `seccallback response is missing secPoisonId or program data`；scripting 失败 `RuntimeError(res.msg 或 f'scripting HTTP <status>')` |

来源：`websectiga_cli.js:13-15`, `:210-217`；`xhs_utils/xhs_core/runtime.py:14`, `:17-51`, `:65-84`；`xhs_utils/xhs_pc/runtime.py:35`, `:224-269`；`apis/xhs_creator_login_apis.py:44-49`, `:607-621`, `:643-672`；`apis/xhs_pc_login_apis.py:260-261`, `:402-405`。

执行成功后：Creator 调 `profile.update_cookies({'websectiga', 'sec_poison_id'})`（`xhs_creator_login_apis.py:674-677`）；PC 写 `cookies['websectiga']`、`cookies['sec_poison_id']` 并把 `dsllt` 设为 `mark_tiga_updated()` 的返回值（`xhs_pc_login_apis.py:412-417`）。

> ⚠️ 未确认：服务端下发的程序具体探测了哪些宿主特征、`seccallback` 是否会被多次调用、结果是否依赖时间或随机数。这只能通过实际响应判断；参考仓库没有保存样本。

---

## 3. B 部分：`_dsl` 锚点与 `_dsf` 签名程序

### 3.1 获取 URL 与参数（已确认）

| 平台 | URL | 请求头 | 来源 |
|---|---|---|---|
| PC | `https://as.xiaohongshu.com/api/sec/v1/ds?appId=xhs-pc-web` | `User-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36`、`Referer: https://www.xiaohongshu.com/`、`Accept: */*`；GET，超时 8 s；默认客户端 `PcHttpClient`（未传 `http_client` 时） | `R/xhs_utils/xhs_pc/dsl.py:50-51`, `:123-129`, `:130-149` |
| Creator | `https://as.xiaohongshu.com/api/sec/v1/ds?appId=ugc` | 同 UA，`Referer: https://creator.xiaohongshu.com/`，`Accept: */*`；GET，超时 8 s；`http_client is None` 时用 `requests` | `R/xhs_utils/xhs_core/dsl.py:31-33`, `:83-100`；`R/xhs_utils/xhs_creator/dsl.py:6` |

响应是 JS 文本（`xhs_pc/dsl.py:11-27` 的注释称其为 obfuscator.io 混淆的 Sabo VMP：首行 `function getdss() { return '<13 位时间戳>'; };`，随后是字符串表、`var __$c='<VMP 字节码 hex>'` 与对 `glb['_BHjFmfUMEtxhI'](__$c, [,,undefined,Uint8Array,getdss])` 的调用；注释还称服务端 `cache-control: max-age=300`。⚠️ 这些是对响应内容的文字描述，本文未联网核实）。

**同一程序的另一个来源**：登录链里的 scripting 接口也返回它。

- PC `_initialize_security`：`POST /api/sec/v1/scripting`，体 `{"callFrom": "web", "callback": "", "type": "ds", "appId": "xhs-pc-web"}`，tier `0201`，profile `security_initial`；从 `data.data` 用同一正则提取后 `self.dsl = match.group(1)`（`apis/xhs_pc_login_apis.py:379-391`；正则 `:43`）。
- Creator `_bootstrap_dsl_program`：体 `{'callFrom': 'creator-platform', 'callback': '', 'type': 'ds', 'appId': 'ugc'}`，tier `0201`，`dsl_pair_value = f'{loadts};undefined'`；解析失败或缺字段时回退 `get_ds_bundle`（`apis/xhs_creator_login_apis.py:428-484`）。

### 3.2 正则提取（已确认）

```
function\s+getdss\s*\(\s*\)\s*\{\s*return\s+'(\d+)'
```

三处定义完全相同：`xhs_core/dsl.py:11`、`xhs_pc/dsl.py:50`、`apis/xhs_creator_login_apis.py:44`（PC 登录 API 另有一份 `apis/xhs_pc_login_apis.py:43`）。`search` 取第一个匹配，`group(1)` 为 13 位数字字符串。

Creator 的 `DsFetcher._fetch` 额外要求响应文本包含 `'_dsf'` 或 `'__$c'`，否则 `ValueError('ds response does not contain the DS runtime program')`（`xhs_core/dsl.py:112-113`）；它返回 `(getdss 值, 响应全文)`，全文即 `_dsf` 程序。

### 3.3 缓存 300 s 的实现（已确认）

两个 `DsFetcher` 逻辑相同（`xhs_core/dsl.py:38-76`；`xhs_pc/dsl.py:75-113`）：

1. 无锁快速路径：`not force and 已有值 and (now - _fetched_at) < ttl` → 直接返回。
2. 否则 `with self._lock`：**重新采样 `now`**、再做一次同样判断（双重检查）。
3. 未命中 → `_fetch()`；成功则写值，`_fetched_at = now`（**锁内采样、fetch 之前**的时间，所以 TTL 从发起请求算起）。
4. `_fetch` 抛任何异常：若已有旧值 → 返回旧值（静默降级）；否则抛错。PC 文案 `ds 接口首次 fetch 失败：{e}`；Creator 文案 `ds fetch failed for appId={app_id}: {exc}`。
5. `ttl` 默认 `_TTL = 300`（注释：与服务端 max-age 对齐）。`force=True` 跳过缓存（`refresh_dsl` 用）。
6. 单例：PC 模块级 `_default`（`xhs_pc/dsl.py:161-162`），`get_dsl(proxies, force, http_client)`（`:165-181`）；Creator `_default = DsFetcher('ugc', referer='https://creator.xiaohongshu.com/')`，`get_dsl`/`get_ds_bundle`（`xhs_creator/dsl.py:6-30`）。`peek()`/`peek_program()` 不发请求返回缓存。

### 3.4 `_dsl` 的去向：`X-S-Common.x12`（已确认）

- PC：`dsl_pair = f'{dsllt};{dsl}'`；`dsl` 为空时抛 `ValueError('_dsl 为空')`（`xhs_utils/xhs_pc/state.py:678-689`）。`XHSPcAuth.dsl_pair` 属性在 `self.dsl` 为空时调 `get_dsl()`（`xhs_pc/auth.py:387-398`；`refresh_dsl` 在 `:400-407`）。
- Creator：`f'{dsllt};{self.dsl or "undefined"}'`（`xhs_utils/xhs_creator/state.py:598-601`）；DS 未就绪的早期请求显式传 `f'{loadts};undefined'`。
- `dsllt`：会话状态里的时间戳，`ensure_dsllt(ts)` 在 `force` 或 `ts - dsllt >= 15 分钟`（`DS_REFRESH_INTERVAL_MS = 900000`）时刷新为 `ts`（PC `state.py:289-293`；Creator `state.py:320-324`）。Creator 在安装 DS 程序时把 `dsllt` 设为当前时间（`state.py:418-433`，`activate_security`），并在 `now - dsllt >= 15 分钟` 时强制重新拉取 bundle 并重置 `dsllt`（`xhs_creator/auth.py:234-261`）。

所以存在**两个不同的时间常数**：HTTP 缓存 TTL 300 s（`DsFetcher`）与 `dsllt` 刷新间隔 15 分钟（会话状态）。

### 3.5 `_dsf` 程序如何被执行（已确认）

**触发条件**（`R/xhs_utils/xhs_core/js/sign.js:137`, `:144-154`）：

```
deviceTag  = String(input.deviceTag || input.dsn || 'a3')
dsfProgram = input.dsfProgram || input.dsProgram
if deviceTag !== 'nop' && dsSigBytes 未提供 && dsfProgram:   → 执行服务端程序
```

Python 侧：Creator `run_signer` 在 tier `0101`、`deviceTag != 'nop'` 且上下文缺 `dsProgram` 时直接抛 `ValueError('Creator mns0101 requires the server-issued DS program for exact _dsf')`（`xhs_creator/runtime.py:96-103`），并把 `dsProgram` 同时以 `dsfProgram` 名写入 payload（`:125-126`）。`dsProgram` 来自 `profile.next_sign_context()['dsProgram'] = self.ds_program`（`xhs_creator/state.py:562`），由 `activate_security(dsl, ds_program=…)` 安装。

**输入**（`sign.js:146-152`）：24 字节数组

```
[ now 的 8 字节小端 (BigInt(now) 逐字节 ) ] || [ md5(api) 的 16 个原始字节 ]
```

`now` = 签名上下文的毫秒时间戳；`api` = 传给签名器的接口字符串（含查询串），UTF-8 的 MD5（`sign.js:134`）。

**执行**（`runDsfProgram`，`sign.js:85-104`）：

1. 程序文本为空，或既不含 `'__$c'` 也不包含 `'_dsf'` → `Error('Creator DS program is missing or invalid')`。
2. `sandbox = {}; sandbox.global = sandbox;` → `vm.runInNewContext(source, sandbox, { timeout: Number(timeoutMs) })`，`timeoutMs` 默认 10000（可由 `input.dsfTimeoutMs` 覆盖）。
3. `typeof sandbox._dsf !== 'function'` → `Error('Creator DS program did not export _dsf')`。
4. `output = Array.from(sandbox._dsf(null, inputBytes) || [])` —— 第一个实参固定为 `null`，第二个是普通数组。
5. 校验：长度必须为 16，且每个元素是 0..255 的整数，否则 `Error('Creator _dsf output must be 16 bytes')`。

**输出格式与去向**（`R/xhs_utils/xhs_core/js/mns.js:167-176`, `:195-200`）：

- 16 字节原样进入 MNS 明文包的**尾部**，放置形式为 `0x10 || (每个字节 ⊕ vKey)`，其中 `vKey = version & 0xff`（`version` 是每次签名随机生成的 u32）。它排在 `deviceTag` 的长度字节与内容之后，是包的最后 17 个字节。
- 分支规则（`mns.js:168-175`）：`deviceTag === 'nop'` → 尾部用 `md5(api)` 的 16 字节（同样 ⊕ vKey）；提供了 `dsSigBytes` → 必须恰为 16 字节，否则 `Error('mns dsSigBytes must be 16 bytes')`；都没有 → 调本地 `dsf(le64(ts) ++ md5(api))`。
- 本地静态 `dsf()`（`mns.js:104-135`，PC `a3` 路径使用）：自定义 4 轨道 ARX 哈希。初值 `h1 = 0x6d2b79f5 ^ len`、`h2 = 0x1b873593 ^ (len << 8)`、`h3 = 0x85ebca6b ^ (len << 16)`、`h4 = 0xc2b2ae35 ^ (len << 24)`（32 位有符号运算）；按 8 字节块读两个小端 32 位字 `w0, w1`，`h1 = rotl((h1 + w0) ^ h3, 7)`、`h2 = rotl((h2 ^ w0) + h4, 11)`、`h3 = rotl((h3 + w1) ^ h1, 13)`、`h4 = rotl((h4 ^ w1) + h2, 17)`；随后 `h1 ^= len; h2 ^= h1; h3 += h2; h4 ^= h3`；`h1 = rotl(h1,9) h2 = rotl(h2,13) h3 = rotl(h3,17) h4 = rotl(h4,19)`；`h1 += h3; h2 ^= h4; h3 += h1; h4 ^= h2`；输出四个 u32 的小端字节拼接。注释称这是“已经完成静态提纯”的平台路径所用。
- 设备标签常量：Creator `DSN_READY = 'a1'`、`DSN_BOOTSTRAP = 'nop'`（`xhs_creator/dsl.py:33-34`；实际传入来自 `reference_profile.json` 的 `mnsStages[*].deviceTag`）；PC `DSN_STATIC = 'a3'`（`xhs_pc/dsl.py:186`），且 PC 的 `next_sign_context` 不输出 `deviceTag`，JS 侧缺省即 `'a3'`（`xhs_pc/state.py:589-603`）。

> ⚠️ 未确认：服务端 `_dsf` 的内部算法是否与 `mns.js` 的本地 `dsf()` 等价。注释暗示本地版本是静态还原，但没有给出对照测试。

---

## 4. PC 与 Creator 在这两条链路上的差异

| 项 | PC | Creator |
|---|---|---|
| websectiga JS 文件 | `xhs_core/js/websectiga_cli.js`（无 PC 专属副本） | 同一文件 |
| Python 适配 | `xhs_pc/runtime.py:217-269` | `xhs_core/runtime.py:54-84`（经 `xhs_creator/runtime.py:16` 转出） |
| scripting 请求体 | `{"callFrom":"web","callback":"seccallback"}` | `{"callFrom":"creator-platform","callback":"seccallback"}` |
| 档位 / profile | `0101` / `security_callback` | `0101` / `login_callback` |
| `pageUrl` | `https://www.xiaohongshu.com/explore` | `https://creator.xiaohongshu.com/login` |
| `timeoutMs` | 15000（子进程 20 s） | 10000（子进程 30 s） |
| 返回值大小写 | 原样 | `lower()` |
| DS URL appId | `xhs-pc-web` | `ugc` |
| DS Referer | `https://www.xiaohongshu.com/` | `https://creator.xiaohongshu.com/` |
| DS 默认 HTTP 客户端 | `PcHttpClient`（curl_cffi） | `requests` |
| DS 是否保留程序文本 | 否（只要 `getdss` 值） | 是（`get_ds_bundle` 返回 `(值, 全文)`） |
| `_dsf` 来源 | 本地 `mns.js` 静态 `dsf()`，`deviceTag='a3'` | 服务端程序，`deviceTag='a1'`；`'nop'` 阶段用 `md5(api)` |
| `_dsl` 未就绪时 | 抛 `ValueError('_dsl 为空')` | `"<loadts>;undefined"` |
| 设备标签常量 | `DSN_STATIC = 'a3'` | `DSN_READY = 'a1'`、`DSN_BOOTSTRAP = 'nop'` |

---

## 5. 边界与异常汇总

| 条件 | 行为 | 来源 |
|---|---|---|
| stdin 非合法 JSON | `JSON.parse` 抛错，进程非零退出 | `websectiga_cli.js:11` |
| `code` 短于 1000 或形态不符 | `invalid scripting JSVMP code` | `:13-15` |
| 程序运行超时 | `vm` 抛 `Script execution timed out`（`timeoutMs`） | `:205-208` |
| 程序从未调用 `seccallback` | `websectiga: ""`，Python 门禁拒绝 | `:193-196` |
| 程序访问未提供的 DOM API | 得到 `undefined` 或抛 `TypeError`（没有递归 Proxy 兜底） | 宿主清单 `:43-196` |
| `div.appendChild` 被调用 | 抛 `TypeError('Illegal invocation')` | `:82-86` |
| DS 响应无 `getdss()` | PC `ValueError('ds 响应未匹配 getdss() 模式')`；Creator `ValueError('ds response does not contain getdss()')` | `xhs_pc/dsl.py:152-153`；`xhs_core/dsl.py:110-111` |
| Creator DS 响应无程序 | `ValueError('ds response does not contain the DS runtime program')` | `xhs_core/dsl.py:112-113` |
| DS 首次拉取失败 | PC `RuntimeError('ds 接口首次 fetch 失败：{e}')`；Creator `RuntimeError('ds fetch failed for appId=ugc: {exc}')` | `xhs_pc/dsl.py:113`；`xhs_core/dsl.py:74-76` |
| DS 过期后刷新失败 | 返回旧值，不报错 | `xhs_pc/dsl.py:109-112`；`xhs_core/dsl.py:71-73` |
| `_dsf` 程序缺失/不合法 | `Creator DS program is missing or invalid` | `sign.js:87-89` |
| `_dsf` 未导出 | `Creator DS program did not export _dsf` | `sign.js:93-95` |
| `_dsf` 输出非 16 字节 | `Creator _dsf output must be 16 bytes` | `sign.js:97-102` |
| MNS 层 `dsSigBytes` 非 16 字节 | `mns dsSigBytes must be 16 bytes` | `mns.js:172` |
| Creator 0101 缺 `dsProgram` | `Creator mns0101 requires the server-issued DS program for exact _dsf` | `xhs_creator/runtime.py:96-103` |
| Creator 登录时 DS 未激活 | `Creator DS program was not activated after bootstrap` | `apis/xhs_creator_login_apis.py:600-601` |

---

## 6. 重写注意

1. **websectiga 无法“纯算”**：Rust 侧必须内置一个 JS 引擎（QuickJS/boa 等），并按 2.4 的清单构造宿主。第 1 项（`Function.prototype.toString` 改写）与第 5 项（品牌放在原型上）最容易被漏掉；`Object.getOwnPropertyNames(navigator)` 必须为空。
2. `globalThis` 被替换成假 `window`，但 `Array/Object/Math` 等仍是引擎原生对象——在 QuickJS 里这意味着“把假 window 的属性指向引擎的全局内建”，而不是另造一套。
3. `process/Buffer/__dirname/__filename` 是“存在但为 `undefined` 且不可写”，不是删除。
4. `vm.runInThisContext` 的超时需要引擎的中断机制（QuickJS 的 `interrupt_handler`）来实现；超时值 PC 15 s、Creator 10 s。
5. `_dsf` 在**全新 realm** 中运行，只提供 `global`；调用形式固定为 `_dsf(null, [24 个数字])`，结果取 16 个 0..255 整数。
6. 结果的大小写处理不同：Creator 转小写，PC 不转。
7. 两套缓存时间：`DsFetcher` 300 s（从发起请求起算）、`dsllt` 15 分钟。
8. PC 的 `_dsf` 走本地静态实现，不需要服务端程序；Creator 必须有。

---

## 7. 来源索引

| 主题 | 文件:行 |
|---|---|
| websectiga CLI 全文 | `R/xhs_utils/xhs_core/js/websectiga_cli.js:1-220` |
| 环境伪装工具 | `R/xhs_utils/xhs_core/js/websectiga_env.js:18-512`（`setFuncNative :51-66`、`setObjNative :79-89`、`getNativeProto :100-109`、`createProxy :261-394`、`init :407-440`、`report :444-490`） |
| 核心适配 `generate_websectiga` / `run_node_json` | `R/xhs_utils/xhs_core/runtime.py:12-87` |
| PC 适配 `generate_websectiga` | `R/xhs_utils/xhs_pc/runtime.py:20-35`, `:217-269` |
| Creator 转出 | `R/xhs_utils/xhs_creator/runtime.py:16`, `:188` |
| PC 登录链 scripting / websectiga | `R/apis/xhs_pc_login_apis.py:43`, `:234-262`, `:367-417` |
| Creator 登录链 scripting / websectiga / DS | `R/apis/xhs_creator_login_apis.py:44-49`, `:428-511`, `:589-678` |
| 平台 origin | `R/xhs_utils/xhs_core/auth.py:54-85` |
| DS 拉取（通用/Creator） | `R/xhs_utils/xhs_core/dsl.py:11-120` |
| DS 拉取（PC） | `R/xhs_utils/xhs_pc/dsl.py:50-186` |
| Creator DS 单例与标签常量 | `R/xhs_utils/xhs_creator/dsl.py:1-37` |
| `_dsf` 执行与输入构造 | `R/xhs_utils/xhs_core/js/sign.js:85-104`, `:134`, `:137-154` |
| MNS 包尾与本地 `dsf()` | `R/xhs_utils/xhs_core/js/mns.js:104-135`, `:162-176`, `:195-200` |
| Creator 签名门禁 | `R/xhs_utils/xhs_creator/runtime.py:26-32`, `:79-103`, `:113-126`, `:147-157` |
| 会话状态（`dsllt`、`dsl_pair`、`next_sign_context`） | `R/xhs_utils/xhs_creator/state.py:19`, `:320-324`, `:418-433`, `:530-563`, `:598-601`；`R/xhs_utils/xhs_pc/state.py:30`, `:289-293`, `:559-607`, `:678-689` |
| Auth 层 DS 物料 | `R/xhs_utils/xhs_creator/auth.py:230-265`；`R/xhs_utils/xhs_pc/auth.py:387-407`, `:533-545` |
