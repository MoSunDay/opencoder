[feature] Web 控制台 running 模型切换改为入队（不再 409）

一句话：`POST /api/sessions/:id/model` 在会话 running 时不再拒绝（旧契约 409），而是把目标模型
写入 `ModelSwitchQueue` 并返回 `200 {ok, model, queued:true}`——队列在 drain 每轮请求边界被吸收，
下一次 LLM 请求即用新模型；idle 时保持立即生效 `200 {ok, model}`。`persist_default:true` 在
running 时仍 409（副作用开关只在 idle 放行），codex agent 两条路径都 409（web 不代持 codex 覆盖）。

## 背景与决策

- TUI 已是「running 时入队、边界生效」的语义（session runner 的 `apply_queued_model_switches`
  在每次请求前与中断边界运行）；web 端旧的 409 逼用户等到空闲，行为与 TUI 不对齐。
- 队列是 runner 已有的持久化基建（`opencoder_session::ModelSwitchQueue`），web 只是把 pick 挂上去，
  不引入新的生效机制；`ModelOverrideApplied`/`ConfigReloadApplied` 是 ephemeral 帧，依旧只在
  SSE live 通道出现、永不落库。

## 行为与实现

- 新 `crates/web/src/api_model.rs`：`post_model` 从 `api.rs` 迁出并分叉 running/idle——running 经
  `queue_model_switch`（agent 来源 `handle.overrides.agent` ∨ store meta.agent，与 TUI 同源）；
  idle 走原立即路径且先 `drop(drain_round_boundaries(...))` 丢弃过期队列项。测试夹具
  `mode_for_session_agent` 单测主 agent 映射与默认 shared 兜底。
- `handle.rs` 增 `model_switch_queue` 字段；`handle/drain.rs` 在子代理 token 重绑后把 handle 的
  队列克隆回 session，run 回调收集最后一条无错 `ModelOverrideApplied` 的模型并在收尾写回
  `handle.overrides.model`——drain 结束后下一次 pick 读到的"当前模型"与真实生效值一致。
- `api.rs` 仅剩 re-export（792→720 行）；路由不变（Ontology `/api/sessions` 前缀族已覆盖，无需注册）。

## 测试映射

| 行为 | 测试 | 文件 |
|---|---|---|
| running pick → 200 queued:true，下一次请求携带新模型（bare id "next"） | `pick_while_draining_returns_queued_and_applies_before_next_request` | `crates/web/tests/model_switch_running_queue.rs` |
| `ModelOverrideApplied` 只在 SSE live 出现、不落库 | `applied_frame_is_live_only_never_persisted` | 同上 |
| running + persist_default → 409 且零副作用（无事件、无覆盖写） | `persist_default_while_draining_is_409_side_effect_free` | 同上 |
| idle pick 丢弃过期队列项（陈旧 queued pick 不复活） | `idle_pick_discards_stale_queued_pick` | 同上 |
| 最后一条边界之后入队的 pick 在下一次 drain 生效 | `pick_queued_after_last_boundary_applies_on_next_drain` | 同上 |
| drain 期间 pick 入队、agent 覆盖仍 409（TOCTOU 契约更新） | `agent_model_toctou` 各例 | `crates/web/tests/agent_model_toctou.rs` |
| 契约测试同步：draining pick → 200 queued（旧断言 409） | `switch_model_queued_while_draining` | `crates/web/tests/web_contract.rs` |

## 验证

- `cargo test -p opencoder-web --test model_switch_running_queue` → 5 passed。
- Clippy `cargo clippy -p opencoder-web` → 零警告；新文件 `api_model.rs` <400 行。

## Related Docs

- [2026-12-04 web-queue-steer-now-and-panel-parity.md](web-queue-steer-now-and-panel-parity.md)（applied 帧 toast 与队列面板同一迭代）
- [agents/frontend/web/index.md](../../../agents/frontend/web/index.md)
