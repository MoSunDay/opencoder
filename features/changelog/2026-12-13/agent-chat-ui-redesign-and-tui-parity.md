# 2026-12-13 · `/agent#chat` 人因 UI 优化与 TUI 交互全面对齐

## 变更摘要
- **去冗余按钮，自然提交即新建**：
  - 移除侧栏「+ 新建对话」与移动端顶栏「+ 新建」大按钮；空白态直接提交任务即自动创建会话，查看历史会话时可通过 `/new` 命令或侧栏轻量「回到新任务」图标返回空白输入态。
  - 移除输入区与移动端快捷条的冗余「排队」按钮；运行中直接沿用 TUI 键位（`Enter` 追加转向，`Tab` 排队），`QueuePanel` 空态自动收起为零高度（对齐 TUI `queue_h = 0`）。
- **附件与提交一体化胶囊**：
  - 将图片附件触发按钮从最左侧移至提交按钮右侧一体化胶囊（`.oc-composer-submit-group`），支持附带数量徽标；左侧改为 TUI `❯` 提示符并按模式着色（`act` / `plan` / `agent`）。
  - 运行中输入非空内容时，提交胶囊同时提供「中断执行」与「追加发送」按钮，兼顾桌面端与移动端触屏 Steering。
- **全面对齐 TUI 交互与视觉层级**：
  - 新增 `crates/web/spa/src/chat/useTuiComposerKeys.js`：支持 `Ctrl+T` 切换 `act ⇄ plan`、`Shift+Tab` 切换/武装 5s `act_clear_context` 倒计时、运行中双击 `Esc`（600ms）硬中断及瞬态提示、命令补全浮层 `↑↓/Enter/Tab/Esc` 键盘导航、桌面端 `#file` 补全与 `↑/↓` 提示词历史回溯。
  - 新增 `/new`、`/stop`、`/task` 命令入口；新增 `chatWelcome.jsx` 欢迎舞台（含一键在线节点选择胶囊与 TUI 键位速查卡）。
  - 桌面端顶部收敛为单行轻量顶栏，将 TUI 会话状态栏移至输入框正下方（对齐 `crates/tui/src/render.rs` 纵向布局），正文与输入区统一居中阅读列宽（`max-width: 920px`）。

## 回归与验证
| 校验项 | 结果 |
| --- | --- |
| Vitest 前端回归（47 文件，含新增 `tuiComposer.dom.test.jsx`） | 356 passed / 0 failed |
| SPA 构建与漂移门禁（`npm run build` + `scripts/check-spa-drift.sh`） | `spa dist: no drift` |
| Rust `cargo test -p opencoder-web --lib` | 全量通过 |
