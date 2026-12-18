use super::Capability;

/// Every public CLI domain must have a platform catalog entry.
pub const CLI_DOMAINS: &[&str] = &[
    "storage",
    "health",
    "ready",
    "time",
    "drain",
    "exec",
    "session",
    "nodes",
    "operators",
    "dag",
    "todo",
    "project",
    "brain",
    "teams",
    "agents",
    "schedule",
    "ontology",
    "raw",
];

// Longest prefix wins. New public HTTP families belong here before use.
const ENTRIES: &[(&str, &str, &str, &[&str])] = &[
    (
        "models",
        "模型目录",
        "查询可用模型的操作入口",
        &["/api/models"],
    ),
    (
        "skills",
        "技能目录",
        "查询可用技能的操作入口",
        &["/api/skills"],
    ),
    (
        "storage",
        "本地数据库工具",
        "本地数据库的 SQL 桥与维护：serve 默认只读（不取写者锁，另一进程持有数据库时仍可检查），\
写入需显式 --writable（与 --read-only 互斥，桥在 stdin 关闭前持有数据库写者锁，已有写者时立即失败）；\
query 为只读查询，backup 复制一致快照；checkpoint 执行 TRUNCATE 检查点，\
须先停止全部写者并以 --writers-stopped 确认，写者仍活动时拒绝",
        &[],
    ),
    (
        "health",
        "服务健康",
        "查询控制面健康与版本",
        &["/api/health"],
    ),
    ("ready", "服务就绪", "查询服务受理条件", &["/api/ready"]),
    ("time", "服务时间", "查询服务端时间", &["/api/time"]),
    (
        "drain",
        "受理控制",
        "查询、暂停与恢复受理",
        &["/api/admin/drain"],
    ),
    (
        "exec",
        "执行管理",
        "创建执行，读取结果、消息、事件和产物",
        &["/api/executions"],
    ),
    (
        "session",
        "会话管理",
        "创建会话（可携带首条 prompt 与图片附件）、交互、后台 Shell 管理与只读工作区文件读取",
        &["/api/sessions", "/api/workspace"],
    ),
    (
        "nodes",
        "节点管理",
        "查询节点、模型、技能与调度配置",
        &["/api/nodes"],
    ),
    (
        "operators",
        "节点 Operator 与隔离管理",
        "按节点管理内置 root 与隔离 Linux 用户 Operator、POSIX ACL 目录授权与 eBPF L4/L7 网络策略",
        &["/api/operators"],
    ),
    (
        "dag",
        "DAG 工作流",
        "维护定义与派发工作流",
        &["/api/dag", "/api/workflows"],
    ),
    (
        "todo",
        "TODO 工作流",
        "管理模板、环境和工作流执行",
        &["/api/todo", "/api/todos"],
    ),
    (
        "project",
        "项目管理",
        "管理项目、子项、任务、执行关联、评论的追加、编辑和删除，以及项目/子项 Ontology 实体与关系变更追踪和冲突检查",
        &["/api/project"],
    ),
    (
        "brain",
        "Brain 编排",
        "维护能力库、版本化计划和分层运行",
        &["/api/brain"],
    ),
    (
        "teams",
        "Team 组队",
        "维护团队成员与团队定义",
        &["/api/teams"],
    ),
    (
        "agents",
        "Agent 定义与资源",
        "维护 Agent、版本资源与只读导出",
        &["/api/agents"],
    ),
    (
        "schedule",
        "定时任务",
        "管理调度定义与触发历史",
        &["/api/schedules"],
    ),
    (
        "ontology",
        "Ontology",
        "组织能力、实体、关系、图谱与数据保鲜；托管发布仅当前 Server 实例可同步；旧库缺少结构须维护升级",
        &["/api/ontology"],
    ),
    (
        "raw",
        "原生 API 调用",
        "通过方法和路径调用已授权的接口",
        &[],
    ),
    (
        "identity",
        "身份与权限",
        "查看身份、管理用户和凭据的操作入口",
        &["/api/me", "/api/users", "/api/tokens", "/api/auth"],
    ),
    (
        "harness",
        "执行器配置",
        "管理执行器及注册配置的操作入口",
        &["/api/harnesses"],
    ),
    (
        "resource-admission",
        "资源准入",
        "管理资源提供方与受理约束",
        &[
            "/api/resource-admission-provider",
            "/api/resource-admission-providers",
        ],
    ),
    (
        "release",
        "服务版本管理",
        "查询版本与维护服务切换；校验读取兼容及共享库结构，缺表时先维护迁移",
        &["/api/admin/release"],
    ),
    (
        "metrics",
        "调度监控",
        "读取服务调度指标",
        &["/api/metrics", "/metrics"],
    ),
    (
        "tui",
        "终端交互与配置",
        "查询终端可选能力；通过 /env、/envs 管理本地配置 Env（/env 默认写 repo 级选择 project.env，/env global 操作全局 marker）；/model、/config 均仅提供 Act/Plan 两个 scope（Shared 是配置文件中的继承基值，不在菜单中选择），/model 提供模型选择且两行始终显示有效值（未覆盖时继承 Shared 基值），支持 Provider 新增、编辑、删除的 session-only 选择，Shared 会话选择立即生效并优先于 modes.shared.model，{} 或缺省字段表示继承配置，整体 NULL 保留 legacy 语义；/config 配置 Act/Plan 生成参数（思考深度 / 交错思考 / max_tokens / 上下文上限 / 缓存盐）并通过 EnvAware 保存，两个菜单都可在任务运行中打开：session-only 模型选择、/config 生成参数保存与 /model 落盘保存（默认模型 / Provider）都在当前 LLM 请求结束后、下一次请求前生效（进行中的请求沿用旧配置，UI 立即提交显示），/env 切换与 session-only 的 Provider 增删仍需空闲；/cli、/skill 通过 EnvAware 保存，有活动 Env 时写入对应 Env 文件，无活动时回退 legacy Auto；任务 Resume/Fork 重应用进程级显式模型，成功后同步外层 config/client/chat，失败保留原运行时",
        &["/api/tui", "/api/config"],
    ),
];

