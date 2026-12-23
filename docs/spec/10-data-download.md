# 10 · 数据落盘与调用顺序（`xhs_utils/data_util.py`、`spider/spider.py`、`demo.py`、`main.py`）

> 参考实现：`Spider_XHS` @ `7b5a8f3`。行号写法：`data_util.py:起-止`、`spider.py:…`、`demo.py:…`、`main.py:…`；其余依赖写全路径。
> 静态阅读，未执行参考代码；推断项标 ⚠️。
> “逐字节一致”在本文中的含义：目录名、文件名、文本文件内容、Excel 单元格文本逐字一致。`.xlsx` 本身是 zip 容器（含时间戳、库版本差异），**不要求也不应期待逐字节一致**。

---

## 1. 概述

`data_util.py` 是纯数据处理层，不含任何签名或登录逻辑，负责四件事：

1. 把 PC 接口返回的原始 JSON 映射成扁平记录（`handle_user_info` / `handle_note_info` / `handle_comment_info`）。
2. 把记录写入 Excel（`save_to_xlsx`）。
3. 下载媒体文件（`download_media`，带重试的 `download_note`）。
4. 写每条记录的 `info.json` 与 `detail.txt`。

调用方只有 `spider/spider.py` 的 `Data_Spider`（`spider.py:6`）。`handle_user_info` 与 `handle_comment_info` 在仓库内**没有调用点**，但 `save_to_xlsx` 支持它们的表型。

依赖库：`openpyxl`（Excel）、`requests`（下载，python-requests）、`retry`（重试装饰器）、`loguru`（日志）。`requirements.txt` 均未锁版本。

---

## 2. 输入与输出

### 2.1 目录结构（由 `common_util.init()` 决定，`xhs_utils/common_util.py:19-31`）

```
<仓库根>/datas/
├── media_datas/                       # base_path['media']
│   └── <昵称>_<user_id>/              # 一级目录：作者
│       └── <标题>_<note_id>/          # 二级目录：笔记
│           ├── info.json
│           ├── detail.txt
│           ├── image_0.jpg … image_{n-1}.jpg      # 图集
│           └── cover.jpg + video.mp4              # 视频
└── excel_datas/                       # base_path['excel']
    └── <excel_name>.xlsx
```

- 两个根目录不存在时用 `os.makedirs` 创建（仅首次）。
- `init()` 同时读取 `.env` 的 `COOKIES`（python-dotenv），返回 `(cookies_str, {'media': <abs>, 'excel': <abs>})`；路径都经 `os.path.abspath`。
- 路径均相对 `xhs_utils/common_util.py` 所在目录的上级（`../datas/...`）解析。

### 2.2 输入

| 名称 | 类型 | 说明 |
|---|---|---|
| `data`（handle_*） | `dict` | PC 接口原始 JSON 的一级片段：用户信息 / `/api/sns/web/v1/feed` 的单个 item / 单条评论 |
| `user_id` | `str` | `handle_user_info` 额外需要 |
| `datas` | `list[dict]` | handle_* 的输出记录列表 |
| `file_path` | `str` | xlsx 输出路径 |
| `type` | `'note'` / `'user'` / `'comment'` | Excel 表型 |
| `path`、`name`、`url`、`type` | `str` | `download_media`：目录、文件名（不含扩展名）、URL、`'image'` 或 `'video'` |
| `note_info` | `dict` | `handle_note_info` 的输出 |
| `save_choice` | `str` | `all` / `media` / `media-image` / `media-video` / `excel` |

### 2.3 输出

- handle_*：扁平 `dict`（键顺序见 §3.5）。
- `save_to_xlsx`：无返回值，写文件并 `logger.info("数据保存至 <路径>")`。
- `download_note`：返回 `save_path`（二级目录的字符串路径）。
- `Data_Spider.spider_note`：`(success: bool, msg, note_info: dict | None)`。
- `Data_Spider.spider_some_note`：无返回值。
- `Data_Spider.spider_user_all_note` / `spider_some_search_note`：`(note_list: list[str], success, msg)`。

---

## 3. 精确规则

### 3.1 文件名清洗 `norm_str`（`data_util.py:15-17`）

