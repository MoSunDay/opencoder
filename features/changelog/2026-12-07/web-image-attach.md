[feature] Web 会话图片附件链路补齐（服务端校验 + body limit + SPA 附图 UI/载荷/展示）

一句话：Web 会话 API（`POST /api/sessions`、`/prompt`、`/subagents/:task_id/steer`）接受与 TUI 同形的
图片附件（`data:image/<fmt>;base64,...` 或 `http(s)` URL），在写入任何会话输入行之前完成 base64 +
魔数 + 大小校验（单图 4 MiB、最多 6 张、URL ≤4096 字符），路由 body limit 提到 36 MiB；SPA 聊天台补齐
📎 选择、粘贴、拖拽附图与缩略图条，纯图片草稿可 Enter/按钮发送，转录把图片块渲染为 `img.oc-chat-image`。
`create` 请求的 `prompt` 此前被服务端静默丢弃——本次一并修复：首条 prompt 与图片随创建受理（复用
`post_prompt` 的校验/配置/drain 路径）。

## 背景

- TUI 早已把粘贴位图、data URI、http(s) 图片 URL 转成 `ContentBlock::Image` 提交；Web API 的
  `images` 字段没有任何校验，SPA 也没有附图入口，`create` body 的 `prompt` 被 `CreateBody` 反序列化丢弃。
- base64 图片远超 axum 默认 2 MiB body limit；nginx 样例也是 2m。

## 行为（不变量）

- I1 允许的图片来源只有两种：`data:image/(png|jpeg|jpg|webp|gif);base64,<payload>` 与 `http(s)://` URL。
  本地裸路径、`file://`、`javascript:`、SVG、MIME 与魔数不符、非法 base64、空条目一律 400，且
  **不写会话行、不写 pending input**（`create` 被拒不会留下空会话）。
- I2 上限：单图解码后 ≤4 MiB（`MAX_IMAGE_BYTES`）、单次 ≤6 张（`MAX_IMAGES`）、URL ≤4096 字符
  （`MAX_URL_CHARS`）。错误信息带 `images[i]` 下标与规则说明。
- I3 路由 body limit = 36 MiB（`IMAGE_BODY_LIMIT` = 6×4 MiB 的 base64 ≈32 MiB + JSON 开销），
  `POST /api/sessions`、`/prompt`、`/subagents/:task_id/steer` 三条路由一致；控制面
  `POST /api/sessions` 与 relay fallback 同限（relay 超限 400）；nginx 样例同步为
  `client_max_body_size 36m`。Web 路由超限由 axum 直接 413。
- I3a 帧容量：server→node 命令帧 `MAX_COMMAND_BYTES` = 36 MiB + 1 MiB 信封，node→server 回复帧
  `MAX_REPLY_BYTES` 同额；节点 WS 客户端显式配置（tokio-tungstenite 默认 16 MiB 会拒绝 17.3 MiB 的
  创建命令），控制面 accept 侧与 `read_reply` 同步放开。
- I4 校验只做 base64 + 魔数 + 大小，不引入 `image` crate；完整解码仍属控制面附件链。
- I5 `create` 的首条 prompt（含纯图片）在 `harness::initialize` 之后经 `post_prompt` 受理
  （`delivery=steer`）；非 2xx 原样返回，否则仍返回 `{"id": id}`。Codex 车道不透传 `model`
  （模型启动时固定，透传会 409；meta 已存 model）。
- I6 SPA：📎 按钮 / 粘贴文件 / 粘贴 data URI 或图片 URL / 拖拽均可附图；缩略图条可单张删除并显示
  校验错误；纯图片草稿（无文本）Enter 与发送按钮均可提交 `prompt: ''` + `images`（antd-x Sender
  空文本会禁用发送按钮，`suffix` NodeRender 克隆 `disabled:false` 仅在 `!props.disabled &&
  attachments.length` 时生效）；失败保留草稿与图片，成功才清空；`/act_clear_context` 与图片互斥
  （「清除上下文时不能附带图片」）；纯文本 POST 不带 `images` 键（保持既有载荷形状）。
