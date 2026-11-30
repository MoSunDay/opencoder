//! Folding tests for the `/sidecar` Q/A panel: Start/Child/Turn lifecycle,
//! bare-`LlmUsage` cost accounting to the parent, focus semantics and the
//! zero-lines flatten contract. Mirrors `chat_tests/subagent_fold.rs` style.

use super::*;

/// Render a styled `Line` to plain text (span contents concatenated).
fn line_text(line: &Line<'_>) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

fn sc_start(id: &str, question: &str) -> SessionEvent {
    SessionEvent::SidecarStart {
        id: id.into(),
        question: question.into(),
    }
}

fn sc_child(id: &str, ev: SessionEvent) -> SessionEvent {
    SessionEvent::SidecarChild {
        id: id.into(),
        ev: Box::new(ev),
    }
}

fn sc_turn(id: &str, ok: bool, answer: &str, tokens: u64, rounds: usize) -> SessionEvent {
    SessionEvent::SidecarTurn {
        id: id.into(),
        ok,
        answer: answer.into(),
        elapsed_ms: 42,
        total_tokens: tokens,
        rounds,
    }
}

/// The sidecar panel currently open on the view (field `ChatView::sidecar`).
fn panel(v: &ChatView) -> Option<&SidecarPanel> {
    v.sidecar.as_ref()
}

/// Mirror the real entry: only an OPEN panel (placeholder + focus) accepts
/// `SidecarStart` frames — every conversation test opens the panel first.
fn open_panel() -> (
    ChatView,
    tokio::sync::mpsc::Sender<crate::sidecar_ui::SidecarCmd>,
) {
    let (tx, _rx) = tokio::sync::mpsc::channel::<crate::sidecar_ui::SidecarCmd>(1);
    let mut v = ChatView::default();
    crate::sidecar_ui::enter_panel(&mut v, &tx);
    (v, tx)
}

/// `SidecarStart` claims exactly one panel (field `sidecar`) and
/// auto-focuses the sidecar box (the user lands in it without an extra
/// keystroke).
#[test]
fn sidecar_start_claims_the_panel_and_auto_focuses() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "这段代码做什么?"));
    assert!(
        panel(&v).is_some(),
        "panel must be claimed on the view field"
    );
    assert!(v.sidecar_focus, "Start must auto-focus the sidecar box");
    let p = panel(&v).expect("panel present");
    assert_eq!(p.id, "sc-1");
    assert_eq!(p.question, "这段代码做什么?");
    assert!(!p.done, "a fresh panel is still running");
    assert!(!p.ok);
}

/// A second conversation (post `/task` switch rebuild) takes over the single
/// panel — and the old conversation's late frames are swallowed.
#[test]
fn second_start_replaces_the_panel() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "q1"));
    v.apply(&sc_turn("sc-1", true, "a1", 10, 1));
    v.apply(&sc_start("sc-2", "q2"));
    assert!(v.sidecar_focus, "the fresh panel is focused");
    let p = panel(&v).expect("panel holds the new conversation");
    assert_eq!(p.id, "sc-2");
    assert_eq!(p.question, "q2");
    // A late Turn for the replaced conversation must not touch the panel.
    v.apply(&sc_turn("sc-1", true, "late", 99, 9));
    let p = panel(&v).expect("panel still present");
    assert_eq!(
        p.answer.as_deref(),
        None,
        "late Turn for a stale id is swallowed"
    );
    assert_eq!(p.total_tokens, 0, "no late tokens land on the new panel");
    assert_eq!(p.rounds, 0);
}