- 用正则 `[\\/:*?\"<>| ]+` 把**连续的**反斜杠、斜杠、冒号、星号、问号、双引号、小于号、大于号、竖线、**半角空格**整段删除（替换为空串，不是替换为下划线）。
- 再删除所有 `\n` 与 `\r`。
- **不处理**：制表符 `\t`、不间断空格、全角空格等其余空白；也不做 Unicode 归一化；不裁剪首尾。
- 截断（`download_note`，`:284-286`）：先 `norm_str` 再按**字符（码点）**切片——标题取前 **40** 个字符，昵称取前 **20** 个字符。Rust 对应 `s.chars().take(n)`。

### 3.2 Excel 非法字符清洗 `norm_text`（`data_util.py:19-22`）

删除码点在 `0x00–0x08`、`0x0B–0x0C`、`0x0E–0x1F` 的字符（即 openpyxl 的 `ILLEGAL_CHARACTERS_RE`）。保留 `0x09 TAB`、`0x0A LF`、`0x0D CR` 与 `0x7F`。只对 Excel 单元格使用，不用于文件名与文本文件。

### 3.3 时间格式化 `timestamp_to_str`（`data_util.py:25-28`）

输入毫秒时间戳；`time.localtime(ts / 1000)` 后按 `%Y-%m-%d %H:%M:%S` 格式化，**使用本机时区**（无时区参数）。Rust 需读取系统本地时区（如 `chrono::Local`）。

### 3.4 媒体下载 `download_media`（`data_util.py:218-236`）

| 项 | 规则 |
|---|---|
| 目标路径 | `Path(path) / f'{name}.{"jpg" if type == "image" else "mp4"}'` —— `type` 为 `'image'` 用 `.jpg`，**其他一切值**都用 `.mp4` |
| 空 URL | `ValueError(f'{type} url is empty: {name}')` |
| 请求头 | **不带任何自定义头**：没有 UA、没有 Referer、没有 Cookie、没有代理。只有 python-requests 的默认头（⚠️ 未确认：默认 `User-Agent: python-requests/x.y.z`、`Accept-Encoding` 等随安装环境变化） |
| 超时 | `REQUEST_TIMEOUT = 15` 秒，连接与读取共用同一值 |
| 图片 | `requests.get(url, timeout=15)`，`raise_for_status()`，整体写入（`"wb"`） |
| 视频 | `requests.get(url, stream=True, timeout=15)`，`raise_for_status()`，按 `iter_content(chunk_size=1024 * 1024)` **1 MiB 分块**顺序写入（`"wb"`）。累计的 `size` 变量未被使用 |
| `type` 既非 `image` 也非 `video` | 不下载也不报错，静默返回 |

### 3.5 重试装饰器（`data_util.py:279`）

`@retry(tries=3, delay=1)` 装饰在 `download_note` **整个函数**上（不是单个文件）。

| 参数 | 含义 |
|---|---|
| `tries=3` | 最多调用 3 次（首次 + 2 次重试） |
| `delay=1` | 基础间隔 1 秒 |
| 触发条件 | 默认任何 `Exception` |
| 其余参数（`backoff`、`jitter`、`max_delay`） | 取 `retry` 库默认值 |

⚠️ 未确认：`requirements.txt` 只写了 `retry` 未锁版本，默认 `backoff`/`jitter` 的精确语义需以实际安装版本为准。

**副作用**：任何一张图失败都会让整个 `download_note` 从头重跑——重写 `info.json`、`detail.txt`，并重新下载之前已成功的文件。

### 3.6 `download_note` 流程（`data_util.py:280-307`）

1. `title = norm_str(note_info['title'])[:40]`；`nickname = norm_str(note_info['nickname'])[:20]`。
2. 若 `title.strip() == ''` → `title = '无标题'`（在截断**之后**判断）。
3. `save_path = str(Path(path) / f'{nickname}_{user_id}' / f'{title}_{note_id}')`；`mkdir(parents=True, exist_ok=True)`。
4. 写 `info.json`：`open(…, 'w', encoding='utf-8')`，内容为 `json.dumps(note_info) + '\n'`。**默认参数**：`ensure_ascii=True`（中文 → `\uXXXX`，小写十六进制）、分隔符 `', '` 与 `': '`（**带空格**）、单行、键顺序即 `handle_note_info` 的输出顺序。
5. 写 `detail.txt`（`save_note_detail`，见 §3.7）。
6. 分支：
   - `note_type == '图集'` 且 `save_choice ∈ {'media', 'media-image', 'all'}` → 对 `image_list` 按下标 `i` 依次 `download_media(save_path, f'image_{i}', url, 'image')`（从 `image_0` 开始）。
   - `note_type == '视频'` 且 `save_choice ∈ {'media', 'media-video', 'all'}` → `video_cover` 为真值则下载 `cover`（image），否则 `logger.warning("video cover url is empty: <note_id>")`；`video_addr` 为真值则下载 `video`（video），否则 `logger.warning("video url is empty: <note_id>")`。