- I7 展示：快照 image marker 增 `url`（`imageUrlOf`），`TextContent` 渲染
  `<img className="oc-chat-image" src={safeImageSrc(url)} alt="[image]" />`；`safeImageSrc` 只放行
  data:image 与 http(s)，其余不渲染。

## 实现

- 新增 [api_images.rs](../../../crates/web/src/api_images.rs)：`validate_images` /
  `validate_images_with_limit`、data URI 与 URL 校验、魔数探测（`detect_format` + `mime_matches`），
  常量 `MAX_IMAGES` / `MAX_IMAGE_BYTES` / `MAX_URL_CHARS` / `IMAGE_BODY_LIMIT`。
- [api.rs](../../../crates/web/src/api.rs)：`CreateBody` 增 `prompt: Option<String>`、`images: Vec<String>`；
  `create_session` 先校验 images 再建会话，`harness::initialize` 后用 `PromptBody` 直调 `post_prompt`；
  `post_prompt` 与 `post_subagent_steer` 在 `reject_node_session` 之后 `validate_images`，失败 `error_400`。
- [lib.rs](../../../crates/web/src/lib.rs)：`pub mod api_images;` + 三条路由
  `DefaultBodyLimit::max(api_images::IMAGE_BODY_LIMIT)`。
- [core/fleet/protocol.rs](../../../crates/core/src/fleet/protocol.rs)：`MAX_IMAGE_BODY_BYTES`（36 MiB）、
  `MAX_COMMAND_BYTES`（+1 MiB 信封）、`MAX_REPLY_BYTES`（= 命令帧）；`MAX_FRAME_BYTES` 保留给非会话帧。
- [node/fleet/client.rs](../../../crates/node/src/fleet/client.rs)：WS 客户端 `max_frame_size` /
  `max_message_size` 提到 `MAX_COMMAND_BYTES`（默认 16 MiB 低于一条 17.3 MiB 的创建命令），入站文本
  守卫同步；[control/transport/socket.rs](../../../crates/control/src/transport/socket.rs) accept 侧
  `max_message_size` / `max_frame_size` → `MAX_REPLY_BYTES`，[socket_io.rs](../../../crates/control/src/transport/socket_io.rs)
  server→node 帧守卫 → `MAX_COMMAND_BYTES`。
- [control/routes.rs](../../../crates/control/src/routes.rs) + [api/session.rs](../../../crates/control/src/api/session.rs)：
  `POST /api/sessions` 与 relay fallback 的 body limit → `MAX_IMAGE_BODY_BYTES`，relay 读取超限 → 400。
- [worker/operations/query/mod.rs](../../../crates/worker/src/operations/query/mod.rs)：`read_reply` 上限
  → `MAX_REPLY_BYTES`，带图片 data URI 的转录回复不再因旧 2 MiB 上限让整次节点操作失败。
- [deploy/nginx/opencoder.conf](../../../deploy/nginx/opencoder.conf)：`client_max_body_size 36m`。
- SPA 新增 [ui/imageSrc.js](../../../crates/web/spa/src/ui/imageSrc.js)（`safeImageSrc` / `imageUrlOf` /
  `imageFingerprint`）、[chat/attachments.js](../../../crates/web/spa/src/chat/attachments.js)
  （`validateImageFile` / `fileToDataUrl` / `fileToAttachment` / `attachmentFromText` /
  `attachmentDataUrls` / `describeSendError` / `IMAGE_ACCEPT`）、
  [chat/useChatAttachments.js](../../../crates/web/spa/src/chat/useChatAttachments.js)（`list,error,addFiles,
  addText,remove,clear`，generation ref 防过期追加）。
- [chat/conversationInput.jsx](../../../crates/web/spa/src/chat/conversationInput.jsx)：📎 按钮 + 隐藏
  file input、`header` 缩略图条 + 删除 + 错误、`onPasteFile` / `onPaste`、拖拽高亮
  `.oc-chat-drop-active`、图片-only Enter 调 `onSubmit('', 'steer')` 并返回 `false` 否决 Sender 自身提交、
  `withSendClass` 支持 `forceSend` 克隆 SendButton。
