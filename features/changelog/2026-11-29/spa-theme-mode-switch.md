# SPA：浅色 / 深色主题可配置切换（默认浅色），去掉 Tag 页全局作用域说明文案

> **已回滚**：服务端 Web 控制台的主题改动已于 2026-12-01 完整回滚，恢复主题改动之前的原版外观（单套浅色 antd 主题配置 + 原始 `app.css`，无 `--oc-*` token、无主题切换），见 [server-web-theme-rollback.md](../2026-12-01/server-web-theme-rollback.md)。
> 以下保留当时的变更记录原文。

一句话：控制台主题从「只有深色」变为浅色 / 深色双模式——首次访问为浅色，头部新增切换按钮，选择以
`oc_theme_mode` 持久化并在首帧前由 `index.html` 内联脚本写到 `<html data-theme>`（无闪白 / 闪黑）；
antd 配置按模式由 `buildTheme(mode)` 生成，`--oc-*` token 以 `:root`（浅色）+ `:root[data-theme="dark"]`
（深色）双块提供，原深色外观逐值保持不变。Tag 页「全局 Tag 在所有项目、子项及未归属 TODO 中可用；同名时
子项优先，其次项目，最后全局。」说明文案按要求删除。

## 背景与决策

- 11-27 把 SPA 整体切到深色（单套 `palette` + 单 `:root` + `darkAlgorithm`，锁步测试 `theme.test.js`），
  用户随后要求「黑白主题要可以配置切换，默认使用白色」。
- 决策：
  - 浅色色板取 GitHub Primer light 与深色集一一对应的角色（画布 `#f6f8fa`、面板 `#ffffff`、主色 `#0969da`、
    正文 `#1f2328`、状态色 `#1a7f37` / `#9a6700` / `#cf222e`），深色集原值不动（`#0d1117` / `#161b22` / `#58a6ff` …）。
  - 模式只落在 `<html data-theme>`：样式表与 antd 配置都从这一个事实派生；`index.html` 在模块脚本之前用
    内联 classic script 读 `localStorage.oc_theme_mode`（与 `useLocalStorage` 同为 JSON 字符串），仅当为 `"dark"`
    时预置属性，任何存储异常保持默认。
  - 组件局部样式不得再持有任何模式专属字面量：共享样式表（`app.css` / `shell.css` / `canvas.css` / 看板卡片）
    里的深色滚动条、hover、React Flow 遮罩、`.cm-activeLine`、投影、`#777` 回退色全部改为 `--oc-*` token
    （新增 `--oc-row-hover`、`--oc-shadow-floating`、`--oc-mask-bg`、`--oc-text-rgb`），测试对两套字面量双向封禁。
  - Tooltip 表面按模式：深色沿用控制边框灰，浅色反相为正文色（antd 的 tooltip 文本固定为纯白，浅灰面会吞掉文字）。
  - 实体详情 HTML 预览 iframe 是独立文档，`data-theme` 不跨文档边界：`TextPreview` 通过 `ThemeModeContext`
    取当前模式，`srcDoc` 以 `PALETTES[mode]` 派生 token 并写 `color-scheme:<mode>`。

## 变更

