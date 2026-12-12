# Web TUI 对齐与移动端全量回归验证、主题变量收敛及规范审计（06-2）

## 变更摘要
- **主题 CSS 变量闭环收敛（修复 `src/theme.test.js` 零悬空校验）**：
  - `crates/web/spa/src/chat/chatStatus.css`：`--oc-accent` → `--oc-primary`。
  - `crates/web/spa/src/chat/planReviewDrawer.jsx`、`crates/web/spa/src/transcript/transcriptMobile.css`：`--oc-bg-subtle` → `--oc-fill-subtle`。
  - `crates/web/spa/src/chat/chatTopControls.jsx`、`crates/web/spa/src/transcript/transcriptMobile.css`：`--oc-text-muted` → `--oc-text-secondary`。
  - `crates/web/spa/src/app.css`：在 `:root` 显式声明动态 VisualViewport 变量默认值 `--oc-vvh: 100dvh` 与 `--oc-vv-offset-top: 0px`，并通过 `npm run build` + `scripts/check-spa-drift.sh` 保持零漂移。

## 回归测试与静态检查汇总
- **前端 Vitest**：
  - 受影响全量模块（`theme.test.js`、`chat/*`、`shell/*`、`transcript/*`、`ui/*`、`project/*`、`sse*`、`questionModal`、`queuePanel`、`subagent*`、`stepsBlock`、`commandMenu`、`sidebar`、`chat`、`app`、`appNavigation`）：**106 files / 742 tests 全部通过（0 failed）**。
  - 全仓 `npx vitest run`：253 / 254 文件通过（唯一失败项为基线既有未改动模块 `dag/editor/editor.dom.test.jsx` 中新增内存估算输入框导致 `getByRole('textbox')` 命中多个元素）。
- **Rust Clippy**：
  - `cargo clippy -p opencoder-web -p opencoder-control -p opencoder-worker --all-targets -- -D warnings`：**0 warnings / 0 errors**。
- **Rust 定向单测与集成测试**：
  - `cargo test -p opencoder-web --lib`：**55 passed / 0 failed**。
  - `cargo test -p opencoder-web` 19 个 TUI 对齐集成测试套件（`web_api_workspace`、`web_api_config_scope`、`web_api_ops`、`web_inputs`、`web_questions`、`web_steer_now`、`web_steer_turn_cancel`、`web_image_admit`、`prompt_image_validation`、`subagent_list_api`、`subagent_steer_api`、`subagent_cancel_api`、`sse_bounded_replay`、`sse_overlap_dedup`、`sse_presubscribe_gap`、`running_mode_gate`、`session_model_metadata`、`model_switch_running_queue`、`clear_sessions_api`）：**19 suites / 96 passed / 0 failed**。
  - `cargo test -p opencoder-control --lib`：**198 passed / 0 failed**；`--test e2e sessions_relay`：**12 passed / 0 failed**。
  - `cargo test -p opencoder-worker --lib`：**174 passed**（2 项既有 `dag-rootfs` 过期容器镜像测试与本次变更无关）。
- **代码规范全量审计（`c0c69df83..HEAD`）**：
  - 85 个新增代码文件：最大 383 行（全部 ≤400 行）；
  - 58 个修改代码文件：最大 779 行（全部 ≤800 行）；
  - 零面向对象 `class` 定义，零硬编码敏感信息/凭证。
