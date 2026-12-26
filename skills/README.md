# xhsctl Skills

技能按职责拆开，工具说明与运营判断分离；整篇运营由薄入口按需路由，不让一个大 prompt 同时研究、定策略、写稿、画图、发布和复盘。

| Skill | 职责 | 独立调用场景 |
|---|---|---|
| [`xhsctl`](xhsctl/SKILL.md) | CLI/MCP 命令、数据与风控边界 | 使用 xhsctl 工具 |
| [`xhs-operations`](xhs-operations/SKILL.md) | 薄流程入口与模块路由 | 请求完整运营流程 |
| [`xhs-research`](xhs-research/SKILL.md) | 热点、对标、来源与事实边界 | 只做调研/核实 |
| [`xhs-strategy`](xhs-strategy/SKILL.md) | 受众、选题角度和可验证假设 | 只做定位/选题 |
| [`xhs-voice`](xhs-voice/SKILL.md) | 本人素材驱动的采访、起草和编辑 | 写作、改稿、去模板腔 |
| [`xhs-visual`](xhs-visual/SKILL.md) | 视觉方向、图文信息层级与素材真实标注 | 封面/图片设计或评审 |
| [`xhs-publishing`](xhs-publishing/SKILL.md) | dry-run、发布审查和单次授权 | 检查或发布 |
| [`xhs-review`](xhs-review/SKILL.md) | 官方指标复盘与下一步实验 | 数据分析 |

## 声线与个人信息隔离

- 安装时仅生成空白模板到 `~/.xhsctl/operator-profile.template.md`；需要账号声线时本人可复制并填写为 `~/.xhsctl/operator-profile.md`。
- `$XHSCTL_HOME` 可覆盖默认目录。个人 profile、语音/文案样本、账号指标、笔记链接与分析输出应留在 `$XHSCTL_HOME`，不提交到 GitHub。
- 没有本人样本时，`xhs-voice` 先提问或交结构草稿；不靠通用“博主人设”伪造人声、经历和观点。
- 视觉内容不得将排版/生成内容描述为手绘、实拍或本人制作。

## 提交前隐私检查

```bash
scripts/check-public-data.sh
```

脚本检查 staged diff 中的本机账号路径和常见会话凭证。它不是完整 DLP；仍需人工确认没有真实粉丝/内容指标、笔记链接/ID、截图、语音或文案样本等个人资料。项目需要的 GitHub repo/owner 链接保留。

## 安装

推荐使用新版二进制：

```bash
xhsctl skill install
```

默认安装全部 8 个技能到 `~/.agents/skills/`，并仅在模板文件不存在时创建 `~/.xhsctl/operator-profile.template.md`。也可手动复制：

```bash
mkdir -p ~/.agents/skills
cp -R skills/* ~/.agents/skills/
```

MCP 提供对应资源：`xhsctl://guide`、`xhsctl://operations`、`xhsctl://research`、`xhsctl://strategy`、`xhsctl://voice`、`xhsctl://visual`、`xhsctl://publishing`、`xhsctl://review`，以及状态/自检资源。
