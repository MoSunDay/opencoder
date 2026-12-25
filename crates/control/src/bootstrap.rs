use crate::{admission::AdmissionGate, transport::Hub, AppState};
use anyhow::{Context, Result};
use opencoder_brain::activation::configured_request as configured_planner_request;
use opencoder_core::Config;
use opencoder_llm::{ChatClient, ChatRequest, ChatStream, LlmEvent};
use opencoder_store::{fleet::FleetStore, Store, TursoStore};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// Resolves the two provider routes at the point of use. A server can manage
/// nodes without LLM credentials; a brain call reports the actual config error.
struct BrainClient {
    config: Config,
}
impl BrainClient {
    fn client(&self, embedding: bool) -> Result<ChatClient> {
        let cfg = &self.config;
        let ep = if embedding {
            cfg.resolve_embedding_endpoint()?
        } else {
            cfg.resolve_endpoint()?
        };
        ChatClient::from_config(cfg, &ep)
    }
}
impl ChatStream for BrainClient {
    fn request_body(&self, req: &ChatRequest) -> Result<serde_json::Value> {
        self.client(false)?
            .request_body(&configured_planner_request(&self.config, req.clone()))
    }
    fn chat_stream(&self, req: ChatRequest) -> Result<tokio::sync::mpsc::Receiver<LlmEvent>> {
        self.client(false)?
            .chat_stream(configured_planner_request(&self.config, req))
    }
    fn embed(&self, texts: &[String], model: &str) -> Result<Vec<Vec<f32>>> {
        self.client(true)?.embed(texts, model)
    }
    fn backend(&self) -> &'static str {
        "configured-brain"
    }
}

pub async fn new_state(
    workdir: PathBuf,
    data: PathBuf,
    client: Option<Arc<dyn ChatStream>>,
) -> Result<Arc<AppState>> {
    tokio::fs::create_dir_all(&data).await?;
    #[cfg(target_os = "linux")]
    if unsafe { libc::geteuid() } == 0 {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if let Ok(meta) = std::fs::symlink_metadata(&data) {
            if !meta.file_type().is_symlink() && meta.is_dir() && meta.uid() == 0 {
                let _ = std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700));
            }
        }
    }
    let turso = Arc::new(TursoStore::open_catalog(data.join("definitions.db")).await?);
    new_state_with_projects(workdir, data, client, turso).await
}

/// Test/injection seam over `new_state`: swaps only the project store while
/// the shared `store` keeps the internal turso. Production goes through
/// `new_state`.
pub async fn new_state_with_projects(
    workdir: PathBuf,
    data: PathBuf,
    client: Option<Arc<dyn ChatStream>>,
    projects: Arc<dyn opencoder_store::ProjectStore>,
) -> Result<Arc<AppState>> {
    state_with_projects(
        workdir,
        data,
        client,
        projects,
        true,
        opencoder_ontology::SchemaPolicy::InitializeEmpty,
    )
    .await
}

pub(crate) async fn new_resource_state(workdir: PathBuf, data: PathBuf) -> Result<Arc<AppState>> {
    tokio::fs::create_dir_all(&data).await?;
    let projects = Arc::new(TursoStore::open_catalog(data.join("definitions.db")).await?);
    state_with_projects(
        workdir,
        data,
        None,
        projects,
        false,
        opencoder_ontology::SchemaPolicy::Validate,
    )
    .await
}