7. 返回 `save_path`。

**注意**：第 3-5 步不受 `save_choice` 影响——只要调用了 `download_note`，目录、`info.json`、`detail.txt` 一定会生成。`spider_some_note` 只在 `save_choice == 'all'` 或 `'media' in save_choice` 时才调用它。

### 3.7 `detail.txt` 内容（UTF-8，`data_util.py:238-275`）

每行 `"<标签>: <值>\n"`，用 `open(…, "w", encoding="utf-8")` 写入——换行符按**文本模式**处理（POSIX 为 `\n`，Windows 会变成 `\r\n`）。值一律用 Python `str()` 转换：列表是 Python 列表 `repr`（如 `['a', 'b']`，空列表 `[]`），`None` 是字面量 `None`。

`save_note_detail` 的 19 行，标签逐字（顺序即 `handle_note_info` 的键顺序）：

`笔记id`、`笔记url`、`笔记类型`、`用户id`、`用户主页url`、`昵称`、`头像url`、`标题`、`描述`、`点赞数量`、`收藏数量`、`评论数量`、`分享数量`、`视频封面url`、`视频地址url`、`图片地址url列表`、`标签`、`上传时间`、`ip归属地`

`save_user_detail` 的 12 行，标签逐字：

`用户id`、`用户主页url`、`用户名`、`头像url`、`小红书号`、`性别`、`ip地址`、`介绍`、`关注数量`、`粉丝数量`、`作品被赞和收藏数量`、`标签`

### 3.8 Excel 三种表头与行映射（`save_to_xlsx`，`data_util.py:197-216`）

工作簿：`openpyxl.Workbook()` 新建，使用默认活动表（标题 `Sheet`），无任何样式、列宽、类型设置；`wb.save(file_path)`。所有单元格都是**字符串**（数字、计数也以文本写入）。

单元格值 = `norm_text(str(data.get(key, '')))`。注意：键存在但值为 `None` 时得到字面量 `None`（例如图集笔记的“视频封面url”“视频地址url”两列就是 `None` 文本）；列表是 Python 列表 `repr`。

表型选择：`type == 'note'` → note 表头；`'user'` → user 表头；**其他任何值** → comment 表头与 comment 键。

**note（19 列，表头与键一一对应）**

| # | 表头（逐字） | 键 |
|---|---|---|
| 1 | 笔记id | `note_id` |
| 2 | 笔记url | `note_url` |
| 3 | 笔记类型 | `note_type` |
| 4 | 用户id | `user_id` |
| 5 | 用户主页url | `home_url` |
| 6 | 昵称 | `nickname` |
| 7 | 头像url | `avatar` |
| 8 | 标题 | `title` |
| 9 | 描述 | `desc` |
| 10 | 点赞数量 | `liked_count` |
| 11 | 收藏数量 | `collected_count` |
| 12 | 评论数量 | `comment_count` |
| 13 | 分享数量 | `share_count` |
| 14 | 视频封面url | `video_cover` |
| 15 | 视频地址url | `video_addr` |
| 16 | 图片地址url列表 | `image_list` |
| 17 | 标签 | `tags` |
| 18 | 上传时间 | `upload_time` |
| 19 | ip归属地 | `ip_location` |

**user（12 列）**

| # | 表头（逐字） | 键 |
|---|---|---|
| 1 | 用户id | `user_id` |
| 2 | 用户主页url | `home_url` |
| 3 | 用户名 | `nickname` |
| 4 | 头像url | `avatar` |
| 5 | 小红书号 | `red_id` |
| 6 | 性别 | `gender` |
| 7 | ip地址 | `ip_location` |
| 8 | 介绍 | `desc` |
| 9 | 关注数量 | `follows` |
| 10 | 粉丝数量 | `fans` |
| 11 | 作品被赞和收藏数量 | `interaction` |
| 12 | 标签 | `tags` |

