use crate::{
    journal::Journal,
    runtime::{capacity_error, AdmissionState},
    DirectoryLayout, WorkerRuntime,
};
use anyhow::Result;
use opencoder_core::{fleet::*, Config};
use opencoder_llm::ChatStream;
use opencoder_store::{Store, TursoStore};
use std::{
    collections::HashMap,
    fs::File,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};
use tokio::sync::{Mutex, Semaphore};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

mod config_cache;
pub struct WorkerOptions {
    pub name: String,
    pub workdir: PathBuf,
    pub data_dir: PathBuf,
    pub workflow_root: Option<PathBuf>,
    pub max_runs: Option<usize>,
    pub dag: bool,
}
#[derive(Clone)]
pub struct Worker {
    pub(crate) inner: Arc<Inner>,
}
pub(crate) struct Inner {
    pub state: Arc<opencoder_web::AppState>,
    pub client: Option<Arc<dyn ChatStream>>,
    pub layout: DirectoryLayout,
    pub result_reader: crate::result_reader::ResultReader,
    pub registration: NodeRegistration,
    pub generation: String,
    pub sequence: AtomicU64,
    pub report_cursor: Mutex<crate::brain::outbox::ReportCursor>,
    pub persistence_error: std::sync::Mutex<Option<String>>,
    pub persistence_retry: std::sync::Mutex<crate::runtime::persistence::PersistenceRetry>,
    pub admission_state: AdmissionState,
    pub runtime: WorkerRuntime,
    pub data_dir: PathBuf,
    pub cpu: f64,
    pub scheduling: crate::runtime::SchedulingState,
    pub host_capacity: Option<crate::runtime::capacity::HostCapacity>,
    pub pending_runs: AtomicU64,
    pub stopping: CancellationToken,
    pub journal: Mutex<Journal>,
    pub inventory: Mutex<crate::inventory::InventoryCache>,
    pub active: Mutex<HashMap<String, CancellationToken>>,
    pub tasks: Arc<ExecutionTasks>,
    pub background_tasks: Arc<ExecutionTasks>,
    pub lifecycle_gates: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    pub preparation_gates: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    pub slots: Arc<Semaphore>,
    pub admission: Arc<Mutex<()>>,
    pub resource_preparations: Arc<Semaphore>,
    pub maintenance: std::sync::Mutex<HashMap<String, opencoder_session::extensions::Registration>>,
    pub config_cache: std::sync::Mutex<Option<(config_cache::ConfigKey, Arc<Config>)>>,
    pub operators: std::sync::Mutex<Vec<OperatorSpec>>,
    pub ebpf: crate::operations::operator_env::ebpf::NodeEbpfState,
    _lock: NodeLock,
}

struct NodeLock(File);

impl Drop for NodeLock {
    fn drop(&mut self) {
        if let Err(error) = fs2::FileExt::unlock(&self.0) {
            tracing::error!(%error, "failed to release node data directory lock");
        }
    }
}

impl Worker {
    pub async fn open(options: WorkerOptions, client: Option<Arc<dyn ChatStream>>) -> Result<Self> {
        Self::open_with_runtime(options, client, WorkerRuntime::default()).await
    }

