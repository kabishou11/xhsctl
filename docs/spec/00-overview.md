# 00 · 总览：仓库地图、平台常量、调用约定、依赖与入口

> 参考仓库：`/Users/kabishou11/媒体运营/_ref/Spider_XHS`，git 提交 `7b5a8f35516276fb18ec21e50dab5e081d689ca1`（提交说明 `docs: add AdsPower sponsor ad (#199)`）。
> 本文所有 `路径:行号` 均相对该仓库根目录。只读审阅，未执行任何上游代码。
> 标注约定：**[已确认]** = 直接读自源码/数据文件；**⚠️ 未确认** = 推断或需运行才能证实。

---

## 1. 概述

Spider_XHS 是一个 Python 3.10+ 客户端，把小红书四个 Web 侧平台（PC 主站、创作者中心、直播/私信、蒲公英/千帆）的 HTTP 接口封装成可直接调用的 API 类。所有签名参数（`a1`、`web_id`、`b1`、`websectiga`、`sec_poison_id`、`gid`、`x-s`、`x-t`、`x-s-common`、`x-b3-traceid`、`x-xray-traceid`、`x-rap-param`、`search_id`、`request_id`、`profileData`）都由本地计算，**密码学与签名的唯一实现是 Node.js 脚本**（`xhs_utils/xhs_core/js/`），Python 只负责：输入校验、拼 argv/stdin、启动 `node` 子进程、校验输出。全程不启动、不连接浏览器。（README.md:84-86, 309-313）

分层（自上而下）：

```
入口层      main.py / spider/spider.py / demo.py
API 层      apis/*.py                （每个方法 = 组装 + 发请求 + 解析）
鉴权层      xhs_utils/xhs_pc/        xhs_utils/xhs_creator/      xhs_utils/xhs_auth.py
            ├─ auth.py    用户输入 + Cookie/存储生命周期（XHSPcAuth / XHSCreatorAuth）
            ├─ state.py   b1/MNS/会话计数/release 模板（PcDeviceProfile / CreatorDeviceProfile）
            ├─ params.py  请求头模板 + 请求头顺序表 + 签名调用
            ├─ runtime.py Node 适配层
            ├─ http.py    curl_cffi 传输默认值
            └─ dsl.py     _dsl 锚点拉取
共享层      xhs_utils/xhs_core/      （auth.py 平台常量、http.py 传输、cookies.py、runtime.py、dsl.py、ssk.py、params.py、js/）
算法层      xhs_utils/xhs_core/js/   唯一算法实现；xhs_pc/js、xhs_creator/js 只放平台模板与薄封装
```

**被谁调用**：`XHS_Apis` 只接受 `XHSPcAuth`，`XHS_Creator_Apis` 只接受 `XHSCreatorAuth`，`XHSLiveAPI` 只接受 `XHSPcAuth`；类型不符直接抛 `TypeError`（apis/xhs_pc_apis.py:82-85；apis/xhs_creator_apis.py:153-159；apis/xhs_live.py:888-891）。两个 Auth 只能经工厂创建，直接构造抛 `TypeError`（xhs_utils/xhs_pc/auth.py:193-199；xhs_utils/xhs_creator/auth.py:110-116）。

---

## 2. 仓库地图（每个源码文件一句话职责）

行数/字节为 `wc` 实测。`author/` 目录（README 图片、logo、赞助商图）略过。

### 2.1 根目录与入口

| 文件 | 行/字节 | 职责 |
|---|---|---|
| `main.py` | 125 / 3955 | 手动测试入口：顶部三个常量选平台/登录方式/笔记链接，统一登录后各发一个请求（main.py:21-28, 100-121） |
| `demo.py` | 230 / 8434 | 三合一最小示例：`DEMO_TYPE` 选 `publish` / `live` / `im`（demo.py:22, 218-226） |
| `spider/spider.py` | 173 / 8147 | 爬虫入口：`Data_Spider` 封装「取笔记 → 下载媒体 → 写 Excel」三种批量流程（spider/spider.py:9-103, 106-173） |
| `spider/__init__.py` | 0 / 0 | 空文件，仅用于 `python -m spider.spider` |
| `requirements.txt` | 11 / 107 | Python 依赖（见 §6） |
| `package.json` / `package-lock.json` | 9 / 184，21 / 532 | Node 依赖，仅 `crypto-js ^4.2.0`（锁定 4.2.0） |
| `Dockerfile` | 29 / 550 | 镜像构建（见 §7） |
| `.env.example` | 1 / 11 | 一行 `COOKIES=''`，仅 `cookie` 登录模式读取（README.md:249-253） |
| `README.md` | 445 / 18746 | 功能清单、快速开始、目录说明、更新日志 |

### 2.2 `apis/`

| 文件 | 行/字节 | 职责 |
|---|---|---|
| `apis/__init__.py` | 17 / 477 | 只从 `xhs_live` 再导出 `XHSLiveAPI`、`XHSWebSocket` 与 7 个 protobuf/IM 编解码函数；**不导出** `XHS_Apis`、`XHS_Creator_Apis` |
| `apis/xhs_pc_apis.py` | 1558 / 67321 | `XHS_Apis`：PC 端采集接口（首页频道/推荐、用户、笔记、搜索、评论、消息、风控扫码、无水印地址），含 RAP/xy-direction 判定与 2 张 Creator note-manager 顺序表 |
| `apis/xhs_pc_login_apis.py` | 986 / 36369 | `XHSLoginApi`：PC 纯 HTTP 登录链（导航 → 安全初始化 → activate → webprofile → 二维码/短信 → 正式会话校验） |
| `apis/xhs_creator_apis.py` | 973 / 37780 | `XHS_Creator_Apis`：发布链（话题/地点/上传许可/上传/转码/发布）与已发布列表；含 Creator 发布 Cookie 顺序表 |
| `apis/xhs_creator_login_apis.py` | 1278 / 49938 | `XHSCreatorLoginApi`：Creator 纯 HTTP 登录链（含 customer 域 CAS、406 整会话重建重试） |
| `apis/xhs_live.py` | 1526 / 69321 | `XHSLiveAPI`（直播间/IM 的签名 HTTP）、`XHSWebSocket`（RWP 推送长连接、帧信封）、protobuf 编解码、短视频链接 RSA 加密 |
| `apis/xhs_pugongying_apis.py` | 176 / 7878 | `PuGongYingAPI`：蒲公英 KOL 搜索/详情/粉丝画像/合作邀请（用 `requests`，非 curl_cffi） |
| `apis/xhs_qianfan_apis.py` | 116 / 5495 | `QianFanAPI`：千帆分销商列表/详情/店铺/商品/粉丝（用 `requests`，无签名） |