**comment（13 列）**

| # | 表头（逐字） | 键 |
|---|---|---|
| 1 | 笔记id | `note_id` |
| 2 | 笔记url | `note_url` |
| 3 | 评论id | `comment_id` |
| 4 | 用户id | `user_id` |
| 5 | 用户主页url | `home_url` |
| 6 | 昵称 | `nickname` |
| 7 | 头像url | `avatar` |
| 8 | 评论内容 | `content` |
| 9 | 评论标签 | `show_tags` |
| 10 | 点赞数量 | `like_count` |
| 11 | 上传时间 | `upload_time` |
| 12 | ip归属地 | `ip_location` |
| 13 | 图片地址url列表 | `pictures` |

### 3.9 记录映射

**`handle_note_info(data)`**（`data_util.py:69-152`）—— 输出键顺序：
`note_id, note_url, note_type, user_id, home_url, nickname, avatar, title, desc, liked_count, collected_count, comment_count, share_count, video_cover, video_addr, image_list, tags, upload_time, ip_location`

| 键 | 取值规则 |
|---|---|
| `note_id` | `data['id']` |
| `note_url` | `data['url']`（由 `spider_note` 在调用前注入，见 §3.12） |
| `note_type` | `data['note_card']['type'] == 'normal'` → `'图集'`；**其他任何值** → `'视频'` |
| `user_id` / `nickname` / `avatar` | `data['note_card']['user']` 的 `user_id` / `nickname` / `avatar` |
| `home_url` | `https://www.xiaohongshu.com/user/profile/<user_id>` |
| `title` | `note_card['title']`；`title.strip() == ''` → `'无标题'`（此处**未**截断） |
| `desc` | `note_card['desc']` |
| `liked_count` / `collected_count` / `comment_count` / `share_count` | `note_card['interact_info']` 同名键，**原样保留**（可能是 `"1.2万"` 之类字符串，⚠️ 未确认实际类型） |
| `image_list` | 对 `note_card['image_list']` 每项取 `image['info_list'][1]['url']`（**固定下标 1**）；该项抛 `KeyError/IndexError/TypeError` 则跳过该图 |
| `video_cover` | 视频：`image_list[0]`，空列表则 `None`；图集：`None` |
| `video_addr` | 见 §3.10；图集为 `None` |
| `tags` | `note_card['tag_list']` 每项的 `name`；`KeyError/TypeError` 跳过 |
| `upload_time` | `timestamp_to_str(note_card['time'])` |
| `ip_location` | `note_card` 含 `ip_location` 键则取其值，否则 `'未知'` |

**视频地址的构造与编码优先级**（`:98-116`）：

1. `stream_map = data['note_card']['video']['media']['stream']`（任一层缺失则空字典）。
2. 编码键优先级：**`h264` → `EF4` → `h265` → `EF5`**，然后是 `stream_map` 里其余键按字典原顺序排在其后（源码注释：新版 Web 把编码名混淆为 EF4(h264) / EF5(h265)，优先兼容性最好的 h264）。
3. 对每个编码键，遍历其流列表，对每条流取地址的优先级：**`master_url` → `url` → `backup_urls[0]`**；取到第一个非空地址即停止。
4. 以上全空且 `video` 下有 `consumer`：若 `consumer['origin_video_key']` 非空 → `https://sns-video-bd.xhscdn.com/<origin_video_key>`。
5. 仍无 → `None`。

**`handle_user_info(data, user_id)`**（`:30-67`）—— 输出键顺序：
`user_id, home_url, nickname, avatar, red_id, gender, ip_location, desc, follows, fans, interaction, tags`

| 键 | 取值 |
|---|---|
| `nickname` / `avatar` / `red_id` / `ip_location` / `desc` | `data['basic_info']` 的同名键（头像键是 `imageb`） |
| `gender` | `basic_info['gender']`：`0` → `'男'`，`1` → `'女'`，其他 → `'未知'` |
| `follows` / `fans` / `interaction` | `data['interactions'][0] / [1] / [2]` 的 `count`（**按下标**取，不按键名） |
| `tags` | `data['tags']` 每项的 `name`，跳过异常项 |

