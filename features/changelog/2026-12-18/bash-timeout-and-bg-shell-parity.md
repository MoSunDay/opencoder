# Bash 超时生效保障与极简后台 Shell (`/bg`) 全栈对齐

## 变更背景与目标
1. 保障 `bash` / `powershell` 显式超时真正生效，消除 `timeout.rs` 解析盲区、GNU `timeout` 裕量竞态及长命令误判，同时避免 `build` 子代理等待长命令时被父看门狗误杀；确认全链路无 130s 静默截断。
2. 为主 Agent（`act`/`plan`/`command`）与 `build` 子代理提供极简低 Token 后台 Shell 能力：`bash`/`powershell` 新增 `background: true` 参数，配套唯一极简 `bg` 工具（`list`/`read`/`stop`），运行时行为（完成门控、串行投递、Context 压缩、硬取消与持久化）与 subagent 全面对齐。
3. 在 TUI 与 Web 端提供一致的 `/bg` 交互体验（状态栏计数、模式切换/压缩门控、实时分页日志、双击确认单任务终止、Compaction 摘要上方历史 `/bg` 块默认折叠与刷新恢复）。

## 关键改动清单

### 1. Bash 超时解析与看门狗保活
- `crates/session/src/tools/bash/timeout.rs` & `timeout_tests.rs`：覆盖分号/逻辑连接符/环境变量赋值/PowerShell `Start-Sleep` 等显式超时提取场景；为内嵌 GNU `timeout` 增加安全裕量避免外部边界竞态；统一 Unix/Windows 超时口径。
- `crates/session/src/lib.rs` & `crates/session/src/runner/subagent.rs`：引入 `SessionState::activity_tx` 静默心跳，使 `build` 子代理执行长前台 bash 或等待嵌套后台 Shell 期间持续续期看门狗且不产生任何事件帧或库行。
- `crates/session/tests/bash_timeout_effective.rs`：端到端验证显式超时生效、不截断于 130s 及 `build` 长命令看门狗保活（3× 连续运行零抖动）。

### 2. 极简后台 Shell 工具链与运行时闭环
- `crates/session/src/tools/bash/bg_launch.rs` & `bg_registry.rs` & `crates/session/src/tools/bg_tool.rs`：落地会话级独立进程组后台启动、孤儿回收及极简 `bg` 工具（`list`/`read`/`stop`，复用 `line_window` 分页读取，Schema Token 预算受单测锁定）；`crates/core/src/agent/mod.rs`、`crates/session/src/bash_guard.rs` 仅向主 Agent 与 `build` 子代理开放并保持只读计划模式门禁。
- Store v44（`crates/store/src/turso_store/conversation/bg_shells.rs`、`crates/store/tests/store_migrations/bg_shells.rs`）：新增 `bg_shells` 表（`ON DELETE CASCADE`、`UNIQUE(session_id, bg_id)`）及 v43→v44 迁移，`resume.rs` 将崩溃残留 `Running` 行收敛为 `Cancelled`。
- `crates/session/src/runner/bg_shell.rs`、`bg.rs`、`bg_wait.rs`、`bg_recover.rs`、`event.rs`：
  - 新增非可丢弃 `SessionEvent::BgShellStart` / `BgShellEnd` 帧与终态合成兜底；
  - 统一 `BackgroundHub`（`BackgroundKind::{Subagent, Shell}`）与完成门控（所有后台 Shell 结束并串行逐轮投递前不发 `Done`）；
  - 截断结果携带 1-based 行对齐幂等指针 `bg(action="read", id="<id>", offset=<K>)`，兼容 Context 压缩与 `tool_safe_split`；
  - 父硬取消与单任务取消清理整组后台 Shell 进程组并幂等写库。