### 2.3 `xhs_utils/`（顶层）

| 文件 | 行/字节 | 职责 |
|---|---|---|
| `xhs_utils/__init__.py` | 0 / 0 | 空 |
| `xhs_utils/common_util.py` | 43 / 1185 | `init()`（建 `datas/` 目录、读 `.env`）、`generate_a1()`、`generate_web_id()` |
| `xhs_utils/cookie_util.py` | 6 / 267 | `trans_cookies()`：Cookie 字符串 → dict（仅 `generate_request_params` 用于取 `a1`） |
| `xhs_utils/http_util.py` | 1 / 21 | 单常量 `REQUEST_TIMEOUT = 15`（全部业务请求的 `timeout`） |
| `xhs_utils/data_util.py` | 311 / 12575 | 数据落地：字段整理、`save_to_xlsx`、`download_media`（`requests` 流式下载）、`download_note` |
| `xhs_utils/xhs_util.py` | 4 / 171 | 旧导入路径兼容：`from xhs_utils.xhs_pc.params import *` |
| `xhs_utils/xhs_auth.py` | 151 / 4453 | `XHSUnifiedAuth`：一次 PC 登录，`pc` / `creator` 两个视图，`creator` 懒初始化 |
| `xhs_utils/xhs_creator_util.py` | 307 / 11654 | Creator 发布业务数据辅助（上传头、图文/视频 body、地点/许可参数）；**唯一使用 PyExecJS 的模块**；加载 Creator RAP 指纹模板 |
| `xhs_utils/xhs_pugongying_util.py` | 149 / 5409 | 蒲公英请求头模板（签名请求用 Edge 122 UA，`user/info` 用 Chrome 152 UA）与 `generate_xs` 签名调用、搜索 body |
| `xhs_utils/xhs_qianfan_util.py` | 75 / 3326 | 千帆请求头模板与列表 body |

### 2.4 `xhs_utils/xhs_core/`（PC/Creator 共用）

| 文件 | 行/字节 | 职责 |
|---|---|---|
| `__init__.py` | 19 / 404 | 导出 `AUTH_LOGIN_SOURCES`、`XHSPlatformConfig`、两个平台配置、`XHSAuth`、`BrowserHttpClient` |
| `auth.py` | 131 / 4186 | 平台身份/origin 元数据（§3）与 `XHSAuth` 基类（`origin()`、`domains`、`_bind_platform`） |
| `http.py` | 198 / 6752 | `BrowserHttpClient`（curl_cffi Chrome 伪装传输）与 `ordered_wire_headers`（请求头顺序契约）—— 见 `01-http-wire.md` |
| `cookies.py` | 180 / 6115 | `HostCookieStore`：按 host 隔离的有序 Cookie 存储 —— 见 `01-http-wire.md` |
| `runtime.py` | 87 / 2966 | `run_node_json()`（stdin JSON → 子进程 → 取 stdout 末行 JSON）、`generate_websectiga()`（core 版）—— 见 `11-js-runtime.md` |
| `params.py` | 34 / 1004 | `generate_x_b3_traceid`、`generate_xray_traceid`、`splice_str`（Creator 侧引用此处的版本） |
| `dsl.py` | 123 / 3670 | `DsFetcher`：按 `appId` 拉 `_dsl` 锚点 + 完整 DS 程序，5 分钟缓存、失败回退旧值 |
| `ssk.py` | 75 / 3094 | Web/App 共用 SSK 原语：X25519 + AES-256-GCM（**依赖未声明的 `cryptography`**） |
| `js/sign.js` | 225 / 9722 | X-s / X-t / X-S-Common 签名入口（调用 mns.js、xs_common.js）；CLI 见 `11-js-runtime.md` |
| `js/mns.js` | 340 / 12634 | mnsv2 三档位（0101/0201/0301）纯算法；启动时读取两份密钥流 JSON |
| `js/xs_common.js` | 79 / 3160 | X-S-Common 纯算 |
| `js/b1.js` | 210 / 8009 | b1 生成/解码（RC4 + 自定义 Base64） |
| `js/websectiga_cli.js` | 220 / 7298 | 在 `vm` 沙箱里执行服务端下发的 scripting 程序，取 `seccallback` 回调值作 `websectiga` |
| `js/websectiga_env.js` | 512 / 19664 | 上者用的「环境补齐引擎」（函数/对象伪装工具、原型工厂、Proxy） |
| `js/mns_keystreams.json` | 0 行 / 2753 | 0201/0301 密钥流 —— 见 `12-data-files.md` |
| `js/mns_0101_keystream.json` | 5 / 301 | 0101 密钥流 —— 见 `12-data-files.md` |

### 2.5 `xhs_utils/xhs_pc/`

