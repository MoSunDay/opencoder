//! 端到端集成：todo 执行器维度（dag / team / brain，真 store +
//! MockChatClient）。覆盖：内联 dag spec 的本地工作流执行 + 工件落盘、
//! 内联 team spec 的本地讨论收敛、brain 钉住能力经路由表落到已登记 dag
//! 定义、节点缺 brain 运行时时在 claim 之前拒绝；控制面 override 经
//! 派发交接在无 brain 运行时的节点上直驱（D1）、override 禁止把 brain
//! 预解析成 brain、dag 解析早期失败不留悬挂 session 引用（D3①）。

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use opencoder_llm::{ChatStream, LlmEvent, MockChatClient};
use opencoder_project::ProjectService;
use opencoder_store::{
    ProjectExecutorKind, ProjectStore, ProjectTodoRecord, ProjectTodoRunStatus, ProjectTodoStatus,
    Store, TursoStore,
};
use serde_json::json;
#[path = "../../dag-runtime/tests/support/model.rs"]
mod model_fixture;
#[path = "../../dag-runtime/tests/support/container.rs"]
#[allow(dead_code)]
mod native_fixture;

fn done(text: &str) -> Vec<LlmEvent> {
    vec![LlmEvent::Completed {
        text: text.into(),
        tool_calls: Vec::new(),
        usage: None,
    }]
}

struct Harness {
    service: Arc<ProjectService>,
    store: Arc<TursoStore>,
    projects: Arc<dyn ProjectStore>,
    dir: PathBuf,
    _keep: tempfile::TempDir,
    _config_home: opencoder_core::config::ScopedConfigHome,
    _native: native_fixture::ContainerFixture,
    _bridge: model_fixture::ModelBridge,
}