- [chat.jsx](../../../crates/web/spa/src/chat.jsx)：`useChatAttachments`；`sendSession(prompt, delivery,
  images=[])`（attemptKey 用 `imageFingerprint`，create body 带 images，标题兜底 `[图片]`）；
  `dispatchSubmit(..., images=[])`（busy 车道带 images，成功 `attachments.clear()`，失败用
  `describeSendError`）；`send` 守卫 `(!prompt && images.length===0)`；清除上下文与图片互斥；
  `composerKeyDown` busy 分支条件改为 `draftOrImages`。
- [chat/inputAttempt.js](../../../crates/web/spa/src/chat/inputAttempt.js)：重试签名用
  `imageFingerprint(images)`（不把多 MiB base64 塞进 key）；纯文本 POST 省略 `images` 键。
- [reduce/snapshot.js](../../../crates/web/spa/src/reduce/snapshot.js) image marker 增 `url`；
  [transcript.jsx](../../../crates/web/spa/src/transcript.jsx) 渲染 `img.oc-chat-image`；
  [app.css](../../../crates/web/spa/src/app.css) 增 `.oc-chat-attachments` / `.oc-chat-attachment` /
  `.oc-chat-attachment-remove` / `.oc-chat-attachment-error` / `.oc-chat-image` / `.oc-chat-drop-active`，
  触屏 40px 点击高度纳入 `.oc-chat-attach-btn`。
- TUI 零改动，只补回归断言（`paste_local_path_attaches`）。

## 测试映射

| 功能 | 测试 | 文件 |
|------|------|------|
| 允许的 data URI / URL、MIME×魔数、非法 base64、超限、超张数、裸路径、`javascript:`/SVG、空条目 9 例 | 内联单测 | `crates/web/src/api_images.rs` |
| prompt 拒裸路径 / `file://` / 7 张；纯图片轮次落 `ContentBlock::Image`；create 受理首条 prompt+图片；create 被拒不留空会话；真实 server 413 | `prompt_image_validation.rs` 7 例 | `crates/web/tests/prompt_image_validation.rs` |
| 子代理 steer 拒裸路径图片 | `steer_rejects_path_images` | `crates/web/tests/subagent_steer_api.rs` |
| 既有图片受理契约回归 | `web_image_admit.rs` / `web_contract.rs` | `crates/web/tests/` |
| 附件校验 / data URI 识别 / URL 识别 / 错误文案 | `attachments.test.js` | `spa/src/chat/attachments.test.js` |
| `safeImageSrc` / `imageUrlOf` / `imageFingerprint` | `imageSrc.test.js` | `spa/src/ui/imageSrc.test.js` |
| 重试签名指纹、图片载荷变化换 ID、纯文本省略 images 键 | `inputAttempt.test.js` | `spa/src/chat/inputAttempt.test.js` |
| 📎 缩略图条 / 删除 / 错误 / 拖拽 / 粘贴 8 例 | `attachments.dom.test.jsx` | `spa/src/chat/attachments.dom.test.jsx` |
| 创建带图 / 纯图片 / 既有会话 /prompt 带图 / 失败保留 4 例 | `attachmentsFlow.dom.test.jsx` | `spa/src/chat/attachmentsFlow.dom.test.jsx` |
| 快照 image marker `url` | `reducer.test.js` | `spa/src/steps/reducer.test.js` |
| 转录 `img.oc-chat-image` | `transcript.dom.test.jsx` | `spa/src/fleet/detail/transcript.dom.test.jsx` |
| TUI 本地路径粘贴回归（data URI、label 为文件名、composer 为空） | `paste_local_path_attaches` | `crates/tui/src/app_loop_tests/image_paste_tests.rs` |
| 控制面 create 携带多 MiB 图片到节点 journal / relay 以 http 命令转发 / 创建命令帧超过节点客户端默认 16 MiB / relay 返回多 MiB 节点回复 | `session_create_carries_multimegabyte_images_to_the_node_journal` / `session_relay_forwards_multimegabyte_images_as_http_commands` / `session_create_command_frame_exceeds_the_node_client_default` / `session_relay_returns_multimegabyte_node_replies` | `crates/control/tests/e2e/sessions/images.rs` |
| relay 超限（36 MiB+1）在调用节点前拒绝 | `relay_rejects_bad_ids_tails_and_bodies_before_any_node_call` | `crates/control/tests/e2e/sessions_relay.rs` |
| 节点 `read_reply` 接受图片尺寸的回复 | `read_reply_accepts_image_sized_responses` | `crates/worker/src/operations/query/tests.rs` |
| 节点初始输入受理纯图片并到达模型与持久化 | `image_only_initial_input_is_admitted_and_reaches_the_model` | `crates/worker/tests/image_initial_input.rs` |
| 浏览器 e2e：选择器缩略图 / 纯图片 Enter 创建载荷 / 既有会话 prompt+images / 条带清空 | `conversations/attachments.js`（`ui/scope.js` 的 `chat-attachments`） | `scripts/acceptance/conversations/attachments.js` |

