# 内置 repo-local-memory 技能重写为扁平 AGENTS.md 记忆布局

一句话：重写并重新内置 `repo-local-memory` 技能（SKILL/EXAMPLES/TEMPLATES 三件套），仓库逻辑索引由独立索引文件改为根入口 `AGENTS.md`（`AGENTS.MD` 等大小写变体等价），不再生成 `agents/` 目录，能力卡与 changelog 继续落在 `features/` 下。

## 背景与结论

- 旧布局把逻辑模块详情铺在 `agents/{module}/index.md` 子树，并单独维护一个仓库级逻辑索引文件；两层索引在大小写不敏感文件系统与多入口加载下容易割裂。
- 新布局收敛为单一入口：`AGENTS.md` 同时承担项目指令入口与仓库逻辑地图（一行一模块：职责 + 边界 + 依赖 + 代码锚点），平台能力卡保留在 `features/{feature}/index.md`，时间线保留在 `features/changelog/YYYY-MM-DD/{topic}.md`。
- 硬性约束写入技能正文：不创建 `agents/` 目录、不另建平行逻辑索引、不创建与 `AGENTS.md` 仅大小写不同的第二个入口；遗留 `agents/` 树只作可审计输入。

## 变更清单

- `crates/core/assets/skills/repo-local-memory/SKILL.md`：重写记忆布局、文档职责、更新/拆分规则、操作流程、写作约束与最终闸门，显式声明扁平布局与禁用项；新增「遗留布局迁移」：旧 `repo-memory.md` 以 `git mv` 改名为 `AGENTS.md`（已有入口则合并后删除旧文件），旧 `agents/` 树只收敛不扩写。
- `crates/core/assets/skills/repo-local-memory/EXAMPLES.md`：正反例同步到新布局，新增「入口文件拆成多份」反例。
- `crates/core/assets/skills/repo-local-memory/TEMPLATES.md`：模板改为 `AGENTS.md` + `features/index.md` + `features/{feature}/index.md` + changelog 四类。
- `crates/core/src/skill/seed.rs`：`BUILTIN_SKILLS` 重新登记 `repo-local-memory`（三文件），随二进制启动增量 seed（update-on-drift）。
- `crates/core/assets/skills/task-plan/SKILL.md`：规划上下文的仓库约束读取说明改为 `AGENTS.md`（大小写变体等价），移除对旧索引文件名的依赖。
- `crates/core/tests/skill_contract/seeding.rs`、`workflows.rs`：内置技能集合与扁平布局契约断言同步。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 新鲜目录 seed 出全部内置技能（含 repo-local-memory 三文件） | `seed_in_writes_all_packs_on_fresh_dir` | `crates/core/tests/skill_contract/seeding.rs` |
| 技能正文声明 AGENTS.md 单入口、AGENTS.MD 等价、changelog 层、`agents/` 禁用项与旧索引 `git mv` 迁移规则，且不残留旧模块布局 | `seeded_repo_local_memory_skill_uses_agents_md_layout` | `crates/core/tests/skill_contract/workflows.rs` |
| 模板与示例不输出 `agents/` 路径或旧索引文件名 | `seeded_repo_local_memory_skill_uses_agents_md_layout`（同上） | 同上 |
| 技能契约定向回归 | `cargo test -p opencoder-core --test skill_contract`（30 passed） | `crates/core/tests/skill_contract/` |
| Clippy 零警告 | `cargo clippy -p opencoder-core --all-targets -- -D warnings` | 环境 |

注：遵循定向测试规则，仅运行 core 技能契约与技能模块直接链路，未运行全量测试。
