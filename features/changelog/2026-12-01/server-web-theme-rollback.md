# Web 控制台回滚主题改动：恢复深色主题之前的原版外观

一句话：完整撤销服务端 Web 控制台的三次主题改动——2026-11-28「切换深色主题」（`7a040c033`）、
2026-11-29「浅色 / 深色可切换」（`a5ce639ef`）与「主题收尾」（`5acdbc6d0`），SPA 回到主题改动之前的
单套浅色 antd 主题配置（`theme.js`）+ 原始 `app.css`；不含 `--oc-*` 设计 token 体系、不含头部主题切换
按钮与 `index.html` 首帧预绘脚本。只回滚样式，转录 / 会话等渲染逻辑不在回滚范围。

## 行为与实现

- `git revert` 三个提交并逐文件核对：`theme.js`、`app.css`、`main.jsx`、`index.html`、`chat.jsx`（仅
  `boxShadow` 由 token 换回原字面量）、`ui/mono.js`、`ui/files/editor.jsx`、`project/tags/tab.jsx`、
  `brain/workbench/milestone/canvas.jsx`、`ontology/.../TextPreview.tsx` 及各页面局部样式
  （`brain/workbench/`、`dag/run/`、`project/`、`todo/review/`、`ontology/`、`ui/files/`、
  `ui/runContent/`）全部回到 `7a040c033^` 的内容；删除主题时代新增的 `styles/tokens.css`、
  `styles/shell.css`、`styles/canvas.css`、`shell/themeMode.js`、`shell/themeToggle.jsx` 及其测试
  （`themeMode.dom.test.jsx`、`themeToggle.dom.test.jsx`、`themeModes.test.js`、
  `TextPreview.test.tsx`、`content.test.js`）。
- 唯一保留的非回滚项：`brain/workbench/history/style.css` 的 `.brain-history-id` 引用的是从未定义的
  `--oc-font-mono`（主题改动之前就存在的悬空引用，`theme.test.js` 的 dangling 守护当时即为红），
  保留 `7a040c033` 对它的修正 `var(--oc-mono, monospace)`，不重新引入旧缺陷。
- 不在回滚范围（与 HEAD 逐字节一致）：`reduce.js` / `reduce/`、`steps/`、`stepsBlock.jsx`、
  `subagentBlock.jsx`、`transcript.jsx` / `transcript/`、`conversations/transcript.js`、`ui/scope.js`
  等转录渲染对齐 TUI 的逻辑，以及 Rust 侧 session / tui / store。
- `dist/` 由回滚后的源码重建（`scripts/check-spa-drift.sh` 无漂移）。
- 文档同步：`agents/frontend/web/index.md`、`repo-memory.md` 去掉主题描述；`README.md` /
  `README.en.md` 去掉「支持浅/深色主题」；2026-11-27 与 2026-11-29 两篇主题记录加「已回滚」提示并指向本记录。
  `features/changelog/2026-11-29/fleet-local-release-5acdbc6d0.md` 的本机发布包含主题改动，属历史记录，
  不改写；下一次发布会带上本次回滚。

## 测试覆盖

