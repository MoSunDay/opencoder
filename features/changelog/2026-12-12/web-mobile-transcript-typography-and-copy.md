# 移动端转录排版优化：代码块横向滚动/一键复制、消息复制与 Step 阶梯触屏折叠

- **TODO**: `05-1` (`pt-01M9N4XN5QNT2VC628KG6SVJQE`)
- **变更范围**:
  - `crates/web/spa/src/ui/clipboard.js`、`crates/web/spa/src/ui/copyButton.jsx`: 新增局域网 HTTP 兼容的纯函数剪贴板复制工具（`navigator.clipboard` 优先 + 隐藏 textarea `execCommand("copy")` 降级）与带「已复制」即时反馈的轻量复制按钮。
  - `crates/web/spa/src/project/markdown.jsx`: 保留 DOMPurify 唯一清洗边界不变，挂载后为代码块注入语言标签 + 「复制」头部条（`.oc-md-code-block` + 横向内部滚动），并将 Markdown 表格包裹在 `.oc-md-table-wrap` 内防撑破窄屏。
  - `crates/web/spa/src/transcript/text.jsx`、`crates/web/spa/src/stepsBlock.jsx`、`crates/web/spa/src/transcript.jsx`、`crates/web/spa/src/transcript/transcriptMobile.css`: 为定稿 Assistant Say 气泡补充一键「复制消息」按钮；加固工具输入/输出与气泡容器 `max-width: 100%; overflow-wrap: anywhere`；移动端气泡改为紧凑垂直头部排布腾出 ≥88% 屏宽，并将 Step 阶梯头与 `⤒ 收起` 触屏热区放大至 ≥40px（顺带修复 `stepsBlock.jsx` 独立步骤回退分支 `turn.say` 引用）。
  - `crates/web/spa/dist/static/app.{js,css}`: 重新构建 SPA 产物并通过防漂移校验。
- **定向验证**:
  - `npx vitest run src/ui/clipboard.test.js src/transcript/transcriptMobile.dom.test.jsx src/project/markdown.dom.test.jsx src/stepsBlock.dom.test.jsx src/fleet/detail/transcript.dom.test.jsx src/subagentFold.dom.test.jsx` → 6 files / 58 passed / 0 failed
  - `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift`
