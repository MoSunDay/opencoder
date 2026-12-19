# feat(core,session,web): harness 原生支持 `view_image` 并向主 Agent 开放

## 背景

`ViewImageTool` 此前虽已在 `session::tools::registry()` 注册，但未加入内置主 Agent（`act` / `plan` / `command`）的工具白名单、系统提示词与 `plan` 只读门禁；同时读取文件时未严格校验光栅魔数（遇到 SVG/纯文本会伪装为 `image/png` 污染后续 LLM 请求），Web SPA 也不展示工具返回的图片。

## 变更

- **主 Agent 原生接入**（`crates/core/src/agent/mod.rs`、`crates/session/src/bash_guard.rs`）：
  - 将 `view_image` 加入主 Agent（`act`、`plan`、`command`）的 `ToolFilter::Allow`，保持子代理（`explore` / `build` / `sidecar`）与纯 JSON 调度器（`workflow`）原有窄工具集不变。
  - 在 `BASE_PROMPT` 与 `tool_preamble()`（Unix / Windows）中补充 `view_image` 工具说明，保持 `BUILD_DELEGATION_CLAUSE` 剥离契约不变。
  - 在 `bash_guard::PLAN_ADMITTED` 中放行只读工具 `view_image`。
- **Harness 原生安全与元信息加固**（`crates/session/src/tools/image_data.rs`、`crates/session/src/tools/view_image.rs`、`crates/session/src/runner/execute.rs`）：
  - 新增纯函数 `detect_raster_mime`、`looks_like_svg`、`encode_raster_data_uri`、`parse_image_dimensions`：严格校验 PNG/JPEG/GIF/WebP 魔数（与 `opencoder_core::image_input` 和 SPA `safeImageSrc` 对齐）；拒绝 SVG 并给出先光栅化提示；拒绝纯文本/BMP 等非支持格式且绝不附加 `images`，避免污染会话转录；成功输出携带 MIME 与宽高元信息。
  - 将 `view_image` 纳入 `leaf_tool_timeout` 本地文件工具快速超时组（`BASH_TIMEOUT_SECS`）；收紧工具 Schema，单测锁定其 Token 增量 ≤120。
- **Web SPA 工具图片展示对齐**（`crates/web/spa/src/ui/imageSrc.js`、`reduce.js`、`reduce/snapshot.js`、`stepsBlock.jsx`）：
  - 新增 `safeImagesOf` 过滤工具返回图片；实时 SSE `tool_end` 与历史回放 `tool_result` 均保留安全图片列表，展开 `ToolContent` 时渲染 `img.oc-chat-image` 并复用 `ImageLightbox` 预览；重建 `crates/web/spa/dist` 并通过零漂移校验。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 主 Agent 白名单与提示词守卫 | `view_image_is_primary_agents_only` | `crates/core/src/agent/tests/mod.rs` |
| 主 Agent Schema 暴露与 Token 预算 | `view_image_schema_advertised_for_primary_agents_and_within_token_budget` | `crates/session/src/tools/mod.rs` |
| 严格光栅魔数与宽高解析 | `detect_raster_mime_accepts_four_vision_formats_and_rejects_others`、`encode_raster_data_uri_distinguishes_svg_from_generic_unsupported`、`parse_image_dimensions_reads_png_gif_jpeg_webp_and_handles_short_headers` | `crates/session/src/tools/image_data.rs` |
| `view_image` SVG/非图片拒绝与元信息 | `whitespace_only_path_returns_error_output`、`rejects_svg_with_rasterize_hint_and_no_images`、`rejects_non_image_and_bmp_files_without_attaching_images`、`reports_dimensions_and_mime_for_png_with_ihdr_size` | `crates/session/src/tools/view_image.rs` |
| 本地工具超时路由与 Plan 门禁 | `leaf_tool_timeout_routes_read_edit_search_to_bash_budget`、`admitted_set_matches_plan_agent_tool_filter` | `crates/session/src/runner/execute_timeout_tests.rs`、`crates/session/src/bash_guard.rs` |
| 端到端契约（`act`/`plan`/SVG 不污染） | `tool_returned_image_reaches_request_body`、`plan_agent_advertises_and_executes_view_image`、`view_image_svg_rejection_does_not_poison_next_request` | `crates/session/tests/tool_image_contract.rs` |
| Web 内置 Agent 工具清单视图 | `builtins_show_real_definitions_and_resource_writes_are_forbidden` | `crates/web/tests/agent_resources/isolation.rs` |
| Web SPA 工具图片归约/回放/预览 | `viewImageTool.dom.test.jsx`（4 用例） | `crates/web/spa/src/viewImageTool.dom.test.jsx` |

- 定向回归：
  - `cargo test -p opencoder-core --lib agent::tests` → 25 passed / 0 failed
  - `cargo test -p opencoder-core --lib image_input` → 10 passed / 0 failed
  - `cargo test -p opencoder-session --lib tools::image_data` → 11 passed / 0 failed
  - `cargo test -p opencoder-session --lib tools::view_image` → 9 passed / 0 failed
  - `cargo test -p opencoder-session --lib tools::tests` → 13 passed / 0 failed
  - `cargo test -p opencoder-session --lib bash_guard::tests` → 21 passed / 0 failed
  - `cargo test -p opencoder-session --lib runner::execute` → 20 passed / 0 failed
  - `cargo test -p opencoder-session --lib compaction::image_tests` → 6 passed / 0 failed
  - `cargo test -p opencoder-session --test tool_image_contract` → 3 passed / 0 failed
  - `cargo test -p opencoder-session --test image_request` → 2 passed / 0 failed
  - `cargo test -p opencoder-session --test resume_image_survival` → 2 passed / 0 failed
  - `cargo test -p opencoder-llm --test lower_messages --test tool_pairing_wire --test responses` → 39 passed / 0 failed (16 + 7 + 16)
  - `cargo test -p opencoder-web --test agent_resources builtins_show_real_definitions_and_resource_writes_are_forbidden` → 1 passed / 0 failed
  - `cargo test -p opencoder-tui --lib image_render` → 18 passed / 0 failed
  - `cargo test -p opencoder-local --lib display::tests` → 11 passed / 0 failed
  - `cargo test -p opencoder-worker --lib operations::query::tests` → 20 passed / 0 failed
  - `cd crates/web/spa && npx vitest run src/viewImageTool.dom.test.jsx src/ui/imageSrc.test.js src/steps/reducer.test.js src/reduce.parity.test.js src/chat.dom.test.jsx src/chat/attachmentsFlow.dom.test.jsx` → 6 files, 66 passed / 0 failed
  - `bash scripts/check-spa-drift.sh` → `spa dist: no drift`
- Clippy：`cargo clippy -p opencoder -p opencoder-core -p opencoder-session -p opencoder-llm -p opencoder-web -p opencoder-tui -p opencoder-local -p opencoder-worker -p opencoder-control --all-targets -- -D warnings` → 零警告
- 实机端到端验证（`target/debug/opencoder`，`glm-5.2/glm-5.4`）：
  - `act` 主 Agent 绘制矢量图 → 渲染 PNG → 两次调用 `view_image` 视觉自检并迭代修正通过；
  - `plan` 模式并行调用 `view_image` 与 `explore` 子代理通过；
  - 传入 SVG 时触发清晰报错且不污染会话，同会话内继续 `view_image` PNG 恢复成功；
  - 恢复含 `view_image` 历史图片的会话继续追问通过；
  - `command` 模式在不显式提及工具名的自然提示下自主选择并调用 `view_image` 通过。
- 测试范围：本次修改及其直接影响的链路；未运行全量测试。