**`handle_comment_info(data)`**（`:154-196`）—— 输出键顺序：
`note_id, note_url, comment_id, user_id, home_url, nickname, avatar, content, show_tags, like_count, upload_time, ip_location, pictures`

| 键 | 取值 |
|---|---|
| `note_id` / `note_url` | `data['note_id']` / `data['note_url']`（调用方需保证 `note_url` 存在） |
| `comment_id` | `data['id']` |
| `user_id` / `nickname` | `data['user_info']` 的 `user_id` / `nickname` |
| `avatar` | `data['user_info']['image']` |
| `content` / `show_tags` / `like_count` | `data` 同名键，原样 |
| `upload_time` | `timestamp_to_str(data['create_time'])` |
| `ip_location` | `data['ip_location']`，`KeyError` → `'未知'` |
| `pictures` | `data['pictures']` 每项取 `picture['info_list'][1]['url']`；整个 `pictures` 键缺失或为 `None` 则 `[]` |

### 3.10 图片去水印 URL 规则

**当前流水线不使用去水印**：`handle_note_info` 与 `handle_comment_info` 里的去水印调用都被注释掉（`data_util.py:94-95, 176-177`），`image_list` / `pictures` 保存的就是 `info_list[1]['url']` 原值。Rust 版若要对齐现状，应保持原值；去水印函数实现为可选能力。

规则本体在 `apis/xhs_pc_apis.py:1529-1558`（`XHS_Apis.get_note_no_water_img(img_url)`，静态方法，返回 `(success, msg, new_url)`），按顺序匹配：

| 条件 | token 取法 | 结果 URL |
|---|---|---|
| URL 含 `notes_pre_post/` | `'notes_pre_post/'` + 该子串之后的内容，先在首个 `!` 处截断，再在首个 `?` 处截断 | `https://ci.xiaohongshu.com/<token>?imageView2/format/jpeg` |
| 否则 URL 含 `spectrum` | 路径最后两段用 `/` 连接，同样在 `!`、`?` 处截断 | 同上 |
| 否则 URL 含 `.jpg` | 路径最后三段用 `/` 连接，同样截断 | 同上 |
| 否则 | 路径最后一段，同样截断 | 同上 |

任何异常 → `success=False`。源码注释给出的示例：`https://sns-webpic-qc.xhscdn.com/<time>/<hash>/notes_pre_post/<img_id>!nd_dft_wlteh_webp_3` → `https://ci.xiaohongshu.com/notes_pre_post/<img_id>?imageView2/format/jpeg`。

### 3.11 `check_and_create_path`（`data_util.py:310-311`）

`Path(path).mkdir(parents=True, exist_ok=True)`。

### 3.12 `Data_Spider` 调用链（`spider/spider.py`）

构造：`Data_Spider(auth)` → `self.xhs_apis = XHS_Apis(auth)`（`:9-12`）。

**`spider_note(note_url, proxies=None)`**（`:14-26`）

1. `success, msg, note_info = xhs_apis.get_note_info(note_url, proxies)`（接口 `POST /api/sns/web/v1/feed`，`apis/xhs_pc_apis.py:513-545`）。
2. 成功时：`note_info = note_info['data']['items'][0]`；**注入** `note_info['url'] = note_url`；`note_info = handle_note_info(note_info)`。
3. 任何异常 → `success=False, msg=<异常对象>`。
4. `logger.info('爬取笔记信息 <url>: <success>, msg: <msg>')`；返回三元组。

**`spider_some_note(notes, base_path, save_choice, excel_name='', proxies=None)`**（`:28-52`）

1. 若 `save_choice ∈ {'all', 'excel'}` 且 `excel_name == ''` → `ValueError('excel_name 不能为空')`。
2. 逐个 `spider_note`，收集 `note_info is not None and success` 的记录。
3. 若 `save_choice == 'all'` 或 `'media' in save_choice` → 对每条记录 `download_note(note_info, base_path['media'], save_choice)`。
4. 若 `save_choice ∈ {'all', 'excel'}` → `save_to_xlsx(note_list, abspath(join(base_path['excel'], f'{excel_name}.xlsx')))`（**默认 `type='note'`**）。

