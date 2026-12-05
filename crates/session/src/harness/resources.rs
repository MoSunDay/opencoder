//! Materialize the selected agent resources inside the execution workspace.
use crate::SessionState;
use anyhow::{Context, Result, ensure};
use opencoder_core::{Agent, AgentKind, AgentMode, ToolFilter, agent};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const RESOURCE_INDEX: &str = "\n\n## Agent resource files\nRead referenced files from these exact paths. Resolve their relative links from the containing file. Execute tool scripts using the listed absolute paths if shell startup changes PATH.\n";

/// Stable instructions exclude the per-session materialized path index.
pub fn instruction_text(prompt: &str) -> &str {
    prompt
        .rsplit_once(RESOURCE_INDEX)
        .map_or(prompt, |(text, _)| text)
}

pub fn invalidate_native(session: &mut SessionState) {
    if session.harness.harness == opencoder_core::harness::Harness::Opencoder {
        session.agent.prompt = instruction_text(&session.agent.prompt).to_owned();
        session.harness.resource_root = None;
    }
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    name: String,
    kind: AgentKind,
    mode: AgentMode,
    description: String,
    prompt: String,
    tools: ToolFilter,
    tools_path: Vec<PathBuf>,
    skill_roots: Vec<PathBuf>,
}

pub fn restore_agent(root: &Path) -> Result<Agent> {
    let s: Snapshot = serde_json::from_slice(&std::fs::read(root.join("snapshot.json"))?)?;
    Ok(Agent {
        name: s.name,
        kind: s.kind,
        mode: s.mode,
        description: s.description,
        prompt: s.prompt,
        tools: s.tools,
    })
}

pub async fn prepare(session: &mut SessionState) -> Result<()> {
    if let Some(root) = &session.harness.resource_root {
        let s: Snapshot = serde_json::from_slice(
            &std::fs::read(root.join("snapshot.json"))
                .context("agent resource snapshot missing")?,
        )?;
        if s.name != session.agent.name {
            session.harness.resource_root = None;
            // One-level recursion (the cleared root takes the card path).
            // Boxed: an async fn may not call itself unboxed.
            return Box::pin(prepare(session)).await;
        }
        session.agent.prompt = s.prompt;
        session.tools_path = s.tools_path;
        session.skill_roots = s.skill_roots;
        return Ok(());
    }
    let card: Option<agent::AgentMeta> = match agent::agent_dir(&session.agent.name) {
        Some(dir) => match std::fs::read(dir.join("meta.json")) {
            Ok(bytes) => Some(
                serde_json::from_slice(&bytes).context("invalid agent resource card or harness")?,
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        },
        None => None,
    };
    if card.is_none() && session.harness.harness == opencoder_core::harness::Harness::Opencoder {
        return Ok(());
    }
    // Everything below is blocking FS/process IO (workspace canonicalize,
    // `git rev-parse`, recursive copy tree). Materialize on the blocking pool
    // so async callers — notably the bare-switch control path, which must
    // stay latency-free — do not stall the worker runtime.
    let plan = MaterializePlan {
        workdir: session.working_dir.clone(),
        session_id: session.id.clone(),
        agent: session.agent.clone(),
        tools_path: session.tools_path.clone(),
        card,
    };
    // The agents root is a task-local; a blocking-pool thread does not
    // inherit it, so carry the caller's root into the closure explicitly.
    let scope = agent::scope::current_root();
    // The blocking pool cannot be cancelled: dropping this future (cancel,
    // timeout) leaves the closure running to completion, and its final
    // rename would leave a runtime directory no session references. The
    // guard marks the in-flight root abandoned on drop, so the closure (after
    // its rename) and the next sweep both know to reclaim it.
    let abandoned = Arc::new(AtomicBool::new(false));
    let _drop_guard = AbandonOnDrop(Arc::clone(&abandoned));
    let (s, root) = tokio::task::spawn_blocking(move || {
        agent::scope::with_root_sync(scope, || materialize(plan, abandoned))
    })
    .await
    .map_err(|error| anyhow::anyhow!("agent resource materialization failed: {error}"))??;
    claim_root(&root);
    session.agent.prompt = s.prompt;
    session.tools_path = s.tools_path;
    session.skill_roots = s.skill_roots;
    session.harness.resource_root = Some(root);
    Ok(())
}

/// A runtime root handed out by [`materialize`] that no session has claimed
/// yet. `root` is registered BEFORE anything is created, so an awaiter dropped
/// at any point still leaves a trace; `abandoned` is flipped by the awaiter's
/// [`AbandonOnDrop`] guard. Process-local by design: a crash loses the ledger
/// exactly like the in-flight directory itself.
struct PendingRoot {
    root: PathBuf,
    abandoned: Arc<AtomicBool>,
}

static PENDING_ROOTS: OnceLock<Mutex<Vec<PendingRoot>>> = OnceLock::new();

fn pending_roots() -> &'static Mutex<Vec<PendingRoot>> {
    PENDING_ROOTS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Record `root` as materializing under `abandoned` (called by the blocking
/// closure right before it creates the directory).
fn register_pending(root: PathBuf, abandoned: Arc<AtomicBool>) {
    pending_roots()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(PendingRoot { root, abandoned });
}

/// The awaiter took ownership: the root is no longer a reclaim candidate.
fn claim_root(root: &Path) {
    pending_roots()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|pending| pending.root != root);
}

/// Remove the directories of abandoned, unclaimed roots. Entries whose
/// awaiter is still alive stay untouched: a concurrent session may be in the
/// middle of its own materialization. Missing directories are fine (the
/// closure failed before its rename); other removal failures only log — a
/// sweep must never fail the materialization it precedes.
fn reclaim_abandoned() {
    let mut pending = pending_roots().lock().unwrap_or_else(|e| e.into_inner());
    let mut kept = Vec::with_capacity(pending.len());
    for entry in pending.drain(..) {
        if !entry.abandoned.load(Ordering::SeqCst) {
            kept.push(entry);
            continue;
        }
        if let Err(error) = std::fs::remove_dir_all(&entry.root) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(
                    root = %entry.root.display(),
                    error = %error,
                    "agent resource runtime directory left by a cancelled materialization could not be reclaimed"
                );
            }
        }
    }
    *pending = kept;
}