async fn state_with_projects(
    workdir: PathBuf,
    data: PathBuf,
    client: Option<Arc<dyn ChatStream>>,
    projects: Arc<dyn opencoder_store::ProjectStore>,
    enable_ontology: bool,
    ontology_policy: opencoder_ontology::SchemaPolicy,
) -> Result<Arc<AppState>> {
    tokio::fs::create_dir_all(&data).await?;
    let config = Config::load(&workdir)?;
    if enable_ontology {
        crate::project_files::initialize(&config, &workdir, &data)?;
    }
    let files = crate::ontology::checked_files_root(&config, &workdir, &data)?;
    let ontology = if enable_ontology {
        Some(
            opencoder_ontology::AppState::open_with_policy(
                &data.join("ontology.db"),
                &files,
                ontology_policy,
            )
            .await?,
        )
    } else {
        None
    };
    let turso = Arc::new(TursoStore::open_catalog(data.join("definitions.db")).await?);
    let store: Arc<dyn Store> = turso;
    let client = client.unwrap_or_else(|| {
        Arc::new(BrainClient {
            config: config.clone(),
        })
    });
    let brain = opencoder_brain::Runtime::new(store.clone(), client, config.embedding_model_id());
    let fleet = Arc::new(FleetStore::open(&data.join("control.db")).await?);
    let admission = Arc::new(AdmissionGate::load(data.join("admission.json"))?);
    let hub = Arc::new(Hub::new(fleet.nodes().await?));
    for index in fleet.indexes(None, None, 10000).await? {
        if index.status == opencoder_core::fleet::ExecutionStatus::Pending {
            hub.reserve(&index).await;
        }
    }
    let lifecycle = Arc::new(crate::release::Lifecycle::default());
    let state = Arc::new(AppState {
        lifecycle,
        http: crate::release::http::shared()?,
        ontology,
        workdir,
        data_dir: data,
        store,
        projects,
        fleet,
        hub,
        brain,
        brain_gate: Default::default(),
        admission,
        placement: tokio::sync::Mutex::new(()),
        sse_groups: Default::default(),
        overview_cache: Arc::new(crate::api::project::overview_cache::ProjectOverviewCache::new()),
        ontology_snapshot_cache: Arc::new(
            crate::api::project::ontology_changes::OntologySnapshotCache::new(),
        ),
        brain_catalog_cache: Arc::new(crate::api::brain_runs::catalog::BrainCatalogCache::new()),
        session_summary_cache: Arc::new(
            crate::session_summary_cache::SessionSummaryCache::default(),
        ),
        schedule_wakeup: Arc::new(tokio::sync::Notify::new()),
    });
    // Orphan reservations (execution left Pending without a release path)
    // would otherwise inflate reserved_loops and skew node selection forever.
    crate::transport::reconcile::start(&state);
    Ok(state)
}

/// Record the startup token as the bootstrap admin user (idempotent). The
/// bearer middleware authenticates the seed token regardless of this table,
/// but the table row is what `GET /api/me` reports and what admins manage.
/// A name collision means the server restarted with a rotated startup
/// token: the `admin` row is re-pointed at the new digest so the previous
/// credential dies with the rotation instead of surviving it.
async fn seed_admin(store: &Arc<dyn Store>, token: &str) -> Result<()> {
    let digest = opencoder_core::identity::token_hash(token);
    if store.find_user_by_token_hash(&digest).await?.is_some() {
        return Ok(());
    }
    match store
        .create_user(
            "admin",
            &digest,
            opencoder_core::identity::Role::Admin,
            chrono::Utc::now().timestamp_millis(),
        )
        .await
    {
        Ok(_) => Ok(()),
        Err(create_error) => {
            // Only an admin-role `admin` row is a rotation target; a
            // deliberately created non-admin user named "admin" is left
            // untouched (warn and skip).
            let rotatable = match store.find_user_by_name("admin").await {
                Ok(Some(existing)) => Some(existing.role),
                _ => None,
            };
            if rotatable == Some(opencoder_core::identity::Role::Admin) {
                match store.update_user_token_hash("admin", &digest).await {
                    Ok(true) => {
                        tracing::info!("seed admin credential rotated to the new startup token");
                        return Ok(());
                    }
                    other => {
                        tracing::warn!(?other, "seed admin token rotation failed");
                    }
                }
            } else {
                tracing::warn!(%create_error, "seed admin user skipped (name already exists)");
            }
            Ok(())
        }
    }
}

pub async fn serve(
    host: String,
    port: u16,
    web: bool,
    workdir: PathBuf,
    data: Option<PathBuf>,
    token: String,
) -> Result<()> {
    serve_release(
        host,
        port,
        web,
        workdir,
        data,
        ServerCredentials {
            server: token,
            metrics: None,
            auth_enabled: true,
        },
        None,
    )
    .await
}

pub struct ServerCredentials {
    pub server: String,
    pub metrics: Option<String>,
    pub auth_enabled: bool,
}

