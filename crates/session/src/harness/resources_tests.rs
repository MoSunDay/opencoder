//! Tests for the cancelled-materialization reclaim in [`super`]: the
//! blocking pool cannot be cancelled, so a dropped awaiter must leave no
//! runtime directory behind (#29) — neither through the closure's own
//! post-rename check nor through the sweep the next materialization runs.

use super::*;
use opencoder_core::Config;
use opencoder_llm::{ChatStream, MockChatClient};
use std::sync::Arc;

/// Agents root with one resolvable file agent (`worker`) whose only resource
/// is the `soul-set` prompts pool, plus the session/workdir pair a
/// materialization needs. Returned paths are absolute (canonical) where the
/// materialized tree hangs off them.
fn fixture() -> (tempfile::TempDir, tempfile::TempDir, SessionState) {
    let agents = tempfile::tempdir().unwrap();
    let pool = agents.path().join("prompts").join("soul-set");
    std::fs::create_dir_all(pool.join("v1")).unwrap();
    std::fs::write(pool.join("v1").join("soul.md"), "Worker soul.").unwrap();
    std::fs::write(
        pool.join("meta.json"),
        r#"{"name":"soul-set","current":1,"history":[1]}"#,
    )
    .unwrap();
    std::fs::create_dir_all(agents.path().join("worker")).unwrap();
    std::fs::write(
        agents.path().join("worker").join("meta.json"),
        r#"{"name":"worker","current":{"prompt":"soul-set"}}"#,
    )
    .unwrap();
    let workdir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.agent.agents_dir = Some(agents.path().to_path_buf());
    // The session runs the file agent so `prepare` materializes its card.
    let session = agent::scope::with_root_sync(Some(agents.path().to_path_buf()), || {
        SessionState::new(
            "resources-test",
            agent::resolve_agent("worker").expect("fixture agent must resolve"),
            cfg,
            Arc::new(MockChatClient::new()) as Arc<dyn ChatStream>,
            workdir.path().to_path_buf(),
        )
    });
    (agents, workdir, session)
}

/// The plan `prepare` would hand to the blocking closure for `session`.
fn plan_for(session: &SessionState) -> MaterializePlan {
    let card = agent::agent_dir("worker")
        .expect("fixture agents root in scope")
        .join("meta.json");
    MaterializePlan {
        workdir: session.working_dir.clone(),
        session_id: session.id.clone(),
        agent: session.agent.clone(),
        tools_path: session.tools_path.clone(),
        card: Some(serde_json::from_slice(&std::fs::read(card).unwrap()).unwrap()),
    }
}

/// `<workdir>/.opencoder/runtime`: every root a fixture workdir's
/// materializations register hangs off this prefix.
fn runtime_prefix(workdir: &Path) -> PathBuf {
    std::fs::canonicalize(workdir)
        .unwrap()
        .join(".opencoder")
        .join("runtime")
}

/// `<workdir>/.opencoder/runtime/<session>/<agent>/`: every materialized or
/// orphaned root of this agent lives here.
fn agent_runtime_dir(workdir: &Path, session_id: &str, agent: &str) -> PathBuf {
    runtime_prefix(workdir).join(session_id).join(agent)
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Ledger roots under `prefix`. The ledger is process-global and the tests
/// run in parallel, so every assertion is scoped to the roots the test itself
/// created — an unscoped `is_empty()` sees other tests' in-flight entries.
fn ledger_under(prefix: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = pending_roots()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|pending| pending.root.starts_with(prefix))
        .map(|pending| pending.root.clone())
        .collect();
    roots.sort();
    roots
}

/// Flip the abandon flag of `root`'s ledger entry — what the awaiter's drop
/// guard does to an entry that is still registered. Only that entry is
/// touched: the parallel tests own the others.
fn abandon(root: &Path) {
    pending_roots()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|pending| pending.root == root)
        .unwrap_or_else(|| panic!("{:?} must be registered before it can be abandoned", root))
        .abandoned
        .store(true, Ordering::SeqCst);
}

fn flag(value: bool) -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(value))
}

fn with_agents<T>(agents: &Path, f: impl FnOnce() -> T) -> T {
    agent::scope::with_root_sync(Some(agents.to_path_buf()), f)
}