| 文件 | 行/字节 | 职责 |
|---|---|---|
| `__init__.py` | 24 / 667 | 导出 `PC_PARAMETER_SOURCES`、`XHSAuth`、`XHSPcAuth`、`PcHttpClient`、`B1RuntimeState`、`PcDeviceProfile` |
| `auth.py` | 541 / 21617 | `PC_PARAMETER_SOURCES`（参数归属表）与 `XHSPcAuth`（三工厂、Cookie/HostCookieStore 持有、签名上下文、dsl_pair） |
| `state.py` | 797 / 30640 | `PcDeviceProfile` / `PcSessionState` / `B1RuntimeState`：release 模板、`document_cookie`、b1/MNS/会话计数、`dsl_pair` |
| `params.py` | 598 / 23014 | PC 请求头常量、14 张请求头顺序表、4 个 header builder、`generate_xs_xs_common`、`generate_x_rap_param`、`murmur_hash3_32`、search_id 生成 |
| `runtime.py` | 354 / 12270 | PC Node 适配：`generate_b1`、`run_signer`、`create_web_ssk_handshake`/`accept_web_ssk`、`generate_websectiga`、`generate_profile_data` |
| `http.py` | 37 / 835 | `PcHttpClient` 默认值：`chrome146` / `gzip, deflate, br, zstd` / `v2tls` |
| `dsl.py` | 186 / 5870 | PC 专用 `DsFetcher`（仅 `xhs-pc-web`，只取 `getdss()` 值）+ 模块级单例 `get_dsl()`；`DSN_STATIC = 'a3'` |
| `js/sign.js` | 6 / 236 | 薄封装 → `../../xhs_core/js/sign.js` |
| `js/b1.js` | 9 / 376 | 薄封装 → `../../xhs_core/js/b1.js` |
| `js/mns.js` | 4 / 135 | 薄封装 → `../../xhs_core/js/mns.js` |
| `js/xs_common.js` | 4 / 147 | 薄封装 → `../../xhs_core/js/xs_common.js` |
| `js/profile.js` | 141 / 5474 | PC `profileData`：字段装配 → JSON → Base64 → DES-ECB 零填充 → hex（用 `crypto-js`） |
| `js/web_ssk.js` | 82 / 2830 | X25519 握手与 SSK 解密（Node `crypto`） |
| `js/rap_cli.js` | 30 / 1181 | `x-rap-param` CLI：读模板 → `buildRapPure` → 输出 `ByQ…` |
| `js/rap.js` | 173 / 8457 | `x-rap-param` 载荷构造（xxHash32、TLV 段、信封） |
| `js/rap_crypto.js` | 73 / 4485 | RAP 加密侧：gzip → 随机填充 → XOR → AES-128-ECB（自研 S-box） |
| `js/aes_encrypt.js` / `aes_decrypt.js` | 30 / 1837，22 / 1629 | 可换 S-box 的 AES-128 单块加/解密 |
| `js/deflate.js` | 320 / 10520 | 浏览器字节对齐的 DEFLATE/gzip 编码器 |
| `js/reference_profile.json` | 254 / 19305 | PC release/b1/MNS/webProfile/rap 模板 —— 见 `12-data-files.md` |
| `js/rap_fingerprint_template.json` | 7 / 608 | PC RAP 指纹模板 —— 见 `12-data-files.md` |

### 2.6 `xhs_utils/xhs_creator/`

| 文件 | 行/字节 | 职责 |
|---|---|---|
| `__init__.py` | 22 / 734 | 导出 `CREATOR_PARAMETER_SOURCES`、`XHSAuth`、`XHSCreatorAuth`、`CreatorHttpClient`、`CreatorB1RuntimeState`、`CreatorDeviceProfile` |
| `auth.py` | 550 / 22348 | `CREATOR_PARAMETER_SOURCES` 与 `XHSCreatorAuth`（四工厂含 `from_pc_auth`，DS 程序安装） |
| `state.py` | 645 / 24295 | `CreatorDeviceProfile` / `CreatorSessionState` / `CreatorB1RuntimeState`；`document_cookie_header` 白名单式 |
| `params.py` | 360 / 12567 | Creator 请求头常量、11 张顺序表、3 个 header builder、签名调用、`splice_str(safe=':')` |
| `runtime.py` | 189 / 6729 | Creator Node 适配：`generate_b1`、`run_signer`（始终走 `@file`）、`generate_profile_data`；再导出 core 的 `generate_websectiga` |
| `http.py` | 40 / 1124 | `CreatorHttpClient` 默认值：`chrome150` / `gzip, deflate, br, zstd` / `v2tls` |
| `dsl.py` | 37 / 771 | `DsFetcher('ugc', referer=creator)` 单例；`get_ds_bundle()`；`DSN_READY='a1'`、`DSN_BOOTSTRAP='nop'` |
| `js/profile.js` | 115 / 3645 | Creator `profileData`（同算法，字段模板不同；强制要求 `documentCookie`） |
| `js/xhs_creator_signature.js` | 23 / 800 | ROS 上传 `q-signature`（HMAC-SHA1 两轮，**用 `crypto-js`**，经 PyExecJS 调用） |
| `js/xhs_creator_sign.js` | 29 / 771 | `urlSing()`：`md5("hIJXulBFYcGRQjrz" + value + hex(秒))`（经 PyExecJS 调用） |
| `js/reference_profile.json` | 317 / 11061 | Creator release/b1/MNS/webProfile 模板 —— 见 `12-data-files.md` |
| `js/rap_fingerprint_creator.json` | 6 / 1279 | Creator RAP 指纹模板 —— 见 `12-data-files.md` |

---

## 3. 平台 origin 常量表（逐字）

类型 `XHSPlatformConfig`（frozen dataclass，字段 `name` / `app_id` / `cookie_domain` / `origins`），构造时把每个 origin 去掉尾部 `/`，要求至少含 `web` 与 `api` 两个角色，否则抛 `ValueError('platform origins must contain web and api roles')`；每个值必须是 `http`/`https` 且带 netloc，否则抛 `ValueError(f'invalid {name} origin for {role}: {origin}')`。`origin(role)` 默认 `'api'`，角色不存在抛 `KeyError(f'{name} platform has no origin role {role!r}; available: …')`；`host(role)` 返回 netloc。（xhs_utils/xhs_core/auth.py:14-51）

### 3.1 `PC_PLATFORM_CONFIG`（xhs_utils/xhs_core/auth.py:54-68）**[已确认]**

| 字段 | 值 |
|---|---|
| `name` | `'pc'` |
| `app_id` | `'xhs-pc-web'` |
| `cookie_domain` | `'.xiaohongshu.com'` |

| 角色 | origin |
|---|---|
| `web` | `https://www.xiaohongshu.com` |
| `api` | `https://edith.xiaohongshu.com` |
| `search` | `https://so.xiaohongshu.com` |
| `live` | `https://live-room.xiaohongshu.com` |
| `login` | `https://www.xiaohongshu.com` |
| `security` | `https://as.xiaohongshu.com` |
| `captcha` | `https://edith.xiaohongshu.com` |
| `sem` | `https://pages.xiaohongshu.com` |

角色用途（调用点）：`api` = `XHS_Apis.base_url`（apis/xhs_pc_apis.py:87）；`search` = `so_base_url`（:88，用于 `/api/sns/web/v2/search/notes` 与 `/api/sns/web/search/history/sync` 与 `/api/sns/web/v1/dqa/recommend/query`）；登录链 `base_url`=api、`as_url`=security、`web_url`=web、`sem_url`=sem（apis/xhs_pc_login_apis.py:73-77）。`live` 角色虽已定义，但 `XHSLiveAPI` 实际用的是 `xhs_live.py` 自己的常量 `LIVE_ORIGIN`（同值，apis/xhs_live.py:30, 893）。

### 3.2 `CREATOR_PLATFORM_CONFIG`（xhs_utils/xhs_core/auth.py:71-85）**[已确认]**

| 字段 | 值 |
|---|---|
| `name` | `'creator'` |
| `app_id` | `'ugc'` |
| `cookie_domain` | `'.xiaohongshu.com'` |