pub async fn serve_release(
    host: String,
    port: u16,
    web: bool,
    workdir: PathBuf,
    data: Option<PathBuf>,
    credentials: ServerCredentials,
    platform: Option<opencoder_core::fleet::release::PlatformConfig>,
) -> Result<()> {
    let ServerCredentials {
        server: token,
        metrics: metrics_token,
        auth_enabled,
    } = credentials;
    // Guard order matters: this check runs before any filesystem work, so
    // the bootstrap-level rejection test stays side-effect free.
    anyhow::ensure!(
        metrics_token.as_deref() != Some(token.as_str()),
        "metrics credential must differ from the administrator token"
    );
    let data = resolve_data_dir(&workdir, data)?;
    let schema = crate::release::ontology_schema::startup(platform.as_ref(), port, &data).await?;
    tokio::fs::create_dir_all(&data).await?;
    let projects = Arc::new(TursoStore::open_catalog(data.join("definitions.db")).await?);
    let state =
        state_with_projects(workdir.clone(), data, None, projects, true, schema.policy).await?;
    drop(schema);
    if let Some(platform) = platform {
        state
            .lifecycle
            .platform
            .set(platform)
            .map_err(|_| anyhow::anyhow!("release configuration supplied twice"))?;
    }
    if auth_enabled {
        seed_admin(&state.store, &token).await?;
    }
    // One-time import of legacy `schedules.json` definitions into the
    // turso `schedules` table (only when the table is empty; a failure
    // warns and never blocks boot) — see `seed_schedules`.
    crate::seed_schedules::seed_schedules(&state.store, &workdir).await;
    let config = Config::load(&workdir)?;
    if let Some(platform) = state.lifecycle.platform.get() {
        let url = reqwest::Url::parse(&platform.resource_service)?;
        anyhow::ensure!(
            url.scheme() == "http" && url.host_str() == Some("127.0.0.1"),
            "resource service must use loopback HTTP"
        );
        state
            .http
            .internal
            .get(format!(
                "{}/api/health",
                platform.resource_service.trim_end_matches('/')
            ))
            .timeout(crate::release::http::BOUNDED_REQUEST_TIMEOUT)
            .bearer_auth(&token)
            .send()
            .await?
            .error_for_status()?;
    } else {
        autostart_nfs_exports(&workdir, &config, &state.data_dir).await?;
    }
    let _signals = crate::release::signals::start(state.clone())?;
    let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await?;
    let _ = state
        .lifecycle
        .listener_port
        .set(listener.local_addr()?.port());
    println!(
        "opencoder-server {} listening on http://{}",
        opencoder_core::version::VERSION_LONG,
        listener.local_addr()?
    );
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server_state = Arc::clone(&state);
    let mut server = tokio::spawn(async move {
        axum::serve(
            listener,
            crate::build_app_with_auth(server_state, Some(token), metrics_token, web, auth_enabled)
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = stopped.await;
        })
        .await
    });
    tokio::select! {
        result = &mut server => {
            if let Some(ontology) = &state.ontology { ontology.drained().await; }
            result.context("server task failed")??;
            return Ok(());
        }
        result = shutdown_signal() => result?,
        _ = state.lifecycle.retired() => {},
    }
    state.lifecycle.retire();
    tracing::info!("Server retirement started");
    if let Some(retirement) = state.lifecycle.retirement.get() {
        if retirement.successor_port.is_some() {
            // New requests relay to the successor, so draining local work is
            // finite. Release Node sockets before waiting on ingress workers:
            // a Node behind Nginx would otherwise keep its worker alive forever.
            state.lifecycle.drained().await;
            if let Some(ontology) = &state.ontology {
                ontology.drained().await;
            }
            state.lifecycle.retire_channels();
            tracing::info!("local HTTP work drained; Node channels migrating");
        }
        // SSE migration starts at retirement, while this listener continues
        // serving requests that an older ingress worker accepted earlier.
        tokio::select! {
            _ = crate::release::ingress::wait(&retirement.ingress_workers) => {},
            result = shutdown_signal() => result?,
        }
    }
    let _ = stop.send(());
    tracing::info!("ingress workers drained; listener closing");
    state.lifecycle.drained().await;
    state.lifecycle.retire_channels();
    state.hub.close_connections().await;
    server.await.context("server task failed")??;
    if let Some(ontology) = &state.ontology {
        ontology.drained().await;
    }
    tracing::info!("Server HTTP retirement complete");
    Ok(())
}

