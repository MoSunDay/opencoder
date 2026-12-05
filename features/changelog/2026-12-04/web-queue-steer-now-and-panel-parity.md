[feature] Web 会话级 steer-now 端点 + 队列面板对齐 + applied 帧 toast

一句话：队列面板补齐 TUI 交互——`POST /api/sessions/:id/steer` 立即吸收待处理 steer（running
时打断当前父轮 / 硬取消 live 子代理，idle 时以空 prompt 启动 drain 消费队列行）；面板 `›` 按钮
接该端点，0→N 自动展开；`ModelOverrideApplied`/`ConfigReloadApplied` applied 帧落地为 toast。

## 背景与决策

- TUI 队列面板早有 `>`（立即吸收）键；web 面板此前只展示队列，无法主动推进，"pending steer
  卡在面板里等下一轮请求"的体验与 TUI 不一致。
- steer-now 的语义域与 TUI `steer_dispatch::resolve` 对齐：running + pending steer → 软取消
  父轮（边界吸收，绝不硬 abort）；有 live 子代理 → 硬取消子代理（可选叠加父轮软取消）；
  什么都不 pending → token 零触动的 noop；idle + pending → 空 prompt drain。
- applied 帧（`ModelOverrideApplied`/`ConfigReloadApplied`）是 ephemeral、只走 SSE live；
  toast 是它们唯一的 UI 落点，不改任何持久化。

## 行为与实现

- 新端点 `crates/web/src/api_inputs.rs::post_steer_now`（node 会话 409，与其它写端点同门禁）；
  返回 `action ∈ steered | cancelled_children | cancelled_children_and_steered | started | noop`。
  idle 路径复用 `api_ops::load_config`/`build_client`（`build_client` 收窄为 `pub(crate)`）+
  `start_drain_locked`；noop 也会 get-or-create handle（`draining=false`），不产生任何事件。
- `spa/src/queuePanel.jsx`：`›`（aria-label「立即吸收」）调 `steerNow()`，按 action 映射中文
  toast 并刷新面板；`stopPropagation` 防误触头部折叠；0→N 自动展开（`prevCount` ref）。
- 新 `spa/src/chat/modelNotice.js`：纯函数 `appliedNotice(frame)`——`ModelOverrideApplied`
  ok → 「模型已切换: <id>」、err → 错误 toast；`ConfigReloadApplied` err → 错误、ok → 静默
  （null）；无关帧/垃圾 → null。`useTranscriptStream.js` 在 `onFrame` 接线 toast；
  `agent_switched` 帧经可选 `onAgentSwitched` 通知外部（`queue_consumed` 仍驱动面板刷新）。

## 测试映射

| 行为 | 测试 | 文件 |
|---|---|---|
| running + pending steer → 软取消父轮、硬 token 不动 | `running_with_pending_steer_fires_turn_cancel` | `crates/web/tests/web_steer_now.rs` |
| running + live 子代理 → 硬取消子代理、父轮不动 | `running_with_children_fires_child_cancels` | 同上 |
| running 无 pending → noop、零 token 触动 | `running_with_nothing_pending_is_noop_and_fires_nothing` | 同上 |
| idle + pending → started 且行被消费 | `idle_with_pending_starts_drain_and_consumes_rows` | 同上 |
| idle 无 pending → noop、不启动 run（handle 不 draining、无事件） | `idle_with_nothing_pending_is_noop` | 同上 |
| node 会话 → 409、行不被消费 | `node_session_is_409` | 同上 |
| 已完成子代理记录不构成 "children" | `running_with_completed_child_record_still_steers_parent` | 同上 |
| `›` 立即吸收、action→toast、自动展开 | `queuePanel.dom.test.jsx`（11 例） | `crates/web/spa/src/queuePanel.dom.test.jsx` |
| applied 帧 → toast（ok/err/config/garbage） | `modelNotice.test.js` 5 例 + `chat/modelNotice.dom.test.jsx` 4 例 | `crates/web/spa/src/` |
| 面板选模型 queued/切换/拒绝 toast | `modelModal.dom.test.jsx` 3 例 | `crates/web/spa/src/modelModal.dom.test.jsx` |

## 验证

- `cargo test -p opencoder-web --test web_steer_now` → 7 passed。
- `npx vitest run`（指定集 45 例 + modelNotice.dom 4 例）全绿；`npx vite build` +
  `scripts/check-spa-drift.sh` → no drift。

## Related Docs

- [2026-12-04 web-running-model-pick-queued.md](web-running-model-pick-queued.md)
- [agents/frontend/web/index.md](../../../agents/frontend/web/index.md)
