//! End-to-end loop for the queued/steer panel fold across the real store:
//! persisted `Input` rows survive a quit→resume cycle (`restore_pending_
//! mirrors`, the `run_app` startup path), feed the frame's fold glyph and
//! click target, a real left click folds the top-level panel, rows admitted
//! while folded keep it collapsed, and draining the store re-arms the panel
//! to expanded — driving the exact per-frame call order of `app.rs`
//! (`restore_pending_mirrors` → `render` → `handle_mouse` →
//! `claim_next_queue` → `rearm_queue_fold`).

use std::path::Path;
use std::sync::Arc;

use crate::app::app_display::rearm_queue_fold;
use crate::app_helpers::{handle_mouse, MouseOutcome};
use crate::chat::ChatView;
use crate::queue_panel::restore_pending_mirrors;
use crate::render::{render, MouseHits};
use crate::render_viewport::ViewportCache;
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use opencoder_store::{Delivery, SessionInput, SessionMeta, Store, TursoStore};
use ratatui::backend::TestBackend;
use ratatui::text::Line;
use ratatui::Terminal;

fn session_meta(id: &str) -> SessionMeta {
    SessionMeta {
        id: id.to_string(),
        title: Some(format!("title-{id}")),
        agent: Some("act".into()),
        model: Some("m".into()),
        workdir_hash: None,
        created_at: 1000,
        updated_at: 1000,
        summary: None,
        summary_seq: None,
        summary_images: vec![],
        handoff_seq: None,
        handoff_plan: None,
        skill: None,
        task_type: None,
        requirement: None,
        kind: None,
    }
}

fn queued_input(session_id: &str, prompt: &str) -> SessionInput {
    SessionInput {
        seq: None,
        id: format!("in-{}", prompt.replace(' ', "-")),
        session_id: session_id.into(),
        delivery: Delivery::Queue,
        prompt: prompt.into(),
        images: Vec::new(),
        display_text: None,
        admitted_seq: 0,
        promoted_seq: None,
    }
}

fn steered_input(session_id: &str, prompt: &str) -> SessionInput {
    SessionInput {
        delivery: Delivery::Steer,
        ..queued_input(session_id, prompt)
    }
}

/// Resume exactly as `run_app` does: a fresh view plus mirrors rebuilt from
/// the store's pending rows.
async fn resume(store: &Arc<dyn Store>, sid: &str) -> (ChatView, Vec<(i64, String)>) {
    let mut chat = ChatView::default();
    let mut steer_items = Vec::new();
    let queue_items = restore_pending_mirrors(store, sid, &mut steer_items).await;
    chat.steer_items = steer_items;
    (chat, queue_items)
}

/// One frame through the top-level `render` with the view's own fold state
/// and the resumed mirrors; returns nothing — assertions read the terminal.
fn draw(
    terminal: &mut Terminal<TestBackend>,
    chat: &ChatView,
    queue_items: &[(i64, String)],
    hits: &mut MouseHits,
) {
    let mut scroll = 0u32;
    let mut queue_scroll = 0u32;
    let mut viewport: Option<ViewportCache> = None;
    render(
        terminal,
        chat,
        "",
        0,
        &Line::raw("title"),
        false,
        0,
        0,
        200_000,
        200_000,
        "idle",
        &chat.steer_items,
        queue_items,
        chat.queue_collapsed,
        &mut scroll,
        true,
        &mut queue_scroll,
        0,
        0,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        hits,
        &mut viewport,
        false,
        false,
        &[],
        false,
        None,
        None,
        0,
        0,
        true,
        "act",
        false,
        None,
        None,
    )
    .unwrap();
}

fn frame_text(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    let mut s = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            s.push_str(buf[(x, y)].symbol());
        }
        s.push('\n');
    }
    s
}

