//! Server-only control plane. No dependency on a session or workload runtime.
pub mod admission;
pub mod api;
mod bootstrap;
mod catalog_guard;
mod ontology;
mod ontology_catalog;
mod ontology_freshness;
pub mod release;
mod resource_scope;
pub mod role_gate;
mod routes;
pub mod scheduler;
pub mod seed_schedules;
pub mod session_summary_cache;
pub mod transport;

// Share the existing stateless/global-definition HTTP implementations with
// the node API. Their state seam has no execution handles on the server.
#[path = "../../web/src/api_agent_nfs.rs"]
pub mod api_agent_nfs;
#[path = "../../web/src/api_agent_resources.rs"]
pub mod api_agent_resources;
#[path = "../../web/src/api_agents.rs"]
pub mod api_agents;
#[path = "../../web/src/api_brain.rs"]
pub mod api_brain;
#[path = "../../web/src/api_dag_binaries.rs"]
pub mod api_dag_binaries;
#[path = "../../web/src/api_dag_binaries_nfs.rs"]
pub mod api_dag_binaries_nfs;
#[path = "../../web/src/api_dag_workspace_nfs.rs"]
pub mod api_dag_workspace_nfs;
#[path = "../../web/src/api_project.rs"]
pub mod api_project;
#[path = "../../web/src/api_project_initiatives.rs"]
pub mod api_project_initiatives;
#[path = "../../web/src/api_project_people.rs"]
pub mod api_project_people;
#[path = "../../web/src/api_project/summary.rs"]
pub mod api_project_summary;
#[path = "../../web/src/api_project_tags.rs"]
pub mod api_project_tags;
#[path = "../../web/src/api_project_todos.rs"]
pub mod api_project_todos;
#[path = "../../web/src/api_todo_directory/mod.rs"]
pub mod api_todo_directory;
#[path = "../../web/src/api_todo_envs.rs"]
pub mod api_todo_envs;
#[path = "../../web/src/api_todo_template_versions.rs"]
pub mod api_todo_template_versions;
#[path = "../../web/src/api_todo_templates.rs"]
pub mod api_todo_templates;
#[path = "../../web/src/api_todo_util.rs"]
pub mod api_todo_util;
#[path = "../../web/src/auth_mw.rs"]
pub mod auth_mw;
#[path = "../../web/src/html.rs"]
pub mod html;
#[path = "../../web/src/http_perf.rs"]
pub mod http_perf;
#[path = "../../web/src/nfs_exports.rs"]
pub mod nfs_exports;
pub use api::project_util as api_project_util;

pub use bootstrap::{new_state, new_state_with_projects, serve, serve_release, ServerCredentials};
use opencoder_store::{fleet::FleetStore, ProjectStore, Store};
pub use routes::{build_app, build_app_with_auth, build_app_with_metrics};
use std::{path::PathBuf, sync::Arc};

pub struct AppState {
    pub lifecycle: Arc<release::Lifecycle>,
    /// Process-wide loopback HTTP clients, built once at bootstrap.
    pub http: release::http::Clients,
    pub ontology: Option<opencoder_ontology::AppState>,
    pub workdir: PathBuf,
    pub(crate) data_dir: PathBuf,
    pub store: Arc<dyn Store>,
    pub projects: Arc<dyn ProjectStore>,
    pub fleet: Arc<FleetStore>,
    pub hub: Arc<transport::Hub>,
    pub brain: opencoder_brain::Runtime,
    pub(crate) brain_gate: api::brain_dispatch::BrainGate,
    pub admission: Arc<admission::AdmissionGate>,
    /// Serializes placement plus reservation; never held waiting for a node.
    pub placement: tokio::sync::Mutex<()>,
    /// SSE viewers of one `(stream, cursor)` share a single node poller
    /// (`api::stream::fanout`); groups vanish with their last viewer.
    pub sse_groups: api::stream::fanout::Registry,
    /// Revision-stamped snapshot & ETag cache for `GET /api/project/overview`.
    pub overview_cache: Arc<api::project::overview_cache::ProjectOverviewCache>,
    /// Revision-stamped single-flight cache for Ontology inspect snapshots & lightweight scopes.
    pub ontology_snapshot_cache: Arc<api::project::ontology_changes::OntologySnapshotCache>,
    /// Revision-stamped cache for Brain capability-target projections.
    pub brain_catalog_cache: Arc<api::brain_runs::catalog::BrainCatalogCache>,
    /// Bounded LRU cache for `/api/sessions` summaries.
    pub session_summary_cache: Arc<session_summary_cache::SessionSummaryCache>,
    /// Event-driven wakeup for the control-plane cron scheduler loop.
    pub schedule_wakeup: Arc<tokio::sync::Notify>,
}

impl AppState {
    /// Published resource versions affect future assignments. Running nodes
    /// retain their pinned snapshot, so there are no drains to reload here.
    pub async fn reload_agents(&self) {}
}

mod project_files;
