# Web Mobile SSE 前后台自动重连、状态补齐与任务待确认提醒（05-3）

## 背景
手机端提交需求后锁屏、切后台或进入电梯/地铁弱网环境再切回时，原有的 SSE 连接可能半开或已错过服务端终态事件，导致对话卡在「等待首个事件…」、状态未收敛或阻塞中的 `QuestionModal` 提问延迟弹出。

## 变更摘要
- **SSE 主动唤醒恢复 (`crates/web/spa/src/sse.js`)**：
  - `openStream()` 新增 `resume(overrideAfter)` 与 `isStopped()`，切前台或恢复网络时可立即取消退避等待、作废旧半开连接并携带最新游标重连，且通过 `connectGen` + `myCtrl.signal.aborted` 防止并发重复连接。
  - `onResync` 支持返回 `{ floor, done: true }` 直接收敛停流，同时完全兼容原有的数字游标返回值。
- **前后台/断网状态探活与收敛 (`crates/web/spa/src/chat/useTranscriptStream.js`)**：
  - 新增纯函数 `isSessionRunning(detail)`，统一判断 `draining` / `initializing` / `running`。
  - 监听 `document.visibilitychange`（切回 `visible`）、`window.online` 与 `window.offline`：存在运行中或中断的会话时立即并发探活 `GET /api/sessions/:id` 与 `/seq`；
    - 远端仍在运行：拉取 `subagentTasksOf` 通过 `resyncState` 对齐最新快照并立即 `resume(head)`（若原流已失败关闭则保活现有状态重开 SSE）；
    - 远端已结束：立即中止旧流、执行 `reloadAfterDone(sid)`（拉取最终快照与子代理记录）、收敛 `connecting=false`/`busy=false`/`status='done'`，避免卡死；
    - 探活失败或离线：展示 `offline` 连接态并支持点击重试或随 `online` 自动恢复。
- **阻塞提问秒级同步与任务提醒 (`questionModal.jsx`, `chat/useRunAttention.js`, `chat/chatTopControls.jsx`)**：
  - `QuestionModal` 监听 `visibilitychange`/`online` 及 `refreshSignal`，切回前台秒级轮询 `/questions`，并通过 `onQuestionChange` 上报待确认状态。
  - 新增纯函数 Hook `useRunAttention`：待确认提问或后台运行结束时更新 `document.title`（`【待确认】` / `【已完成】`），且仅在用户显式授权后发送 Web Notification（移动端快捷设置 Sheet 内提供「开启通知 / 已开启」显式开关）。
- **轻量连接态提示条 (`chat/transcriptStage.jsx`, `transcript/transcriptMobile.css`)**：
  - 在转录区域顶边缘新增非侵入 `StreamLinkBar`（`重连中…` / `已同步最新进度` / `网络已断开，点击重试`），正常流态下不占位。

## 验证
- 新增/扩展单测：`sse.resume.test.js`（7 passed）、`chat/useTranscriptStream.resume.test.jsx`（6 passed），联合 SSE/Stream/QuestionModal/SubagentRestore/ImmersiveChat 回归全部通过（11 files / 57 tests passed）。
- 重新构建 SPA 并通过 `scripts/check-spa-drift.sh` 零漂移校验。
