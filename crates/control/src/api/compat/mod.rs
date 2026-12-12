mod dag_instances;
use crate::AppState;
use axum::{
    routing::{get, post},
    Router,
};
use std::sync::Arc;
pub mod sessions;
mod todo_review;
pub mod workflows;
pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/models", get(sessions::models))
        .route("/api/skills", get(sessions::skills))
        .route(
            "/api/config",
            get(sessions::config).patch(sessions::patch_config),
        )
        .route("/api/config/envs", get(sessions::config_envs))
        .route("/api/workspace/files", get(sessions::workspace_files))
        .route("/api/workspace/file", get(sessions::workspace_file))
        .route("/api/nodes/:id/tasks", post(sessions::task))
        .route(
            "/api/nodes/:id/dialogs",
            get(sessions::dialogs).delete(sessions::clear_dialogs),
        )
        .route("/api/nodes/:node/tasks/:id/cancel", post(sessions::cancel))
        .route("/api/nodes/tasks/:id/events", get(super::stream::events))
        .route("/api/sessions/:id/task", get(sessions::owner))
        .route(
            "/api/dag/defs/:id",
            get(workflows::dag_definition).delete(workflows::delete_dag),
        )
        .route("/api/dag/defs/:id/dispatch", post(workflows::dispatch_dag))
        .route("/api/dag/runs", get(workflows::dags))
        .route("/api/dag/runs/:id", get(workflows::dag))
        .route("/api/dag/runs/:id/progress", get(workflows::dag_progress))
        .route("/api/dag/runs/:id/steps/:step", get(workflows::dag_step))
        .route(
            "/api/dag/runs/:id/steps/:step/instances",
            get(dag_instances::list),
        )
        .route(
            "/api/dag/runs/:id/steps/:step/instances/:index",
            get(dag_instances::detail),
        )
        .route(
            "/api/dag/runs/:id/steps/:step/instances/:index/events",
            get(super::stream::dag_instance_events),
        )
        .route(
            "/api/dag/runs/:id/steps/:step/events",
            get(super::stream::dag_step_events),
        )
        .route("/api/dag/runs/:id/events", get(super::stream::events))
        .route("/api/dag/runs/:id/cancel", post(workflows::cancel))
        .route(
            "/api/todo/templates/:name/:version/run",
            post(workflows::dispatch_todos),
        )
        .route(
            "/api/todo/context-preview",
            post(todo_review::context_preview),
        )
        .route("/api/todo/workflows", get(workflows::todos))
        .route("/api/todo/workflows/:id", get(workflows::todo))
        .route("/api/todo/workflows/:id/review", get(todo_review::review))
        .route("/api/todo/workflows/:id/rerun", post(todo_review::rerun))
        .route("/api/todo/workflows/:id/events", get(super::stream::events))
        .route(
            "/api/todo/workflows/:id/interrupt",
            post(workflows::interrupt),
        )
        .route("/api/todo/workflows/:id/resume", post(workflows::resume))
        .route("/api/project/todos/:id/runs", get(super::project::runs))
        .route("/api/project/runs/:id/cancel", post(workflows::cancel))
}
