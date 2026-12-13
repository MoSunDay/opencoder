# 2026-12-13 · `/agent#chat` 收敛 Operator 单链路、极简顶栏与全屏聚焦模式（`?fullscreen=1`）

## 变更摘要
- **固定 Operator 链路，移除模式切换与右侧配置区**：
  - `/agent#chat` 固定走 Operator 创建链路，移除 `Operator 模式 | Agent 模式` 切换控件；
  - 将「执行节点」选择器移至原模式切换位置（顶栏左上角，紧邻 `act | plan`），左侧栏收敛为纯粹的历史会话列表；
  - 移除顶栏右侧全部非 TUI 配置按钮（模型 / 子任务 / 审阅 / 转 TODO / 启动配置），统一通过 `/` 命令与底部 TUI 状态栏操作。
- **新增全屏聚焦按钮与 URL 参数同步（`fullscreen=1`）**：
  - `crates/web/spa/src/chat/chatDeepLink.js` 新增 `fullscreen=1`（兼容 `focus=1` / `full=1`）参数解析与 `withChatFullscreen` 纯函数 URL 同步。
  - 桌面端开启全屏聚焦时自动隐藏平台顶栏（`.fleet-header`）、平台左侧导航（`.fleet-sidebar`）与会话侧栏（`.oc-chat-sidebar`），保留顶栏左上角节点/模式切换与右上角「退出全屏」。
  - 移动端开启全屏聚焦时隐藏左侧「会话」抽屉按钮，仅保留精简节点状态胶囊与退出全屏按钮，支持直接通过 `/agent#chat?node=node04&fullscreen=1` 进入聚焦交互态。

## 验证结果
- Vitest 前端回归：47 文件 / 344 passed / 0 failed
- SPA 构建与漂移检查：`spa dist: no drift`
- Rust 单元测试：`opencoder-web` 55 passed，`opencoder-cli` 6 passed