/// The body block's bottom border row — where the fold glyph lives.
fn bottom_text(terminal: &Terminal<TestBackend>, hits: &MouseHits) -> String {
    let buf = terminal.backend().buffer();
    let body = hits.body.expect("body rect recorded");
    let y = body.bottom() - 1;
    (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
}

fn left_click(col: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: col,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

/// One real left click on the registered fold target through
/// `handle_mouse` (the app's mouse path, not a flag poke).
async fn click_fold(
    hits: &MouseHits,
    chat: &mut ChatView,
    queue_items: &mut Vec<(i64, String)>,
    store: &Arc<dyn Store>,
    sid: &str,
) -> MouseOutcome {
    let r = hits.queue_toggle_btn.expect("fold click target registered");
    let mut scroll = 4u32;
    let mut follow = false;
    let mut focus = None;
    let mut sys = 0u64;
    let mut queue_scroll = 0u32;
    let mut images = Vec::new();
    handle_mouse(
        left_click(r.x + 1, r.y),
        hits,
        &mut scroll,
        &mut follow,
        chat,
        &mut focus,
        &mut sys,
        Path::new("."),
        queue_items,
        sid,
        store.as_ref(),
        &mut queue_scroll,
        &mut images,
    )
    .await
}

#[tokio::test]
async fn resumed_rows_paint_open_glyph_click_folds_and_frame_follows() {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store.create_session(&session_meta("s1")).await.unwrap();
    store
        .admit_input(&queued_input("s1", "queued after resume"))
        .await
        .unwrap();
    store
        .admit_input(&steered_input("s1", "steer after resume"))
        .await
        .unwrap();

    // Resume restores both mirrors; the fold flag starts expanded.
    let (mut chat, mut queue_items) = resume(&store, "s1").await;
    assert!(!chat.queue_collapsed);
    assert_eq!(queue_items.len() + chat.steer_items.len(), 2);

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut hits = MouseHits::default();
    draw(&mut terminal, &chat, &queue_items, &mut hits);
    let body = hits.body.expect("body rect recorded");
    let bottom = bottom_text(&terminal, &hits);
    assert!(
        bottom.contains("> [tok cost"),
        "expanded glyph on the resumed frame's bottom border; got: {bottom}"
    );
    // Buffer and hit rect cannot drift apart: scan the painted cells for the
    // glyph and require the 3-column click target to cover it (the rect spans
    // one column of space either side of the glyph).
    let row = body.bottom() - 1;
    let buf = terminal.backend().buffer();
    let glyph_col = (body.x..body.x + 8)
        .find(|&x| buf[(x, row)].symbol() == ">")
        .expect("painted '>' on the bottom border");
    let btn = hits.queue_toggle_btn.expect("fold hit registered");
    assert_eq!((btn.y, btn.width, btn.height), (row, 3, 1));
    assert!(
        btn.x <= glyph_col && glyph_col < btn.x + btn.width,
        "glyph col {glyph_col} inside hit rect {}..{}",
        btn.x,
        btn.x + btn.width
    );
    assert_eq!(buf[(glyph_col, row)].symbol(), ">");
    let text = frame_text(&terminal);
    assert!(text.contains("queued after resume") && text.contains("steer after resume"));
    assert!(hits.queue_panel.is_some());

    // Click folds: the store-backed rows leave the frame, the glyph flips.
    let outcome = click_fold(&hits, &mut chat, &mut queue_items, &store, "s1").await;
    assert_eq!(outcome, MouseOutcome::None);
    assert!(chat.queue_collapsed);
    let mut hits = MouseHits::default();
    draw(&mut terminal, &chat, &queue_items, &mut hits);
    assert!(hits.queue_panel.is_none(), "folded: panel hit cleared");
    assert!(
        hits.queue_toggle_btn.is_some(),
        "folded: glyph stays reachable"
    );
    let text = frame_text(&terminal);
    assert!(!text.contains("queued after resume") && !text.contains("steer after resume"));
    assert!(bottom_text(&terminal, &hits).contains("\u{25b8} [tok cost"));

    // Second click re-expands: rows and the open glyph come back.
    let outcome = click_fold(&hits, &mut chat, &mut queue_items, &store, "s1").await;
    assert_eq!(outcome, MouseOutcome::None);
    assert!(!chat.queue_collapsed);
    let mut hits = MouseHits::default();
    draw(&mut terminal, &chat, &queue_items, &mut hits);
    assert!(bottom_text(&terminal, &hits).contains("> [tok cost"));
    assert!(frame_text(&terminal).contains("queued after resume"));
}

#[tokio::test]
async fn arrivals_hold_fold_drain_rearms_via_app_call_shape() {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store.create_session(&session_meta("s2")).await.unwrap();
    store
        .admit_input(&queued_input("s2", "first queued"))
        .await
        .unwrap();
    store
        .admit_input(&steered_input("s2", "pending steer"))
        .await
        .unwrap();
    let (mut chat, mut queue_items) = resume(&store, "s2").await;
    assert_eq!(
        queue_items.len() + chat.steer_items.len(),
        2,
        "resume sees both persisted rows before the fold"
    );
    chat.toggle_queue_panel();
    assert!(chat.queue_collapsed, "user folds the resumed panel");

    // A row admitted while folded must not be silently hidden forever:
    // pending > 0 holds the fold, and the glyph still shows folded state.
    store
        .admit_input(&queued_input("s2", "arrived while folded"))
        .await
        .unwrap();
    let mut steer = Vec::new();
    queue_items = restore_pending_mirrors(&store, "s2", &mut steer).await;
    chat.steer_items = steer;
    assert_eq!(queue_items.len(), 2);
    rearm_queue_fold(&mut chat, None, &queue_items);
    assert!(chat.queue_collapsed, "pending > 0 keeps the user's fold");
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut hits = MouseHits::default();
    draw(&mut terminal, &chat, &queue_items, &mut hits);
    assert!(bottom_text(&terminal, &hits).contains("\u{25b8} [tok cost"));

    // Drain the queue the way the runner does; the steer keeps it folded.
    while let Some((seq, _)) = store.claim_next_queue("s2").await.unwrap() {
        queue_items.retain(|(s, _)| *s != seq);
    }
    assert!(queue_items.is_empty(), "all queue rows consumed");
    rearm_queue_fold(&mut chat, None, &queue_items);
    assert!(chat.queue_collapsed, "a pending steer still holds the fold");

    // Steer consumed mid-turn (the retain the event loop applies): pending
    // hits zero and the fold re-arms to expanded — nothing stays hidden.
    chat.steer_items.clear();
    rearm_queue_fold(&mut chat, None, &queue_items);
    assert!(!chat.queue_collapsed, "store drained: fold re-arms");
    let mut hits = MouseHits::default();
    draw(&mut terminal, &chat, &queue_items, &mut hits);
    let bottom = bottom_text(&terminal, &hits);
    assert!(bottom.contains("[tok cost"));
    assert!(!bottom.contains("> [") && !bottom.contains("\u{25b8} ["));
    let re_restored = restore_pending_mirrors(&store, "s2", &mut Vec::new()).await;
    assert!(
        re_restored.is_empty(),
        "claimed rows are gone from the store"
    );
}
