# OpenCLI adapter for xhsctl

把 xhsctl 注册为 [OpenCLI](https://github.com/jackwener/OpenCLI) 的一个站点（`opencli xhsctl <command>`），让已有 OpenCLI 工作流的 Agent 直接复用 xhsctl 的**纯 API、无浏览器**能力。

这是一个反向适配：xhsctl 自身的可选 OpenCLI 桥（`xhsctl ext opencli ...` / `xhsctl ask`）是把 OpenCLI 当作浏览器引擎用；本适配器则是把 xhsctl 变成 OpenCLI 的一个数据源。两个方向互补，都是只读。

## 安装

```bash
# 1. 安装 OpenCLI（Node 20+）
npm install -g @jackwener/opencli

# 2. 把本目录的 xhsctl 站点符号链接进 OpenCLI 的适配器目录
ln -s "$(pwd)/integrations/opencli/xhsctl" ~/.opencli/clis/xhsctl

# 3. 校验（不执行任何请求）
opencli adapter check xhsctl

# 4. 实测（会走 xhsctl 的限流/风控/预算）
opencli xhsctl search "咖啡" --limit 5
```

要求：

- `opencli >= 2.2.0`（symlink 站点目录与 `@jackwener/opencli/registry` 子路径导出需要较新版本）；
- `xhsctl` 在 `PATH` 上，或设置 `XHSCTL_BIN` 指向绝对路径；
- xhsctl 已 `login`（涉及个人数据的命令）。

## 命令（7 个，全部只读）

| OpenCLI 命令 | 对应 xhsctl | 说明 |
|---|---|---|
| `opencli xhsctl search <query>` | `search` | 搜索笔记，支持 limit/sort/note-time/note-type |
| `opencli xhsctl note <url>` | `note` | 笔记详情（summary 扁平行） |
| `opencli xhsctl comments <url>` | `comments` | 评论（含楼中楼拉平） |
| `opencli xhsctl profile` | `creator profile` | 账号资料（粉丝/关注/赞藏/等级） |
| `opencli xhsctl creator-stats` | `creator stats` | 创作者 7/30 天总览 + 每日趋势 |
| `opencli xhsctl creator-notes` | `creator notes --with-metrics` | 单篇笔记数据看板 |
| `opencli xhsctl creator-note-detail <note-id>` | `creator note-detail` | 单篇四段数据（基础/来源/画像/趋势） |

## 错误映射

适配器解析 xhsctl 的 JSON 信封，把 `error.kind` 映射到 OpenCLI 的错误码与退出码（sysexits 约定）：

| xhsctl kind | OpenCLI code | 退出码 |
|---|---|---|
| `not-logged-in` | `AUTH_REQUIRED` | 77 |
| `usage` | `ARGUMENT` | 2 |
| `rate-limited` | `RATE_LIMITED` | 75（可稍后重试） |
| `not-found` | `EMPTY_RESULT` | 66 |
| `risk-verify` | `SECURITY_BLOCK` | 75（需先人工完成 `xhsctl risk verify` 才能恢复，重试本身无害但不会成功） |
| 其他 | 原样 | 1 |

xhsctl 未安装时抛 `XHSCTL_NOT_FOUND`（69）并提示 PATH / `XHSCTL_BIN`；clap 层参数解析错误映射为 `ARGUMENT`（2）；子进程超过 120 秒抛 `TIMEOUT`（75）。适配器会拒绝以 `-` 开头的位置参数值，防止被 clap 解析成无关 flag。

## 合规与边界

- 适配器只声明 `access: 'read'` 的命令，不提供任何写入/互动入口；
- 所有请求仍走 xhsctl 本地的限流（1 rps / 预算 800）与 461/471 风控暂停，不存在绕过；
- 适配器本身不打开浏览器（`browser: false`、`Strategy.PUBLIC`），只是调用本地 xhsctl 二进制。

## 致谢

[OpenCLI](https://github.com/jackwener/OpenCLI)（Apache-2.0）的自定义适配器机制：`~/.opencli/clis/<site>/<command>.js` 支持符号链接到外部 Git 仓库，并自动解析 `@jackwener/opencli/registry` 与 `@jackwener/opencli/errors`。本目录未复制任何 OpenCLI 代码。
