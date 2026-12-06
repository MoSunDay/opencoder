# feat(session/store/web): subagent 结果全文回读 `task_result` + 存储随机别名命名（v43）

一句话：(1) 子代理结果在父转录中只保留截断头（`subagent_result_max_chars`，默认 32k 字符），
全文落库 `subagent_tasks`（DB 是唯一事实源）；新增 `task_result` 工具按 `read` 同款窗口语义
（行号 / tab 展开 / 单一 token 预算 / resume footer，`line_window.rs` 共享渲染）把全文从 store
分页读出——截断通知携带 `task_id` 与续读 offset，模型一句 `task_result(task_id=…, offset=…)`
即可继续。(2) 每个 subagent 任务入库时生成 `<形容词>-<名词>` 随机别名（`name` 列，可空、仅展示），
由 call_id 经 FNV-1a 确定性派生（无新依赖），通知头 / ack / SPA / web API 均显示别名；
`(parent_session_id, task_id)` 唯一索引落库（schema v42→43，不建新表）。

## 背景与决策

- 32k 截断后结果不可读是硬伤：模型只能看到头部的结果永远拿不到尾部。全文已落库
  （`complete_subagent_task`），缺的只是回读通道——`task_result` 以 DB 为唯一事实源，
  不复制状态、不新增表。
- 截断通知必须自带指针：`[truncated: first N of M chars; full result is stored — continue with
  task_result(task_id="…", offset=K)]`；`K` = 头部换行数 + 1（1-based 行号，与 `read` 对齐——
  行中截断则重读该行，至多一行重叠）。仅在确知已落库（`complete_subagent_task` 返回 Ok ⇒
  `persisted = true`）时携带；落库失败降级为纯截断通知 + `tracing::warn!`。
- `truncate_result(text, limit, pointer)` 幂等：末行已是 `[truncated: first ` 开头即原样返回，
  后台通知的第二次截断（同一 limit）不会削掉指针或错报总数。
- 身份契约：`UNIQUE(parent_session_id, task_id)`——不同父会话可复用同一 task_id；回读永远按
  父会话过滤（`list_subagent_tasks(session_id)` 后按 task_id 命中），跨会话 task_id 互不可见。
  `name` 不参与唯一键，是可空展示别名。**收尾补充前提**：`complete` / `cancel` /
  `get_subagent_task` 按 `task_id` 单键写读，依赖「task_id 是全局唯一 call id（`new_id()`）」
  这一不变量——唯一键虽允许跨父复用，生产 id 不会复用；前提已在 `Store` 契约与 SQL 层
  doc-comment 显式化（`store/contract/part_1.rs`、`conversation/subagent_tasks.rs`）。
- 命名去重为 best-effort：同批 `task` 调用经 `FuturesUnordered` 并发执行
  （`runner/mod.rs`），两个派发可能都读到彼此 INSERT 之前的占用名集合而撞名——仅影响展示
  （投递头同时携带短 call id），故不做跨共享状态的去重，边界已在
  `subagent_name.rs::for_task` doc-comment 写明。
- 别名用 call_id 的 FNV-1a 确定性派生而非随机数：重放 / 测试可复现，且不引入新依赖。撞名按
  `-2` / `-3` 后缀去重，再退 call_id 尾段。
- 唯一索引为 pre-migration 批次中的 best-effort 创建（病态重复数据不阻止库打开）；迁移
  `from < 43` 只加列。

## 行为与实现

- Store v43：
  - `crates/store/src/types.rs` `SubagentTaskRecord` +`name: Option<String>`；
    `chat_tables.rs` 建表 +`name TEXT`；`conversation/subagent_tasks.rs` INSERT/SELECT 带 name
    （列序 11）；`parts/part_1.rs` `SCHEMA_VERSION = 43` + `CREATE_INDEX_SA_TASK_UNIQUE`
    （`UNIQUE(parent_session_id, task_id)`，best-effort）；`migrations.rs` `from < 43` 仅加列。