pub fn platform_capabilities() -> Vec<Capability> {
    ENTRIES
        .iter()
        .map(|(id, name, description, paths)| Capability {
            key: format!("platform:{id}"),
            source: "platform".into(),
            source_id: (*id).into(),
            kind: "platform".into(),
            name: (*name).into(),
            description: (*description).into(),
            version: crate::version::VERSION_LONG.into(),
            cli: if *id == "tui" {
                vec![
                    "TUI /env".into(),
                    "TUI /envs".into(),
                    "TUI /model".into(),
                    "TUI /config".into(),
                    "TUI /cli".into(),
                    "TUI /skill".into(),
                    "TUI /bg".into(),
                    "opencoder-cli raw call METHOD PATH".into(),
                ]
            } else if CLI_DOMAINS.contains(id) {
                vec![format!("opencoder-cli {id} --help")]
            } else {
                vec!["opencoder-cli raw call METHOD PATH".into()]
            },
            api: paths.iter().map(|path| (*path).to_owned()).collect(),
            ..Default::default()
        })
        .collect()
}

pub fn platform_for_path(path: &str) -> Option<&'static str> {
    ENTRIES
        .iter()
        .flat_map(|(id, _, _, prefixes)| prefixes.iter().map(move |prefix| (*id, *prefix)))
        .filter(|(_, prefix)| {
            path == *prefix
                || path
                    .strip_prefix(prefix)
                    .is_some_and(|suffix| suffix.starts_with('/'))
        })
        .max_by_key(|(_, prefix)| prefix.len())
        .map(|(id, _)| id)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_identifiers_are_unique_and_routes_use_path_boundaries() {
        let entries = platform_capabilities();
        let keys: std::collections::BTreeSet<_> = entries.iter().map(|entry| &entry.key).collect();
        assert_eq!(entries.len(), keys.len());
        for domain in CLI_DOMAINS {
            assert!(entries.iter().any(|entry| entry.source_id == *domain));
        }
        assert_eq!(
            platform_for_path("/api/ontology/envs/debug/entities"),
            Some("ontology")
        );
        assert_eq!(platform_for_path("/api/project/todos"), Some("project"));
        assert_eq!(
            platform_for_path("/api/project/todos/task/comments/1"),
            Some("project")
        );
        assert_eq!(
            platform_for_path("/api/project/goals/g1/ontology-changes"),
            Some("project")
        );
        assert_eq!(
            platform_for_path("/api/project/ontology-conflicts/check"),
            Some("project")
        );
        assert!(entries
            .iter()
            .find(|entry| entry.source_id == "project")
            .unwrap()
            .description
            .contains("编辑和删除"));
        assert!(entries
            .iter()
            .find(|entry| entry.source_id == "project")
            .unwrap()
            .description
            .contains("Ontology 实体与关系变更追踪和冲突检查"));
        assert!(entries
            .iter()
            .find(|entry| entry.source_id == "session")
            .unwrap()
            .description
            .contains("图片附件"));
        assert_eq!(platform_for_path("/api/sessions/s1/bg"), Some("session"));
        assert_eq!(
            platform_for_path("/api/sessions/s1/bg/bg_01/cancel"),
            Some("session")
        );
        assert_eq!(platform_for_path("/api/project-unregistered"), None);
        assert_eq!(platform_for_path("/api/unknown"), None);
        assert!(entries
            .iter()
            .all(|entry| !entry.name.is_empty() && !entry.description.is_empty()));
    }

    /// The `storage` entry documents the writer/reader split of its CLI: the
    /// bridge is read-only unless a caller opts into writes, and the TRUNCATE
    /// checkpoint stays gated on stopped writers. Its entrypoints stay
    /// CLI-only (no HTTP API) and its identity is unchanged by the rewording.
    #[test]
    fn storage_entry_documents_read_only_default_and_stopped_writer_checkpoint() {
        let entries = platform_capabilities();
        let storage = entries
            .iter()
            .find(|entry| entry.key == "platform:storage")
            .expect("storage is a registered platform capability");
        assert_eq!(storage.source_id, "storage");
        assert_eq!(storage.name, "本地数据库工具");
        for text in [
            "serve 默认只读",
            "--writable",
            "与 --read-only 互斥",
            "写者锁",
            "query 为只读查询",
            "backup 复制一致快照",
            "checkpoint 执行 TRUNCATE 检查点",
            "--writers-stopped",
            "写者仍活动时拒绝",
        ] {
            assert!(
                storage.description.contains(text),
                "missing {text}: {}",
                storage.description
            );
        }
        assert_eq!(
            storage.cli,
            vec!["opencoder-cli storage --help".to_string()],
            "the CLI domain stays the entrypoint of the reworded entry"
        );
        assert!(storage.api.is_empty(), "storage has no HTTP API");
    }
}
