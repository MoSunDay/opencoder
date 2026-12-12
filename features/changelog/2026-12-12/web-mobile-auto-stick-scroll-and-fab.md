# 智能滚动锁定与「回到底部 / 新消息」悬浮按钮（FAB）

- **TODO**: `05-2` (`pt-01M9N4XN72QPBFK908KNP1VS59`)
- **变更范围**:
  - `crates/web/spa/src/chat/useAutoStickScroll.js`: 新增纯函数滚动跟随模块（126 行），距底 >96px 时解除自动滚底锁定（流式输出绝不抢手指滚动），并在锁定解除期间有新 `pendingSay` 或新 Turn/Step 抵达时标记 `hasUnreadBelow`；手动滑回底部或点击 FAB 平滑滚底并恢复跟随，切换会话自动复位状态。
  - `crates/web/spa/src/chat/transcriptStage.jsx`、`crates/web/spa/src/transcript/transcriptMobile.css`、`crates/web/spa/src/chat.jsx`: 抽离转录滚动舞台容器（并将 `autoScroll={autoStick.locked}` 传给 `TranscriptView`），在舞台右下角渲染「↓ 回到底部 / 新消息（带脉动未读点）」悬浮 FAB，自动避让输入框、软键盘与 `QueuePanel`，并为末行预留底部留白防遮挡复制按钮（`chat.jsx` 同步精简至 771 行）。
  - `crates/web/spa/dist/static/app.{js,css}`: 重新构建 SPA 产物并通过防漂移校验。
- **定向验证**:
  - `npx vitest run src/chat/useAutoStickScroll.test.jsx src/chat/chatMobile.dom.test.jsx src/transcript/transcriptMobile.dom.test.jsx src/ui/useVisualViewport.test.js` → 4 files / 25 passed / 0 failed
  - `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift`