| 功能 | 测试名 | 文件 |
| --- | --- | --- |
| 原版 `--oc-*` token 无悬空引用 | `leaves no var(--oc-*) reference dangling in production sources` | `crates/web/spa/src/theme.test.js` |
| antd 主题配置 ↔ `app.css` 锁步 | `derives every --oc-*-rgb from its hex twin`、`pins --oc-border-strong to the control border tokens` | `crates/web/spa/src/theme.test.js` |
| 等宽字体栈与 `--oc-mono` 同序 | `is the same stack the --oc-mono custom property declares in app.css` | `crates/web/spa/src/ui/mono.test.js` |
| 外壳 / 头部无主题切换入口、登录与品牌菜单 | `App shell landmarks (antd 6 under jsdom)` 全部用例、`headerContract.dom.test.jsx` 21 用例 | `crates/web/spa/src/app.dom.test.jsx`、`crates/web/spa/src/shell/headerContract.dom.test.jsx` |
| Tag 页恢复原版（含作用域说明文案） | `lists both same-name definitions and creates a tag on a standalone initiative` | `crates/web/spa/src/project/tags/tab.dom.test.jsx` |
| 实体详情 HTML 预览 iframe 原版 `srcDoc` | 主题时代的 `TextPreview.test.tsx` / `content.test.js` 随回滚删除；整站挂载回归见 `App shell landmarks` | `crates/web/spa/src/app.dom.test.jsx` |
| Archive 路径列表原版样式 | `imports a zip into the draft, overwriting same-name files and keeping the rest` | `crates/web/spa/src/agents/archiveUpload.dom.test.jsx` |
| 里程碑画布 / 文件编辑器原版样式 | `在真实画布编辑节点后，表单提交保存新版本且不会启动运行`、`each file keeps its own undo history and selection` | `crates/web/spa/src/brain/workbench/milestone/editor.dom.test.jsx`、`crates/web/spa/src/ui/files/editor.dom.test.jsx` |
| 转录渲染逻辑未受影响 | `stepsBlock.dom.test.jsx`、`subagentBlock.dom.test.jsx` 全部用例 | `crates/web/spa/src/stepsBlock.dom.test.jsx`、`crates/web/spa/src/subagentBlock.dom.test.jsx` |
| dist 契约 | `shell_is_the_console_entry`、`shell_has_no_external_references`、`shell_references_resolve_through_the_whitelist`、`static_whitelist_serves_fixed_build_outputs`、`bundle_bootstraps_the_react_root` | `crates/web/src/html.rs`（`html::tests`） |

## 验证

- 定向 Vitest 20 个文件（theme / mono / archiveUpload / app / tags tab+panel / milestone editor+run+model /
  workbench draft+editing / files editor+tree / shell 四件 / agentDetail / stepsBlock / subagentBlock）：
  首轮 237 passed / 1 failed——失败即上文 `--oc-font-mono` 旧悬空引用；修正后 `theme.test.js` +
  `mono.test.js` 31 passed，其余 18 个文件 207 passed 且代码未再变化。
- `npm run typecheck:ontology` 通过。
- `cargo test -p opencoder-web --lib html::` → 5 passed（dist 重建后复跑）。
- `npm run build` + `scripts/check-spa-drift.sh` → `spa dist: no drift`。
- 全仓 grep：主题专属 token / 符号（`--oc-veil`、`data-theme`、`buildTheme`、`PALETTES`、
  `oc_theme_mode`、`themeToggle`、`themeMode`）在 `crates/web`、`scripts` 中无残留引用；
  26 个在用 `--oc-*` 中仅 `--oc-font-mono` 未定义（已修正）。
- 四宽响应式门禁 4/4 PASS（1920 / 1280 / 768 / 390，高 1080，fixture 回放，不接真实 server）：
  每宽度 exit 0、`passed=true`、visited 17/17 页（`nav.js` 全部注册页）、`fixture_misses=[]`、
  `page_errors=[]`、43–44 条 measurement 全部无横向溢出；证据与截图
  `/tmp/uitest/theme-rollback/responsive-{1920,1280,768,390}/`（各含 `receipt.json` + 17 张页面截图；
  1920 首轮四路并行偶发少测 Tag 页新建弹窗一项，串行补跑 `responsive-1920-rerun` 44/44 全测且无溢出）。
  门禁所测 dist 指纹：`app.js` `4d419e7e27d9948295b7…`、`app.css` `3dbdc172e982404117d0…`、
  `index.html` `6b144618fdffa7bce736…`。
- 未运行全量 SPA 测试与 Rust 全量测试；实例上的真实浏览器目视验收随后续本机发布执行。

## 本机发布

- 本回滚已随提交 `b5385a8a9` 构建换装 18080 / 8091 / 18081（2026-12-01，stamp
  `20261201205811`），线上恢复原版浅色外观，验证与回滚预案见
  [fleet-local-release-b5385a8a9.md](fleet-local-release-b5385a8a9.md)。