/// Child text streams into the panel's nested view only — the parent
/// transcript grows no Assistant block from sidecar content, and the parent's
/// flat transcript carries nothing from the panel (the focused body is
/// swapped in by `compute_display`).
#[test]
fn sidecar_child_text_streams_into_block_not_parent() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "q"));
    v.apply(&sc_child(
        "sc-1",
        SessionEvent::TextDelta("旁路回答 alpha".into()),
    ));
    let p = panel(&v).expect("panel present");
    // The child's Say is OPEN inside the nested view: it streams as that
    // view's TRANSCRIPT content (raw rows under the `say:` header), never
    // as parent transcript content.
    let child_text = p
        .view
        .flatten()
        .iter()
        .map(|l| {
            l.spans
                .iter()
                .map(|s| s.content.clone())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        child_text.contains("旁路回答 alpha"),
        "child delta must stream in the panel's nested view: {child_text:?}"
    );
    assert_eq!(p.view.blocks.len(), 1, "delta creates exactly one block");
    assert!(!p.done, "no Turn yet");
    assert!(
        !block_text(&v).contains("旁路回答 alpha"),
        "the flat parent transcript shows nothing from the panel"
    );
}

/// Child deltas target their own conversation: an id mismatch is swallowed
/// (a late frame after a `/task` switch must not corrupt the new view).
#[test]
fn sidecar_child_for_unknown_id_is_swallowed() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "q"));
    v.apply(&sc_child(
        "sc-other",
        SessionEvent::TextDelta("ghost".into()),
    ));
    let p = panel(&v).expect("panel present");
    assert!(
        !block_text(&p.view).contains("ghost"),
        "frames of unknown sidecar ids must be dropped"
    );
    assert!(
        !block_text(&v).contains("ghost"),
        "and nothing leaks into the parent transcript"
    );
}

/// The child's `LlmUsage` arrives **wrapped** in `SidecarChild` — the parent
/// arm must skip it so the token is not counted twice (the tagged
/// `SidecarUsage` forward already accumulated it).
#[test]
fn sidecar_child_llm_usage_is_not_double_counted() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "q"));
    let parent_before = v.tokens_total;
    let ctx_before = v.real_context_tokens;
    v.apply(&sc_child(
        "sc-1",
        SessionEvent::LlmUsage {
            total_tokens: 500,
            input_tokens: 400,
            output_tokens: 100,
        },
    ));
    assert_eq!(
        v.tokens_total, parent_before,
        "wrapped child usage must not inflate the parent total"
    );
    assert_eq!(
        v.real_context_tokens, ctx_before,
        "a child round is not part of the parent's context window"
    );
}

/// The tagged `SidecarUsage` the actor forwards IS a parent event, but a
/// cost-only one: it accumulates `tokens_total` and leaves the parent's
/// `real_context_tokens` (status-bar ctx) exactly where the parent's own
/// last round put it — the sidecar's window (snapshot + Q/A) is not the
/// main task's context.
#[test]
fn sidecar_usage_accounts_cost_without_moving_the_parent_ctx() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "q"));
    // The parent's own latest round: ctx = 1_000 (provider truth).
    v.apply(&SessionEvent::LlmUsage {
        total_tokens: 1_000,
        input_tokens: 900,
        output_tokens: 100,
    });
    assert_eq!(v.real_context_tokens, Some(1_000));
    assert_eq!(v.tokens_total, 1_000);

    // Sidecar round on a snapshot: a bigger window, but NOT the parent's.
    v.apply(&SessionEvent::SidecarUsage {
        id: "sc-1".into(),
        total_tokens: 9_000,
        input_tokens: 8_900,
        output_tokens: 100,
    });
    assert_eq!(
        v.tokens_total, 10_000,
        "sidecar cost lands on the main task"
    );
    assert_eq!(
        v.real_context_tokens,
        Some(1_000),
        "sidecar usage must not move the main task's ctx"
    );
}

