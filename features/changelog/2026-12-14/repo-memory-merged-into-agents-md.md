# 仓库逻辑索引并入 AGENTS.md（repo-memory.md 退役）

一句话：按内置 `repo-local-memory` 技能的「遗留布局迁移」规则处理本仓库自身：独立逻辑索引 `repo-memory.md` 合并进根入口 `AGENTS.md` 后删除，仓库只剩一个逻辑入口，`agents/` 树保留为遗留详情层且不扩写。

## 背景与结论

- 本仓库此前仍是旧双索引布局：`AGENTS.md` 只承载仓库指令，`repo-memory.md` 单独维护逻辑地图（模块索引 + 规则索引），两处入口在加载与引用上重复。
- 技能重写（见 [rewrite-repo-local-memory-skill-flat-layout.md](rewrite-repo-local-memory-skill-flat-layout.md)）已把扁平布局定为唯一约定：`AGENTS.md`（大小写变体等价）同时承担项目指令与仓库逻辑地图，能力卡落 `features/{feature}/index.md`，时间线落 `features/changelog/YYYY-MM-DD/`。
- 迁移结论：`AGENTS.md` 已存在，故不走 `git mv` 单文件改名，而是把 `repo-memory.md` 的逻辑地图内容合并进 `AGENTS.md`（保留原 `Commit:` 基线行与「测试范围」节），再删除旧索引文件；全仓不再保留指向旧索引的 Markdown 链接。

## 变更清单

- `AGENTS.md`：追加 `## 测试范围`、`## 逻辑地图`（模块索引 + 规则索引），原「逻辑索引见 repo-memory.md」指针行改为 in-file 引用（`see 逻辑地图 below`），成为唯一逻辑入口（100 行，未超迭代文件上限）。
- `repo-memory.md`：`git rm` 删除；内容已完整并入 `AGENTS.md`，历史经 git 可追溯。
- `rules/03-test-pyramid.md`：「模块详情」链接由 `repo-memory.md` 改指 `AGENTS.md` 逻辑地图。
- `.github/workflows/platform.yml`：两处 `paths` 过滤删除已不存在的 `"repo-memory.md"`（`AGENTS.md` 已在列），避免死路径过滤。
- 历史 changelog 断链修复（链接目标改指现存文件，正文语义保留并注明「原 repo-memory.md」）：
  - `features/changelog/2026-11-28/database-multi-writer-wal-and-maintenance-lease.md`、`features/changelog/2026-12-07/web-image-attach.md`：Related Docs 的 `repo-memory.md` 链接 → `AGENTS.md`。
  - `features/changelog/2026-11-10/test-organization.md`：`repo-memory.md` 链接 → `AGENTS.md`；顺带修复既有断链 `rules/11-test-organization.md` → `rules/03-test-pyramid.md`（注明已并入）。
  - `features/changelog/2026-10-09/project-execution-results.md`：`repo-memory.md` 链接 → `AGENTS.md`；顺带修复既有断链 `../../project/index.md` → `../../platform/project/index.md`。
- 不改动：`agents/` 遗留详情树（28 个文件）继续作为逻辑地图的可点击详情层被引用，本次只收敛入口、不扩写、不折叠（折叠会突破单文件 800 行上限）；旧 changelog 正文中对 `repo-memory.md` 的历史性叙述（非链接）保留原样，作为时间线事实。

## 测试覆盖

| 功能 | 检查 / 命令 | 结果 |
|------|-------------|------|
| 改动文档的相对链接全部可解析 | 内联 Python 链接检查（解析 Markdown 相对链接并校验目标文件存在），覆盖 `AGENTS.md`、`rules/03-test-pyramid.md`、4 篇修复的 changelog 与本记录 | `broken: []` |
| 全仓无残留旧索引链接 | `grep -rn "repo-memory\.md)"` 与 `grep -rln "](repo-memory.md"` | 零命中（仅剩历史叙述性纯文本） |
| 工作流路径过滤与现存文件一致 | `git diff .github/workflows/platform.yml` 人工核验 | 仅删除死路径，`AGENTS.md` 过滤保留 |

- 定向回归：纯文档改动，未修改 Rust/SPA 代码，Clippy 与 cargo/vitest 测试不适用。
- 测试范围：仅文档内容与链接检查；未运行全量测试。