    pub async fn open_with_runtime(
        options: WorkerOptions,
        client: Option<Arc<dyn ChatStream>>,
        runtime: WorkerRuntime,
    ) -> Result<Self> {
        if options.name.trim().is_empty() || options.max_runs == Some(0) {
            anyhow::bail!("node name and positive max-runs required");
        }
        std::fs::create_dir_all(&options.data_dir)?;
        let data_dir = std::fs::canonicalize(&options.data_dir)?;
        let workflow_root = options
            .workflow_root
            .map(|path| -> std::io::Result<PathBuf> {
                if path.is_absolute() {
                    Ok(path)
                } else {
                    Ok(std::env::current_dir()?.join(path))
                }
            })
            .transpose()?;
        let layout = DirectoryLayout::new(data_dir.clone(), workflow_root)?;
        let lock = crate::migration_io::open_lock_file(&data_dir.join("node.lock"))?;
        fs2::FileExt::try_lock_exclusive(&lock)
            .map_err(|e| anyhow::anyhow!("node data directory already in use: {e}"))?;
        let lock = NodeLock(lock);
        let admission_state = AdmissionState::load(&data_dir)?;
        #[cfg(not(windows))]
        opencoder_dag_runtime::sandbox::runc::cleanup_owned_containers(&[
            layout
                .checked_kind_root(ExecutionKind::Brain)?
                .join("bundles"),
            layout
                .checked_kind_root(ExecutionKind::Dag)?
                .join("bundles"),
            layout.checked_legacy_workflow_root()?.join("bundles"),
        ])
        .await
        .map_err(|error| anyhow::anyhow!("node-owned runc recovery failed: {error:#}"))?;
        let identity_path = data_dir.join("node-id");
        crate::migration_io::reject_symlink(&identity_path, "node identity")?;
        let id = if identity_path.exists() {
            std::fs::read_to_string(&identity_path)?.trim().to_string()
        } else {
            let id = format!("node-{}", ulid::Ulid::new());
            opencoder_core::atomic_write(&identity_path, id.as_bytes())?;
            id
        };
        if !valid_id(&id) {
            anyhow::bail!("invalid persisted node identity");
        }
        Config::load(&options.workdir)?;
        let runtime_db = data_dir.join("runtime.db");
        for path in [
            runtime_db.clone(),
            data_dir.join("runtime.db-wal"),
            data_dir.join("runtime.db-shm"),
            data_dir.join("runtime.db-tshm"),
            data_dir.join("runtime.db.engine.json"),
        ] {
            crate::migration_io::reject_symlink(&path, "node runtime database")?;
        }
        let turso = Arc::new(TursoStore::open(runtime_db).await?);
        let store: Arc<dyn Store> = turso.clone();
        let project = opencoder_project::ProjectService::new();
        // 节点执行面没有 brain 运行时：brain todo 在节点上拒绝启动（由
        // 控制面预解析后再派发）。
        project
            .init(
                store.clone(),
                turso,
                options.workdir.clone(),
                client.clone(),
                None,
            )
            .await?;
        *project.require()?.archive_root.lock().unwrap() = data_dir.join("project-runs");
        let state = Arc::new(opencoder_web::AppState {
            config_home: None,
            store: store.clone(),
            workdir: options.workdir,
            handles: opencoder_web::handle::new_handle_map(),
            nodes: Arc::new(opencoder_web::nodes_state::NodeHub::new()),
            controls: Arc::new(opencoder_web::control_state::ControlHub::new()),
            project,
            // These legacy HTTP contexts are never used for fleet team/brain
            // execution. The workload adapters own those explicitly below.
            team: opencoder_web::team_state::production(store.clone(), &data_dir)?,
            brain: opencoder_web::api_brain::degraded_brain(store),
            client_override: client.clone(),
        });
        let kinds = opencoder_core::platform::execution_kinds(options.dag);
        let cpu = opencoder_node::fleet::cpu::capacity();
        let max_runs = options.max_runs.unwrap_or(cpu.ceil() as usize).max(1);
        let scheduling = crate::runtime::SchedulingState::load(&data_dir, max_runs)?;
        // The persisted scheduling workdir must exist before sessions run in
        // it; a missing mount only degrades sessions, never node startup.
        if let Some(dir) = &scheduling.get().workdir {
            if let Err(error) = std::fs::create_dir_all(dir) {
                tracing::warn!(workdir = %dir, error = %error, "scheduling workdir unavailable");
            }
        }
        let journal_layout = layout.clone();
        let journal = tokio::task::spawn_blocking(move || Journal::load(journal_layout)).await??;
        #[cfg(not(windows))]
        for summary in journal
            .summaries
            .values()
            .filter(|s| s.index.kind == ExecutionKind::Dag && s.dag_parent)
        {
            let record = journal
                .get(&summary.index.id)
                .await?
                .expect("loaded execution");
            let parent = crate::layout::dag::accepted_parent(&record)?;
            let run_id = &record.assignment.index.id;
            if parent.join(run_id).exists() {
                opencoder_dag_runtime::sandbox::run::cleanup_run(&parent.join(run_id), run_id)
                    .await?;
            }
        }
        state.project.cleanup_dag_containers().await?;
        let mut journal = tokio::task::spawn_blocking(move || journal.recover()).await??;
        crate::brain::outbox::initialize(&state.store, &mut journal).await?;
        let host_capacity = crate::runtime::capacity::HostCapacity::load(&data_dir).await?;
        for summary in journal.summaries.values().filter(|r| {
            r.index.kind == ExecutionKind::Project
                && r.index.status == ExecutionStatus::Pending
                && r.queue.is_some()
        }) {
            let record = journal
                .get(&summary.index.id)
                .await?
                .expect("loaded project");
            if let Some(id) = record.result["next_run_id"].as_str() {
                state
                    .project
                    .require()?
                    .reserved
                    .lock()
                    .unwrap()
                    .insert(id.into());
            }
        }
        let persisted_operators =
            crate::operations::operator_env::persistent_user::registry::load(&data_dir);
        #[cfg(target_os = "linux")]
        crate::operations::operator_env::linux_identity::host_hardening::harden_node_sensitive_paths(
            &data_dir,
        );
        #[cfg(target_os = "linux")]
        let reconciled_operators =
            crate::operations::operator_env::linux_identity::reconcile::reconcile_startup(
                &layout,
                persisted_operators,
            );
        #[cfg(not(target_os = "linux"))]
        let reconciled_operators = persisted_operators;
        let (ebpf, reconciled_operators) =
            crate::operations::operator_env::ebpf::NodeEbpfState::initialize(
                &id,
                &runtime.ebpf,
                reconciled_operators,
            )
            .await;
        let pending = journal
            .summaries
            .values()
            .filter(|r| r.index.status == ExecutionStatus::Pending && r.queue.is_some())
            .count();
        let worker = Self {
            inner: Arc::new(Inner {
                result_reader: crate::result_reader::ResultReader::default(),
                state,
                client,
                layout,
                registration: NodeRegistration {
                    protocol_version: PROTOCOL_VERSION,
                    maintenance_agent_id: format!("maintainer-{id}"),
                    id,
                    name: options.name,
                    version: env!("CARGO_PKG_VERSION").into(),
                    kinds,
                },
                generation: ulid::Ulid::new().to_string(),
                sequence: AtomicU64::new(0),
                report_cursor: Mutex::new(Default::default()),
                persistence_error: std::sync::Mutex::new(None),
                persistence_retry: std::sync::Mutex::new(Default::default()),
                admission_state,
                runtime,
                data_dir,
                cpu,
                scheduling,
                host_capacity,
                pending_runs: AtomicU64::new(pending as u64),
                stopping: CancellationToken::new(),
                journal: Mutex::new(journal),
                inventory: Mutex::new(Default::default()),
                active: Mutex::new(HashMap::new()),
                tasks: Arc::new(ExecutionTasks::new()),
                background_tasks: Arc::new(ExecutionTasks::new()),
                lifecycle_gates: Mutex::new(HashMap::new()),
                preparation_gates: Mutex::new(HashMap::new()),
                slots: Arc::new(Semaphore::new(MAX_NODE_RUNS)),
                admission: Arc::new(Mutex::new(())),
                resource_preparations: Arc::new(Semaphore::new(4)),
                maintenance: std::sync::Mutex::new(HashMap::new()),
                config_cache: std::sync::Mutex::new(None),
                operators: std::sync::Mutex::new(reconciled_operators),
                ebpf,
                _lock: lock,
            }),
        };
        crate::operations::queue::start_scheduler(&worker);
        Ok(worker)
    }
    #[cfg(target_os = "linux")]
    #[doc(hidden)]
    pub fn keep_ebpf_pins_on_drop(&self) {
        self.inner.ebpf.keep_pins_on_drop();
    }