/// Start the configured read-only NFS exports before accepting HTTP traffic.
async fn autostart_nfs_exports(workdir: &Path, config: &Config, data: &Path) -> Result<()> {
    if config.agent.nfs.enabled {
        crate::api_agent_nfs::start_locked(config)
            .await
            .map_err(anyhow::Error::msg)?;
    }
    // The control-plane server owns the DAG binary pool. Expose it through
    // the second read-only NFS export before the HTTP listener accepts
    // requests, matching the standalone web server startup path.
    crate::api_dag_binaries_nfs::autostart(workdir).await?;
    crate::api_dag_workspace_nfs::autostart(workdir).await?;
    crate::ontology::autostart(config, workdir, data).await?;
    crate::project_files::nfs::autostart(config, workdir, data).await?;
    Ok(())
}

fn resolve_data_dir(workdir: &std::path::Path, explicit: Option<PathBuf>) -> Result<PathBuf> {
    let data = explicit.unwrap_or_else(|| opencoder_core::data_dir_for(workdir).join("server-v2"));
    anyhow::ensure!(data.is_absolute(), "server data directory must be absolute");
    Ok(data)
}

/// Resolve when the process is asked to exit (SIGTERM / Ctrl-C). Shared by
/// the main server loop and the auxiliary resource servers so they drain
/// in-flight requests the same way.
pub(crate) async fn shutdown_signal() -> Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(signal) => signal,
                Err(error) => {
                    tracing::error!(%error, "install SIGTERM handler");
                    let _ = tokio::signal::ctrl_c().await;
                    return Ok(());
                }
            };
        tokio::select! {
            result = tokio::signal::ctrl_c() => {
                if let Err(error) = result {
                    tracing::error!(%error, "wait for Ctrl-C");
                }
            }
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::error!(%error, "wait for Ctrl-C");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{autostart_nfs_exports, configured_planner_request, resolve_data_dir};
    use opencoder_core::Config;
    use opencoder_llm::ChatRequest;
    use std::path::{Path, PathBuf};

    #[test]
    fn planner_inherits_configured_reasoning_and_preserves_request_overrides() {
        let config = Config {
            reasoning_effort: Some("low".into()),
            ..Config::default()
        };
        let request = ChatRequest {
            purpose: opencoder_llm::RequestPurpose::Conversation,
            model: "planner".into(),
            messages: vec![],
            tools: vec![],
            tool_choice: None,
            temperature: Some(0.2),
            max_tokens: Some(2048),
            reasoning_effort: None,
            cache_salt: None,
        };
        let inherited = configured_planner_request(&config, request.clone());
        assert_eq!(inherited.reasoning_effort.as_deref(), Some("low"));
        assert_eq!(inherited.model, "planner");
        assert_eq!(inherited.max_tokens, Some(2048));
        let explicit = ChatRequest {
            reasoning_effort: Some("high".into()),
            ..request.clone()
        };
        assert_eq!(
            configured_planner_request(&config, explicit)
                .reasoning_effort
                .as_deref(),
            Some("high")
        );
        assert!(configured_planner_request(&Config::default(), request)
            .reasoning_effort
            .is_none());
    }

    #[test]
    fn explicit_data_dir_is_used_and_must_be_absolute() {
        let explicit = PathBuf::from("/srv/opencoder/server");
        assert_eq!(
            resolve_data_dir(Path::new("/work"), Some(explicit.clone())).unwrap(),
            explicit
        );
        assert!(resolve_data_dir(Path::new("/work"), Some(PathBuf::from("relative"))).is_err());
    }

    #[test]
    fn omitted_data_dir_keeps_the_existing_server_v2_default() {
        let workdir = Path::new("/tmp/opencoder-work");
        assert_eq!(
            resolve_data_dir(workdir, None).unwrap(),
            opencoder_core::data_dir_for(workdir).join("server-v2")
        );
    }

    #[tokio::test]
    async fn server_startup_starts_the_dag_binary_export() {
        let _ = crate::nfs_exports::stop(crate::nfs_exports::DAG_BINARY_EXPORT).await;
        let dir = tempfile::tempdir().unwrap();
        let _scope = opencoder_core::config::scoped_config_home(dir.path().into());
        let workdir = dir.path().join("work");
        let pool = dir.path().join("binary");
        std::fs::create_dir_all(&workdir).unwrap();
        std::fs::create_dir_all(&pool).unwrap();
        std::fs::write(
            workdir.join("opencoder.json"),
            serde_json::json!({
                "dag": {
                    "binary_dir": pool,
                    "nfs": {"enabled": true, "port": 0, "read_only": true}
                }
            })
            .to_string(),
        )
        .unwrap();
        let config = Config::load(&workdir).unwrap();

        autostart_nfs_exports(&workdir, &config, &dir.path().join("data"))
            .await
            .unwrap();
        let status = crate::nfs_exports::status(crate::nfs_exports::DAG_BINARY_EXPORT).await;
        assert!(status.running);
        assert!(status.read_only);
        assert!(status.port > 0);
        assert!(crate::nfs_exports::stop(crate::nfs_exports::DAG_BINARY_EXPORT).await);
    }
}

