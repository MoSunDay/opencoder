Commit: 6c3491fd94ec48f28aa51058feb4dd7c9e3daf83

# project 模块

项目数据与旧执行链的领域模块；层级为 TODO → 可选专项 → 可选项目，
看板指派走控制面执行入口。

## 索引
- `crates/project/src/` — 旧项目执行入口与领域服务（`service.rs` 的 `ProjectService`）
- `crates/project/src/executor/dag_state.rs` — DAG 受理回执（`Accepted`）落盘与恢复读取
- `crates/store/src/project.rs` — `ProjectStore` 存储接缝与执行持久化
- `crates/store/src/project/overview.rs` — 概览快照与纯进度投影
- `crates/store/src/project/summary.rs` — 用户维护概述与版本数上限
  `SUMMARY_HISTORY_LIMIT`
- `crates/store/src/project/tags.rs` — Tag 范围解析纯函数
- `crates/store/src/project/people.rs` — 人员归属与关注人字段规范化
- `crates/store/src/project/acceptance.rs` — 看板完成前提纯校验
- `crates/store/src/project/comments.rs` — TODO 评论数据与幂等追加
- `crates/store/src/project/ontology_changes.rs`、`turso_store/projects/project/ontology_changes.rs` — 项目/子项 Ontology 变更与跳过状态记录（表 `project_ontology_changes`、`project_ontology_skips`，保持回滚兼容与删除触发器清理）
- `crates/control/src/api/project/ontology_conflicts/`、`ontology_changes/` — 纯函数式四类冲突引擎（同实体/同关系/端点耦合/非目录邻接依赖）、实时本体富化、概览轻量摘要与预检接口
- `crates/control/src/api/project_links.rs`、`project_links/` — 关联既有
  执行与派发适配
- `crates/control/src/api/executions/results/` — 按需读取执行当前结论
- `crates/control/src/project_files/mod.rs` — Server 上传任务文件与只读
  NFS 导出，见 [任务文件](../../../crates/control/src/project_files)

## 相关
- [项目模块约定](../../../rules/07-project-module-contract.md) — 归属、看板、执行关联、实时结果读取与进度规则
- [brain](../../orchestration/brain/index.md)、[control](../../platform/control/index.md)
- [dag-runtime](../../workflow/dag-runtime/index.md)、[执行约定](../../../rules/04-dag-execution-contract.md)
