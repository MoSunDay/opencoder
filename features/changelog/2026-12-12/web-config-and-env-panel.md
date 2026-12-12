# Web Agent 会话侧 `/config` 生成参数与 `/env` 命名环境切换面板及 Server 节点中继（TODO 02-1）

一句话：在 Agent 页补齐 `/config` 与 `/env`（别名 `/envs`）命令与侧边抽屉，支持按 `repo / env / global` 作用域查看与编辑 Act/Plan 生成参数、在空闲态一键切换/停用/清除命名环境（运行中触发 TUI 对等 `ENV_BUSY_FLASH` 门禁，只读账号禁用编辑），并补齐 Server 模式 `/api/config` 与 `/api/config/envs` 节点中继与权限回归测试。

## 行为与实现

- **后端中继与 Env 查询**：
  - `crates/web/src/api_ops.rs` & `crates/web/src/lib.rs`：新增 `GET /api/config/envs`（`get_config_envs`），返回可用命名环境名及当前生效来源（`repo` / `global` / `none`），不外泄文件系统路径或凭证。
  - `crates/worker/src/operations/maintenance.rs` & `crates/control/src/admission.rs`：新增 `"config_envs"` 与 `"configure_scoped"` 维护动作，将 `?scope=repo|global|env` 透传至节点原生 `PATCH /api/config`。
  - `crates/control/src/api/compat/mod.rs` & `sessions.rs`：注册 `GET/PATCH /api/config` 与 `GET /api/config/envs` 节点中继路由，在发往节点前完成 `scope` 合法性预检（非法 scope 直接 400），并继续由 `role_gate` 强制 Admin 权限边界（Viewer/Editor 403）。
- **前端命令与面板**：
  - `crates/web/spa/src/commandMenu.js` & `chat/sessionGates.js`：注册 `/config`、`/env`、`/envs`；新增 `ENV_BUSY_FLASH` 与 `envSwitchGate(busy)`。
  - `crates/web/spa/src/chat/configEnvModel.js`：纯函数提取与校验 Act/Plan `reasoning_effort`、`interleaved_thinking`、`max_tokens`、`context_limit`、`cache_salt`，确保生成参数补丁不含 `project.env`、Env 切换补丁恒走 `scope=repo`。
  - `crates/web/spa/src/chat/configEnvDrawer.jsx`：纯函数 `ConfigEnvDrawer`（`/config` 与 `/env` 双页签），覆盖运行态门禁、只读用户（`useCanEdit()`）禁用编辑、失败展示真实错误与重试入口。
  - `crates/web/spa/src/chat/useSessionCommands.js`、`ChatDialogs.jsx`、`chat.jsx`：完成菜单点击与直接回车命令接线；重建 `crates/web/spa/dist/` 并通过零漂移校验。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| `/config` 与 `/env` 命令目录注册 | `carries the fixed slash entries with their kinds` | `crates/web/spa/src/commandMenu.test.js` |
| 生成参数提取/校验与 Env `scope=repo` 契约 | `extracts Act/Plan form defaults and shared hints without mutating config`、`builds valid Act/Plan patches without project.env and rejects invalid numbers`、`always binds Env mutations to scope=repo and formats node/scope query paths` | `crates/web/spa/src/chat/configEnvModel.test.js` |
| 空闲保存、`scope` 透传、运行中 `/env` 拒绝、只读禁用与错误重试 | `loads node config and saves Act/Plan generation params under the chosen scope without project.env`、`switches named Env via scope=repo when idle and blocks Env switching when busy`、`disables editing controls for read-only viewer role and shows real load errors with retry`、`refuses /env while a run is busy with ENV_BUSY_FLASH, while still allowing /config` | `crates/web/spa/src/chat/configEnvDrawer.dom.test.jsx` |
| 节点 `GET /api/config/envs` 与 `PATCH /api/config?scope=repo` | `cargo test -p opencoder-web --test web_api_config_scope` | `crates/web/tests/web_api_config_scope.rs` |
| Server 节点中继 `scope` 预检、无节点 503 与 RBAC 403 | `cargo test -p opencoder-control --test node_config_relay` | `crates/control/tests/node_config_relay.rs` |
| 定向 Vitest 回归 | `npx vitest run src/commandMenu.test.js src/chat/configEnvModel.test.js src/chat/configEnvDrawer.dom.test.jsx src/chat/sessionGates.test.js src/chat/agentPick.dom.test.jsx` → 5 files / 55 passed / 0 failed | `crates/web/spa/src/` |
| Rust Clippy | `cargo clippy -p opencoder-web -p opencoder-worker -p opencoder-control --all-targets -- -D warnings` → 零告警 | Rust workspace |
| SPA dist 防漂移 | `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift` | 环境 |
