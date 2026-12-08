//! CLI dispatch for the `session` subcommand (the `config` and `models`
//! subcommands live in `config_cmd.rs`).
//!
//! `session list|show|delete` reads the turso store — shared with P3 resume.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};

use opencoder_store::{
    export_bundle, import_bundle, read_bundle, write_bundle, SessionFilter, SessionMeta, Store,
    TursoStore,
};

use crate::{Cli, SessionSub};

/// `session list|show|export` only read. They open the store read-only so a
/// live TUI or `run` owning the same database is never displaced, and they
/// never create the database just to report that it is empty.
fn reads_only(sub: &SessionSub) -> bool {
    matches!(
        sub,
        SessionSub::List | SessionSub::Show { .. } | SessionSub::Export { .. }
    )
}

pub async fn session_dispatch(sub: &SessionSub, cli: &Cli) -> Result<()> {
    let workdir = current_workdir(cli)?;
    if reads_only(sub) {
        let Some(store) = open_reader_store(&workdir).await? else {
            return match sub {
                SessionSub::List => {
                    println!("(no sessions for this workdir)");
                    Ok(())
                }
                SessionSub::Show { id, .. } | SessionSub::Export { id, .. } => {
                    Err(anyhow!("session not found: {id}"))
                }
                _ => unreachable!("only list, show and export open read-only"),
            };
        };
        return inspect(&store, &database_for(&workdir), read_session(&store, sub)).await;
    }
    let store = open_store(&workdir).await?;
    match sub {
        SessionSub::Delete { id } => {
            store.delete_session(id).await?;
            println!("deleted {id}");
            Ok(())
        }
        SessionSub::Import { input } => {
            let mut file = std::fs::File::open(input).with_context(|| "open bundle file")?;
            let bundle = read_bundle(&mut file)?;
            let id = import_bundle(&store, &bundle, None).await?;
            println!(
                "imported session {id} ({} messages, {} subagents)",
                bundle.messages.len(),
                bundle.subagents.len()
            );
            println!("continue with: opencoder --session {id}");
            Ok(())
        }
        // `reads_only` returned above, so the reading subcommands never reach
        // the writable store this match dispatches from.
        _ => unreachable!("only delete and import open the store for writing"),
    }
}

/// The read-only arms of `session`: list, show (text or JSON) and export.
async fn read_session(store: &TursoStore, sub: &SessionSub) -> Result<()> {
    match sub {
        SessionSub::List => {
            let items = store
                .list_sessions(&SessionFilter {
                    limit: 50,
                    ..Default::default()
                })
                .await?;
            if items.is_empty() {
                println!("(no sessions for this workdir)");
                return Ok(());
            }
            for it in items {
                let title = it.title.unwrap_or_else(|| "(untitled)".into());
                println!("{}\t{}\t{}", it.id, title, it.preview);
            }
            Ok(())
        }
        SessionSub::Show { id, json } => {
            if *json {
                return show_session_json(store, id).await;
            }
            // Match the JSON path: a missing session is an error, not an
            // empty (silent) listing.
            if store.get_session(id).await?.is_none() {
                anyhow::bail!("session not found: {id}");
            }
            for m in store.load_messages(id).await? {
                println!("{}", show_message_line(&m));
            }
            Ok(())
        }
        SessionSub::Export { id, out } => {
            let bundle = export_bundle(store, id).await?;
            let path = out
                .clone()
                .unwrap_or_else(|| format!("{id}.opencoder").into());
            let mut file = std::fs::File::create(&path)
                .with_context(|| format!("create {}", path.display()))?;
            write_bundle(&bundle, &mut file)?;
            let sub_count = bundle.subagents.len();
            println!("exported {id} ({sub_count} subagents) → {}", path.display());
            Ok(())
        }
        SessionSub::Delete { .. } | SessionSub::Import { .. } => {
            unreachable!("delete and import open the store for writing")
        }
    }
}

