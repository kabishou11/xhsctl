---
name: xhsctl
description: 小红书 CLI 与 MCP 工具（xhsctl）使用指南。当用户需要搜索小红书笔记或用户、查看笔记详情与评论、浏览用户主页、获取首页推荐、做选题调研、追踪笔记数据或下载去水印素材时使用。
---

# xhsctl — 小红书控制面

`xhsctl` 是小红书的 CLI + MCP 工具（学习用途，禁止商用）。只读优先；
写操作默认关闭（需要 `--yes` 单次确认）；不做无人值守循环、自动互动、多账号矩阵。

## CLI 速查

| 场景 | 命令 |
|---|---|
| 登录（扫码） | `xhsctl login` |
| 登录状态 | `xhsctl status` |
| 自己的信息 | `xhsctl me` |
| 搜索笔记 | `xhsctl search "关键词" [--sort 0..4] [--note-type 0..2] [--limit N]` |
| 搜索用户 | `xhsctl search "关键词" --users` |
| 笔记详情 | `xhsctl note <url>`（`--comments` 拉全部评论） |
| 用户信息 / 笔记 | `xhsctl user <url>`（`--notes` 拉全部笔记） |
| 首页推荐 | `xhsctl feed [--category homefeed_recommend] [--limit 20]` |
| 选题调研 | `xhsctl research "关键词" --limit 20` |
| 追踪笔记数据 | `xhsctl track <url>`，之后 `xhsctl report --days 7` |
| 导出 CSV | `xhsctl export --out notes.csv` |
| 下载去水印 | `xhsctl download <url> --out dir` |
| 自检 | `xhsctl doctor` |
| Creator 登录 | `xhsctl creator login`（`creator status` / `creator logout`） |
| Creator 账号 / 作品 / 话题 | `xhsctl creator me`、`xhsctl creator notes --limit N`、`xhsctl creator topics "关键词"` |
| Creator 发布图文 | 先预览：`xhsctl creator publish --title T --desc D --topics "a,b" --images a.png,b.png`；确认后加 `--yes` 单次发布 |
| Creator 发布视频 | 先预览：`xhsctl creator publish --title T --desc D --video demo.mp4`（自动抽帧封面并展示元数据）；确认后加 `--yes` 单次发布 |
| 直播 | `xhsctl live categories`、`xhsctl live square`、`xhsctl live room <room_id>` |
| 私信（只读） | `xhsctl im chats`、`xhsctl im history <user_id>`、`xhsctl im unread`、`xhsctl im following` |
| 私信发送 | 仅用户明确同意后：`xhsctl im send <user_id> --content "..." --yes`（单次写操作） |
| MCP 服务 | `xhsctl mcp`（stdio）或 `xhsctl mcp --http 127.0.0.1:8765` |

所有命令支持 `--format auto|json|table`（`auto`：终端表格、管道 JSON 信封
`{ok, schema_version, data, error, meta}`）。

## 退出码

`0` 成功 · `1` 通用 · `2` 用法 · `3` 未登录 · `4` 限流 · `5` 不存在 ·
`6` 风控验证（交人工）· `7` 协议漂移 · `8` 写操作被拦截

## MCP 工具（13 个只读）

`xhs_status` · `xhs_get_me` · `xhs_search_notes` · `xhs_search_users` ·
`xhs_search_suggest` · `xhs_get_note` · `xhs_get_note_comments` ·
`xhs_get_user` · `xhs_get_user_notes` · `xhs_get_feed` ·
`xhs_get_notifications` · `xhs_download_note` · `xhs_research`

常用参数：`limit`（截断 items）、`fields`（字段投影，节省上下文）。

## 最佳实践

- 搜索/翻页尽量带 `limit`；读长评论用 `fields` 裁剪。
- 每次会话只做只读查询；发布、评论、点赞等写操作必须用户明确确认。
- 遇「风控验证」（HTTP 461/471，退出码 6）：停止自动化调用，提示用户在 App 内完成验证。
- 项目主页：https://github.com/kabishou11/xhsctl
