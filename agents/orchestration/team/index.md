Commit: 6c3491fd94ec48f28aa51058feb4dd7c9e3daf83

# team 模块

团队目录与消息扇出运行时；captain 是唯一规划者，成员仅产出 answer/alignment 应答，不参与规划。
权威进度在 worker 本地团队目录（`team_root`，位置由目录派生，`run_topic` 即恢复），成员以 agent 名标识。

## 索引
- `crates/team/src/runtime.rs`、`runtime/stages.rs` — plan/sub-turn/closing 状态机
- `crates/team/src/decide.rs`、`src/prompts.rs` — 决策校验与提示；`src/dispatcher.rs` — 成员消息扇出（`TeamDispatcher`）
- `crates/team/src/fs_store/`、`src/cursor.rs` — 目录 IO（tmp+rename 原子写）、`<team>/<topic>/` 布局与执行位置
- `crates/team/tests/topic_contract_flow.rs` — 话题推进合约回归