## 实测记录

- 验证环境：主工作树含他人并行未提交改动（`crates/session`、`crates/tui`、`crates/core` config 等非本任务
  文件），不具备编译条件；Rust 全量门禁在隔离 worktree（`HEAD` + 本次全部文件，`CARGO_TARGET_DIR` 独立，
  不复用主树 `target`）执行。SPA 单测、构建与 dist 校验在主树执行（SPA 源码无他人在途改动）。发布 bundle
  （`scripts/platform/release/build.sh`）仍要求干净工作树，不在本次验证范围。
- Rust 全量门禁（隔离 worktree）：
  - `cargo build --workspace` → 通过；
  - `cargo clippy --workspace --all-targets -- -D warnings` → 通过（修正 `image_initial_input.rs` 一处
    `clone_on_copy` 后零警告）；
  - `cargo test --workspace` 共跑三轮，前两轮的失败全部是隔离 target 缺环境前置（非代码）：
    ① 默认 fail-fast：镜像未制备，`dag_e2e` 14 例在 `runners_image()` 预检处 panic 后整轮停止；
    ② `--no-fail-fast`，镜像已用 `scripts/prepare-dag-rootfs.sh <target>/debug/dag-rootfs` 制备：
    6934 passed / 228 failed——91 例 dag-runtime/worker 夹具「prepare the native test image」（夹具按祖先目录
    名 `target` 回退查找，隔离目录名不是 `target`）、119 例 control e2e `TooManyOpenFiles`（`ulimit -n` 1024）
    及其 6 例下游 500/503/等待超时、6 例负载时序抖动（见下）、`dag_e2e` 5 例、既有 2 例（见下）；
    ③ `--no-fail-fast` + `DAG_TEST_ROOTFS=<target>/debug/dag-rootfs` + `ulimit -n 4096`：
    572 条结果、**7155 passed / 7 failed / 7 ignored**，失败集中于 4 个二进制 7 例，逐例核验：
    - 时序抖动（单独复跑均通过）：第③轮 2 例——control e2e
      `resource_admission::resource_queue_waits_then_dispatches_in_order_without_duplicate_node_creates`（5ms 间隔
      入队顺序翻转）→ 4/4；control `release_handoff::retiring_server_accepts_late_ingress_connections_until_workers_exit`
      → 5/5。第②轮另有 6 例仅在 load 150–440 下失败、第③轮通过：`tui_startup_exit_timing_e2e` 4 例（首帧
      4.3s > 3s 预算）→ 8/0；agent lib `three_runtime_versions_keep_live_model_calls_and_global_fifo`（10s 等待）
      → 36/0；session `parent_turn_cancel_within_the_grace_window_lets_the_child_finish` → 3/0；
    - `dag_e2e` 3 例 180s 终态等待超时（`dynamic::runc_dynamic_agent_and_binary_read_isolated_copies_and_argv`、
      `binary_pool::binary_pool_versions_rollbacks_and_pins`、`clone3_lifecycle::node_restart_interrupts_the_run_and_resume_reuses_it`）：
      卡点为 dag-runtime runc 清理「waiting for owned container init kernel teardown」（本机 runc 1.1.12、
      嵌套系统容器，`runc delete` 反复 exit 1），两轮失败集合不同（load 400+ 时是 `flow`/`cancel_fail` 超时、
      `binary_pool` 通过）；同一二进制改以 `--test-threads=4` 单跑 → 17 passed / 1 failed（仅剩上述既有 `clone3_agent`，68s），即并行 runc 容器 teardown 争用；dag-runtime、`tests/dag_e2e`、`tests/support` 相对 HEAD 逐字节一致，
      与本改动无代码路径交集；
    - 既有 2 例（2026-12-02 门禁已记录）：`dag_e2e` `clone3_agent::harness_agent_step_runs_the_runners_image_binary_inside_the_sandbox`
      OCI 首挂载断言 `/bin`≠`/`（本机确定性，与 runc 1.4+ 根挂载策略同域）；store
      `brain_v4_tables_do_not_increment_current_schema_version` schema 43≠42（本改动不触及 store）。
  - 本功能相关用例在第③轮全量门禁内全部通过：web lib 64（含 `api_images` 9）、`prompt_image_validation` 7、
    `web_image_admit` 2、`subagent_steer_api` 8、`web_contract` 15、control e2e 271 中 `session_images` 4 与
    `sessions_relay::relay_rejects_bad_ids_tails_and_bodies_before_any_node_call`（36 MiB+1 → 400 且无节点往返）、
    worker `image_initial_input` 1、TUI lib `paste_local_path_attaches` 1。