`save_choice` 取值含义：`all` 媒体 + Excel；`media` 图片 + 视频；`media-image` 只图片；`media-video` 只视频；`excel` 只 Excel。其他值什么都不做（除非子串含 `media`）。

**`spider_user_all_note(user_url, base_path, save_choice, excel_name='', proxies=None)`**（`:54-71`）

1. `xhs_apis.get_user_all_notes(user_url, proxies)`（`apis/xhs_pc_apis.py:364-390`，游标翻页直到 `has_more` 为假）。
2. 成功：`logger.info('用户 <url> 作品数量: <n>')`；对每个 `simple_note_info` 生成 `https://www.xiaohongshu.com/explore/<note_id>?xsec_token=<xsec_token>`。
3. `save_choice ∈ {'all', 'excel'}` 时 `excel_name = user_url.split('/')[-1].split('?')[0]`（即路径最后一段，通常就是 `user_id`），覆盖传入值。
4. 调 `spider_some_note(...)`。异常 → `success=False`。返回 `(note_list, success, msg)`。

**`spider_some_search_note(query, require_num, base_path, save_choice, sort_type_choice=0, note_type=0, note_time=0, note_range=0, pos_distance=0, geo=None, excel_name='', proxies=None)`**（`:73-103`）

1. 按位置参数顺序调 `xhs_apis.search_some_note(query, require_num, sort_type_choice, note_type, note_time, note_range, pos_distance, geo, proxies)`（`apis/xhs_pc_apis.py:1011-1043`，翻页直到够数或 `has_more` 为假，再截断到 `require_num`）。
2. 只保留 `model_type == "note"` 的项；`logger.info('搜索关键词 <q> 笔记数量: <n>')`。
3. URL：`https://www.xiaohongshu.com/explore/<id>?xsec_token=<xsec_token>`。
4. `save_choice ∈ {'all', 'excel'}` 时 `excel_name = query`（⚠️ **未清洗**：关键词含 `/` 等字符会直接进入文件路径）。
5. 调 `spider_some_note(...)`。返回 `(note_list, success, msg)`。

筛选参数取值（docstring，`:77-82`）：`sort_type_choice` 0 综合/1 最新/2 最多点赞/3 最多评论/4 最多收藏；`note_type` 0 不限/1 视频/2 图文；`note_time` 0 不限/1 一天内/2 一周内/3 半年内；`note_range` 0 不限/1 已看过/2 未看过/3 已关注；`pos_distance` 0 不限/1 同城/2 附近（1/2 必须传 `geo`，形如 `{"latitude": 39.9725, "longitude": 116.4207}`）。

---

## 4. 边界与异常

| 场景 | 行为 |
|---|---|
| 标题为空或全空白 | `'无标题'` |
| 标题/昵称清洗后为空 | 昵称可变成空串 → 目录名变成 `_<user_id>`；标题被兜底为 `无标题` |
| `norm_str` 后长度超过限制 | 按码点截断到 40 / 20 |
| 笔记缺 `ip_location` | `'未知'` |
| 评论缺 `ip_location` | `'未知'` |
| `image_list` 项缺 `info_list[1]` | 跳过该图 |
| 视频无封面 / 无地址 | `logger.warning`，不中断 |
| 下载失败 | `download_note` 整体重试，最多 3 次；耗尽后异常向外抛出，`spider_some_note` **不捕获**（会中断后续笔记） |
| HTTP 4xx/5xx | `raise_for_status()` 抛出 |
| `save_choice` 为 `all`/`excel` 但 `excel_name` 为空 | `ValueError` |
| `handle_*` 遇到缺失键 | `KeyError` 直接抛出（`spider_note` 捕获后记为失败，其余调用方不捕获） |
| Excel 行值 | 键缺失 → `''`；值为 `None` → 字面量 `None` |
| 视频下载中途失败 | 已写入的部分文件残留（源码未清理） |

---

## 5. 重写注意