/// A root materialized under an awaiter that is already gone is removed by
/// the closure itself right after its final rename, and leaves no ledger
/// entry behind.
#[test]
fn abandoned_awaiter_removes_the_root_after_rename() {
    let (agents, workdir, session) = fixture();
    let error = match with_agents(agents.path(), || {
        materialize(plan_for(&session), flag(true))
    }) {
        Ok(_) => panic!("an abandoned materialization must not hand out the root"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("abandoned"),
        "distinctive error: {error}"
    );
    let dir = agent_runtime_dir(workdir.path(), &session.id, "worker");
    assert!(dir.is_dir(), "the parent directory was still created");
    assert!(
        entries(&dir).is_empty(),
        "no root and no staging left behind: {:?}",
        entries(&dir)
    );
    assert!(
        ledger_under(&runtime_prefix(workdir.path())).is_empty(),
        "the reclaimed root must not stay in the ledger"
    );
}

/// The drop guard behind the abandon flag: dropping the awaiting future's
/// guard (what a cancel/timeout does) flips the flag the closure reads.
#[test]
fn abandon_guard_flips_the_flag_on_drop() {
    let abandoned = flag(false);
    {
        let _guard = AbandonOnDrop(Arc::clone(&abandoned));
        assert!(!abandoned.load(Ordering::SeqCst));
    }
    assert!(abandoned.load(Ordering::SeqCst));
}

/// The sweep removes only abandoned, unclaimed roots: a live awaiter's entry
/// (concurrent materialization) and its directory survive untouched, and a
/// directory that never came to be (closure failed before its rename) is
/// simply dropped from the ledger.
#[test]
fn sweep_reclaims_only_abandoned_roots() {
    let orphan = tempfile::tempdir().unwrap();
    let live = tempfile::tempdir().unwrap();
    let never_created = tempfile::tempdir().unwrap();
    let gone = never_created.path().join("runtime").join("root");
    register_pending(orphan.path().to_path_buf(), flag(true));
    let live_flag = flag(false);
    let live_root = live.path().to_path_buf();
    register_pending(live_root.clone(), Arc::clone(&live_flag));
    register_pending(gone.clone(), flag(true));

    reclaim_abandoned();

    assert!(!orphan.path().exists(), "abandoned root reclaimed");
    assert!(live.path().is_dir(), "live awaiter's root untouched");
    assert!(
        ledger_under(orphan.path()).is_empty(),
        "the reclaimed entry is gone: {:?}",
        ledger_under(orphan.path())
    );
    assert_eq!(
        ledger_under(live.path()),
        vec![live_root.clone()],
        "only the live entry stays"
    );
    assert!(
        ledger_under(&gone).is_empty(),
        "never-created root dropped from the ledger"
    );
    assert!(!gone.exists(), "never-created root stays absent");

    // The live awaiter is dropped later: the next sweep reclaims it.
    live_flag.store(true, Ordering::SeqCst);
    reclaim_abandoned();
    assert!(!live.path().exists(), "now abandoned -> reclaimed");
    assert!(
        ledger_under(live.path()).is_empty(),
        "nothing of this test left in the ledger"
    );
}

/// End-to-end through `prepare`: a root left unclaimed by an awaiter dropped
/// after the closure's final check (the window the closure cannot see) is
/// reclaimed by the next materialization, which then claims its own root.
#[tokio::test]
async fn next_prepare_sweeps_the_orphan_a_dropped_awaiter_left() {
    let (agents, workdir, mut session) = fixture();
    let scope = runtime_prefix(workdir.path());
    let orphan = with_agents(agents.path(), || {
        materialize(plan_for(&session), flag(false)).unwrap().1
    });
    assert!(orphan.is_dir(), "orphan materialized");
    assert_eq!(
        ledger_under(&scope),
        vec![orphan.clone()],
        "orphan unclaimed in the ledger"
    );
    // The awaiter dropped before claiming: flip its flag like the guard does.
    abandon(&orphan);

    agent::scope::with_root(Some(agents.path().to_path_buf()), prepare(&mut session))
        .await
        .unwrap();
    let own_root = session.harness.resource_root.clone().unwrap();
    assert!(!orphan.exists(), "the orphan was reclaimed by the sweep");
    assert!(own_root.is_dir(), "the new materialization is intact");
    assert_ne!(own_root, orphan, "a fresh root, not the orphan reused");
    assert!(
        ledger_under(&scope).is_empty(),
        "the new root was claimed by its awaiter"
    );
    assert_eq!(session.agent.name, "worker", "prepare keeps the agent");
    assert!(
        session.agent.prompt.ends_with(&format!(
            "- prompts: {}/prompts/soul-set/v1\n",
            own_root.display()
        )),
        "resource index points at the claimed root"
    );
}

/// The real cancellation shape: a single blocking thread is held busy, so
/// `prepare`'s closure is queued when its awaiting task is aborted. The
/// closure then runs to completion with nobody waiting — and must remove the
/// root it just renamed instead of leaving an orphan.
#[test]
fn closure_queued_behind_a_dropped_awaiter_leaves_no_orphan() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let (agents, workdir, mut session) = fixture();
        let dir = agent_runtime_dir(workdir.path(), &session.id, "worker");
        assert!(!dir.exists(), "fixture starts without a runtime tree");

        // Occupy the only blocking thread until released.
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let blocker = tokio::task::spawn_blocking(move || {
            started_tx.send(()).unwrap();
            release_rx.recv().ok();
        });
        started_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("blocker must occupy the blocking thread");

        let agents_path = agents.path().to_path_buf();
        let task = tokio::spawn(async move {
            agent::scope::with_root(Some(agents_path), prepare(&mut session)).await
        });
        // Let the task run up to `spawn_blocking` (its closure queues behind
        // the blocker; nothing of the tree exists yet), then cancel it.
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        task.abort();
        assert!(
            task.await.unwrap_err().is_cancelled(),
            "awaiting task dropped"
        );

        release_tx.send(()).unwrap();
        blocker.await.unwrap();
        // Single blocking thread, FIFO queue: once this returns, the queued
        // materialization has completed.
        tokio::task::spawn_blocking(|| ()).await.unwrap();

        assert!(dir.is_dir(), "the closure did run to its rename step");
        assert!(
            entries(&dir).is_empty(),
            "the orphaned root was reclaimed: {:?}",
            entries(&dir)
        );
        assert!(
            ledger_under(&runtime_prefix(workdir.path())).is_empty(),
            "nothing left to sweep"
        );
    });
}