/// A `SidecarUsage` arriving **wrapped** in `SidecarChild` (the runner never
/// emits it that way, but the fold must be total) is dropped at the same gate
/// as the wrapped `LlmUsage`: no double count on the parent, and the nested
/// view's own cost/ctx meters are not moved either.
#[test]
fn sidecar_child_wrapped_sidecar_usage_is_dropped() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "q"));
    let (parent_cost, parent_ctx) = (v.tokens_total, v.real_context_tokens);
    let nested = v.sidecar.as_ref().expect("panel present").view.as_ref();
    let (nested_cost, nested_ctx) = (nested.tokens_total, nested.real_context_tokens);
    v.apply(&sc_child(
        "sc-1",
        SessionEvent::SidecarUsage {
            id: "sc-1".into(),
            total_tokens: 9_000,
            input_tokens: 8_900,
            output_tokens: 100,
        },
    ));
    assert_eq!(v.tokens_total, parent_cost, "no parent double count");
    assert_eq!(v.real_context_tokens, parent_ctx, "parent ctx untouched");
    let panel = v.sidecar.as_ref().expect("panel still present");
    assert_eq!(panel.view.tokens_total, nested_cost, "no nested cost");
    assert_eq!(panel.view.real_context_tokens, nested_ctx, "no nested ctx");
    assert!(
        panel.view.blocks.is_empty(),
        "nothing folded into the nested view"
    );
}

/// Without any parent round yet, a sidecar round still leaves ctx `None`
/// (status bar renders `—`), never the sidecar's window size.
#[test]
fn sidecar_usage_before_any_parent_round_keeps_ctx_unknown() {
    let (mut v, _tx) = open_panel();
    v.apply(&SessionEvent::SidecarUsage {
        id: "sc-1".into(),
        total_tokens: 9_000,
        input_tokens: 8_900,
        output_tokens: 100,
    });
    assert_eq!(v.tokens_total, 9_000, "cost still lands on the main task");
    assert_eq!(v.real_context_tokens, None, "ctx stays unknown");
}

/// `SidecarTurn` finalizes the panel: status, answer summary, and the
/// per-conversation running totals (tokens/rounds accumulate across
/// follow-up turns).
#[test]
fn sidecar_turn_finalizes_and_follow_ups_accumulate() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "q1"));
    v.apply(&sc_turn("sc-1", true, "第一个答案", 100, 1));
    let p = panel(&v).expect("panel present");
    assert!(p.done);
    assert!(p.ok);
    assert_eq!(p.answer.as_deref(), Some("第一个答案"));
    assert_eq!(p.total_tokens, 100);
    assert_eq!(p.rounds, 1);
    assert_eq!(p.elapsed_ms, 42);

    // Follow-up on the SAME conversation: the panel is reused and totals run.
    v.apply(&sc_turn("sc-1", true, "第二个答案", 30, 1));
    let p = panel(&v).expect("panel present");
    assert_eq!(
        p.answer.as_deref(),
        Some("第二个答案"),
        "latest answer wins"
    );
    assert_eq!(p.total_tokens, 130, "per-conversation running sum");
    assert_eq!(p.rounds, 2);
    assert!(v.sidecar_focus, "Turn never steals the focus away");
}

/// A failed turn keeps the panel visible with its error summary and a
/// non-empty-answer contract (empty answers never overwrite a previous one).
#[test]
fn failed_turn_keeps_previous_answer_and_reports_failure() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "q"));
    v.apply(&sc_turn("sc-1", true, "好的", 10, 1));
    v.apply(&sc_turn("sc-1", false, "", 0, 0));
    let p = panel(&v).expect("panel present");
    assert!(p.done);
    assert!(!p.ok, "failure must be visible in the header status");
    assert_eq!(
        p.answer.as_deref(),
        Some("好的"),
        "an empty failure answer must not wipe the previous one"
    );
}

/// The flat main transcript carries ZERO sidecar lines: the focused body is
/// swapped in by `compute_display` and exit clears the panel — the bypass
/// Q/A is not a transcript artifact.
#[test]
fn flatten_emits_zero_lines_for_sidecar_blocks() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "进度怎么样?"));
    v.apply(&sc_child(
        "sc-1",
        SessionEvent::TextDelta("内部delta".into()),
    ));
    let running = v.flatten_with(0, 1_000);
    assert!(
        !running.iter().any(|l| line_text(l).contains("sidecar")),
        "running panel leaves no flat trace"
    );

    v.apply(&sc_turn("sc-1", true, "全部完成", 70, 1));
    let done_lines = v.flatten_with(0, 1_000);
    assert!(
        !done_lines.iter().any(|l| line_text(l).contains("sidecar")),
        "finished panel leaves no flat trace either"
    );
}