| 角色 | origin |
|---|---|
| `web` | `https://creator.xiaohongshu.com` |
| `api` | `https://creator.xiaohongshu.com` |
| `login` | `https://customer.xiaohongshu.com` |
| `security` | `https://as.xiaohongshu.com` |
| `captcha` | `https://edith.xiaohongshu.com` |
| `edith` | `https://edith.xiaohongshu.com` |
| `upload` | `https://ros-upload.xiaohongshu.com` |
| `public_web` | `https://www.xiaohongshu.com` |

角色用途：`XHS_Creator_Apis` 的 `base_url`=api、`upload_url`=upload、`edith_url`=edith、`xhs_web_url`=public_web（apis/xhs_creator_apis.py:162-165）；登录链 `customer_url`=login、`creator_url`=web、`as_url`=security、`edith_url`=captcha（apis/xhs_creator_login_apis.py:116-120）。注意 `login` 指向 `customer.xiaohongshu.com`（CAS 域），不是 creator 页面。

### 3.3 `AUTH_LOGIN_SOURCES`（xhs_utils/xhs_core/auth.py:11）**[已确认]**

`frozenset({'cookie', 'qrcode', 'phone'})`。`_bind_platform()` 把 `login_source` 缺省为 `'cookie'`，不在集合内抛 `ValueError('login_source must be cookie, qrcode, or phone')`（:114-122）。

---

## 4. 其他基址与 URL 常量（逐字）**[已确认]**

| 用途 | 值 | 来源 |
|---|---|---|
| DS 锚点（PC） | `https://as.xiaohongshu.com/api/sec/v1/ds?appId=xhs-pc-web` | xhs_utils/xhs_pc/dsl.py:51（`_DS_URL`） |
| DS 锚点（通用，按 appId 拼） | `https://as.xiaohongshu.com/api/sec/v1/ds?appId={app_id}` | xhs_utils/xhs_core/dsl.py:31-33；Creator 用 `appId=ugc`（xhs_utils/xhs_creator/dsl.py:6） |
| 直播 origin | `LIVE_ORIGIN = "https://live-room.xiaohongshu.com"` | apis/xhs_live.py:30 |
| 推送 WebSocket | `PUSH_URL = "wss://apppush-rws.xiaohongshu.com/rwp"` | apis/xhs_live.py:31 |
| 推送握手 Origin | `https://www.xiaohongshu.com` | apis/xhs_live.py:628 |
| 推送 Cookie 计算用 URL | 把 `PUSH_URL` 的 `wss://` 换成 `https://`（`ws://`→`http://`）后交给 `cookies_for_url` | apis/xhs_live.py:619-621 |
| 蒲公英基址 | `https://pgy.xiaohongshu.com` | apis/xhs_pugongying_apis.py:17 |
| 蒲公英 `user/info` | `https://pgy.xiaohongshu.com/api/solar/user/info` | apis/xhs_pugongying_apis.py:125, 150 |
| 千帆全部接口基址 | `https://pgy.xiaohongshu.com/api/draco/distributor-square/...`（7 条完整路径） | apis/xhs_qianfan_apis.py:10, 30, 54, 65, 80, 95, 110 |
| 无水印图片输出 | `https://ci.xiaohongshu.com/{token}?imageView2/format/jpeg` | apis/xhs_pc_apis.py:1545, 1548, 1551, 1554 |
| 无水印视频拼接 | `https://sns-video-bd.xhscdn.com/{origin_key}` | xhs_utils/data_util.py:116 |
| 无水印视频来源（HTML 抓取） | `https://www.xiaohongshu.com/explore/{note_id}`，取 `<meta name="og:video" content="…">` | apis/xhs_pc_apis.py:1514, 1521 |
| 风控二维码内容 | `https://www.xiaohongshu.com/web-login/qrcode-transfer?rid={rid}&verifyUuid={verify_uuid}&verifyType={verify_type}` | apis/xhs_pc_apis.py:1160-1161 |
| 风控二维码接口 | `POST /api/redcaptcha/v2/qr/init`、`POST /api/redcaptcha/v2/qr/status/query`（基址 = `XHSLoginApi.base_url` = edith） | apis/xhs_pc_apis.py:1154, 1176 |
| 公开笔记页导航 | `self.home_url = origin('web') + '/explore'` | apis/xhs_pc_login_apis.py:78 |
| websectiga 默认 pageUrl（PC） | `https://www.xiaohongshu.com/explore?channel_id=homefeed_recommend` | xhs_utils/xhs_pc/runtime.py:237 |
| websectiga 默认 pageUrl（core） | `https://creator.xiaohongshu.com/login` | xhs_utils/xhs_core/runtime.py:74-77 |

**蒲公英 / 千帆 的两条注意**：(1) 两者直接用 `requests`（HTTP/1.1，无浏览器 TLS 伪装），不走 `BrowserHttpClient`（apis/xhs_pugongying_apis.py:2；apis/xhs_qianfan_apis.py:2）；(2) 其请求头字典含键 `"authority": "pgy.xiaohongshu.com"`（xhs_utils/xhs_pugongying_util.py:59；xhs_utils/xhs_qianfan_util.py:6, 24），而 `ordered_wire_headers` 会剔除 `authority`（xhs_utils/xhs_core/http.py:48-52）——这两条路径不经过它。⚠️ 未确认：`requests` 是否把 `authority` 当普通头发到线上（按 `requests` 语义会原样发送，未抓包验证）。

---

## 5. 调用约定（返回形态）

### 5.1 三种返回形态 **[已确认]**

| 形态 | 定义 | 行为 |
|---|---|---|
| **A. 旧式三元组** | `return success, msg, res_json` | 整个方法体包在 `try/except Exception` 里；HTTP/JSON/签名任何异常都被吞掉，`logger.exception` 记录后 `success=False`、`msg=str(e)`、`res_json` 保持 `None` 或部分结果 |
| **B. 新式直返** | `return response.json()` | 不捕获异常；签名失败、`ordered_wire_headers` 契约失败、超时、非 JSON 都直接向上抛 |
| **C. 布尔 / 自身** | `risk_qr_verify → bool`；`bootstrap → self` | `bootstrap` 失败抛 `RuntimeError` |