async fn harness_on(
    store: Arc<TursoStore>,
    mock: Arc<MockChatClient>,
    brain: Option<opencoder_brain::Runtime>,
) -> Harness {
    let client: Arc<dyn ChatStream> = mock.clone();
    let dir = tempfile::tempdir().unwrap();
    // `Config::load` merges the developer's global config, active Env and
    // environment overlays on top of this fixture; pin config discovery to an
    // empty home so host model / provider settings cannot reach the sandboxed
    // step launches (thread-local: every task here runs on the test thread).
    let config_home = dir.path().join("home");
    std::fs::create_dir_all(&config_home).unwrap();
    let config_scope = opencoder_core::config::scoped_config_home(config_home);
    let native = native_fixture::ContainerFixture::open(dir.path());
    let bridge = model_fixture::ModelBridge::start(client.clone());
    let mut config = opencoder_core::Config::default();
    native.configure(&mut config);
    bridge.configure(&mut config);
    config.dag.data_dir = Some(dir.path().join("dag/runs"));
    // Config::load merges the developer's global settings into this fixture.
    // Keep the optional knowledge mount local as well as the execution data.
    let knowledge = dir.path().join("knowledge");
    std::fs::create_dir_all(&knowledge).unwrap();
    config.dag.knowledge_root = Some(knowledge);
    config.team_root = dir.path().join("team");
    config.agent.agents_dir = native.config.agent.agents_dir.clone();
    // Keep team data in this fixture as well: with no explicit team_root the
    // team executor falls back to `<global data root>/<workdir-hash>/team`,
    // which outlives the tempdir and litters the developer's global data
    // directory with per-test `project-t-team` leftovers. A project-level
    // `opencoder.json` (`Config::load` reads it from the workdir and merges
    // per key) pins `team_root` inside the fixture, so team data is removed
    // together with the tempdir just like the archived runs below.
    std::fs::write(
        dir.path().join("opencoder.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let service = ProjectService::new();
    service
        .init(
            store.clone(),
            store.clone(),
            dir.path().to_path_buf(),
            Some(client),
            brain,
        )
        .await
        .unwrap();
    // Keep archived inputs and artifacts in this fixture, independent of the
    // developer's global data directory and unrelated disk writers.
    *service.require().unwrap().archive_root.lock().unwrap() = dir.path().join("runs");
    Harness {
        service,
        store: store.clone(),
        projects: store,
        dir: dir.path().to_path_buf(),
        _keep: dir,
        _config_home: config_scope,
        _native: native,
        _bridge: bridge,
    }
}

async fn harness_with(
    scripts: Vec<Vec<LlmEvent>>,
    brain: Option<opencoder_brain::Runtime>,
) -> Harness {
    let store = Arc::new(TursoStore::open_memory().await.unwrap());
    let mut mock = MockChatClient::new();
    for script in scripts {
        mock = mock.push_script(script);
    }
    harness_on(store, Arc::new(mock), brain).await
}

async fn seed_todo(
    projects: &Arc<dyn ProjectStore>,
    id: &str,
    kind: ProjectExecutorKind,
    executor_ref: Option<String>,
    executor_spec: Option<String>,
) {
    let now = 1000;
    projects
        .create_todo(&ProjectTodoRecord {
            people: Default::default(),
            id: id.into(),
            initiative_id: None,
            title: format!("待办 {id}"),
            draft: "整理项目结构".into(),
            plan_md: Some("# 方案\n1. 落地目录约定".into()),
            status: ProjectTodoStatus::Planned,
            agent: "act".into(),
            executor_kind: kind,
            executor_ref,
            executor_spec,
            active_session_id: None,
            board_status: "backlog".into(),
            position: 0,
            capability_id: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .unwrap();
}

/// 失败诊断：DAG 运行时的错误文本（`run_finished` / 步骤事件的 error）
/// 只落在以 run id 为 session 的事件表里，容器启动日志又随临时目录销毁，
/// run 行只留 `DAG 终态 error`。断言消息带上两者，CI 失败摘要
/// （`scripts/ci/brain.py`）才能定位到具体宿主差异。
async fn failure_details(
    store: &TursoStore,
    run: &opencoder_store::ProjectTodoRunRecord,
) -> String {
    const LIMIT: usize = 8 * 1024;
    let mut lines = Vec::new();
    if let Ok(events) = store.events_after(&run.id, 0).await {
        for event in events {
            let Some(error) = event
                .payload
                .pointer("/payload/error")
                .and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            let kind = event.sse_kind.as_deref().unwrap_or("event");
            let step = event
                .payload
                .get("step")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("-");
            lines.push(format!("{kind} [{step}]: {error}"));
        }
    }
    if let Some(root) = run.output_ref.as_deref() {
        let log = PathBuf::from(root).join("private/start.log");
        if let Ok(text) = std::fs::read_to_string(&log) {
            let head: String = text.chars().take(LIMIT).collect();
            lines.push(format!("{}: {head}", log.display()));
        }
    }
    lines.join("\n")
}

async fn wait_run_done(
    store: &TursoStore,
    projects: &Arc<dyn ProjectStore>,
    run_id: &str,
) -> opencoder_store::ProjectTodoRunRecord {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let run = projects
            .get_todo_run(run_id)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("run row missing: {run_id}"));
        if run.status != ProjectTodoRunStatus::Running {
            return run;
        }
        assert!(
            Instant::now() < deadline,
            "run {run_id} did not finish; last output {:?}\n{}",
            run.output_md,
            failure_details(store, &run).await
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// 单步 agent 工作流 spec（type=agent 步）。
fn one_step_dag_spec() -> String {
    json!({"name":"项目单步","steps":[{"name":"run","kind":{"type":"agent","prompt":"输出 done"}}]})
        .to_string()
}

#[tokio::test]
async fn dag_executor_runs_inline_spec_and_writes_artifacts() {
    let h = harness_with(vec![done("done")], None).await;
    let todo_id = "t-dag".to_string();
    seed_todo(
        &h.projects,
        &todo_id,
        ProjectExecutorKind::Dag,
        None,
        Some(one_step_dag_spec()),
    )
    .await;

    let run_id = h.service.start_execute(&todo_id).await.unwrap();
    let run = wait_run_done(&h.store, &h.projects, &run_id).await;
    let details = failure_details(&h.store, &run).await;
    assert_eq!(
        run.status,
        ProjectTodoRunStatus::Done,
        "output_md: {:?}\noutput_ref: {:?}\nsession_id: {:?}\n{details}",
        run.output_md,
        run.output_ref,
        run.session_id
    );
    assert_eq!(run.executor_kind, ProjectExecutorKind::Dag);
    assert!(run.agent.starts_with("dag:"), "label {}", run.agent);
    let out_ref = run.output_ref.clone().expect("dag run output_ref");
    assert!(
        out_ref.contains("dag/runs") && out_ref.ends_with(&run_id),
        "output_ref {out_ref}"
    );
    let output = run.output_md.as_deref().unwrap_or("");
    assert!(output.contains("run"), "output_md {output:?}");
    // 宿主 session 以 run id 落库（DAG 事件挂在它名下）。
    assert!(h.store.get_session(&run_id).await.unwrap().is_some());
    assert_eq!(
        h.store.get_session_model_overrides(&run_id).await.unwrap(),
        Some(opencoder_store::SessionModelOverrides::default())
    );
    // 工件：<workflow_root>/<run_id>/run/{output.txt, meta.json}
    let step_dir = PathBuf::from(&out_ref).join("run");
    assert!(step_dir.join("output.txt").exists(), "{step_dir:?}");
    assert!(step_dir.join("meta.json").exists(), "{step_dir:?}");
    let todo = h.projects.get_todo(&todo_id).await.unwrap().unwrap();
    assert_eq!(todo.status, ProjectTodoStatus::Done);
}

#[tokio::test]
async fn dag_executor_rejects_an_unsupported_step_without_a_session() {
    let h = harness_with(vec![], None).await;
    let todo_id = "t-dag-python".to_string();
    seed_todo(
        &h.projects,
        &todo_id,
        ProjectExecutorKind::Dag,
        None,
        Some(
            json!({"name":"旧定义","steps":[{"name":"run","kind":{"type":"python","code":"pass"}}]})
                .to_string(),
        ),
    )
    .await;

    let run_id = h.service.start_execute(&todo_id).await.unwrap();
    let run = wait_run_done(&h.store, &h.projects, &run_id).await;

    assert_eq!(run.status, ProjectTodoRunStatus::Failed);
    let output = run.output_md.as_deref().unwrap_or("");
    assert!(
        output.contains("unknown variant `python`"),
        "output {output:?}"
    );
    // 会话未创建时不留悬挂引用。
    assert!(run.session_id.is_none(), "session_id {:?}", run.session_id);
}

#[tokio::test]
async fn team_executor_runs_inline_spec_to_completion() {
    // 调用顺序：队长 plan → 成员回答 → 队长 summary → 队长 closing。
    let plan =
        json!({"question":"目录怎么组织","participants":["act"],"rationale":"理由"}).to_string();
    let summary = json!({"summary":"全员一致","aligned":true,"ambiguities":[]}).to_string();
    let closing =
        json!({"complete":true,"next_question":null,"final_summary":"最终结论：按模块拆分"})
            .to_string();
    let h = harness_with(
        vec![
            done(&plan),
            done("成员意见：按模块分目录"),
            done(&summary),
            done(&closing),
        ],
        None,
    )
    .await;
    let spec = json!({
        "name": "服务端小队",
        "captain": {"node_id": "act", "name": "队长"},
        "members": [{"node_id": "act", "name": "成员", "capabilities": []}]
    })
    .to_string();
    let todo_id = "t-team".to_string();
    seed_todo(
        &h.projects,
        &todo_id,
        ProjectExecutorKind::Team,
        None,
        Some(spec),
    )
    .await;

    let run_id = h.service.start_execute(&todo_id).await.unwrap();
    let run = wait_run_done(&h.store, &h.projects, &run_id).await;

    assert_eq!(run.status, ProjectTodoRunStatus::Done);
    assert_eq!(run.executor_kind, ProjectExecutorKind::Team);
    assert!(run.agent.starts_with("team:"), "label {}", run.agent);
    // output_ref 是 topic id（ULID），话题目录物化在 team_root 下。
    let topic_id = run.output_ref.clone().expect("team run output_ref");
    ulid::Ulid::from_string(&topic_id).expect("topic id is a ULID");
    let team_root = h.dir.join("team");
    let topic_dir = team_root.join("project-t-team").join(&topic_id);
    assert!(topic_dir.is_dir(), "{topic_dir:?}");
    assert_eq!(
        run.output_md.as_deref(),
        Some("最终结论：按模块拆分"),
        "final summary is the run output"
    );
    let todo = h.projects.get_todo(&todo_id).await.unwrap().unwrap();
    assert_eq!(todo.status, ProjectTodoStatus::Done);
}

#[tokio::test]
async fn legacy_brain_todos_reject_before_claim_even_with_a_pinned_target_or_override() {
    let h = harness_with(vec![], None).await;
    for (id, reference) in [
        ("legacy-empty", None),
        ("legacy-pinned", Some("cap".into())),
    ] {
        seed_todo(&h.projects, id, ProjectExecutorKind::Brain, reference, None).await;
        assert!(h
            .service
            .start_execute(id)
            .await
            .unwrap_err()
            .to_string()
            .contains("migration required"));
        let ov = serde_json::from_value(json!({"kind":"agent","ref":"act"})).unwrap();
        assert!(h.service.start_execute_with(id, Some(ov)).await.is_err());
        assert!(h.projects.list_todo_runs(id).await.unwrap().is_empty());
        assert_eq!(
            h.projects.get_todo(id).await.unwrap().unwrap().status,
            ProjectTodoStatus::Planned
        );
    }
}

/// D3①：dag 解析在宿主 session 创建之前失败（引用了不存在的 dag 定义）
/// → run Failed 且 session_id 为空，store 里没有以 run id 为 id 的会话
/// （不悬挂引用）。
#[tokio::test]
async fn dag_early_failure_leaves_no_dangling_session_id() {
    let h = harness_with(vec![], None).await;
    let todo_id = "t-dag-missing".to_string();
    seed_todo(
        &h.projects,
        &todo_id,
        ProjectExecutorKind::Dag,
        Some("no-such-dag".to_string()),
        None,
    )
    .await;

    let run_id = h.service.start_execute(&todo_id).await.unwrap();
    let run = wait_run_done(&h.store, &h.projects, &run_id).await;

    assert_eq!(run.status, ProjectTodoRunStatus::Failed);
    assert!(
        run.output_md
            .as_deref()
            .unwrap_or("")
            .contains("no-such-dag"),
        "output {:?}",
        run.output_md
    );
    assert!(run.session_id.is_none(), "宿主会话未创建：不留悬挂引用");
    assert!(h.store.get_session(&run_id).await.unwrap().is_none());
    let todo = h.projects.get_todo(&todo_id).await.unwrap().unwrap();
    assert_eq!(todo.status, ProjectTodoStatus::Failed);
}
