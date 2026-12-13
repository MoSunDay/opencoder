# 新增内置 project-create 技能与底栏计秒去除 streaming 文案

- 新增 `opencoder` 内置技能 `project-create`（`crates/core/assets/skills/project-create/SKILL.md` 与 `references/payload-templates.md`），注册至 `BUILTIN_SKILLS` 随 `opencoder` / `opencoder-agent` 启动自动 seed 到 `~/.opencoder/skills/project-create/`，提供「项目 Goal → 子项 Initiative → 任务 TODO」三层立项、查重、`--json @file` 安全落盘与回读验收标准 SOP。
- 去掉 WebUI 底部状态栏运行计秒旁的 `streaming` 文字，完全对齐 TUI `crates/tui/src/render_status.rs`（仅保留计秒 + Braille spinner）。