形态 A 的统一模板（以 `get_user_me` 为例，apis/xhs_pc_apis.py:318-333）：`res_json=None` → `try`：`api` 拼路径 → `_request_params(api, data, method)` 得 `(headers, cookies, body)` → `self.http.get/post(url, headers=, data=, cookies=, proxies=, timeout=REQUEST_TIMEOUT)` → `res_json=response.json()` → `success, msg = res_json["success"], res_json.get('msg', '')` → `except Exception as e: success=False; msg=_log_api_error(e)`。注意 `res_json["success"]` 是**下标访问**：响应缺 `success` 键会 `KeyError`，被同一个 `except` 吞成 `success=False`。

### 5.2 `XHS_Apis`（apis/xhs_pc_apis.py）逐方法分类 **[已确认]**

**形态 A（32 个）**：`get_homefeed_all_channel` :187 · `get_homefeed_recommend` :204 · `get_homefeed_recommend_by_num` :255 · `get_user_info` :285 · `get_user_me` :318 · `get_user_note_info` :335 · `get_user_all_notes` :364 · `get_user_like_note_info` :395 · `get_user_all_like_note_info` :423 · `get_user_collect_note_info` :454 · `get_user_all_collect_note_info` :482 · `get_note_info` :513 · `get_search_keyword` :666 · `get_web_config` :686 · `get_system_config` :708 · `search_note` :938 · `search_some_note` :1011 · `search_user` :1047 · `search_some_user` :1076 · `get_note_out_comment` :1195 · `get_note_all_out_comment` :1222 · `get_note_inner_comment` :1251 · `get_note_all_inner_comment` :1280 · `get_note_all_comment` :1311 · `get_unread_message` :1335 · `get_metions` :1352 · `get_all_metions` :1375 · `get_likesAndcollects` :1400 · `get_all_likesAndcollects` :1423 · `get_new_connections` :1448 · `get_all_new_connections` :1471 · `get_note_no_water_video` :1497（静态方法）· `get_note_no_water_img` :1529（静态方法，不发请求）。
其中 `*_by_num` / `get_user_all_*` / `search_some_*` / `get_note_all_*` / `get_all_*` 是分页聚合器，第三项是列表（`note_list` / `user_list` / `comment` / `video_addr` / `new_url`）而非原始 JSON；聚合器内部调用形态 A 的单页方法，单页失败则 `raise Exception(msg)` 再被自己捕获。

**形态 B（16 个）**：`share_code` :565 · `get_widgets` :583 · `worldcup_note_seo` :606 · `report_note_metrics` :628 · `report_history_web` :646 · `get_trending_queries` :727 · `get_celestial_lt` :761 · `get_user_board` :780 · `get_dqa_recommend` :795 · `get_global_config` :815 · `get_worldcup_display_period` :826 · `get_worldcup_live_bar` :837 · `sync_search_history` :848 · `sync_search_history_captured` :868 · `search_onebox` :896 · `search_filter` :916。
形态 B 的共同差异：请求后调用 `self._merge_response_cookies(response, target)` 把响应 Cookie 并回 Auth（:931-936）；前 5 个（:565-663）不做这步。`share_code`/`get_widgets`/`worldcup_note_seo`/`report_note_metrics`/`report_history_web` 入参先经 `_captured_json_body(data, required, operation=…)` 校验：非 dict 抛 `TypeError(f'{operation} requires a mapping body')`，缺字段抛 `ValueError(f'{operation} missing captured fields: …')`，返回按入参顺序的新 dict（:548-563）。

**形态 C**：`bootstrap(proxies=None)` :90（调 `get_user_me`，取 `data.user_id`，调 `auth.set_user_id`，返回 `self`；失败抛 `RuntimeError('bootstrap user/me failed: {msg}')` 或 `RuntimeError('bootstrap: user/me 未返回 user_id')`）· `risk_qr_verify(...)` :1104（返回 `True` 验证通过 / `False` 超时）。

**内部**：`_request_params(api, data='', method='POST', tier=None, *, target_origin=None)` :120 → `(headers, wire_cookies, body)`；`_needs_rap` / `_needs_xy` :104-118（见 `01-http-wire.md` §7）。

### 5.3 `XHS_Creator_Apis`（apis/xhs_creator_apis.py）**[已确认]**

全部业务方法都是形态 A，但**入参错误直接抛**（不被吞）：
- `get_user_info` :241 · `get_topic` :282 · `get_location_info` :317 · `query_transcode` :520 · `encryption` :556 · `get_posted_notes_page` :878 → `(success, msg, res_json)`。
- `get_fileIds(media_type, proxies)` :343 → `(success, msg, (res_json, xt))`，第三项是二元组；成功文案 `'获取fileIds成功'`，内部 HTTP 异常时 `(False, msg, (last_json, last_xt))`；对 HTTP 406 或 `code == -1` 最多重试 3 次（:354, 429-443）。`get_file_ids` 是其别名 :450。
- `upload_media` :454 → `(True, "上传成功", res)` 或 `(False, msg, None)`；`res` 键：`fileIds`, `width`, `height`, `video_id`（图像额外 `file_size`, `mime_type="image/png"`；视频额外 `file_size`）。
- `post_note(noteInfo)` :587 → `(success, msg, res_json)`；`msg` 取 `msg → message → ('成功' | '发布失败')`；对 `code == -1` 最多重试 3 次（:737-751）；地点未找到、上传失败、话题不存在、视频未就绪等均 `raise`（:603, 606, 625, 628, 657, 670, 680, 700, 702）。
- `get_all_posted_notes(tab=0)` :935 → `(True, '成功', notes)`；`get_all_publish_note_info` :965 是其别名。
- `bootstrap` :234 → `self`，失败抛 `RuntimeError(f'Creator bootstrap user/info failed: {msg}')`。
- `get_user_info` 的 `msg` 规则不同：`res_json.get('msg') or ('成功' if success else '登录态无效')`（:276-277）。

### 5.4 `XHSLiveAPI`（apis/xhs_live.py）**[已确认]**

全部 HTTP 方法经 `_request(origin, api, *, method='GET', data='', referer=…, extra_headers=None)` :896-939，**一律 `return response.json()`（形态 B）**，异常上抛；`_request` 在返回前把响应 Cookie 经 `auth.update_cookies(updates, source_url=target)` 并回（:932-938）。`get_celestial_lt` :1419 额外把 `aLt/rLt/expiredAt/uid` 写进 `local_storage['RWP_LOGIN_TOKEN']`（JSON 字符串）并返回原始响应。

### 5.5 登录类 **[已确认]**