1. **三种 JSON 序列化并存**：`info.json` 用 Python 默认（非 ASCII 转义、带空格分隔符）；PC/直播 body 用紧凑 + 不转义；蒲公英/千帆用紧凑 + 转义。`info.json` 要逐字对齐需自定义序列化器（`, ` 与 `: ` 分隔、`\uXXXX` 小写、代理对）。
2. **Python `str()` 语义**：列表 → `repr`（单引号，元素含单引号时改双引号）；`None` → `None`。Excel 单元格与 `detail.txt` 都依赖它。
3. **文件名清洗只删不换**：空格与非法字符被删除而非替换；按码点截断，不是字节。
4. **时间用本地时区**，结果依赖运行机器时区；若要可复现，测试时固定 `TZ`。
5. **下载不带 UA/Referer/Cookie**，依赖 CDN 地址本身可匿名访问。
6. **`download_note` 的重试粒度是整条笔记**，重跑会重复下载；Rust 版可改为按文件重试，但要意识到这是行为差异。
7. **Excel 文件名来自用户输入**（搜索关键词），未清洗。
8. **去水印当前未启用**，`image_list` 是原图 URL。
9. `.xlsx` 逐字节一致不可行（zip 时间戳、库实现差异）；验收标准应是“打开后单元格文本逐字一致、列顺序一致”。

---

## 6. 集成测试场景清单（按 demo.py / spider.py / main.py 的调用顺序）

### 6.1 `main.py`（手动测试入口，`main.py:100-121`）

| 场景 | 调用顺序 | 预期 |
|---|---|---|
| M1 `PLATFORM="pc"`, `LOGIN_TYPE="qrcode"` | 校验 `NOTE_URL` 非空 → `XHSUnifiedAuth.from_qrcode_login(show_in_terminal=True)` → `XHS_Apis(auth.pc).bootstrap()` → `get_note_info(NOTE_URL)` → 打印 `{"success","message","result"}`（`indent=2, ensure_ascii=False, default=str`）→ `success` 为假时 `RuntimeError(message)` → `finally: auth.close()` | 输出三元组 JSON |
| M2 `PLATFORM="pc"`, `LOGIN_TYPE="phone"` | 同上，但 `from_phone_login()` | 同上 |
| M3 `PLATFORM="creator"`, `LOGIN_TYPE="qrcode"` | `XHS_Creator_Apis(auth.creator).bootstrap()` → `get_all_posted_notes()` → 同样的打印与异常 | 已发布作品列表 |
| M4 `PLATFORM="creator"`, `LOGIN_TYPE="phone"` | 同上，但 `from_phone_login()` | 同上 |
| M5 非法 `PLATFORM` / `LOGIN_TYPE` | `ValueError` | — |

`PLATFORM` 默认 `"creator"`，`LOGIN_TYPE` 默认 `"qrcode"`（`main.py:22, 25`）。旧入口名 `qrcode_login` / `phone_login` 分别是 M1 / M2 的别名（`:96-97`）。

### 6.2 `demo.py`（扫码登录后三个最小示例，`DEMO_TYPE` 选择，`demo.py:22, 218-226`）

| 场景 | 调用顺序 | 预期 |
|---|---|---|
| D1 `DEMO_TYPE="publish"` | 把 `PUBLISH_IMAGE_PATHS` 展开为绝对路径（空列表 → `ValueError`；文件不存在 → `FileNotFoundError`）→ `from_qrcode_login(show_in_terminal=True)` → `XHS_Creator_Apis(auth.creator).bootstrap()` → `post_note({"title","desc","media_type":"image","images":[…],"type":1})` → 打印 → 失败 `RuntimeError` → `auth.close()` | 发布一篇图文 |
| D2 `DEMO_TYPE="live"` | `LIVE_ROOM_ID` 为空 → `ValueError` → `from_qrcode_login` → `XHSLiveAPI(auth.pc)` → `await connect_push_from_storage(room_id=LIVE_ROOM_ID)` → `async for event in ws.events(): _print_event(event)`（Ctrl+C 结束）→ `finally: ws.close(); auth.close()` | 持续打印单行摘要 `[时间] 动作 | 内容 | 人` |
| D3 `DEMO_TYPE="im"` | `IM_RECEIVER_ID` 为空 → `ValueError` → `from_qrcode_login` → `XHSLiveAPI(auth.pc)` → `await connect_push_from_storage()`（**不进房**）→ `await ws.send_private_message(IM_RECEIVER_ID, IM_MESSAGE)` → 打印 `私信已发送 | <正文> | mid=<mid>` → `events()` 循环 | 收到自己消息的 `chatACK` 与对端 `chatMessage` |
| D4 非法 `DEMO_TYPE` | `ValueError` | — |