### 3. TUI `/bg` 查看器与状态/折叠对齐
- `crates/tui/src/command.rs`、`bg_detail.rs`、`bg_detail_render.rs`、`app_bg.rs`：注册 `/bg` 并提供全屏响应式查看器（分页尾部日志 + `c` 二次确认取消 + 本地/远端双路径），兼容保留 `/ps` 与 `/stop`。
- `crates/tui/src/chat_bg.rs`、`session_ui/replay_bg.rs`、`chat_flatten.rs`、`chat_headers.rs`、`render_status.rs`、`app_loop_actions.rs`：新增 `ChatBlock::BgShell`、行计账三镜像、状态栏 `bg: N` 徽章、`/plan`/`/act`/`/compact`/双击 Esc/`/stop` 忙门控与 Compaction 摘要上方 `▸ bg shells` 自动折叠。

### 4. Web 后端 API、Relay 与 SPA 全对齐
- `crates/web/src/api_bg_shells.rs` & `crates/web/src/lib.rs`：新增会话级 `GET /api/sessions/:id/bg`（不暴露宿主机 `output_path`）、`GET /api/sessions/:id/bg/:bg_id/output`、`POST /api/sessions/:id/bg/:bg_id/cancel`（强 `(session_id, bg_id)` 隔离、404/409 对齐 `post_subagent_cancel`、Viewer 403 / Editor 200、保留 `/api/bg` 向后兼容，经 Control fallback relay 无缝转发，非新执行准入不阻塞取消）。
- `crates/web/spa/src/commandMenu.js`、`chat/bgModel.js`、`chat/bgDrawer.jsx`、`bgShellBlock.jsx`、`chat/useChatDrawers.js`、`reduce.js`、`reduce/snapshot.js`、`bubbleItems.js`、`transcript.jsx`、`chat/sessionGates.js`、`chat/sessionStatusBar.jsx`、`chat.jsx`（795 行）：完成 `/bg` 命令与响应式 Drawer、SSE `bg_shell_start`/`bg_shell_end`、刷新/重连并行恢复、Compaction 上方 `▸ bg shells (N)` 自动折叠、状态栏「后台 N」胶囊及门控对齐，并重编 `crates/web/spa/dist/` 校验零漂移。
- `crates/core/src/ontology/platform.rs`：更新 `session` 平台能力公开描述覆盖后台 Shell 管理。

## 核心不变量
1. 任何活跃后台 Shell 未结束并完成结果投递前，主任务不进入 `Done` 空闲终态，模式切换（`/plan`/`/act`）与 `/compact` 均被拒绝。
2. HTTP API 严格校验 `(session_id, bg_id)` 归属且绝不暴露宿主机 `output_path`；只读角色禁止触发取消（HTTP 403、UI 隐藏写按钮）。
3. Compaction 压缩块上方历史 `/bg` 块在 TUI 与 Web 端均默认折叠、摘要下方新块保持展开；TUI 行计账三镜像精确一致。

## 验证证据矩阵
- 运行时超时与后台工具：`bash_timeout_effective`（3× 全绿）、`bg_launch_tests`、`bg_tool_tests`、`bg_shell_completion_gate`、`bg_shell_serial_and_compaction`、`bg_shell_cancel_and_build`、`store_migrations`（v44）、`brain_layered_v4` 全绿；
- TUI：`session_ui`（61/61）、`chat::tests`（265/265）、`worker::tests`（45/45）、`switch_gate_tests`（7/7）、`render::tests::status_bar`（15/15）、`compaction_summary_replay`（7/7）、`subagent_replay`（6/6）、`bg_detail`（4/4）全绿，`opencoder-tui --all-targets` clippy 0 警告；
- Web 后端与 Control：`bg_shells_api`（3/3）、`node_messages_relay`（4/4）、`opencoder-control --lib admission`（9/9）、`opencoder-control --test ontology_catalog`、`opencoder-ontology` 全绿，三 crate clippy 0 警告；
- Web SPA：13 个定向 Vitest 套件（156/156）全绿，`scripts/build-spa.sh && scripts/check-spa-drift.sh` 输出 `spa dist: no drift`。
