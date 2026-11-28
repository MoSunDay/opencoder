# `/task` 隐藏空会话 + 纯 TUI 启动即落会话行

一句话：`/task` / `/fork` 此前会列出尚无任何用户消息的会话（选中即得到一个空会话）；同时纯 `opencoder tui`
启动的会话行直到第一条消息才惰性写入，首帧期间该会话 id 在存储层不可解析。本轮两件一起落地：列表项新增
`has_user_message`（SQL 内由 `messages` 是否存在 `role = 'user'` 行推导，快路径与点查回退路径一致），选择器
只列出该标志为真的会话；纯启动分支在构造 `SessionState` 后立即 `ensure_session_row()`（幂等）落行，空行在
`/task` 中保持不可见，直到第一条用户消息写入。

## 行为与实现

- `crates/store/src/types.rs`：`SessionListItem` 新增 `has_user_message: bool`（`#[serde(default)]`，缺省 false）。
- `crates/store/src/turso_store/conversation/sessions/listing.rs`：快路径 `fetch_page` 新增 `HAS_USER_SUBQUERY`
  （`EXISTS(SELECT 1 FROM messages m WHERE m.session_id = s.id AND m.role = 'user')`，精确值，需读 `messages`
  页），置于 `{ITEM_COLUMNS}` 与 `{PREVIEW_SUBQUERY}` 之间；点查回退 `fetch_item` 不读 `messages` 页，改用仅走
  `idx_messages_session` 覆盖索引的近似 `HAS_MESSAGE_SUBQUERY`（`EXISTS(... m.session_id = s.id)`）置于 `NULL`
  预览占位之前；`query_items` 列序改为 7 = has_user、8 = preview、9 = skill。近似只在不健康存储的回退路径上
  生效：空会话在索引中同样无条目，故仍被隐藏；只有非用户消息行的会话在回退路径上会被列出（上界），切换
  成败仍走原加载路径。索引页不可读时会话点查整体失败并由既有回退逻辑跳过该行，不把标志默认成 true。
- `crates/tui/src/task.rs`：`TaskPicker::new` 入参先按 `has_user_message` 过滤再存储（`new_fork` 复用 `new`，
  故 `/fork` 同步隐藏）。
- `crates/session/src/lib.rs`：新增幂等 `ensure_session_row()`：已标记 created 直接返回；未挂 store 直接返回；
  否则走 `create_session_row`。行创建时尚无用户文本则置 `title_pending`，`persist` 在成功追加消息后调用
  `backfill_title`：用 `update_session(SessionPatch { title })` 把首条用户文本回填到行上并清除标志；回填失败
  只记 warn 并在下一次 persist 重试，不影响当前轮次（标题是展示字段）。惰性落行路径（非纯启动）行为不变。
- `crates/session/src/resume.rs`：恢复时 `title_pending = title 为空 && 转录中无用户文本`，即仅"提前落行且从未
  使用"的空行在恢复后仍等待回填；已带标题的行恢复后不会被改写。
- `crates/tui/src/app_bootstrap.rs`：仅纯新会话分支（最后的 `else`）调用 `session.ensure_session_row().await?`；
  远端路径、`--session` 恢复路径与未知 id 的 `ts_origin()` 路径不变。
- `crates/tui/src/task.rs`：`has_user_message` 过滤抽为私有纯函数 `visible`，`TaskPicker::new` 与
  `reset_sessions`（"Clear all" 后就地刷新）共用，刷新不会再把空会话放回列表。
- 标题：会话 `title` 此前在首条消息落行时由首条用户文本推导；行提前创建后 `INSERT OR IGNORE` 存入的是
  `NULL`，故由上述 `backfill_title` 在首条用户文本出现时回填（`session list` / Web 列表不再显示 `(untitled)`）。
  首条持久化消息不是用户消息时标志保持，直到首条用户文本出现。
- 已知影响（未改）：每次未发消息就退出的纯 TUI 启动会留下一条隐藏的空会话行（`/task` 不可见；
  `opencoder session list` 仍会列出）。回退路径（存储不可读降级）上标志为"存在任意消息"的索引近似。

## 功能 → 测试名 → 文件

| 功能 | 测试名 | 文件 |
|------|--------|------|
| `has_user_message` 由持久化行推导：无消息为 false，追加一条 `Message::user` 后为 true，其它会话仍为 false；仅追加非用户消息时快路径仍为 false（精确）、点查回退为 true（索引近似），空会话在两条路径都为 false | `has_user_message_follows_persisted_user_rows_on_both_paths` | `crates/store/src/turso_store/conversation/sessions/listing_tests.rs` |
| 无用户消息的会话不出现在 `/task` 列表，遍历全部行均无法选中它；`/fork` 同样跳过 | `sessions_without_user_message_are_hidden_and_unselectable` | `crates/tui/src/task.rs` |
| "Clear all" 后的 `reset_sessions` 就地刷新与构造走同一过滤：刷新列表里的空会话仍被隐藏，选中与确认状态复位 | `reset_sessions_keeps_hiding_sessions_without_user_message` | `crates/tui/src/task.rs` |
| 提前落的行 `title == None`；首条用户消息后 `has_user_message` 变 true 且 `title` 回填为首条用户文本，后续用户消息不改写标题 | `ensure_session_row_is_idempotent_and_hidden_until_first_user_message` | `crates/session/tests/startup_session_row.rs` |
| 首条持久化消息非用户消息时既不回填标题也不翻可见性标志；首条用户文本出现后两者同时落地 | `title_backfill_waits_for_the_first_user_text` | `crates/session/tests/startup_session_row.rs` |
| 恢复一个提前落行且从未使用的空行后仍不可见、标题仍为空；首条用户消息后可见且标题回填；再次恢复后新消息不改写标题 | `resumed_empty_startup_row_still_backfills_its_title` | `crates/session/tests/startup_session_row.rs` |
| `ensure_session_row()` 两次调用幂等（仅一行）、落行后列表项 `has_user_message == false`，`record` 一条用户消息后变为 true | `ensure_session_row_is_idempotent_and_hidden_until_first_user_message` | `crates/session/tests/startup_session_row.rs` |
| 未挂 store 时 `ensure_session_row()` 为无副作用 no-op，之后挂 store 再调用仍会落行 | `ensure_session_row_without_store_defers_to_the_first_store` | `crates/session/tests/startup_session_row.rs` |

## 验证（定向）

- `cargo test -p opencoder-store --lib turso_store::sessions::listing` → 3 passed / 0 failed。
- `cargo test -p opencoder-session --test startup_session_row` → 4 passed / 0 failed。
- `cargo test -p opencoder-tui --lib task::tests` → 48 passed / 0 failed（含匹配到的 `app_task` / `app_subtask` 用例）。
- `cargo clippy -p opencoder-store -p opencoder-session -p opencoder-tui --all-targets -- -D warnings` → 零警告。
- `cargo fmt`：本次触及文件通过 `rustfmt --check`；工作区内另有他人未格式化的 `model_menu` 改动未触碰。
- 未运行全量测试；live 数据库仅以 `?mode=ro` 只读探测（验证精确/索引探针在损坏库上的可答性），未写入。