D2/D3 的摘要格式（`demo.py:69-88, 133-153`）：优先打印 `decoded.room` 事件与 `decoded.im`；否则 `t == 2` 的帧打印“系统应答”（`b.a.c == 0` 为“成功”）；其余打印“其他 | 前 200 字符”。它可作为事件解析的**人工验收参考**，不是协议规格。

### 6.3 `spider/spider.py` 的 `__main__`（`spider.py:106-173`）

| 步骤 | 调用 | 说明 |
|---|---|---|
| S1 | `cookies_str, base_path = init()` | 创建 `datas/media_datas`、`datas/excel_datas`，读 `.env` |
| S2 | 按 `login_type` 建 Auth | `'qrcode'` → `XHSPcAuth.from_qrcode_login(show_in_terminal=True)`；`'phone'` → `from_phone_login()`；`'cookie'` → `COOKIES` 为空则 `ValueError`，否则 `from_cookie(cookies_str)`；其他 → `ValueError`。默认 `'cookie'` |
| S3 | `data_spider = Data_Spider(auth)`；`data_spider.xhs_apis.bootstrap()` | 解析 `user_id` 等 |
| S4 | `spider_some_note([<单条笔记 URL>], base_path, 'all', 'test')` | 期望：`media_datas/<昵称>_<uid>/<标题>_<nid>/{info.json, detail.txt, 媒体}` + `excel_datas/test.xlsx` |
| S5 | `spider_user_all_note(<用户主页 URL>, base_path, 'all')` | 期望：每个作品一个目录 + `excel_datas/<user_id>.xlsx` |
| S6 | `spider_some_search_note('榴莲', 10, base_path, 'all', 0, 0, 0, 0, 0, geo=None)` | 期望：≤10 篇笔记目录 + `excel_datas/榴莲.xlsx` |

### 6.4 `apis/xhs_live.py` 的 `_run_demo`（`xhs_live.py:1501-1526`）

`ROOM_ID` 为空 → `RuntimeError`；`XHSPcAuth.from_qrcode_login(show_in_terminal=True)` → `XHSLiveAPI(auth)` → `current_room_info(ROOM_ID)` 打印 → `connect_push_from_storage(room_id=ROOM_ID)` → `events()` 逐条打印 → `finally: ws.close(); auth.close()`。

### 6.5 蒲公英 / 千帆

仓库内无调用点、无 demo。只能按 `09-api-pgy-qf.md` 的方法清单逐个手工验证。

---

## 7. 来源索引

| 主题 | 来源 |
|---|---|
| `norm_str` / `norm_text` / 时间 | `xhs_utils/data_util.py:15-28` |
| `handle_user_info` | `data_util.py:30-67` |
| `handle_note_info`（含视频地址优先级） | `data_util.py:69-152`（视频 `:98-119`） |
| `handle_comment_info` | `data_util.py:154-196` |
| `save_to_xlsx` | `data_util.py:197-216` |
| `download_media` | `data_util.py:218-236` |
| `save_user_detail` / `save_note_detail` | `data_util.py:238-275` |
| `download_note` 与重试 | `data_util.py:279-307` |
| `check_and_create_path` | `data_util.py:310-311` |
| 目录初始化 | `xhs_utils/common_util.py:13-31` |
| 去水印规则 | `apis/xhs_pc_apis.py:1529-1558`；注释掉调用处 `data_util.py:94-95, 176-177` |
| `Data_Spider` | `spider/spider.py:9-103` |
| spider 入口 | `spider/spider.py:106-173` |
| 被调 PC 接口 | `apis/xhs_pc_apis.py:90`（bootstrap）、`:364-390`、`:513-545`、`:1011-1043` |
| `main.py` | `main.py:22-121` |
| `demo.py` | `demo.py:22-34, 69-153, 156-226` |
| live 自带演示 | `apis/xhs_live.py:1501-1526` |
| 超时 | `xhs_utils/http_util.py:1` |
| 依赖 | `requirements.txt:2`（requests）、`:4`（loguru）、`:6`（retry）、`:7`（openpyxl） |
