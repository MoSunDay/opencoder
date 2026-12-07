[fix] Web DAG 定义编辑器回传 memory_estimate_bytes——保存信封携带当前预估（留空 = 显式清除），列表显示已声明预估

一句话：SPA 的 DAG 定义保存此前只提交 `{ spec }`，按服务端「信封记录最新声明、省略即清空」的语义，在编辑器里改一下
spec 就会悄悄清掉已声明的 `memory_estimate_bytes`。本次给编辑器加独立的「内存预估（字节）」字段，保存信封始终回传当前声明
（留空 = 显式清除，键省略），非负整数本地校验；定义列表展示已声明预估。服务端契约不变。

## 背景

- T7（`2991df853`）把定义 `memory_estimate_bytes` 作为受理选点的硬约束；收尾（`c14e4c68f`）把它落到 Team 类型化字段与
  DAG 信封元数据，`POST /api/dag/defs` 以最新声明为准、省略即清空（`8b033265a` 用例固化）。
- 评审 P2 指出 `crates/web/spa/src/dag/defsTab.jsx` 的保存只提交 `{ spec }`：UI 任何一次保存都会清空预估，而用户无从察觉。

## 行为与实现

- `dag/definitionEnvelope.js`（新增，纯函数）：`estimateOf`（存储值 → 字节或 null）、`estimateInputValue`（字段文本，精确字节）、
  `parseEstimateInput`（'' → null 即显式清除；非负整数 → 字节；其余 → 错误文案）、`saveEnvelope`（键仅在声明时出现）、
  `fmtBytes`（提示用 IEC 单位）。
- `dag/defEditor.jsx`：抽屉新增「内存预估（字节）」输入（`aria-label="dag-def-memory-estimate"`），打开时按定义预填、新建为空；
  实时提示（合法 → `≈ 1 GiB · 受理时作为节点选点的硬约束；留空保存即清除`，空 → `留空 = 不约束；保存即清除已声明的预估`，
  非法 → 错误文案）；提交时估算错误与 spec 问题并入同一问题列表、不发请求；`onSave(spec, estimateBytes)`。
- `dag/defsTab.jsx`：`save(spec, estimateBytes)` → `apiPost('/api/dag/defs', saveEnvelope(...))`；定义行名称下方展示
  `内存预估 ≈ <IEC>`（仅已声明时）。派发 / 删除路径不变。
- 服务端无改动：`POST /api/dag/defs` 仍按信封顶层读取（`crates/control/src/api/catalog.rs`），裸 spec 仍是 `deny_unknown_fields`。
- dist 未随本提交重建：`crates/web/spa/dist` 由并行会话在途修改（含其未提交源码的构建产物），本提交只含源码与测试；
  控制面内嵌的 SPA 要在下次 `vite build` 后才带上该修复（构建已在隔离 outDir 验证通过，未写入共享 dist）。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 存储值读取 / 字段文本精确字节 / 非法值视为未声明 | `estimateOf / estimateInputValue` 组 | `crates/web/spa/src/dag/definitionEnvelope.test.js` |
| 空字段 → null（显式清除）；整数 → 字节；单位后缀 / 符号 / 小数 / 越界 → 错误 | `parseEstimateInput` 组 | `crates/web/spa/src/dag/definitionEnvelope.test.js` |
| 保存信封仅在声明时携带键（0 也算声明） | `saveEnvelope` 组 | `crates/web/spa/src/dag/definitionEnvelope.test.js` |
| 提示用 IEC 单位格式化，非法输入为空串 | `fmtBytes` 组 | `crates/web/spa/src/dag/definitionEnvelope.test.js` |
| DOM：已存储定义不改 spec 直接保存，信封仍带预估；列表显示已声明值 | `re-sends the declared estimate when a stored spec is saved unchanged` | `crates/web/spa/src/dag/defsTab.dom.test.jsx` |
| DOM：清空字段保存 → 键省略（显式清除） | `omits the key when the field is emptied (explicit clear)` | `crates/web/spa/src/dag/defsTab.dom.test.jsx` |
| DOM：未声明定义原样保存不带键 | `leaves an undeclared definition undeclared when saved untouched` | `crates/web/spa/src/dag/defsTab.dom.test.jsx` |
| DOM：新建定义可声明预估，提示显示换算值 | `declares the typed estimate on a new definition` | `crates/web/spa/src/dag/defsTab.dom.test.jsx` |
| DOM：非法预估本地拒绝、不发请求 | `refuses a malformed estimate locally and never posts` | `crates/web/spa/src/dag/defsTab.dom.test.jsx` |
| 既有 DefEditor / DefsTab 回归（spec 文本框改按 placeholder 定位，与新增输入框区分） | `dag.dom.test.jsx` 全部 15 例 | `crates/web/spa/src/dag/dag.dom.test.jsx` |

- 定向回归（实跑）：`npx vitest run src/dag/definitionEnvelope.test.js src/dag/defsTab.dom.test.jsx src/dag/dag.dom.test.jsx` → 3 files，26 passed / 0 failed。
- 构建：`npx vite build --outDir /tmp/oc-spa-build-check --emptyOutDir` → 成功，bundle 含 `dag-def-memory-estimate`；共享 `dist/` 未写入。
- Clippy：未修改 Rust，不适用。
- 测试范围：DAG 定义 tab 与编辑器的三组 Vitest 用例；未运行 SPA 全量测试 / 全站 UI 验收，未做浏览器实跑。

## 关联

- 前序：[phase3-resource-optimizations.md](../2026-12-06/phase3-resource-optimizations.md)（T7 / 收尾 / 收尾（二））
- 契约：[规则 06](../../../rules/06-brain-scheduling-contract.md)、[控制面索引](../../../agents/platform/control/index.md)
