# 移动端相册/拍照客户端自适应压缩与缩略图大图预览

- **TODO**: `04-3` (`pt-01M9N4XN165E7XSMN6E0YZ5KB7`)
- **变更范围**:
  - `crates/web/spa/src/chat/imageCompress.js`: 新增纯函数图像自适应压缩模块（178 行），对 >3.2 MiB 或最长边 >2560px 的非 GIF 栅格图片使用 `createImageBitmap` + Canvas 等比缩放并阶梯降低质量（WebP/JPEG 降级回退）压缩至 ≤3.5 MiB；小图与动图 GIF 保持零损直通，生成可读提示（「已自动压缩 X MiB → Y MiB」），不可压缩超限图片给出清晰中文拒绝提示。
  - `crates/web/spa/src/chat/attachments.js`、`crates/web/spa/src/chat/useChatAttachments.js`: 接入先严审 MIME/空文件、再自适应压缩、最后严格复验 ≤4 MiB 的全链路，新增 `processing` 与 `hint` 状态反馈。
  - `crates/web/spa/src/ui/imageLightbox.jsx`、`crates/web/spa/src/chat/conversationInput.jsx`、`crates/web/spa/src/chat/chatComposerArea.jsx`、`crates/web/spa/src/subagentView.jsx`、`crates/web/spa/src/transcript.jsx`、`crates/web/spa/src/chat/chatMobileChrome.css`: 新增全屏图片预览浮层（支持双指捏合缩放、按钮缩放/双击重置、安全区留白与一键/Esc/蒙层关闭），同时支持待发送缩略图与转录内 `img.oc-chat-image` 点击查看大图。
  - `crates/web/spa/dist/static/app.{js,css}`: 重新构建 SPA 产物并通过防漂移校验。
- **定向验证**:
  - `npx vitest run src/chat/imageCompress.test.js src/chat/attachments.test.js src/chat/attachments.dom.test.jsx src/chat/attachmentsFlow.dom.test.jsx src/chat/subtasksDrawer.dom.test.jsx` → 5 files / 31 passed / 0 failed
  - `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift`