| 类 / 方法 | 返回 |
|---|---|
| `XHSLoginApi.generate_init_cookies()` :548 | 匿名 Cookie `dict`（异常上抛） |
| `XHSLoginApi.generate_qrcode(cookies)` :580 | `(True, '成功', {'cookies','qr_id','code','qr_url'})` 或 `(False, msg, None)` |
| `XHSLoginApi.check_qrcode_status(qr_id, code, cookies)` :621 | `(bool, msg, cookies)`；`codeStatus` 0/1/2/3 → `请扫描二维码` / `请确认登录` / `验证成功` / `二维码已过期` |
| `XHSLoginApi.get_user_info(cookies)` :741 | `(res.get('success', False), res.get('data', {}), cookies)` —— 第二项是 data，**不是 msg** |
| `XHSLoginApi.send_phone_code(phone, cookies, zone='86')` :761 | `(bool, msg, res)` |
| `XHSLoginApi.login_by_phone(phone, code, cookies, zone='86')` :782 | `(bool, msg, dict)` |
| `XHSLoginApi.qrcode_login(show_in_terminal=True, timeout_seconds=180, poll_interval=2.0)` :875 | Cookie 字符串或 `None`（任何失败都 `logger.error` 后返回 `None`） |
| `XHSLoginApi.phone_login()` :951 | Cookie 字符串或 `None`（用 `input()` 读手机号/验证码） |
| `XHSCreatorLoginApi.query_session(cookies)` :890 | `dict`（含 `active`、`success`、`message`、`cookies`） |
| `XHSCreatorLoginApi.check_session(cookies)` :896 | `(active, cookies)` |
| `XHSCreatorLoginApi.query_qrcode_status(qr_id, cookies)` :900 | `dict` |
| `XHSCreatorLoginApi.check_qrcode_status(qr_id, cookies)` :952 | `(success, message, cookies)` |
| `XHSCreatorLoginApi.get_user_info(...)` :956 | `(success, data, values)` |
| `XHSCreatorLoginApi.send_phone_code(...)` :1000 | `(success, message, dict)` |
| `XHSCreatorLoginApi.login_by_phone(...)` :1053 | `(success, message, dict)` |
| `XHSCreatorLoginApi.qrcode_login(show_in_terminal=True)` :1167 | Cookie 字符串或 `None` |
| `XHSCreatorLoginApi.phone_login()` :1230 | Cookie 字符串或 `None` |
| `XHSCreatorLoginApi.generate_init_cookies(*, complete_security=True)` :278 | Cookie `dict` |
| `XHSCreatorLoginApi.bootstrap_publish_navigation(*, path=...)` :325 | Cookie `dict`；HTTP ≥ 400 抛 `RuntimeError('Creator publish navigation failed (HTTP {status})')` |

### 5.6 蒲公英 / 千帆 **[已确认]**

`PuGongYingAPI`：`get_all_categories → dict`、`get_track/get_user_detail/get_user_fans_detail/get_user_fans_history/get_user_notes_detail/get_self_info/get_self_info_signed/send_invite → response.json()`、`get_user_by_page → (user_list, total)`、`get_some_user → list`、`choose_categories → (contentTag, distribution_category)`（交互式 `input()`）。`QianFanAPI` 同构，且**完全不签名**（无 `x-s`/`x-t`）。两者无 try/except，异常上抛。

### 5.7 超时 **[已确认]**

所有 `self.http.*` 与 `requests.*` 业务调用都传 `timeout=REQUEST_TIMEOUT`，`REQUEST_TIMEOUT = 15`（秒，xhs_utils/http_util.py:1）。例外：DS 拉取 `timeout=8`（xhs_utils/xhs_pc/dsl.py:139, 148；xhs_utils/xhs_core/dsl.py:99, 106）；扫码等待 `timeout_seconds=180` / `timeout=180.0`（apis/xhs_pc_login_apis.py:878；apis/xhs_pc_apis.py:1105）；Node 子进程超时见 `11-js-runtime.md`。

---

## 6. 依赖清单

### 6.1 `requirements.txt`（逐字，requirements.txt:1-10）**[已确认]**

```
PyExecJS
requests
curl_cffi==0.15.0
loguru
python-dotenv
retry
openpyxl
aiohttp
opencv-python
numpy
qrcode
```

### 6.2 `package.json`（逐字，package.json:6-8）**[已确认]**

`"dependencies": { "crypto-js": "^4.2.0" }`；`package-lock.json:15` 锁定 `4.2.0`，`lockfileVersion: 3`。`name: spider_xhs`、`version: 1.0.0`、`private: true`。

### 6.3 实际 import 与声明的差异 **[已确认]**

| 包 | 声明 | 实际使用点 | 结论 |
|---|---|---|---|
| `cryptography` | **未声明** | `xhs_utils/xhs_core/ssk.py:15-18`（X25519、AESGCM）；被 `apis/xhs_pc_login_apis.py:8-13` 导入，用于二维码/短信登录的 `client_public_key_base64` 与 SSK 解密 | **隐式依赖**：PC 登录链在 `import` 时就会 `ImportError` |
| `PyExecJS` | 声明 | 仅 `xhs_utils/xhs_creator_util.py:4, 16`（`execjs.compile`）；被 `signature_js` / `sign_js` 两个 `LazyStaticJS` 使用（:39-40） | 只服务 Creator 上传签名；PyExecJS 自身需要外部 JS 运行时（Node 已有） |
| `retry` | 声明 | 仅 `xhs_utils/data_util.py:10`（`from retry import retry`，用于媒体下载重试） | 不影响协议 |
| `requests` | 声明 | `data_util.py`（媒体下载）、`apis/xhs_pugongying_apis.py`、`apis/xhs_qianfan_apis.py`、`xhs_core/dsl.py:93`（无 `http_client` 时的回退） | HTTP/1.1 路径 |
| `curl_cffi==0.15.0` | **精确锁定** | `xhs_utils/xhs_core/http.py:13` | 见 §6.4 |
| `aiohttp` | 声明 | `apis/xhs_live.py:616`（WebSocket 与会话） | 推送长连接 |
| `opencv-python` / `numpy` | 声明 | `apis/xhs_creator_apis.py:104-105`（`_load_opencv`） | 图片/视频上传读取尺寸、抽封面 |
| `qrcode` | 声明 | `apis/xhs_pc_login_apis.py:860, 868`；`apis/xhs_pc_apis.py:1120` | 终端/图片二维码 |
| `loguru` / `python-dotenv` / `openpyxl` | 声明 | 日志 / `.env` / Excel | — |