| 区域 | 内容 |
|------|------|
| `crates/web/spa/src/theme.js` | `THEME_MODES` / `DEFAULT_THEME_MODE='light'`、`PALETTES{light,dark}`（同 12 键）、`tintsFor(mode)`、`surfacesFor(mode)`（浮层投影 / 遮罩）、`buildTheme(mode)`（light → `defaultAlgorithm`，dark → `darkAlgorithm`，共用 `pinReferenceHues(seed, derived)`）；`palette` / `tints` / `theme` / `shadow*` / `maskBg` / `algorithm` 保留为默认模式别名 |
| `src/styles/tokens.css` | `:root` 浅色（含字体与 `color-scheme: light`）+ `:root[data-theme="dark"]` 覆盖全部颜色；新增 `--oc-text-rgb`、`--oc-row-hover`、`--oc-shadow-floating`、`--oc-mask-bg`、`--oc-veil`（画布 chrome 遮罩：React Flow minimap / attribution，深色 `rgba(1, 4, 9, 0.6)` 与改前字面量一致，浅色 `rgba(31, 35, 40, 0.08)`） |
| 字面量 token 化 | `app.css`（滚动条）、`styles/shell.css`（tab hover）、`styles/canvas.css`（React Flow 遮罩 / attribution、`.cm-activeLine`）、`project/board/card.css`（卡片投影 → `--oc-shadow-panel`）、`chat.jsx`（内联投影 → `--oc-shadow-floating`）、`ui/files/editor.jsx`（`#777` 回退） |
| `src/shell/themeMode.js`（新） | `THEME_MODE_KEY`、`normalizeThemeMode`、`applyThemeMode`、`ThemeModeContext`、`useThemeModeController`（`useLocalStorage` + `useLayoutEffect` 写属性）、`useThemeMode` |
| `src/shell/themeToggle.jsx`（新） | 头部切换按钮（Moon / Sun 图标，`aria-label` 为目标模式，`aria-pressed`） |
| `src/main.jsx` | `App` 持有模式，`useMemo(buildTheme)` 包裹 `ConfigProvider` 与 `ThemeModeContext.Provider`；`.fleet-header-side` 首位放 `ThemeToggle` |
| `crates/web/spa/index.html` | `<head>` 内联预绘脚本（try/catch） |
| `ontology/pages/entityTypes/details/TextPreview.tsx` | `previewTokens(mode)` / `previewCss(mode)`，模式来自 `useThemeMode()` |
| `src/project/tags/tab.jsx` | 删除全局 Tag 作用域说明文案（`Typography` 导入随之移除） |
| `scripts/acceptance/spa_responsive.js` | 新增 `--theme light\|dark`（种子 `oc_theme_mode`），receipt 记录 `theme` |
| `crates/web/spa/dist` | 由 HEAD + 本次改动的独立 worktree 重建（不编入并行会话未完成的 ontology 改动），`scripts/check-spa-drift.sh` 在该 worktree 报 `no drift` |

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 两种模式、默认浅色；模块级导出指向默认模式 | `switches between light and dark, light first` / `keeps the module-level exports pointing at the default mode` | `crates/web/spa/src/themeModes.test.js` |
| 12 键色板契约值、`tokens.css` 两块同值、两模式无共享值 | `carries the contract values under the twelve palette keys` / `paints the same values through the mode token block` / `shares no value with the other mode` | `themeModes.test.js` |
| 行 hover / 浮层投影 / 遮罩按模式；算法链 `defaultAlgorithm` / `darkAlgorithm` + 色相钉 | `hovers rows with the body text hue at 4%` / `floats layers on the mode drop and masks with the mode hue` / `runs the mode algorithm behind the reference-hue pin` | `themeModes.test.js` |
| 共享样式表与源码不含任一模式专属字面量；旧字面量已走 token | `keeps every mode-specific value out of the sheets and sources both modes share` / `routes the former mode-specific literals through the shared tokens` | `themeModes.test.js` |
| 对比度下限锁：正文 ≥ 12、次要 / 主色 / 状态色 ≥ 4.5、三级 ≥ 2.5、CSS-only 强调色 ≥ 3（在 panel / bgLayout / fillSubtle 三个面上） | `keeps every text hue above its floor on every surface of the mode` | `themeModes.test.js` |
| token 表结构、`color-scheme`、`-rgb` 孪生、antd 派生 token ↔ CSS 锁步（按模式参数化） | `token stylesheet structure` / `CSS palette (%s)` / `palette lockstep (%s)` / `theme config shape (%s)` | `crates/web/spa/src/theme.test.js` |
| 等宽字体栈仍只在 `:root` | `mono.test.js` 全部 | `crates/web/spa/src/ui/mono.test.js` |
| 模式归一化、`<html data-theme>` 写入、无 DOM 空操作 | `selects dark only for the exact dark string` / `writes the attribute the stylesheet keys its dark block on` / `is a no-op without a DOM` | `crates/web/spa/src/shell/themeMode.dom.test.jsx` |
| 控制器：默认浅色不写存储；恢复存储的 dark；切换双向持久化（JSON）并同步属性；非 JSON 值回退 | `starts in light and applies it to <html> without writing storage` / `restores a stored dark mode (JSON string) as the attribute` / `persists a switch as JSON and mirrors it to the attribute, both ways` / `falls back to light for a hand-edited value that is not JSON` | `themeMode.dom.test.jsx` |
| `index.html` 预绘脚本：位于 `<head>` 且在模块入口前；存储 dark 时首帧前置属性；存储不可用不抛 | `is an inline classic script in <head>, before the module entry` / `applies dark before the first paint when the stored mode is dark` / `never throws when storage is unavailable` | `themeMode.dom.test.jsx` |
| 切换按钮：图标随模式、无文字、`aria-label` 指向目标模式 | `swaps the icon with the mode` / `is a small text button that fits the header side block` / `names the target mode` | `crates/web/spa/src/shell/themeToggle.dom.test.jsx` |
| 外壳链路：头部按钮切换后属性与存储跟随 | `flips the theme mode from the Header toggle: attribute and storage follow` | `crates/web/spa/src/app.dom.test.jsx` |
| 预览 iframe 按当前模式取色板与 `color-scheme` | `gives the HTML preview element the same canvas the srcDoc body paints in every theme mode` | `crates/web/spa/src/ontology/pages/entityTypes/details/TextPreview.test.tsx` |
| Tag 页表单 / 列表行为（文案删除后） | `tab.dom.test.jsx` 7 项、`panel.dom.test.jsx` 3 项 | `crates/web/spa/src/project/tags/` |
| dist 外壳契约（`#root`、static 引用、无外链） | `bundle_bootstraps_the_react_root` / `shell_references_resolve_through_the_whitelist` / `shell_has_no_external_references` / `shell_is_the_console_entry` | `crates/web/src/html.rs` |

