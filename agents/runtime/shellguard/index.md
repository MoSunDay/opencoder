Commit: 6c3491fd94ec48f28aa51058feb4dd7c9e3daf83

# shellguard 模块

sandbox shell 命令安全分类器（rable AST 判定）。细节以代码为准。
接缝：session 的 plan/sidecar 只读执行门经此判定 Bash 命令。

## 策略
- 每个带风险的写操作一律拦截，仅指向 `/dev/null` 与 `/tmp` 的写被释放（工作目录不属于释放集）；
  `Allow` 放行、`Ask`/`Deny` 拦截；未注册命令按默认放行（类型化 `AllowReason::UnknownCommand`），
  无法解析的输入与动态命令名 fail-closed（[src/lib.rs](../../../crates/shellguard/src/lib.rs) 模块注释）

## 索引
- [src/lib.rs](../../../crates/shellguard/src/lib.rs) — `classify`/`classify_in`
  唯一入口
- [analyzer_dispatch.rs](../../../crates/shellguard/src/analyzer_dispatch.rs)
  — 命令分发与 `default_verdict`
- [src/verdict.rs](../../../crates/shellguard/src/verdict.rs) — `Verdict`
  （Allow/Ask/Deny、`writes_state`）与 fail-closed 合并；
  [allow_reason.rs](../../../crates/shellguard/src/allow_reason.rs) — `AllowReason`
- [src/handlers/](../../../crates/shellguard/src/handlers) — 命令 handler 注册表；
  [sandbox_release.rs](../../../crates/shellguard/src/handlers/sandbox_release.rs) —
  释放集内操作数的放行判定（`operand_in_release`）
- [src/allowlists.rs](../../../crates/shellguard/src/allowlists.rs)
  — simple-safe 白名单