/// Build the full session JSON value: meta (incl. compaction summary) + all
/// message blocks (Text/Reasoning/ToolUse/ToolResult) + subagent task records
/// (status/result/ok). Extracted from `show_session_json` so the shape is
/// unit-testable without capturing stdout.
pub(crate) async fn build_session_json(store: &TursoStore, id: &str) -> Result<serde_json::Value> {
    let meta = store
        .get_session(id)
        .await?
        .ok_or_else(|| anyhow!("session not found: {id}"))?;
    // A clear-context boundary (`/act_clear_context`) persists internal
    // markers in handoff_plan so resume can rebuild the fresh-start marker
    // or the last-say seed message. The blank sentinel is redacted entirely;
    // a seed marker is stripped to its preserved text. Raw markers must
    // never be output (handoff_seq still records that a boundary exists).
    let meta = SessionMeta {
        handoff_plan: meta.handoff_plan.and_then(|p| {
            if opencoder_session::is_clear_context_seed(&p) {
                Some(opencoder_session::clear_seed_text(&p).to_string())
            } else {
                (!opencoder_session::is_clear_context_handoff(&p)).then_some(p)
            }
        }),
        ..meta
    };
    let messages = store.load_messages(id).await?;
    let subagent_tasks = store.list_subagent_tasks(id).await?;
    Ok(serde_json::json!({
        "meta": meta,
        "messages": messages,
        "subagent_tasks": subagent_tasks,
    }))
}

/// Emit full session state as JSON (see `build_session_json`). Machine-readable
/// surface for deep e2e assertions, decoupled from storage internals.
async fn show_session_json(store: &TursoStore, id: &str) -> Result<()> {
    let body = build_session_json(store, id).await?;
    println!("{}", serde_json::to_string_pretty(&body)?);
    Ok(())
}

/// The working directory a command operates on: `--workdir` when given,
/// else the process cwd.
pub(crate) fn current_workdir(cli: &Cli) -> Result<PathBuf> {
    if let Some(w) = &cli.workdir {
        return Ok(w.clone());
    }
    std::env::current_dir().context("get current dir")
}

pub(crate) async fn open_store(workdir: &Path) -> Result<TursoStore> {
    let data_dir = opencoder_core::data_dir_for(workdir);
    tokio::fs::create_dir_all(&data_dir).await.ok();
    TursoStore::open(data_dir.join("opencoder.db")).await
}

/// The per-workdir database the `session` and `todos` commands open.
pub(crate) fn database_for(workdir: &Path) -> PathBuf {
    opencoder_core::data_dir_for(workdir).join("opencoder.db")
}

/// Read-only store for the inspecting commands; `None` when the workdir has
/// no database yet, which for those commands simply means "nothing to show".
pub(crate) async fn open_reader_store(workdir: &Path) -> Result<Option<TursoStore>> {
    let database = database_for(workdir);
    if !database.is_file() {
        return Ok(None);
    }
    TursoStore::open_reader(&database).await.map(Some)
}

/// Run one read of a read-only command against `store`, the database file at
/// `database`. A reader never migrates, so a store whose schema predates this
/// build's queries fails on that read with the engine's raw "no such column"
/// error; such a failure is reported with the recorded schema version and the
/// remedy instead. Any other failure (current schema: a missing row, I/O) is
/// returned unchanged.
pub(crate) async fn inspect<T, Fut>(store: &TursoStore, database: &Path, read: Fut) -> Result<T>
where
    Fut: std::future::Future<Output = Result<T>>,
{
    match read.await {
        Ok(value) => Ok(value),
        Err(error) => match recorded_schema_version(store).await {
            Some(version) if version >= opencoder_store::turso_store::schema_watermark() => {
                Err(error)
            }
            found => Err(error.context(older_schema(database, found))),
        },
    }
}