- `npx vitest run`（SPA 全量）→ 33 files / 342 passed。
- `node --test scripts/acceptance/ui/scope.test.js` → 5 passed（`chat-attachments` 已登记）。
- `scripts/build-spa.sh` → 构建成功；`scripts/check-spa-drift.sh` → `spa dist: no drift`（dist 随本提交入库）。
- 浏览器 e2e `scripts/acceptance/conversations/attachments.js`（Chrome；server/agent 二进制由隔离 worktree
  源码按当时 SPA dist 摘要重建，脚本核对 `--build-info` 一致）：
  - 内置小图 → `result: PASS`（缩略图、纯图片 Enter 创建载荷落 `/api/sessions`、既有会话
    `/prompt` 带 prompt+images、成功后条带清空）；
  - 3 MiB 图（超过旧 2 MiB 帧上限，小于 4 MiB 单图上限）→ `result: PASS`（同三场景）；
  - 机器高负载（load average 400+）下大图首次运行因控制面非 Create 调用 15s 请求超时返回 504，
    同一二进制重跑通过——环境抖动，非功能缺陷。

## 边界（有意不变的部分）

- TUI 本地链路保持现状：纯图片 Enter 不支持（已知边界），只加回归断言；TUI 远程瘦客户端的
  `/prompt` 复用节点侧同一校验，`image/bmp` 与 MIME×魔数不符的 data URI 会被 400 拒绝（与 Web 一致），
  本地 TUI 仍可粘贴 bmp——已知差异，如需对齐再扩白名单。
- `create` 的校验失败不留空会话；若首条 prompt 在建行后因配置/端点等非校验原因失败，会话行保留并
  返回非 2xx（已知边界）。
- 服务端不解码图片像素（无 `image` crate）；URL 图片不抓取，原样转发给模型侧。
- 图片只在会话输入链路受理；`/api/executions` 等其他入口不变。

## Impact Surface

- 用户可感知：Web 会话（创建 / 追加 prompt / 子代理 steer）可附图片，纯图片草稿可发送；转录显示图片。
- 调用方可感知：`POST /api/sessions` 接受 `prompt` / `images`；三条会话路由 body limit 36 MiB（413）；
  非法图片 400 且不留空会话；控制面 relay 超限 400。
- 不影响：TUI 本地链路（仅加回归断言）、`/api/executions` 等其他入口、非会话帧的 2 MiB 上限、
  服务端不抓取 URL 图片、不解码像素。

## Related Docs

- [agents/frontend/web/index.md](../../../agents/frontend/web/index.md)
- [AGENTS.md（原 repo-memory.md）](../../../AGENTS.md)
- [既有相关 changelog](../2026-12-06/web-session-gates-and-queue-parity.md)
