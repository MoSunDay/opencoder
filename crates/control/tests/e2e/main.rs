//! End-to-end coverage of the `opencoder-server` control plane: the real
//! `opencoder_control::build_app` router (bearer auth + web assets + the full
//! `/api` surface) driven over real HTTP by a scripted in-process WS node
//! (`opencoder_node::fleet::run`), matching the deploy topology of
//! `opencoder-server` + `opencoder-agent`. One module per API family; see
//! `support.rs` for the harness.

mod support;

mod admin_drain;
mod agents_api;
mod agents_resources_extra;
mod brain_api;
mod codex_profiles;
mod compat_nodes;
mod dag_dispatch_extra;
mod dag_runs;
mod dag_step_events;
mod executions_artifacts;
mod executions_core;
mod executions_paging;
mod executions_streams;
mod executions_submit;
mod fleet_admin_extra;
mod fleet_maintenance;
mod infra_static;
mod layered_api;
mod operators_api;
mod project_api;
#[path = "project_api/comment_mutations.rs"]
mod project_comment_mutations;
#[path = "project_api/comments.rs"]
mod project_comments;
mod project_crud_extra;
mod project_links;
#[path = "project_api/ontology_changes/mod.rs"]
mod project_ontology_changes;
#[path = "project_api/overview_cache.rs"]
mod project_overview_cache;
mod project_store_failure;
mod project_tags;
mod release_status;
mod resource_admission;
mod schedule_api;
mod scheduler_metrics;
#[path = "sessions/acceptance.rs"]
mod session_acceptance;
#[path = "sessions/images.rs"]
mod session_images;
mod sessions_agent;
mod sessions_compat_extra;
mod sessions_relay;
mod support_knobs;
mod teams_dag_defs;
mod todo_templates_extra;
mod todo_workflows;
mod users_api;

mod dag_instances;
mod http_compression;
mod sessions_batch_cache;
mod sse_push_scheduler;
