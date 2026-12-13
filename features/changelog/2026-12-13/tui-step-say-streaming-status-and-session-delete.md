# WebUI 对齐 TUI Step/Say、流式跟随/Markdown/底栏与单会话删除僵尸修复

## 变更摘要
1. **贯彻 TUI Step & Say 渲染契约**（对齐 `crates/tui/src/chat_step_render.rs`、`chat_flatten.rs`、`chat_live_turn.rs`）：
   - 配对 Step + Say 头部统一渲染绿色粗体 `▸ Say(n steps):` / `❯ Say(n steps):`；无 Say 阶梯渲染主题蓝粗体 `▸ N Steps` + 琥珀色 Braille spinner `⠋ running`；
   - 独立助手回复渲染 `❯ Say:`，用户提示渲染 `❯ User:`；流式 Say（`StreamingSay`）渲染 `❯ Say: ⠋`，流式进行中 Step（`TurnLiveRegion`）保持 `> streaming` / `▸ streaming`；
   - 3 级折叠树（`Step(k)` 绿色、`💭 Thinking` 洋红色、`N Function calls` 主题蓝、`🔧 tool` Braille spinner + 左侧引导线）与去卡片化全宽 TUI 转录排版，补齐 `AssistantTurnContent` 一键复制按钮。
2. **去掉 `streaming…` 蓝色标签 + 回合落定即渲染 Markdown + 自动跟随最新输出**：
   - 移除 `transcript.jsx::StatusTag` 中的蓝色 `streaming…` 标签；
   - `reduce.js::flushPendingSay` 在每个回合边界（`llm_round_end`、`tool_start` 等）立即封口已落地的助手 Say（`open: false`），随即渲染完整 GFM Markdown；
   - `useAutoStickScroll.js` 深度追踪 thinking/tool/subagent/pendingSay/Markdown 封口并结合 `ResizeObserver` 与高度增长判定，实现 TUI `follow` 语义的实时紧贴跟随（向上滚动立即解除，提交新提示自动恢复锁定）。
3. **输入框底部状态栏对齐 TUI**（`crates/tui/src/render_status.rs` & `theme.rs::context_meter`）：
   - 等宽无框底栏：`● [act]/[plan] · thr ▰▰▰▱▱▱▱▱▱▱ 30% ctx (used/limit)  12s  ⠋ streaming`，右侧展示双击 Esc 提示、待切模型与可点击模型简称。
4. **修复 `DELETE /api/sessions/:id` 报 `session not found` 及刷新僵尸复生**：
   - `crates/store` 新增事务性 `FleetStore::delete_session_index`（限定 `operator`/`agent`）；
   - `crates/worker` 独立处理 `DELETE /api/sessions/:id`：运行中返回 `409` 保护活跃任务，容忍未初始化/已缺行的 `404`，释放 Linux operator 身份并调用 `journal.forget(id)` 防止索引上报复活；
   - `crates/control` 在节点返回 `2xx` 或已存在控制面索引且节点返回 `404` 时清理控制面索引并返回 `200`。
