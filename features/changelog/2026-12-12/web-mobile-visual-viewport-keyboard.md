# 移动端 VisualViewport 软键盘联动与动态高度布局

- **TODO**: `03-2` (`pt-01M9N4XMSQC33M89GTKREW520G`)
- **变更范围**:
  - `crates/web/spa/index.html`、`crates/web/spa/dist/index.html`: viewport meta 补齐 `viewport-fit=cover, interactive-widget=resizes-content`，适配 iOS 安全区与 Android Chrome 软键盘视口收缩。
  - `crates/web/spa/src/ui/useVisualViewport.js`: 新增纯函数 Hook 与键盘联动工具（`computeViewportMetrics`、`isNearBottom`、`shouldDismissKeyboardOnSwipe`、`useVisualViewport`、`useTranscriptKeyboardLink`），通过 `window.visualViewport` 的 `resize`/`scroll` + rAF 节流向根节点写入 `--oc-vvh`、`--oc-vv-offset-top` 与 `html.oc-keyboard-open`，无 `visualViewport` 时自动降级回 `100dvh`；支持键盘弹起且原本位于底部附近时平滑滚底，以及点击转录空白区或向下轻扫自动收起软键盘。
  - `crates/web/spa/src/app.css`、`crates/web/spa/src/chat/chatMobileChrome.css`、`crates/web/spa/src/main.jsx`、`crates/web/spa/src/chat.jsx`: 移动端 `.fleet-root` 绑定 `var(--oc-vvh, 100dvh)`，沉浸式模式联动 `--oc-vv-offset-top`，键盘打开时抑制多余的 `env(safe-area-inset-bottom)` 底部留白。
  - `crates/web/spa/dist/static/app.{js,css}`: 重新构建 SPA 产物并通过防漂移校验。
- **定向验证**:
  - `npx vitest run src/ui/useVisualViewport.test.js src/chat/chatMobile.dom.test.jsx src/shell/immersiveChat.dom.test.jsx` → 3 files / 21 passed / 0 failed
  - `cargo test -p opencoder-web --lib html` → 7 passed / 0 failed
  - `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift`