    pub async fn shutdown(&self) -> Result<()> {
        self.inner.stopping.cancel();
        let _admission = self.inner.admission.lock().await;
        for cancel in self.inner.active.lock().await.values() {
            cancel.cancel();
        }
        opencoder_session::tools::bg::cleanup_all();
        let deadline = tokio::time::Instant::now() + self.inner.runtime.drain.cleanup_grace;
        while !self.inner.active.lock().await.is_empty() {
            if tokio::time::Instant::now() >= deadline {
                anyhow::bail!("node shutdown timed out; unfinished work will be marked interrupted on restart");
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        self.wait_for_cleanup(deadline).await?;
        self.inner.ebpf.shutdown();
        Ok(())
    }

    /// Drain naturally, interrupt leftovers, and prove owned cleanup completed.
    pub async fn drain_shutdown(&self) -> Result<()> {
        self.inner.stopping.cancel();
        self.freeze_admission().await?;
        let natural_deadline = tokio::time::Instant::now() + self.inner.runtime.drain.natural_grace;
        while !self.naturally_quiescent().await {
            if tokio::time::Instant::now() >= natural_deadline {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        let unfinished: Vec<_> = self
            .inner
            .journal
            .lock()
            .await
            .summaries
            .values()
            .filter(|record| {
                crate::lifecycle::shutdown_interrupt_required(record.index.status)
                    && !(record.index.status == ExecutionStatus::Pending && record.queue.is_some())
            })
            .map(|record| record.index.id.clone())
            .collect();
        let mut stop_errors = Vec::new();
        for id in unfinished {
            if let Err(error) =
                crate::operations::durable_stop(self, &id, crate::lifecycle::StopIntent::Interrupt)
                    .await
            {
                stop_errors.push(format!("{id}: {error:#}"));
            }
        }
        opencoder_session::tools::bg::cleanup_all();
        let cleanup_deadline = tokio::time::Instant::now() + self.inner.runtime.drain.cleanup_grace;
        let cleanup = self.wait_for_cleanup(cleanup_deadline).await;
        if !stop_errors.is_empty() {
            anyhow::bail!(
                "node drain could not persist interrupts: {}",
                stop_errors.join("; ")
            );
        }
        cleanup
    }

    pub async fn freeze_admission(&self) -> Result<()> {
        let _gate = self.inner.admission.lock().await;
        self.inner.admission_state.freeze()?;
        opencoder_session::loop_registry::notify_change();
        Ok(())
    }

    pub async fn reopen_admission(&self) -> Result<()> {
        let _gate = self.inner.admission.lock().await;
        if let Some(error) = self.storage_error() {
            anyhow::bail!(error);
        }
        self.inner.admission_state.reopen()?;
        opencoder_session::loop_registry::notify_change();
        Ok(())
    }

    pub fn admission_open(&self) -> bool {
        self.inner.admission_state.is_open()
    }

    pub(crate) fn admission_error(&self) -> Option<String> {
        if !self.admission_open() {
            return Some("node admission is frozen".into());
        }
        self.storage_error()
    }

    fn storage_error(&self) -> Option<String> {
        match (self.inner.runtime.health)(&self.inner.data_dir) {
            Ok(capacity) => capacity_error(capacity),
            Err(error) => Some(format!("node storage health unavailable: {error:#}")),
        }
    }

    async fn naturally_quiescent(&self) -> bool {
        self.inner.active.lock().await.is_empty()
            && self.inner.tasks.active_count() == 0
            && opencoder_session::process::active_owned_processes() == 0
    }

    async fn wait_for_cleanup(&self, deadline: tokio::time::Instant) -> Result<()> {
        let (tasks, background, owners) = tokio::join!(
            self.inner.tasks.wait(deadline),
            self.inner.background_tasks.wait(deadline),
            opencoder_session::process::wait_for_owned_processes(deadline)
        );
        tasks?;
        background?;
        owners?;
        anyhow::ensure!(
            self.inner.active.lock().await.is_empty(),
            "node shutdown completed tasks with active executions remaining"
        );
        Ok(())
    }
    pub(crate) fn next_sequence(&self) -> u64 {
        self.inner.sequence.fetch_add(1, Ordering::SeqCst) + 1
    }
    pub(crate) fn active_runs(&self) -> usize {
        MAX_NODE_RUNS - self.inner.slots.available_permits()
    }
    pub(crate) fn try_slot(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        if self.inner.host_capacity.is_none()
            && self.active_runs() >= self.inner.scheduling.get().max_runs
        {
            return None;
        }
        self.inner.slots.clone().try_acquire_owned().ok()
    }
    pub(crate) async fn lifecycle_gate(&self, id: &str) -> Arc<Mutex<()>> {
        self.inner
            .lifecycle_gates
            .lock()
            .await
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }
    pub(crate) async fn preparation_gate(&self, id: &str) -> Arc<Mutex<()>> {
        self.inner
            .preparation_gates
            .lock()
            .await
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }
    pub(crate) fn configuration(&self) -> Result<Config> {
        Ok((*configuration_shared(self)?).clone())
    }
    /// Configuration for a FRESH admission of `kind`. Operator executions
    /// read the dedicated operator-plane directory under the node data root
    /// (bootstrapped once from the live node config); every other kind keeps
    /// the shared node workdir view. See `operations::operator_config`.
    pub(crate) fn configuration_for(&self, kind: ExecutionKind) -> Result<Config> {
        match kind {
            ExecutionKind::Operator => self.operator_configuration(),
            _ => self.configuration(),
        }
    }
    fn operator_configuration(&self) -> Result<Config> {
        let dir = crate::operations::operator_config::dir(&self.inner.layout);
        crate::operations::operator_config::bootstrap(
            &dir,
            &crate::brain::workdir::node_workdir(self),
        )?;
        Ok(opencoder_core::agent::scope::with_root_sync(None, || {
            Config::load_operator(&dir)
        })?)
    }
    pub(crate) fn client(&self, config: &Config) -> Result<Arc<dyn ChatStream>> {
        if let Some(client) = &self.inner.client {
            return Ok(client.clone());
        }
        Ok(Arc::new(ConfiguredClient(config.clone())))
    }
}

pub(crate) struct ExecutionTasks {
    tracker: TaskTracker,
}

impl ExecutionTasks {
    fn new() -> Self {
        Self {
            tracker: TaskTracker::new(),
        }
    }

    pub(crate) fn spawn<F>(&self, task: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        drop(self.tracker.spawn(task));
    }

    async fn wait(&self, deadline: tokio::time::Instant) -> Result<()> {
        self.tracker.close();
        tokio::time::timeout_at(deadline, self.tracker.wait())
            .await
            .map_err(|_| anyhow::anyhow!("node shutdown timed out waiting for task cleanup"))
    }

    pub(crate) fn active_count(&self) -> usize {
        self.tracker.len()
    }
}

/// Effective node config as a shared value, cached on the per-file stat
/// fingerprint of the config inputs and the interactive active-Env selection
/// (`config_cache`). Snapshot/report and inventory paths call this every cycle;
/// unchanged files keep reusing the config. Calls inside a harness task-local
/// scope bypass the cache (core folds those call-site overrides into the loaded
/// config), and load errors are never cached so every cycle keeps surfacing them.
pub(crate) fn configuration_shared(worker: &Worker) -> Result<Arc<Config>> {
    if opencoder_core::harness::scope::current().is_some()
        || opencoder_core::harness::scope::current_runtime().is_some()
    {
        return Ok(Arc::new(load_node_config(worker)?));
    }
    let workdir = crate::brain::workdir::node_workdir(worker);
    let key = config_cache::config_key(&workdir)?;
    let mut cache = worker
        .inner
        .config_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some((cached, config)) = cache.as_ref() {
        if *cached == key {
            return Ok(config.clone());
        }
    }
    let config = Arc::new(load_node_config(worker)?);
    *cache = Some((key, config.clone()));
    Ok(config)
}

fn load_node_config(worker: &Worker) -> Result<Config> {
    Ok(opencoder_core::agent::scope::with_root_sync(None, || {
        Config::load(&crate::brain::workdir::node_workdir(worker))
    })?)
}

/// Release per-execution worker state at a terminal point (where `active`
/// drops the execution). Gate entries survive only while a caller still
/// holds a clone of the gate (the map's own Arc counts as one), so in-flight
/// gated sections keep working; removing the maintenance registration lets
/// its Drop free the process-global extension slot.
pub(crate) async fn release_execution_state(inner: &Inner, id: &str) {
    inner
        .lifecycle_gates
        .lock()
        .await
        .retain(|_, gate| Arc::strong_count(gate) > 1);
    inner
        .preparation_gates
        .lock()
        .await
        .retain(|_, gate| Arc::strong_count(gate) > 1);
    inner
        .maintenance
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
}

struct ConfiguredClient(Config);
impl ChatStream for ConfiguredClient {
    fn chat_stream(
        &self,
        request: opencoder_llm::ChatRequest,
    ) -> Result<tokio::sync::mpsc::Receiver<opencoder_llm::LlmEvent>> {
        let ep = self.0.resolve_endpoint()?;
        opencoder_llm::ChatClient::from_config(&self.0, &ep)?.chat_stream(
            opencoder_brain::activation::configured_request(&self.0, request),
        )
    }
}

#[cfg(test)]
mod tests;