/// `purge` (the ESC / Ctrl+L exit path) clears the panel field and drops the
/// focus — the destroy contract the transcript relies on.
#[test]
fn purge_clears_the_panel_and_the_focus() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "q1"));
    v.apply(&sc_turn("sc-1", true, "a1", 10, 1));
    v.apply(&sc_start("sc-2", "q2"));
    assert!(v.sidecar_focus);

    crate::chat::sidecar::purge(&mut v);
    assert!(v.sidecar.is_none(), "the panel field is cleared");
    assert!(!v.sidecar_focus, "focus is released");
}

/// The panel's Start adopts the fresh placeholder in place: exactly one
/// panel on the view, its empty id replaced by the real conversation id.
#[test]
fn start_adopts_the_placeholder_in_place() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "这段代码做什么?"));
    let p = v.sidecar.as_ref().expect("exactly one panel on the view");
    assert_eq!(p.id, "sc-1");
    assert_eq!(p.question, "这段代码做什么?");
}

/// A Start arriving while the panel is CLOSED (exit / `/task` switch) is a
/// late frame from a destroyed conversation — swallowed, no panel, no focus.
#[test]
fn start_with_closed_panel_is_swallowed() {
    let mut v = ChatView {
        sidecar_focus: false,
        ..ChatView::default()
    };
    v.apply(&sc_start("sc-1", "迟到的问题"));
    assert!(
        v.sidecar.is_none(),
        "late Start must not claim a zombie panel"
    );
    assert!(!v.sidecar_focus, "and must not steal the focus");
}

// ----- Instant question echo (`sidecar_ui::echo_question`) -----

