//! Replay persisted `bg_shells` records into `ChatView` alongside subagent
//! cards, preserving compaction-fold placement (records started at or before
//! the newest compaction summary splice ABOVE `ChatBlock::Compaction` so
//! `collapse_subagents_above_compaction()` folds them by default; newer
//! records append BELOW the summary and stay expanded).

use std::sync::Arc;

use opencoder_core::Message;
use opencoder_store::{BgShellRecord, BgShellStatus, Store};

use crate::chat::{short, subagent_summary_preview, ChatBlock, ChatView};

/// Convert a durable `BgShellRecord` into its transcript `ChatBlock::BgShell`.
pub(super) fn bg_record_to_block(rec: &BgShellRecord) -> ChatBlock {
    let (done, ok, cancelled) = match rec.status {
        BgShellStatus::Running => (false, false, false),
        BgShellStatus::Completed => (true, true, false),
        BgShellStatus::Failed => (true, false, false),
        BgShellStatus::Cancelled => (true, false, true),
    };
    let elapsed_ms = rec
        .completed_at
        .map(|end| ((end - rec.started_at).max(0)) as u64);
    ChatBlock::BgShell {
        id: rec.bg_id.clone(),
        command: short(&rec.command, 80),
        done,
        ok,
        cancelled,
        exit_code: rec.exit_code,
        summary: rec
            .summary
            .as_deref()
            .map(subagent_summary_preview)
            .unwrap_or_default(),
        started_at_ms: rec.started_at,
        elapsed_ms,
    }
}

/// Timestamp of the newest compaction summary message in `messages`, if any.
fn newest_compaction_summary_ts(messages: &[Message]) -> Option<i64> {
    messages
        .iter()
        .rev()
        .find(|m| super::replay::compaction_summary_of(m).is_some())
        .map(|m| m.created_at)
}

/// Load persisted background shells for `session_id` and place them into
/// `chat.blocks` + update `bg_shells_total` / `bg_shells_running`.
pub(super) async fn replay_bg_shells_into_chat(
    chat: &mut ChatView,
    store: &Arc<dyn Store>,
    session_id: &str,
    messages: &[Message],
    compacting: bool,
) {
    let mut rows = store.list_bg_shells(session_id).await.unwrap_or_default();
    if rows.is_empty() {
        return;
    }
    rows.sort_by(|a, b| {
        a.started_at
            .cmp(&b.started_at)
            .then_with(|| a.bg_id.cmp(&b.bg_id))
    });

    let mut above = Vec::new();
    let mut below = Vec::new();
    let summary_ts = if compacting {
        newest_compaction_summary_ts(messages)
    } else {
        None
    };

    for rec in &rows {
        let block = bg_record_to_block(rec);
        chat.bg_shells_total = chat.bg_shells_total.saturating_add(1);
        if rec.status == BgShellStatus::Running {
            chat.bg_shells_running = chat.bg_shells_running.saturating_add(1);
        }
        if compacting {
            // Records created before/at the compaction summary belong above
            // the summary block (auto-folded); records created after the
            // summary stay expanded below it.
            let pre_compaction = summary_ts.is_none_or(|ts| rec.started_at <= ts);
            if pre_compaction {
                above.push(block);
            } else {
                below.push(block);
            }
        } else {
            below.push(block);
        }
    }

    if !above.is_empty() {
        if let Some(compaction_at) = chat
            .blocks
            .iter()
            .rposition(|b| matches!(b, ChatBlock::Compaction { .. }))
        {
            chat.blocks.splice(compaction_at..compaction_at, above);
        } else {
            chat.blocks.extend(above);
        }
    }
    chat.blocks.extend(below);
}