/// Marks the in-flight root abandoned when the awaiting future is dropped.
struct AbandonOnDrop(Arc<AtomicBool>);

impl Drop for AbandonOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Inputs for the blocking-pool materialization: an owned snapshot of the
/// session fields the staging copy reads.
struct MaterializePlan {
    workdir: PathBuf,
    session_id: String,
    agent: Agent,
    tools_path: Vec<PathBuf>,
    card: Option<agent::AgentMeta>,
}

/// The FS-heavy half of [`prepare`]: workspace canonicalize, git-exclude
/// probe, staging copy tree + atomic rename. Pure blocking IO — runs on the
/// blocking pool only. `abandoned` is the awaiter's drop flag: a root whose
/// awaiter is gone by the time of the final rename is removed at once instead
/// of waiting for the next sweep.
fn materialize(plan: MaterializePlan, abandoned: Arc<AtomicBool>) -> Result<(Snapshot, PathBuf)> {
    // Reclaim roots orphaned by earlier cancelled materializations before
    // adding a new one (blocking pool: the removals are FS IO).
    reclaim_abandoned();
    let MaterializePlan {
        workdir: raw_workdir,
        session_id,
        agent,
        tools_path: session_tools_path,
        card,
    } = plan;
    let workdir = std::fs::canonicalize(&raw_workdir)?;
    let root = workdir
        .join(".opencoder/runtime")
        .join(&session_id)
        .join(&agent.name)
        .join(ulid::Ulid::new().to_string());
    for ancestor in root.ancestors().take_while(|p| *p != workdir) {
        match std::fs::symlink_metadata(ancestor) {
            Ok(meta) => ensure!(
                !meta.file_type().is_symlink(),
                "runtime resource path cannot be a symlink"
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    exclude_runtime_from_git(&raw_workdir)?;
    // Registered before anything is created: a drop from here on leaves a
    // trace the sweep can act on.
    register_pending(root.clone(), Arc::clone(&abandoned));
    std::fs::create_dir_all(root.parent().context("snapshot parent missing")?)?;
    let staging = root.with_extension(format!("staging-{}", ulid::Ulid::new()));
    std::fs::create_dir(&staging)?;
    let result = (|| -> Result<Snapshot> {
        let mut index = String::from(RESOURCE_INDEX);
        let mut tools_path = Vec::new();
        let mut skill_roots = Vec::new();
        if let Some(card) = card {
            for (category, name) in [
                ("prompts", card.current.prompt),
                ("skills", card.current.skills),
                ("tools", card.current.tools),
                ("memory", card.current.memory),
            ] {
                if let Some(name) = name {
                    let source = agent::resource_current_version_dir(category, &name)
                        .with_context(|| format!("agent resource missing: {category}/{name}"))?;
                    let relative = PathBuf::from(category)
                        .join(name)
                        .join(source.file_name().context("resource version missing")?);
                    copy_tree(&source, &staging.join(&relative))?;
                    let path = root.join(&relative);
                    index.push_str(&format!("- {category}: {}\n", path.display()));
                    if category == "tools" {
                        tools_path.push(path.clone());
                    }
                    if category == "skills" {
                        skill_roots.push(path);
                    }
                }
            }
        }
        for source in &session_tools_path {
            let resource = source
                .parent()
                .and_then(Path::file_name)
                .context("tool resource name missing")?;
            let version = source.file_name().context("tool version missing")?;
            let relative = PathBuf::from("tools").join(resource).join(version);
            let path = root.join(&relative);
            if !tools_path.contains(&path) {
                copy_tree(source, &staging.join(&relative))?;
                index.push_str(&format!("- tools: {}\n", path.display()));
                tools_path.push(path);
            }
        }
        let s = Snapshot {
            name: agent.name.clone(),
            kind: agent.kind,
            mode: agent.mode,
            description: agent.description.clone(),
            prompt: format!("{}{}", agent.prompt, index),
            tools: agent.tools.clone(),
            tools_path,
            skill_roots,
        };
        std::fs::write(
            staging.join("snapshot.json"),
            serde_json::to_vec_pretty(&s)?,
        )?;
        std::fs::rename(&staging, &root)?;
        Ok(s)
    })();
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    let s = match result {
        Ok(s) => s,
        Err(error) => {
            // Nothing was renamed into place, so the root never came to be:
            // drop the ledger entry instead of leaving a sweep a no-op.
            claim_root(&root);
            return Err(error);
        }
    };
    if abandoned.load(Ordering::SeqCst) {
        // The awaiter was dropped (cancel/timeout): nobody will ever claim
        // this root, so remove it now rather than leaving it for the sweep.
        claim_root(&root);
        if let Err(error) = std::fs::remove_dir_all(&root) {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(error.into());
            }
        }
        anyhow::bail!("agent resource materialization abandoned: the awaiting session was dropped");
    }
    Ok((s, root))
}

fn copy_tree(source: &Path, target: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(source)?;
    ensure!(
        !meta.file_type().is_symlink(),
        "agent resource cannot be a symlink: {}",
        source.display()
    );
    if meta.is_dir() {
        std::fs::create_dir_all(target)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy_tree(&entry.path(), &target.join(entry.file_name()))?;
        }
    } else {
        ensure!(meta.is_file(), "agent resource must be a regular file");
        std::fs::copy(source, target)?;
        std::fs::set_permissions(target, meta.permissions())?;
    }
    Ok(())
}

fn exclude_runtime_from_git(workdir: &Path) -> Result<()> {
    let result = std::process::Command::new("git")
        .args(["rev-parse", "--git-path", "info/exclude"])
        .current_dir(workdir)
        .stderr(std::process::Stdio::null())
        .output();
    let result = match result {
        Ok(result) => result,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if !result.status.success() {
        return Ok(());
    }
    let path = workdir.join(String::from_utf8(result.stdout)?.trim());
    let mut text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let rule = "**/.opencoder/runtime/";
    if !text.lines().any(|line| line == rule) {
        text.push_str(&format!("\n{rule}\n"));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        opencoder_core::atomic_write(&path, text.as_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "resources_tests.rs"]
mod tests;