- 定向回归（HEAD + 本次改动的干净 worktree）：`npx vitest run src/theme.test.js src/themeModes.test.js
  src/ui/mono.test.js src/shell src/app.dom.test.jsx src/appNavigation.dom.test.jsx
  src/ontology/pages/entityTypes/details src/project/tags src/chat.dom.test.jsx src/ui/files src/project/board`
  → 首轮 22 files / 320 passed；收尾后 22 files / 322 passed / 0 failed（新增对比度锁 2 例）；`npm run typecheck:ontology` 通过。
  主工作区同一命令 2 例失败（`headerContract.dom.test.jsx`、`appNavigation.dom.test.jsx`）均来自并行会话
  未完成的 `ontology/pages/EntityTypesPage.tsx` / `useResource.ts` 改动（`items.find is not a function`），
  与本次文件无关，在干净 worktree 中通过。
- Rust：`cargo test -p opencoder-web --lib html::` → 5 passed / 0 failed（新 dist 内嵌后）。未修改 Rust 源码，Clippy 不适用。
- 浏览器核验（Playwright + 内置 fixture，`dist/`）：无存储 → `data-theme=light`、画布 `#f6f8fa`、头部 `#ffffff`，
  点击切换 → `dark`、`#0d1117` / `#161b22`、存储 `"dark"`；预置 `"dark"` 刷新即为深色；预置非法值 → 浅色；
  Tag 页文案已不存在。
- UI 验收（[rules/05](../../../rules/05-ui-acceptance.md)）：`scripts/acceptance/spa_responsive.js --only Tag|Overview
  --theme light|dark --width 1920|1280|768|390` → 16 次运行全部 PASS（无横向溢出、无页面异常），截图与
  receipt 位于 `/tmp/uitest/theme/<mode>-<width>/`（项目 Overview 及其「子项」「TODO」标签、Tag 页与「新建 Tag」弹层）。
  未做人工目视检查，以计算样式探针与测量结果为准。
- 测试范围：本次修改及其直接影响的链路；未运行全量测试。

## 收尾（评审后）

- `styles/canvas.css` 的 React Flow minimap 遮罩 / attribution 背景改走新 token `--oc-veil`（深色 `0.6` 与改前字面量一致、
  浅色 `rgba(31, 35, 40, 0.08)`），不再复用 0.75 的 `--oc-mask-bg`——深色外观现在逐值不变；`theme.test.js` 悬空引用探针与
  `themeModes.test.js` 的 token 路由断言同步改为 `--oc-veil`。
- `shell/themeMode.dom.test.jsx` 以 `__dirname`（vite-node 注入）定位 `index.html` / `tokens.css`，不再依赖 vitest 的 cwd。
- `themeModes.test.js` 新增 WCAG 对比度下限锁（两模式 × 11 个文字色 × 3 个面）：当前最紧的是浅色三级文字 2.85（面板 3.04，
  placeholder 级，WCAG 豁免非活动文字）与浅色 `--oc-accent-binary` 3.04（图标级）；主色 / 状态色在两模式所有面均 ≥ 4.5。
- dist 再次由干净 worktree（`a5ce639ef` + 收尾改动）重建，`check-spa-drift.sh` 无漂移；`app.js` 与首轮逐字节相同，仅 `app.css` 变化；
  `cargo test -p opencoder-web --lib html::` 5 passed；画布页验收 `spa_responsive.js --only DAG --width 1280 --theme light|dark` 2/2 PASS。

## Impact Surface 披露

- 无 Ontology 变更：未新增 / 修改公共能力、CLI、API 或依赖。
- `dist/` 为提交产物：线上生效需以本提交重建 server 二进制（SPA 由 `crates/web/src/html.rs` 编译期内嵌）。

## Related Docs

- [2026-11-27 server-web-dark-theme.md](../2026-11-27/server-web-dark-theme.md)
- [2026-11-29 fleet-local-release-9e70ce71d.md](fleet-local-release-9e70ce71d.md)
- [2026-11-29 fleet-local-release-5acdbc6d0.md](fleet-local-release-5acdbc6d0.md)（本提交的线上换装记录）
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