- 回读工具：
  - 新 `crates/session/src/tools/line_window.rs`：`read` 的窗口渲染原样抽出（`expand_tabs` /
    `MAX_TOKENS` = 5000 / `WindowMeta` / `render_line_window`），`read.rs` 复用，两工具不漂移。
  - 新 `crates/session/src/tools/task_result.rs`：schema 存根，执行由 runner 分派（runner 才拿得到
    store 句柄）；header `# subagent "<name>" [<agent>] — <status>, <N> lines`；默认 200 行、
    上限 1000。错误文案固定：`results are not persisted in this session` /
    `task_result requires a task_id` / `no subagent task {id} in this session` /
    `still running; delivered when it finishes — do not poll`。
- 命名：
  - 新 `crates/session/src/runner/subagent_name.rs` `for_task(call_id, taken)`：FNV-1a(call_id) →
    20×20 词表 `形容词-名词`；`prepare_launch` 变 async 并接收 `call_id`（后台 ack 前先定名），
    占用名集合 best-effort 读库（Err ⇒ 未命名 + warn）。
  - `run_subagent_body` 提前把 name 种进 `TaskOutcome`——取消 / 超时 / panic 路径的投递头仍带名。
- 截断与投递：
  - `bg.rs` `TaskRef { task_id }`、`truncate_result(text, limit, pointer: Option<&TaskRef>)`
    （幂等 + 指针 offset 行对齐）；`BackgroundDone { name, persisted }`。
  - `bg_wait.rs` `delivery_label`：有名 ⇒ `background subagent <name> (<id 前 8 位>) finished`，
    无名退原样；`notification` 对 persisted 结果带 `TaskRef` 重截断（幂等，指针存活）。
  - `execute.rs`：内联与后台路径统一接 `TaskOutcome`；后台 ack 保留「started in the background」
    措辞，有名形式 `subagent "<name>" (<kind>) started in the background (task_id …)`。
- 门控与注册：
  - `bash_guard.rs` `PLAN_ADMITTED` 增 `task_result`，core `builtin_agents` 的 act / plan
    `ToolFilter::Allow` 同步补齐（镜像一致性测试强制）。**收尾修正**：sidecar 不放行
    （`SIDECAR_ADMITTED` 与 sidecar `ToolFilter` 均不含）——sidecar 是无 store、零持久化、
    自带独立会话 id 的旁路循环（`sidecar.rs::build_sidecar_conv` 刻意不 `.with_store()`），
    `task_result` 在其中永远落到「results are not persisted」；向模型广告一个必然报错的工具
    毫无意义，`sidecar_observer_is_read_only` 追加负断言钉死。
  - `llm_call.rs`：subagent 关闭时与 `task` 一起隐藏 `task_result`（无派发则无回读）。
  - `tools/mod.rs` 注册 `TaskResultTool`。
- 展示层：
  - `crates/web/src/api_subagents.rs` `task_json` 增 `"name"`；SPA `reduce/snapshot.js::subagentTurnOf`
    别名优先（`record.name || record.kind || 'subagent'`）；`subagentView.jsx` 弹窗标题读 `t.name`。
  - `crates/core/src/config.rs` `subagent_result_max_chars` 注释写明全文可经 `task_result` 回读。
- Ontology（rules/09）：工具是运行时 harness 能力，不属 API / 实体级目录条目，无目录变更；
  `crates/control/tests/ontology_*` 定向核验通过。

## 测试矩阵

