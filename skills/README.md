# xhsctl Skills

给 AI 编程助手（Claude Code、Cursor、Codex、ZCode 等）即插即用的两份技能：

| Skill | 用途 | 适用场景 |
|---|---|---|
| [`xhsctl`](xhsctl/SKILL.md) | xhsctl CLI/MCP 全量用法速查：49 个只读 MCP 工具、工作流、退出码、461/471 处置、省上下文技巧 | 任何要查小红书数据/做发布管理的 Agent |
| [`xhs-operations`](xhs-operations/SKILL.md) | 账号日常运营 playbook：热点监控、选题、标题封面、发布检查、复盘与合规边界 | 扮演运营负责人角色的 Agent |

## 安装

方式一（Agent Skills 约定，复制进项目/全局技能目录）：

```bash
git clone https://github.com/kabishou11/xhsctl
mkdir -p ~/.agents/skills
cp -r xhsctl/skills/xhsctl xhsctl/skills/xhs-operations ~/.agents/skills/
```

方式二（MCP Resources，不需要安装文件）：MCP 服务器原生暴露 `xhsctl://guide` 与 `xhsctl://operations` 两个资源，支持 resources 的客户端可直接读取，内容与这两份 SKILL.md 同源。

## 时效说明

两份技能随代码演进同步更新；`xhsctl://guide` 资源由二进制 `include_str!` 内嵌，升级 xhsctl 即自动获得最新版。