/// Nested view's rendered text, markers included.
fn nested_text(v: &ChatView) -> String {
    match v.sidecar.as_ref() {
        Some(p) => p
            .view
            .blocks
            .iter()
            .flat_map(|b| match b {
                ChatBlock::User { rendered } => {
                    rendered.iter().map(|l| line_text(l)).collect::<Vec<_>>()
                }
                ChatBlock::Marker(lines) => lines.iter().map(|l| line_text(l)).collect::<Vec<_>>(),
                _ => Vec::new(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => panic!("expected an open sidecar panel, got {other:?}"),
    }
}

/// The echo lands in the placeholder's nested view immediately: a
/// markdown-rendered `ChatBlock::User` followed by a blank marker — the same
/// shape the main transcript's `push_user` produces.
#[test]
fn echo_question_lands_in_placeholder_view() {
    let (mut v, _tx) = open_panel();
    crate::sidecar_ui::echo_question(&mut v, "**加粗**的问题");
    let text = nested_text(&v);
    assert!(
        text.contains("加粗") && text.contains("的问题"),
        "question text must render into the nested view, got {text:?}"
    );
    // Markdown echo: the literal asterisks are consumed by the renderer.
    assert!(
        !text.contains("**"),
        "echo goes through markdown::render, got {text:?}"
    );
}

/// `SidecarStart` adopts the placeholder IN PLACE (nested view kept), so the
/// pre-Start echo survives exactly once — the lifecycle frames never re-echo
/// the question.
#[test]
fn echo_survives_start_adoption_without_duplication() {
    let (mut v, _tx) = open_panel();
    crate::sidecar_ui::echo_question(&mut v, "第一问");
    v.apply(&sc_start("sc-1", "第一问"));
    assert_eq!(
        nested_text(&v).matches("第一问").count(),
        1,
        "echo exactly once after adoption"
    );
}

/// A follow-up echoes into the SAME (already adopted) conversation block —
/// the question reads above the still-streaming answer.
#[test]
fn followup_echo_joins_the_adopted_block() {
    let (mut v, _tx) = open_panel();
    crate::sidecar_ui::echo_question(&mut v, "第一问");
    v.apply(&sc_start("sc-1", "第一问"));
    crate::sidecar_ui::echo_question(&mut v, "追问");
    assert_eq!(
        nested_text(&v).matches("第一问").count() + nested_text(&v).matches("追问").count(),
        2,
        "both echoes visible in the one adopted panel"
    );
}

/// No open panel (exit purged it): a late echo is a no-op, not a panic and
/// not a stray transcript block.
#[test]
fn echo_without_sidecar_block_is_a_noop() {
    let mut v = ChatView::default();
    crate::sidecar_ui::echo_question(&mut v, "孤儿问题");
    assert!(
        v.blocks.is_empty(),
        "nothing may be pushed, got {:?}",
        v.blocks.len()
    );
    assert!(v.sidecar.is_none());
}

/// An interleaved child round (think-after-text, several open Says) plus
/// the `SidecarTurn` frame: the runner forwards the child's round frames
/// but SWALLOWS its `Done`, so the panel arm must finalize the nested view
/// itself — after the Turn frame no open Assistant may remain and the
/// panel body may not keep raw markdown markers.
#[test]
fn sidecar_turn_finalizes_interleaved_child_says() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "检查这个函数"));
    v.apply(&sc_child(
        "sc-1",
        SessionEvent::LlmRoundStart { started_at_ms: 1 },
    ));
    for k in 0..3 {
        v.apply(&sc_child(
            "sc-1",
            SessionEvent::ReasoningDelta(format!("think{k} ")),
        ));
        v.apply(&sc_child(
            "sc-1",
            SessionEvent::TextDelta(format!("ans{k} **bold{k}** tail\n")),
        ));
    }
    // The runner DOES forward the child's LlmRoundEnd (only `Done` is
    // swallowed) — with several stranded Says that repair alone sealed just
    // the last one pre-fix; the Turn frame must close out the rest.
    v.apply(&sc_child("sc-1", SessionEvent::LlmRoundEnd));
    v.apply(&sc_turn("sc-1", true, "", 10, 1));

    let panel = v.sidecar.as_ref().expect("panel kept");
    assert!(panel.done, "Turn frame marks the panel done");
    let open: Vec<usize> = panel
        .view
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(i, b)| match b {
            ChatBlock::Assistant { done: false, .. } => Some(i),
            _ => None,
        })
        .collect();
    assert!(
        open.is_empty(),
        "SidecarTurn must seal every child Say, open at {open:?}: {:#?}",
        panel.view.blocks
    );
    let flat: Vec<String> = panel.view.flatten().iter().map(|l| line_text(l)).collect();
    assert!(
        !flat.iter().any(|l| l.contains("**")),
        "panel body must render markdown, got {flat:?}"
    );
    assert!(
        flat.iter().any(|l| l.contains("bold0")),
        "rendered bold text must be present: {flat:?}"
    );
}

/// A child round cut mid-stream (crash / timeout before its own
/// `LlmRoundEnd`): even a single stranded open Say must be sealed by the
/// `SidecarTurn` frame, mirroring `mark_subagent_done`'s repair.
#[test]
fn sidecar_turn_seals_a_single_stranded_child_say() {
    let (mut v, _tx) = open_panel();
    v.apply(&sc_start("sc-1", "q"));
    v.apply(&sc_child(
        "sc-1",
        SessionEvent::LlmRoundStart { started_at_ms: 1 },
    ));
    v.apply(&sc_child(
        "sc-1",
        SessionEvent::TextDelta("partial **b**\n".into()),
    ));
    v.apply(&sc_turn("sc-1", false, "", 0, 1));
    let panel = v.sidecar.as_ref().expect("panel kept");
    assert!(panel.done && !panel.ok);
    assert!(
        !panel
            .view
            .blocks
            .iter()
            .any(|b| matches!(b, ChatBlock::Assistant { done: false, .. })),
        "failed turn must still seal the child Say: {:#?}",
        panel.view.blocks
    );
}