| 场景 | 测试 | 位置 |
| --- | --- | --- |
| 别名 roundtrip（NULL → 写入 → 读回） | `create_get_roundtrips_the_alias` | `crates/store/src/turso_store/conversation/subagent_tasks.rs` |
| v42 库迁移后旧行别名为 NULL、新行可写别名 | `v42_database_migrates_and_legacy_rows_keep_null_alias` | `crates/store/tests/store_migrations/subagent_alias.rs` |
| 重复 (parent, task_id) 被唯一索引拒绝、不同父可复用 | `duplicate_parent_task_pair_is_rejected` | 同上 |
| 窗口行号 1-based 稳定 / 空窗口占位 / 首行超预算跳过并报续读 offset | `window_numbers_are_one_based_and_stable` / `empty_window_renders_placeholder` / `oversized_first_line_reports_skip_offset` | `crates/session/src/tools/line_window.rs` |
| readback 分页语义（header / 默认 200 行 / footer / 行上限非 token 截断） | `pages_with_read_window_semantics` | `crates/session/src/tools/task_result_tests.rs` |
| offset/limit 切片与 read 对齐 | `offset_and_limit_slice_like_read` | 同上 |
| token 预算截断 + resume footer | `token_budget_truncates_with_resume_footer` | 同上 |
| 跨会话 / 未知 task_id 不可见（按父会话过滤） | `unknown_or_foreign_task_id_reads_as_missing` | 同上 |
| 运行中拒绝轮询 | `running_task_refuses_polling` | 同上 |
| failed 结果原样返回并标注 | `failed_result_is_returned_and_labelled` | 同上 |
| 无 store 报固定文案 / 缺 task_id 报固定文案 | `no_store_names_the_limit` / `missing_task_id_is_a_model_visible_error` | 同上 |
| 别名形状 / 按 call_id 确定性 / 撞名后缀 / 同会话 call_id 通常不同名 | `shape_is_adjective_noun` / `deterministic_per_call_id` / `collision_gets_numbered_suffixes` / `call_ids_in_one_session_usually_differ` | `crates/session/src/runner/subagent_name.rs` |
| 截断通知指针：行中截断重读该行 / 行界截断无重叠 / 单行 CJK offset=1 / 无上限不漏指针 / 已截断体幂等（含纯通知形态） | `truncate_result_pointer_offsets_are_line_aligned` / `truncate_result_pointer_never_appears_without_a_cap` / `truncate_result_is_idempotent_on_an_already_truncated_body` | `crates/session/src/runner/bg_tests.rs` |
| 通知头带别名（空别名退裸 id）；persisted 结果指针 + 同限重截断幂等 | `notification_header_names_the_stored_alias_when_present` / `notification_of_a_persisted_result_carries_the_task_result_pointer` | `crates/session/src/runner/bg_notification_tests.rs` |
| plan 准入集镜像 agent ToolFilter；sidecar 镜像 + 负断言钉死无 `task_result` | `admitted_set_matches_plan_agent_tool_filter` / `admitted_set_matches_sidecar_agent_tool_filter` / `sidecar_observer_is_read_only` | `crates/session/src/bash_guard.rs` / `crates/core/src/agent/tests/mod.rs` |
| Web 资源视图 builtin 白名单与 core 内建清单一致（含 `task_result`） | `builtins_show_real_definitions_and_resource_writes_are_forbidden` | `crates/web/tests/agent_resources/isolation.rs` |
| SPA：别名优先、kind / 通用标签退化 | `reduce.test.js`（maps record statuses…用例内 3 断言） | `crates/web/spa/src/reduce.test.js` |

## 定向回归

- `cargo test -p opencoder-store`（lib + store_migrations 子集）→ 通过；
- `cargo test -p opencoder-session --lib` → 本提交树 560 passed / 0 failed（工作树当时另含
  一条在途工作流的 4 例 drain 测试，合计 564 亦全绿）；
- `cargo test -p opencoder-session --test background_subagent_delivery --test serial_delivery
  --test subagent --test background_subagent_cancel` → 15 passed / 0 failed；
- `cargo test -p opencoder-core --lib -- agent` → 58 passed / 0 failed；
- SPA `vitest run src/reduce.test.js src/chat/subagentRestore.dom.test.jsx src/subagentFold.dom.test.jsx`
  → 59 passed / 0 failed。
- 补录（2026-12-06）：`cargo test -p opencoder-web --test agent_resources` → 10 passed / 0 failed
  （`isolation` 的 builtin 白名单断言对齐 core 自 v43 起的 `task_result`，此前漂移）。