/// The schema version the last writer recorded in `store`; `None` when there
/// is none to read (no `schema_version` table yet, or the probe itself fails).
async fn recorded_schema_version(store: &TursoStore) -> Option<i64> {
    let conn = store.conn().await.ok()?;
    let mut rows = conn
        .query("SELECT version FROM schema_version LIMIT 1", ())
        .await
        .ok()?;
    rows.next().await.ok()??.get::<i64>(0).ok()
}

/// Wording for a read that failed on a store older than this build: what was
/// found, why a reader cannot fix it, and the command that does.
fn older_schema(database: &Path, found: Option<i64>) -> String {
    let recorded = match found {
        Some(version) => format!("has schema version {version}"),
        None => "records no schema version".to_string(),
    };
    format!(
        "store {} {recorded}, older than this build reads (v{}); read-only commands never \
         migrate it. Open it once with a writer of this build (start `opencoder tui` in that \
         workdir) to migrate it, then retry",
        database.display(),
        opencoder_store::turso_store::schema_watermark()
    )
}

/// One transcript line for `session show`: role tag plus the message text.
/// Echo contract: prefer the verbatim `display` (raw user input, `$skill`
/// tokens included); fall back to the recorded blocks for legacy rows.
fn show_message_line(m: &opencoder_core::Message) -> String {
    let text = m.display.clone().unwrap_or_else(|| m.text());
    format!("[{:?}] {}", m.role, text)
}

#[cfg(test)]
mod tests {
    use opencoder_core::{ContentBlock, Message, Role};

    /// Only the inspecting arms open the store read-only; delete and import
    /// are writers and keep the default open.
    #[test]
    fn only_list_show_and_export_open_the_store_read_only() {
        use super::SessionSub;
        let reading = [
            SessionSub::List,
            SessionSub::Show {
                id: "s1".into(),
                json: true,
            },
            SessionSub::Export {
                id: "s1".into(),
                out: None,
            },
        ];
        assert!(reading.iter().all(super::reads_only));
        assert!(!super::reads_only(&SessionSub::Delete { id: "s1".into() }));
        assert!(!super::reads_only(&SessionSub::Import {
            input: "bundle.opencoder".into()
        }));
    }

    /// A read that fails on an old schema names the store, the version found,
    /// the one this build reads and the writer command that migrates it; a
    /// store without a recorded version is described as such, never as v0.
    #[test]
    fn older_schema_message_is_actionable() {
        let path = std::path::Path::new("/data/opencoder.db");
        let versioned = super::older_schema(path, Some(3));
        assert!(versioned.contains("/data/opencoder.db"), "{versioned}");
        assert!(versioned.contains("has schema version 3"), "{versioned}");
        assert!(
            versioned.contains(&format!(
                "v{}",
                opencoder_store::turso_store::schema_watermark()
            )),
            "{versioned}"
        );
        assert!(versioned.contains("opencoder tui"), "{versioned}");
        assert!(versioned.contains("read-only"), "{versioned}");

        let unversioned = super::older_schema(path, None);
        assert!(
            unversioned.contains("records no schema version"),
            "{unversioned}"
        );
        assert!(!unversioned.contains("version 0"), "{unversioned}");
    }

    /// Echo contract for the `session show` text view: the verbatim display
    /// text wins; a legacy row without `display` falls back to `text()`.
    #[test]
    fn show_message_line_prefers_display_then_blocks() {
        let mut m = Message::user("m1", " fix the bug");
        m.display = Some("$review fix the bug".into());
        assert_eq!(super::show_message_line(&m), "[User] $review fix the bug");

        let legacy = Message::user("m2", "legacy prompt");
        assert_eq!(super::show_message_line(&legacy), "[User] legacy prompt");

        let mut tool = Message {
            provider_state: None,
            id: "m3".into(),
            role: Role::Assistant,
            blocks: vec![ContentBlock::text("done")],
            model: None,
            agent: None,
            usage: Default::default(),
            created_at: 0,
            synthetic: false,
            display: None,
        };
        tool.display = Some("kept".into());
        assert_eq!(super::show_message_line(&tool), "[Assistant] kept");
    }