**Node 侧内置模块**（无需安装）：`fs`、`path`、`crypto`、`vm`、`zlib`。**第三方**：仅 `crypto-js`，用于 `xhs_pc/js/profile.js:3`、`xhs_creator/js/profile.js:3`、`xhs_creator/js/xhs_creator_signature.js:1`（DES 与 HMAC-SHA1）。

### 6.4 ⚠️ 未确认：`curl_cffi==0.15.0` 与 `chrome150` 的矛盾

`CreatorHttpClient` 固定 `impersonate='chrome150'`（xhs_utils/xhs_creator/http.py:13），其注释写明「curl_cffi 0.16.2 does not ship a Chrome 152 profile yet; chrome150 is its newest supported profile」（:10-12）。在线核对 curl_cffi `v0.15.0` 的 README，开源支持目标最高列为 `chrome146`，**未列出 `chrome150`**；按其源码，不支持的 impersonate 值会抛 `ImpersonateError`。因此：按 `requirements.txt` 锁定版本安装时，Creator 请求链很可能在首个请求即失败；作者实际环境应为 0.16.x。**重写时不要照搬「0.15.0」这个绑定**；PC 用 `chrome146`、Creator 用 `chrome150` 这一「TLS/HTTP2 指纹取哪个 Chrome 版本」的事实本身是确认的。

### 6.5 版本事实（README.md:16-17, 227-228）**[已确认]**

README 声明 Python 3.10+、Node.js 20+。

---

## 7. `Dockerfile` 的问题

Dockerfile 全文 29 行，步骤：`python:3.10-slim` → apt 装 `curl gnupg build-essential git` → NodeSource 装 Node 20 → `pip install -r requirements.txt` → `COPY . .` → `EXPOSE 5000` → `ENV PYTHONUNBUFFERED=1`、`ENV NODE_ENV=production` → `CMD ["python", "-m", "spider.spider"]`（Dockerfile:1-29）。

| # | 问题 | 依据 | 影响 |
|---|---|---|---|
| 1 | **没有 `npm install` / `npm ci`** | Dockerfile 全文无 `npm`/`node_modules`；`.gitignore:2` 排除 `node_modules/`，`.gitignore:3-4` 排除 `/.env` 与 `/datas/` | `COPY . .` 后容器内没有 `crypto-js`；`xhs_pc/js/profile.js:3` 与 `xhs_creator/js/profile.js:3` 的 `require('crypto-js')` 在首次 `webprofile`/`profileData` 时抛 `MODULE_NOT_FOUND` → 登录链在 `ensure_webprofile` 处失败。签名主链（`sign.js`、`b1.js`、`mns.js`、`rap_cli.js`）只用 Node 内置模块，不受影响 |
| 2 | `requirements.txt` 锁 `curl_cffi==0.15.0` | §6.4 | 容器内 Creator 链不可用的风险 |
| 3 | `cryptography` 未声明 | §6.3 | 容器内 `import apis.xhs_pc_login_apis` 直接 `ImportError`，而 `XHSPcAuth.from_qrcode_login` 会走到它（xhs_utils/xhs_pc/auth.py:471） |
| 4 | `EXPOSE 5000` | Dockerfile:24 | 没有任何进程监听 5000（CMD 是爬虫脚本）；属于历史残留 |
| 5 | `ENV NODE_ENV=production` | Dockerfile:27 | 对脚本无实际作用 |
| 6 | CMD 运行 `spider.spider` | Dockerfile:29；README.md:326-329 的 `docker run -e COOKIES=…` | `spider/spider.py` 默认 `login_type = 'cookie'` 且读 `.env`/环境变量 `COOKIES`（spider/spider.py:113-129；xhs_utils/common_util.py:13-16）；脚本会连续执行三个示例任务（笔记、用户全部笔记、搜索「榴莲」）并写 `datas/` |

---

## 8. 三个入口各自演示的调用顺序

### 8.1 `main.py`（PC / Creator 登录后的最小手动测试）

常量：`PLATFORM = "creator"`、`LOGIN_TYPE = "qrcode"`、`NOTE_URL = …`（main.py:22-28）。

```
main()
├─ PLATFORM == "pc"
│   ├─ NOTE_URL 为空 → raise ValueError('PLATFORM="pc" 时请先填写 NOTE_URL')
│   ├─ LOGIN_TYPE=="qrcode" → pc_qrcode_login(NOTE_URL)
│   │     XHSUnifiedAuth.from_qrcode_login(show_in_terminal=True)
│   │       → auth.pc → XHS_Apis(auth).bootstrap() → api.get_note_info(note_url)
│   │       → _print_result(success, message, result)   # JSON 缩进 2 打印；失败 raise
│   │       → finally auth.close()
│   └─ LOGIN_TYPE=="phone" → pc_phone_login(note_url)   # XHSUnifiedAuth.from_phone_login()
└─ PLATFORM == "creator"
    ├─ creator_qrcode_login()：XHSUnifiedAuth.from_qrcode_login() → auth.creator（此处首次访问触发 XHSCreatorAuth.from_pc_auth）
    │     → XHS_Creator_Apis(auth).bootstrap() → get_all_posted_notes()
    └─ creator_phone_login()：XHSUnifiedAuth.from_phone_login() → 同上
```

来源：main.py:31-40（`_print_result`：失败 `raise RuntimeError(message)`）、:43-56、:59-92、:100-121。别名 `qrcode_login = pc_qrcode_login`、`phone_login = pc_phone_login`（:96-97）。`LOGIN_TYPE` 非法抛 `ValueError("LOGIN_TYPE 只支持 qrcode 或 phone")`，`PLATFORM` 非法抛 `ValueError("PLATFORM 只支持 pc 或 creator")`。

### 8.2 `spider/spider.py`（`python -m spider.spider`）

```
__main__
├─ cookies_str, base_path = init()          # 建 datas/media_datas、datas/excel_datas；load_dotenv 读 COOKIES
├─ login_type = 'cookie'（代码内改）→ 三选一：
│     'qrcode' → XHSPcAuth.from_qrcode_login(show_in_terminal=True)
│     'phone'  → XHSPcAuth.from_phone_login()
│     'cookie' → 无 COOKIES 则 raise ValueError('cookie 登录模式需要在 .env 中填写 COOKIES')；否则 XHSPcAuth.from_cookie(cookies_str)
│     其他     → ValueError('login_type 只支持 cookie / qrcode / phone')
├─ data_spider = Data_Spider(auth)；data_spider.xhs_apis.bootstrap()
├─ ① data_spider.spider_some_note(notes, base_path, 'all', 'test')
│     逐条 spider_note → XHS_Apis.get_note_info(note_url) → handle_note_info → download_note → save_to_xlsx
├─ ② data_spider.spider_user_all_note(user_url, base_path, 'all')
│     XHS_Apis.get_user_all_notes → 拼笔记 URL（带 xsec_token，无 xsec_source）→ spider_some_note
└─ ③ data_spider.spider_some_search_note(query, query_num, base_path, 'all', sort…, geo=None)
      XHS_Apis.search_some_note → 过滤 model_type == "note" → 拼笔记 URL（带 xsec_token）→ spider_some_note
```

