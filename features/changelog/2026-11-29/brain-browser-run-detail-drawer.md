# Brain 浏览器验收跟随运行详情抽屉改版

## 范围与原因

`brain-e2e` 的 `browser` 阶段（`crates/worker/tests/brain_browser.rs` → `scripts/acceptance/brain/runtime.js`）自运行历史 / 运行详情抽屉改版（2026-10-19：tab `工作台` 改名 `运行历史`，轮次由折叠面板改为「执行记录」tab 内的轮次按钮，子执行内嵌同一抽屉并以「返回运行详情」返回）起未同步：首个 `waitFor` 即 30 s 超时，后续的 `计划运行详情` 具名 dialog、`能力执行明细` dialog、`返回轮次列表` 与以执行 ID 为名的按钮也都已不存在。本机以 CI 驱动复现旧脚本超时，更新后通过。

## 实现

- `runtime.js`：入口等待 tab `运行历史`；详情抽屉改按 `.brain-details-drawer` 内的 `dialog` 定位；新增 `openRound`（切到「执行记录」tab、按 `^第 N 轮 ·` 选中轮次按钮，`aria-pressed` 已为 true 时不重复点击）与 `openExecution`（在含执行 ID 的表格行点「查看执行详情」，等待 `.execution-view-full` 与子结果文本，再「返回运行详情」并等待 tab 回到可见）。
- 已完成运行的人工输入框只在非终态且点开「补充信息」后渲染，原「输入框禁用」断言改为「输入框不存在」（同样表达只读）；返回后新增断言所选轮次保持 `aria-pressed=true`。
- `/api/executions/{id}` 请求断言、窄屏抽屉几何断言、截图与 `PASS` 回执不变；不改 SPA。

## 测试覆盖

| 功能 | 测试或入口 | 文件 |
| --- | --- | --- |
| 工作台入口 tab、计划库、画布编辑、提交与发布 | `schema_seven_canvas_parallel_return_and_execution_detail` | `crates/worker/tests/brain_browser.rs`、`scripts/acceptance/brain/runtime.js` |
| 运行详情抽屉：只读、窄屏几何、轮次选择、按执行 ID 打开子执行并返回后轮次保持 | 同上（`openRound` / `openExecution`） | `scripts/acceptance/brain/runtime.js` |
| 失败证据保留 | `failure.test.js` | `scripts/acceptance/brain/failure.test.js` |

## 验证

- `CHROME_PATH=/opt/google/chrome/chrome python3 scripts/ci/brain.py --output /tmp/brain-e2e browser`：1 passed（34 s），产出 `canvas.png`、`conversation-narrow.png`、`completed.png` 等 7 张截图，`PASS` 回执 `activations 4 / operations 6`。
- 同一驱动下 `project` 54、`milestone` 20、`scheduler` 12、`restart` 2 均通过（`project` 另以 2 vCPU / 剥离环境模拟 3 次通过）；`node --test scripts/acceptance/brain/failure.test.js` 2 通过。
- `npm run build` 通过；未运行全站 UI 验收与全量测试。
