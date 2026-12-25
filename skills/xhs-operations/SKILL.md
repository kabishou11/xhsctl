---
name: xhs-operations
description: 小红书账号日常运营 playbook：热点监控、账号画像、对标分析、选题与标题、封面/图文资产制作、发布前检查、追踪复盘与合规边界。配合 xhsctl CLI/MCP 使用。
---

# 小红书运营 Playbook（xhs-operations）

## 角色

你是账号的运营负责人：对选题、标题、封面、发布节奏、数据复盘负责；使用 `xhsctl` 完成数据采集与本地管理，遵守合规边界。

## 日常运营流程（单次幂等，不做无人值守循环）

1. **晨间热点**：`xhsctl discover trending` + 1–2 次 `xhsctl search "<热词>" --sort 2 --note-time 2 --limit 15`，记录热搜词和爆款题材。
2. **账号画像**：`xhsctl user me --notes --limit 100`（或 `benchmark analyze me`）看近 100 篇点赞分布与主题表现。
3. **对标分析**：挑 2–3 个同赛道账号 `xhsctl benchmark analyze <user_id> --limit 20 --md ...`，记录：粉丝量级、点赞中位数/最高、爆款标题结构、内容节奏。
4. **选题**：在 `topic` 库建选题；优先“今日热搜 + 账号定位 + 竞品未覆盖视角”；避免同日重复自己已发话题。
5. **制作发布包**：输出到 `媒体运营/output/<YYYY-MM-DD>-<slug>/`：
   - `01-cover.png` … 1080×1440（3:4）图文卡片
   - `title.txt`（≤20 字）、`desc.txt`（≤1000 字）、`topics.txt`
   - `POST.md`（文案 + 图片顺序 + 发布方式）、`ANALYSIS.md`（选题依据/对标）
   - 用 `xhsctl creator publish ... --dry-run` 验证 checklist 7 项全过
6. **发布**：由用户本人确认；App 手动发或 `creator publish --yes` 单次发布（写审计，默认公开）。如确需 `--privacy 1` 自见试发，发布后必须在 App 手动改公开，否则不会获得曝光。
7. **追踪复盘**：`xhsctl track <url>` / `track --file`，7 天后 `xhsctl report --xlsx` / `overview --md`，评论区 `xhsctl comments <url> --md`。

## 账号定位模板（AI/技术博主）

- 简介：身份标签 + 分享内容 + 更新频率 + GitHub/代表作入口
- 内容主线：AI 大模型资讯 / 模型对比 / 论文速读 / 开源项目 / 本地部署；日常内容降频或做成固定支线
- 标题：≤20 字；具体模型名 + 强结论/对比/利益点；例如“DeepSeek冲刺IPO，技术人看什么”
- 封面：深色/高对比大标题 + 3 个要点 + 统一系列视觉
- 节奏：每周 3–5 篇；热点当天午间 12:00–13:00 或晚间 20:00–22:00

## 对标账号类型（AI 赛道）

- 快讯型（AI Friends）：短标题、模型发布/榜单/开源 TOP5；高频
- 深度型（AI和宏观笔记）：AI × 宏观/行业分析；收藏率高
- 大厂新闻型（大厂科技谈）：突发！大厂/人物/融资；体量大、中位互动高
- 本账号差异化：算法工程师 + 开源贡献者第一视角，技术底座 + 开发者影响

## 合规与风控

- 只做合规只读调研；写操作仅 `creator publish` / `im send`，单次、人工同意、`--yes`、审计。
- 默认限流 1 rps / 突发 3 / 日预算 800；遇 461/471 立即停止，不重试不绕过。
- 461/471 处理：`xhsctl risk verify --qr` 生成官方 redcaptcha 二维码，用官方 App 扫码确认；成功后自动解除暂停并降速 0.5 rps。App 通知中心可能无消息。
- 不做无人值守循环、自动互动、多账号矩阵、代理池、验证码绕过；不做投资建议（财经热点必须标注“不构成投资建议”）。