来源：spider/spider.py:106-173、:9-103。注意 `XHSPcAuth.from_cookie()` 自身已调一次 `XHS_Apis(auth).bootstrap()`（xhs_utils/xhs_pc/auth.py:452-455），三种 Auth 工厂都会 bootstrap，因此 :132 的显式 `bootstrap()` 是重复调用（多一次 `user/me`）。

### 8.3 `demo.py`（扫码后的发布 / 直播 / 私信）

`DEMO_TYPE = "publish"`（demo.py:22）。

| 分支 | 调用顺序 | 来源 |
|---|---|---|
| `publish` → `creator_qrcode_publish()` | 校验本地图片存在 → `XHSUnifiedAuth.from_qrcode_login(show_in_terminal=True)` → `XHS_Creator_Apis(auth.creator).bootstrap()` → `post_note({'title','desc','media_type':"image",'images':[…],'type':1})` → 打印；`success=False` 则 `raise RuntimeError(message)`；`finally auth.close()` | demo.py:156-179 |
| `live` → `asyncio.run(pc_qrcode_listen_live())` | `LIVE_ROOM_ID` 为空抛 `ValueError("请先填写 LIVE_ROOM_ID")` → 统一登录 → `XHSLiveAPI(auth.pc)` → `await live.connect_push_from_storage(room_id=…)` → `async for event in websocket.events(): _print_event(event)` | demo.py:182-196, 218-222 |
| `im` → `asyncio.run(pc_qrcode_send_and_listen_im())` | `IM_RECEIVER_ID` 为空抛错 → 统一登录 → `XHSLiveAPI(auth.pc)` → `connect_push_from_storage()`（无 room_id；无 `RWP_LOGIN_TOKEN` 时内部先 `get_celestial_lt()`）→ `await websocket.send_private_message(IM_RECEIVER_ID, IM_MESSAGE)` → 持续监听 | demo.py:199-215, 223-224 |
| 其他 | `ValueError("DEMO_TYPE 只支持 publish、live 或 im")` | demo.py:225-226 |

`connect_push_from_storage` 的回退逻辑：`XHSWebSocket.from_auth_storage(auth)`；若 `sid` 为空 → `get_celestial_lt()` → 重建客户端 → `connect(room_id)`（apis/xhs_live.py:1175-1188）。

---

## 9. 重写注意

1. **两个平台各自独立状态、共用服务端登录 Cookie**：`XHSUnifiedAuth.creator` 懒初始化时走 `XHSCreatorAuth.from_pc_auth`，只搬运一份白名单 Cookie（`abRequestId, ets, a1, webId, unread, gid, web_session, id_token, x-rednote-datactry, x-rednote-holderctry, websectiga, sec_poison_id, _gray_did, customer-sso-sid, x-user-id-creator.xiaohongshu.com, customerClientId, access-token-creator.xiaohongshu.com, galaxy_creator_session_id, galaxy.creator.beaker.session.id`），再强制 `webBuild='1.26.0'`、`xsecappid='ugc'`、`loadts=now_ms()`（xhs_utils/xhs_creator/auth.py:350-372）。Rust 侧若做「一次登录两平台」，必须复制这个搬运清单。
2. **三种返回形态并存**，做 parity 表时逐方法标注；旧式方法把所有异常吞成 `success=False`，新式方法把 `ordered_wire_headers` 的 `RuntimeError` 直接抛给调用者。
3. `REQUEST_TIMEOUT=15` 是单一常量，DS 拉取 8 秒，扫码 180 秒；Node 子进程 10/20/30 秒（见 `11-js-runtime.md`）。
4. `XHS_Apis._request_params` 默认 `include_client_hints=False`（apis/xhs_pc_apis.py:151），Creator 同样（apis/xhs_creator_apis.py:204）：**业务 XHR 一律不带 `sec-ch-ua*`**，只有导航请求与登录链的 `security`/`honeypot`/`post`/`get` 类请求才带。详见 `01-http-wire.md`。
5. `requirements.txt` 与真实运行环境不一致（§6.4、§7）；文档以源码里的常量值为准，不以依赖锁定为准。

---

## 10. 来源索引

| 主题 | 来源 |
|---|---|
| 提交号 | `git log -1`：`7b5a8f3…` |
| 分层与设计声明 | README.md:69-88, 255-313, 333-367；xhs_utils/xhs_pc/__init__.py:1-11 |
| 平台配置 | xhs_utils/xhs_core/auth.py:11-122 |
| 其他基址 | apis/xhs_live.py:30-35, 619-629；apis/xhs_pugongying_apis.py:17, 125, 150；apis/xhs_qianfan_apis.py:10-110；xhs_utils/xhs_pc/dsl.py:51；xhs_utils/xhs_core/dsl.py:31-33；apis/xhs_pc_apis.py:1514-1554, 1160-1161；xhs_utils/data_util.py:116 |
| 调用约定 | apis/xhs_pc_apis.py:26-28, 82-185 及各方法；apis/xhs_creator_apis.py:119-232, 234-280, 343-452, 587-757, 935-967；apis/xhs_live.py:896-939；apis/xhs_pc_login_apis.py:548-986；apis/xhs_creator_login_apis.py:278-379, 890-1275；apis/xhs_pugongying_apis.py:15-176；apis/xhs_qianfan_apis.py:7-116 |
| 超时 | xhs_utils/http_util.py:1；xhs_utils/xhs_pc/dsl.py:139-148；apis/xhs_pc_login_apis.py:878；apis/xhs_pc_apis.py:1105 |
| 依赖 | requirements.txt:1-10；package.json:1-9；package-lock.json:1-21；全仓 import grep |
| Dockerfile | Dockerfile:1-29；README.md:324-329 |
| 入口 | main.py:1-125；spider/spider.py:9-173；demo.py:22-230 |
| curl_cffi 0.15.0 支持列表 | 在线核对 `lexiforest/curl_cffi` tag `v0.15.0` 的 `README.md`（未运行，⚠️ 可能与实际二进制支持集有出入） |
