use crate::{
    api::{
        self, admission, brain, catalog, executions, project, project_links, session, stream,
        streaming,
    },
    *,
};
use axum::{
    routing::{get, patch, post, put},
    Router,
};
use serde_json::json;
use std::sync::Arc;

pub fn build_app(state: Arc<AppState>, token: Option<String>, web: bool) -> Router {
    build_app_with_metrics(state, token, None, web)
}

pub fn build_app_with_metrics(
    state: Arc<AppState>,
    token: Option<String>,
    metrics_token: Option<String>,
    web: bool,
) -> Router {
    let auth_enabled = token.is_some();
    build_app_with_auth(state, token, metrics_token, web, auth_enabled)
}

/// Configure public HTTP authentication independently of machine credentials.
pub fn build_app_with_auth(
    state: Arc<AppState>,
    token: Option<String>,
    metrics_token: Option<String>,
    web: bool,
    auth_enabled: bool,
) -> Router {
    crate::release::outbox::start(&state);
    crate::scheduler::start(&state);
    crate::ontology_catalog::start(&state);
    crate::ontology_freshness::start(&state);
    // Captured before the builder chains consume `state`: the bearer
    // middleware resolves platform users through the same store.
    let auth_store = state.store.clone();
    if let Some(token) = &token {
        let _ = state.lifecycle.credential.set(token.clone());
    }
    let mut app = Router::<Arc<AppState>>::new()
        .merge(api::compat::routes())
        .merge(api::brain_runs::routes())
        .merge(crate::ontology_catalog::routes())
        .merge(crate::ontology_freshness::routes())
        .merge(api::schedules::routes())
        .route("/api/metrics/scheduler", get(api::scheduler_metrics::json))
        .route("/metrics", get(api::scheduler_metrics::prometheus))
        .route("/api/health", get(|| async { axum::Json(json!({"ok":true,"protocol_version":opencoder_core::fleet::PROTOCOL_VERSION,"role":"control","commit":opencoder_core::version::VERSION_LONG,"catalog_guard":2,"agent_delete_guard":1})) }))
        .route("/api/ready", get(admission::ready))
        .route("/api/admin/release", get(crate::release::status))
        .route("/api/admin/release/retire", post(crate::release::retire))
        .route(
            "/api/admin/drain",
            get(admission::status)
                .post(admission::freeze)
                .delete(admission::reopen),
        )
        .route("/api/time", get(auth_mw::server_time))
        .route("/api/auth/status", get(move || async move {
            axum::Json(json!({"enabled":auth_enabled}))
        }))
        .route("/api/me", get(api::users::me))
        .route("/api/users", get(api::users::list).post(api::users::create))
        .route("/api/users/:name", patch(api::users::update).delete(api::users::delete))
        .route("/api/tokens", get(api::users::tokens::list).post(api::users::tokens::create))
        .route("/api/tokens/:id", axum::routing::delete(api::users::tokens::revoke))
        .route("/api/nodes", get(catalog::nodes))
        .route("/api/operators", get(api::operators::list_all))
        .route(
            "/api/nodes/:id/operators",
            get(api::operators::list_node).post(api::operators::create),
        )
        .route(
            "/api/nodes/:id/operators/:op",
            get(api::operators::get)
                .patch(api::operators::update)
                .delete(api::operators::delete),
        )
        .route(
            "/api/nodes/:id/operators/:op/status",
            get(api::operators::status),
        )
        .route("/api/nodes/:id/execution-capabilities", get(catalog::execution_capabilities))
        .route("/api/nodes/:id", axum::routing::delete(catalog::unregister))
        .route(
            "/api/nodes/:id/scheduling",
            get(api::settings::get_scheduling).put(api::settings::save_scheduling),
        )
        .route("/api/resource-admission-providers/:name/versions/:version", get(api::resource_admission::providers::get).put(api::resource_admission::providers::save))
        .route("/api/resource-admission-provider", get(api::resource_admission::get).put(api::resource_admission::save))
        .route("/api/executions/:id/resources", get(api::resource_admission::inspect).post(api::resource_admission::command))
        .route("/api/harnesses", get(api::settings::get_harnesses))
        .route("/api/harnesses/:name", put(api::settings::save_harness))
        .route("/api/harnesses/codex/profiles", get(api::settings::registered::profiles))
        .route("/api/harnesses/codex/profiles/:name", put(api::settings::registered::save_profile))
        .route("/api/nodes/channel", get(transport::upgrade))
        .route("/api/nodes/:id/maintenance", post(catalog::maintain))
        .route("/api/executions", get(executions::list).post(executions::create))
        .route("/api/executions/:id", get(executions::inspect))
        .route("/api/executions/:id/result", get(executions::results::get))
        .route("/api/executions/:id/index", get(executions::index))
        .route("/api/executions/:id/receipt", get(executions::receipt))
        .route("/api/executions/:id/commands", post(executions::command))
        .route("/api/executions/:id/events", get(stream::events))
        .route("/api/executions/:id/events-page", get(executions::events_page))
        .route(
            "/api/executions/:id/events/:seq/payload",
            get(executions::event_payload),
        )
        .route(
            "/api/executions/:id/detail-field",
            get(executions::detail_field),
        )
        .route("/api/executions/:id/messages", get(executions::messages))
        .route("/api/executions/:id/todo-items", get(executions::todo_items))
        .route("/api/executions/:id/project-runs", get(executions::project_runs))
        .route("/api/executions/:id/team-turns", get(executions::team_turns))
        .route("/api/executions/:id/artifact", get(streaming::artifact::download))
        .route(
            "/api/sessions",
            get(session::list)
                .post(session::create)
                // Session creation may carry the first prompt + base64 images.
                .layer(axum::extract::DefaultBodyLimit::max(
                    opencoder_core::fleet::MAX_IMAGE_BODY_BYTES,
                )),
        )
        .route("/api/sessions/:id/events", get(stream::events))
        .route("/api/teams", get(catalog::teams).post(catalog::save_team))
        .route("/api/dag/defs", get(catalog::dag_defs).post(catalog::save_dag))
        .route("/api/agents", get(api_agents::list).post(api_agents::create))
        .route("/api/agents/:name/resources/:cat", get(api_agents::resources::get).put(api_agents::resources::put)
            .layer(axum::extract::DefaultBodyLimit::max(3 * 1024 * 1024)))
        .route("/api/agents/:name/resources/:cat/restore", post(api_agents::resources::restore))
        .route("/api/agents/:name/meta", get(api_agents::meta))
        .route("/api/agents/:name", put(api_agents::update).delete(crate::catalog_guard::agents::delete))
        .route("/api/agents/resources/:cat", get(api_agent_resources::list).post(api_agent_resources::create))
        .route("/api/agents/resources/:cat/:name", put(api_agent_resources::put_version).delete(api_agent_resources::delete))
        .route("/api/agents/resources/:cat/:name/meta", get(api_agent_resources::meta))
        .route("/api/agents/resources/:cat/:name/rollback", post(api_agent_resources::rollback))
        .route("/api/agents/resources/:cat/:name/versions/:v/files/*path", get(api_agent_resources::read_file))
        .route("/api/ontology/nfs", get(crate::ontology::status).post(crate::ontology::set_status))
        .route("/api/agents/nfs", get(api_agent_nfs::get_status).post(api_agent_nfs::post_set))
        .merge(binary_resources(state.clone()))
        .route("/api/dag/binaries/nfs", get(api_dag_binaries_nfs::nfs_get).post(api_dag_binaries_nfs::nfs_post))
        .route("/api/dag/workspace/nfs", get(api_dag_workspace_nfs::get_status).post(api_dag_workspace_nfs::set_status))
        .route("/api/todo/envs", get(api_todo_envs::list_envs).post(api_todo_envs::create_env))
        .route("/api/todo/envs/:name", get(api_todo_envs::get_env).put(api_todo_envs::update_env).delete(api_todo_envs::delete_env))
        .route("/api/todo/tools", get(api_todo_envs::list_tools))
        .route("/api/todo/tools/import", post(api_todo_envs::import_tool))
        .route("/api/todo/validate-files", post(api_todo_directory::validate_files))
        .route("/api/todo/templates/:name/:version/files", get(api_todo_directory::files))
        .route("/api/todo/templates", get(api_todo_templates::list_templates).post(api_todo_templates::create_template))
        .route("/api/todo/templates/:name", get(api_todo_templates::get_template).delete(api_todo_template_versions::delete_template))
        .route("/api/todo/templates/:name/todo.json", get(api_todo_templates::get_meta).put(api_todo_templates::update_meta))
        .route("/api/todo/templates/:name/new-version", post(api_todo_template_versions::new_version))
        .route("/api/todo/templates/:name/:version/context.json", get(api_todo_templates::get_context).put(api_todo_templates::put_context))
        .route("/api/todo/templates/:name/:version/env.json", get(api_todo_templates::get_env_binding).put(api_todo_templates::put_env_binding))
        .route("/api/todo/templates/:name/:version", axum::routing::delete(api_todo_template_versions::delete_version))
        .route("/api/project/overview", get(project::overview))
        .route("/api/project/people", get(api_project_people::list))
        .route("/api/project/:collection/:id/summary-versions", get(api_project_summary::versions))
        .route("/api/project/:collection/:id/summary-versions/:version/restore", post(api_project_summary::restore))
        .route("/api/project/goals", get(api_project::list_goals).post(api_project::create_goal))
        .route("/api/project/goals/:id", get(project::details::goal).patch(api_project::patch_goal).delete(api_project::delete_goal))
        .route("/api/project/goals/:id/ontology-changes", get(project::ontology_changes::get_goal_changes).post(project::ontology_changes::record_goal_changes))
        .route("/api/project/goals/:id/ontology-changes/:change_id", axum::routing::delete(project::ontology_changes::delete_goal_change))
        .route("/api/project/goals/:id/ontology-status", put(project::ontology_changes::set_goal_status))
        .route("/api/project/initiatives", get(api_project_initiatives::list).post(api_project_initiatives::create))
        .route("/api/project/goals/:id/initiatives/order", put(api_project_initiatives::reorder))
        .route("/api/project/initiatives/:id", get(project::details::initiative).patch(api_project_initiatives::patch).delete(api_project_initiatives::delete))
        .route("/api/project/initiatives/:id/ontology-changes", get(project::ontology_changes::get_initiative_changes).post(project::ontology_changes::record_initiative_changes))
        .route("/api/project/initiatives/:id/ontology-changes/:change_id", axum::routing::delete(project::ontology_changes::delete_initiative_change))
        .route("/api/project/initiatives/:id/ontology-status", put(project::ontology_changes::set_initiative_status))
        .route("/api/project/ontology-conflicts", get(project::ontology_changes::list_conflicts))
        .route("/api/project/ontology-conflicts/check", post(project::ontology_changes::check_conflicts))
        .route("/api/project/tags", get(api_project_tags::list).post(api_project_tags::create))
        .route("/api/project/tags/:id", patch(api_project_tags::update).delete(api_project_tags::delete))
        .route("/api/project/todos", get(api_project_todos::list_todos).post(api_project_todos::create_todo))
        .route("/api/project/todos/order", put(api_project_todos::reorder_todos))
        .route("/api/project/todos/:id", get(project::details::todo).patch(api_project_todos::patch_todo).delete(crate::project_files::delete_todo))
        .route("/api/project/todos/nfs", get(crate::project_files::nfs::status).post(crate::project_files::nfs::set_status))
        .route("/api/project/todos/:id/files", get(crate::project_files::list))
        .route("/api/project/todos/:id/file", get(crate::project_files::download)
            .put(crate::project_files::upload).delete(crate::project_files::remove)
            .layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/api/project/todos/:id/dispatch", post(project_links::dispatch))
        .route("/api/project/todos/:id/comments", get(project::comments::list).post(project::comments::append))
        .route("/api/project/todos/:id/comments/:seq", patch(project::comments::edit).delete(project::comments::delete))
        .route("/api/project/todos/:id/executions", get(project_links::list).post(project_links::link))
        .route("/api/project/todos/:id/executions/:execution_id", axum::routing::delete(project_links::unlink))
        .route("/api/project/todos/:id/plan", post(project::plan))
        .route("/api/project/todos/:id/execute", post(project::execute))
        .route("/api/brain/capabilities", get(api_brain::list_capabilities).post(api_brain::create_capability))
        .route("/api/brain/capabilities/:id", get(api_brain::get_capability).put(api_brain::update_capability).delete(brain::delete_capability))
        .route("/api/brain/capabilities/:id/target", get(brain::target).put(brain::bind))
        .route("/api/brain/agents", get(brain::agents))
        .route("/api/brain/search", post(api_brain::search))
        .fallback(
            // The relay forwards /api/sessions/:id/* bodies (prompt + images)
            // to the owning node; raise only this fallback's body limit.
            axum::routing::any(api::session::relay).layer(
                axum::extract::DefaultBodyLimit::max(
                    opencoder_core::fleet::MAX_IMAGE_BODY_BYTES,
                ),
            ),
        );
    if let Some(ontology) = &state.ontology {
        app = app.nest(
            "/api/ontology",
            opencoder_ontology::router(ontology.clone()).with_state(()),
        );
    }
    if web {
        app = html::attach_routes(app);
    }
    let mut app = app
        .with_state(state.clone())
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::release::forward_resources,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::catalog_guard::protect,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::api::project::overview_cache::invalidate_on_mutation,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::ontology_catalog::notify_changes,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::release::track,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::resource_scope::configured_agents,
        ))
        // Runs after the bearer middleware: role-gates the non-admin
        // surface (see role_gate::allowed).
        .layer(axum::middleware::from_fn_with_state(
            state,
            crate::role_gate::require_role,
        ));
    if let Some(token) = token {
        app = app.layer(axum::middleware::from_fn_with_state(
            Some(Arc::new(
                auth_mw::AuthState::new(token, auth_store)
                    .with_metrics_token(metrics_token)
                    .with_enabled(auth_enabled),
            )),
            auth_mw::require_bearer,
        ));
    }
    app.layer(http_perf::compression_layer())
}

pub(crate) fn binary_resources(state: Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/dag/binaries",
            get(api_dag_binaries::list).post(api_dag_binaries::create),
        )
        .route(
            "/api/dag/binaries/:name",
            get(api_dag_binaries::get)
                .put(api_dag_binaries::put_version)
                .delete(api_dag_binaries::delete),
        )
        .route(
            "/api/dag/binaries/:name/rollback",
            post(api_dag_binaries::rollback),
        )
        .route(
            "/api/dag/binaries/:name/versions/:v/binary.bin",
            get(api_dag_binaries::download),
        )
        .layer(axum::extract::DefaultBodyLimit::max(48 * 1024 * 1024))
        .layer(axum::middleware::from_fn_with_state(
            state,
            api_dag_binaries_nfs::configured_dag_binary,
        ))
}