#[cfg(test)]
mod seed_admin_tests {
    use super::*;
    use opencoder_core::identity::{token_hash, Role};
    use opencoder_store::Store;

    async fn memory_store() -> Arc<dyn Store> {
        Arc::new(TursoStore::open_memory().await.unwrap())
    }

    async fn name_of_digest(store: &Arc<dyn Store>, token: &str) -> Option<String> {
        store
            .find_user_by_token_hash(&token_hash(token))
            .await
            .unwrap()
            .map(|user| user.name)
    }

    /// The second-layer guard (the CLI one fires first in real boots):
    /// `serve_release` itself refuses a metrics credential equal to the
    /// administrator token, before touching the data directory.
    #[tokio::test]
    async fn serve_release_rejects_metrics_token_equal_to_the_admin_token() {
        let error = serve_release(
            "127.0.0.1".into(),
            0,
            true,
            PathBuf::from("/nonexistent-opencoder-workdir"),
            None,
            ServerCredentials {
                server: "shared-secret".into(),
                metrics: Some("shared-secret".into()),
                auth_enabled: true,
            },
            None,
        )
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("metrics credential must differ"),
            "unexpected error: {error:#}"
        );
    }

    #[tokio::test]
    async fn first_boot_seeds_and_re_boots_are_idempotent() {
        let store = memory_store().await;
        seed_admin(&store, "boot-token").await.unwrap();
        assert_eq!(
            name_of_digest(&store, "boot-token").await,
            Some("admin".into())
        );
        seed_admin(&store, "boot-token").await.unwrap();
        assert_eq!(
            store.list_users().await.unwrap().len(),
            1,
            "same-token restart must not duplicate the admin row"
        );
    }

    #[tokio::test]
    async fn rotating_the_startup_token_repoints_the_admin_credential() {
        let store = memory_store().await;
        seed_admin(&store, "first-boot-token").await.unwrap();
        seed_admin(&store, "rotated-token").await.unwrap();
        // The old seed credential must die with the rotation; the new one
        // owns the row.
        assert_eq!(name_of_digest(&store, "first-boot-token").await, None);
        assert_eq!(
            name_of_digest(&store, "rotated-token").await,
            Some("admin".into())
        );
    }

    #[tokio::test]
    async fn rotation_never_touches_a_non_admin_row_named_admin() {
        let store = memory_store().await;
        store
            .create_user("admin", &token_hash("user-owned-token"), Role::Viewer, 1)
            .await
            .unwrap();
        seed_admin(&store, "seed-token").await.unwrap();
        // The user-created row keeps its credential and role; the seed token
        // has no row of its own (the bearer middleware still authenticates it).
        let row = store.find_user_by_name("admin").await.unwrap().unwrap();
        assert_eq!(row.role, Role::Viewer);
        assert_eq!(name_of_digest(&store, "seed-token").await, None);
        assert_eq!(
            name_of_digest(&store, "user-owned-token").await,
            Some("admin".into())
        );
    }
}
