# Web 一级分类路径路由（/project、/agent、/ontology、/admin）、/agent#chat 参数路由与 opencoder-cli 同步

## 变更摘要
- **后端 SPA 路由与鉴权/RBAC 统一单一事实源 (`crates/core/src/identity/permissions.rs`, `crates/web/src/html.rs`, `crates/web/src/auth_mw.rs`, `crates/web/src/lib.rs`, `crates/control/src/routes.rs`)**：
  - 定义 `SPA_CATEGORY_PATHS = &["/project", "/agent", "/ontology", "/admin"]` 与 `is_spa_shell_path(path)`。
  - `html::attach_routes` 统一挂载 `/` 与四个一级分类路径（返回内嵌 SPA HTML），并为尾斜杠路径（`/project/`、`/agent/`、`/ontology/`、`/admin/`）提供 `307 Temporary Redirect` 去除尾斜杠（保留 `?query` 且浏览器自动保留 `#hash`，确保 `./static/*` 相对资源始终正确解析）。
  - `auth_mw::exempt` 与 `permissions::allowed`（非 Admin 仅放行 GET/HEAD）同步纳入这四个 SPA 壳路径，API RBAC 保持不变。
- **`opencoder-cli` (`crates/ctl/src/ctx.rs`, `crates/ctl/src/lib.rs`)**：
  - `clean_url` 复用 `SPA_CATEGORY_PATHS`，自动剥离用户从浏览器地址栏复制的 `#fragment`、`?query` 与末尾分类路由（如 `http://192.168.31.159:8091/project#project=pg-...`、`http://192.168.31.159:8091/agent#chat?node=node04`、`.../ontology#entities`、`.../admin`），同时保留反向代理子路径前缀（如 `/console`）。
- **前端分类路径 + 二级 `#` 路由与 `/agent#chat` 参数路由 (`crates/web/spa/src/shell/router.js`, `chat/chatDeepLink.js`, `chat/nodeMemory.js`, `urlCredential.js`, `fleet/navigation/*`, `main.jsx`, `store.js`, `chat.jsx`, `manifest.webmanifest`)**：
  - 新增纯函数模块 `shell/router.js`（150 行，无 class），完整映射 4 个一级分类路径与全部 17 个页面二级 `#` 路由（含 `/agent#chat`、`/agent#dag`、`/project#tags`、`/ontology#entities`、`/admin#users` 等），点击导航同步写入浏览器地址栏并响应直达/刷新/前进后退。
  - `chat/chatDeepLink.js` 升级为规范路由 `/agent#chat`（支持 `/agent#chat?node=<id|name>&mode=operator|agent&new=1&session=<id>` 与 `/agent#chat&...`，同时向后兼容 `/?page=chat&...`），`nodeMemory.js` 支持按节点名称（如 `node04`）或 ID 绑定，`urlCredential.js` 支持在 `#chat?token=...&node=...` 场景安全擦除 token。
  - `manifest.webmanifest` 的 `start_url` 与 `scripts/acceptance/conversations/mobile.js` 同步切换至 `/agent#chat`。

## 测试覆盖

| 功能 | 测试名 / 套件 | 文件 |
|------|---------------|------|
| SPA 分类路径 RBAC 白名单（GET/HEAD 放行、写拒） | `spa_category_paths_allow_get_head_only_for_non_admins` | `crates/core/src/identity/permissions.rs` |
| 鉴权豁免与 Web 路由 + 尾斜杠重定向 | `exempt_paths_cover_shell_and_time`、`web_enabled_serves_html_route` | `crates/web/src/{auth_mw.rs,lib.rs}` |
| `opencoder-cli` 浏览器路由 URL 规范化 | `copied_web_router_and_hash_urls_normalize_to_api_base` | `crates/ctl/src/ctx.rs` |
| 前端路径/`#` 路由与 `/agent#chat` 参数解析/URL 同步 | `router.test.js`、`router.dom.test.jsx`、`promoteTodoSheet.dom.test.jsx` | `crates/web/spa/src/{shell/router.test.js,shell/router.dom.test.jsx,chat/promoteTodoSheet.dom.test.jsx}` |
| 既有导航/深链/沉浸壳/主题变量零回归 | `shell/*`、`nav*`、`appNavigation`、`appProjectLinks`、`fleet/navigation/*`、`project/navigation/*`、`urlCredential`、`theme` | `crates/web/spa/src/` |

- 前端定向回归：23 files / 216 passed / 0 failed；`scripts/check-spa-drift.sh` → `spa dist: no drift`。
- Rust Clippy：`cargo clippy -p opencoder-core -p opencoder-web -p opencoder-control -p opencoder-cli --all-targets -- -D warnings` → 零警告。
- Rust 定向测试：`opencoder-core`（5 passed）+ `opencoder-web --lib`（55 passed）+ `opencoder-cli --lib ctx`（6 passed）→ 66 passed / 0 failed。