    #[tokio::test]
    async fn build_session_json_emits_meta_messages_and_subagent_tasks() {
        use super::build_session_json;
        use opencoder_core::{ContentBlock, Message, Role};
        use opencoder_store::{SessionMeta, Store, TursoStore};

        let store = TursoStore::open_memory().await.unwrap();
        store
            .create_session(&SessionMeta {
                id: "s1".into(),
                title: Some("t".into()),
                agent: Some("act".into()),
                model: Some("m".into()),
                workdir_hash: None,
                created_at: 0,
                updated_at: 0,
                summary: None,
                summary_seq: None,
                summary_images: vec![],
                handoff_seq: None,
                handoff_plan: None,
                skill: None,
                task_type: None,
                requirement: None,
                kind: None,
            })
            .await
            .unwrap();
        let msg = Message {
            provider_state: None,
            display: None,
            id: "m1".into(),
            role: Role::Assistant,
            blocks: vec![
                ContentBlock::Text {
                    text: "hello".into(),
                },
                ContentBlock::ToolUse {
                    id: "tu1".into(),
                    name: "bash".into(),
                    input: serde_json::json!({"command": "ls"}),
                },
            ],
            model: None,
            agent: None,
            usage: Default::default(),
            created_at: 0,
            synthetic: false,
        };
        store.append_message("s1", &msg).await.unwrap();

        let body = build_session_json(&store, "s1").await.unwrap();
        assert_eq!(body["meta"]["id"], "s1", "meta.id must round-trip");
        let messages = body["messages"].as_array().expect("messages is array");
        assert_eq!(messages.len(), 1, "one message persisted");
        // Tool-use block survives — NOT filtered to text (the whole point of --json).
        let blocks = messages[0]["blocks"].as_array().expect("blocks is array");
        assert_eq!(blocks.len(), 2, "both content blocks present");
        assert_eq!(blocks[1]["kind"], "tool_use");
        assert_eq!(blocks[1]["name"], "bash");
        assert_eq!(
            body["subagent_tasks"].as_array().unwrap().len(),
            0,
            "no subagent tasks"
        );
    }

    #[tokio::test]
    async fn build_session_json_redacts_clear_context_sentinel() {
        use super::build_session_json;
        use opencoder_store::{SessionMeta, Store, TursoStore};

        let store = TursoStore::open_memory().await.unwrap();
        store
            .create_session(&SessionMeta {
                id: "redact-s1".into(),
                agent: Some("act".into()),
                model: Some("m".into()),
                handoff_seq: Some(1),
                // Exactly what control_cmd::ClearContext persists as the
                // resume-reconstruction boundary marker.
                handoff_plan: Some("<<OPENCODER_CLEAR_CONTEXT_MARKER>>".into()),
                created_at: 0,
                updated_at: 0,
                ..Default::default()
            })
            .await
            .unwrap();

        let body = build_session_json(&store, "redact-s1").await.unwrap();
        let raw = serde_json::to_string(&body).unwrap();
        assert!(
            !raw.contains("<<OPENCODER_CLEAR_CONTEXT_MARKER>>"),
            "sentinel must never be output, got: {raw}"
        );
        assert_eq!(body["meta"]["handoff_seq"], 1, "boundary still visible");
        assert!(
            body["meta"].get("handoff_plan").is_none(),
            "sentinel redacted to None so the marker is never printed"
        );
    }

    #[tokio::test]
    async fn build_session_json_errors_on_missing_session() {
        use super::build_session_json;
        use opencoder_store::TursoStore;

        let store = TursoStore::open_memory().await.unwrap();
        let err = build_session_json(&store, "does-not-exist").await;
        assert!(err.is_err(), "missing session must error, not empty output");
    }
}
