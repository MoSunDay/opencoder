# 本地记忆模板

按需复用骨架，不要机械套用；仓库已有规则优先。所有新建或更新的记忆文档以 `Commit:` 开头，并使用 markdown 相对链接。

---

## 模板：`AGENTS.md`

仓库唯一逻辑入口，同时是 agent 的项目指令入口。`AGENTS.MD`、`agents.md` 等大小写变体视为同一个文件：复用已存在的那个，不新建第二个变体。

```md
Commit: <文档基线 git commit sha>
# <仓库名> Overview

## Overview
- <仓库当前逻辑全貌，一两行>

## 模块索引

**<领域 A>**

- [<模块 A>](<代码目录或入口文件>) — <职责>；边界：<非目标>；依赖：<关键接口/模块>。
- [<模块 B>](<代码目录或入口文件>) — <职责>；边界：<非目标>；依赖：<关键接口/模块>。

**<领域 B>**

- [<模块 C>](<代码目录或入口文件>) — <职责>；边界：<非目标>；依赖：<关键接口/模块>。

## 能力入口

- [features/index.md](./features/index.md)

## 仓库规则

- [<规则或约束文档>](./<rules-path>)
```

保持一行一模块的密度；只写职责、边界、依赖与代码锚点。不要写平台价值、任务流水账、changelog 历史或大段文件树。

---

## 模板：`features/index.md`

```md
Commit: <文档基线 git commit sha>
# Features Index

## 能力分组
- [<能力 A>](./<feature-a>/index.md)
- [<能力 B>](./<feature-b>/index.md)

## Changelog
- [changelog](./changelog/)
```

只作为仓库级能力地图；不要逐条列日期 changelog 条目。

---

## 模板：`features/{feature}/index.md`

```md
Commit: <文档基线 git commit sha>
# <功能名>

## 能力概述
- <用户 / 调用方可感知的能力>

## 触发方式
- <页面 / API / 命令 / 事件 / 工作流>

## 行为与规则
- <核心功能规则>

## 关键状态与异常
- 状态：<关键状态>
- 异常：<主要失败面 / 限制>

## 关联逻辑模块
- [<相关模块>](../../<code-path-or-entry>) — 见 [AGENTS.md](../../AGENTS.md) 模块索引
```

不要写类 walkthrough、目录实现细节或补丁叙事。

---

## 模板：`features/changelog/YYYY-MM-DD/{topic}.md`

```md
Commit: <文档基线 git commit sha>
# <变更主题>

## Context
- <为什么会有这次变更>

## Change Summary
- <改了什么>

## Impact Surface
- <影响到的能力 / 模块 / 接口 / 行为>

## Notes / Compatibility
- <兼容性 / 迁移 / 风险 / 注意事项>

## Related Docs
- [<相关 feature 文档>](../../<feature>/index.md)
- [AGENTS.md](../../../AGENTS.md) — <相关模块条目>
```

不要把 changelog 写成逐提交日记或完整现状重写。
