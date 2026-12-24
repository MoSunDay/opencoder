//! Unit tests for `/bg` fullscreen detail view (`BgView` state, navigation,
//! bounded scroll, two-click cancel confirmation, and ratatui rendering).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::TestBackend;
use ratatui::Terminal;

use super::{render_detail, BgEntry, BgKeyOutcome, BgOutputChunk, BgView};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn entry(id: &str, status: &str, cmd: &str) -> BgEntry {
    BgEntry {
        bg_id: id.into(),
        command: cmd.into(),
        workdir: "/tmp/ws".into(),
        pid: 4242,
        status: status.into(),
        exit_code: match status {
            "completed" => Some(0),
            "failed" => Some(2),
            _ => None,
        },
        output_path: format!("/tmp/{id}.log"),
        started_at: 1_000,
        completed_at: (status != "running").then_some(6_000),
        summary: None,
    }
}

fn render_to_string(view: &BgView, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| render_detail(f, f.area(), view)).unwrap();
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..height {
        let mut x = 0u16;
        while x < width {
            let sym = buf[(x, y)].symbol();
            out.push_str(sym);
            let step = unicode_width::UnicodeWidthStr::width(sym).max(1) as u16;
            x = x.saturating_add(step);
        }
        out.push('\n');
    }
    out
}

#[test]
fn empty_view_renders_hint_and_closes_on_esc() {
    let mut view = BgView::new(vec![]);
    let rendered = render_to_string(&view, 90, 12);
    assert!(rendered.contains("bg shells"));
    assert!(rendered.contains("没有后台执行的 shell"));
    assert_eq!(view.last_detail_lines.get(), 0);
    assert_eq!(view.handle_key(key(KeyCode::Esc), 10), BgKeyOutcome::Close);
}

#[test]
fn list_navigation_clamps_resets_scroll_and_requests_output() {
    let mut view = BgView::new(vec![
        entry("bg-1", "completed", "echo one"),
        entry("bg-2", "running", "sleep 30"),
    ]);
    // Defaults to newest entry (`bg-2`).
    assert_eq!(view.selected_bg_id(), Some("bg-2"));

    // Down at bottom is a clamped no-op.
    assert_eq!(
        view.handle_key(key(KeyCode::Down), 5),
        BgKeyOutcome::Consumed
    );
    assert_eq!(view.selected_bg_id(), Some("bg-2"));

    // Scroll then move up: selection changes, scroll resets, output requested.
    view.last_detail_lines.set(50);
    assert_eq!(
        view.handle_key(key(KeyCode::PageDown), 12),
        BgKeyOutcome::Consumed
    );
    assert_eq!(view.scroll, 12);
    assert_eq!(
        view.handle_key(key(KeyCode::Up), 5),
        BgKeyOutcome::RequestOutput("bg-1".into())
    );
    assert_eq!(view.selected_bg_id(), Some("bg-1"));
    assert_eq!(view.scroll, 0);

    // Up at top stays clamped at index 0.
    assert_eq!(
        view.handle_key(key(KeyCode::Char('k')), 5),
        BgKeyOutcome::Consumed
    );
    assert_eq!(view.selected, 0);

    // Scroll down clamps at last_detail_lines; PageUp clamps at 0.
    view.last_detail_lines.set(10);
    view.handle_key(key(KeyCode::PageDown), 25);
    assert_eq!(view.scroll, 10);
    view.handle_key(key(KeyCode::PageUp), 25);
    assert_eq!(view.scroll, 0);
}

#[test]
fn two_click_cancel_guards_against_accidental_stop_and_ignores_terminal_entries() {
    let mut view = BgView::new(vec![
        entry("bg-done", "completed", "echo ok"),
        entry("bg-live", "running", "sleep 60"),
    ]);
    assert_eq!(view.selected_bg_id(), Some("bg-live"));

    // First `c` arms confirmation; does NOT emit RequestCancel yet.
    assert_eq!(
        view.handle_key(key(KeyCode::Char('c')), 5),
        BgKeyOutcome::Consumed
    );
    assert_eq!(view.confirm_cancel_id.as_deref(), Some("bg-live"));
    assert!(view
        .status_hint
        .as_deref()
        .is_some_and(|s| s.contains("再按一次 c")));

    // Any other key (e.g. `r`) disarms confirmation.
    assert_eq!(
        view.handle_key(key(KeyCode::Char('r')), 5),
        BgKeyOutcome::RequestRefresh
    );
    assert!(view.confirm_cancel_id.is_none());

    // Arm again, then confirm with second `c` -> emits RequestCancel("bg-live").
    assert_eq!(
        view.handle_key(key(KeyCode::Char('c')), 5),
        BgKeyOutcome::Consumed
    );
    assert_eq!(
        view.handle_key(key(KeyCode::Char('c')), 5),
        BgKeyOutcome::RequestCancel("bg-live".into())
    );
    assert!(view.confirm_cancel_id.is_none());

    // Selecting completed entry: `c` refuses without arming or cancelling.
    view.move_selection(-1);
    assert_eq!(view.selected_bg_id(), Some("bg-done"));
    assert_eq!(
        view.handle_key(key(KeyCode::Char('c')), 5),
        BgKeyOutcome::Consumed
    );
    assert!(view.confirm_cancel_id.is_none());
    assert!(view
        .status_hint
        .as_deref()
        .is_some_and(|s| s.contains("已结束")));
}

#[test]
fn apply_entries_preserves_selection_and_renders_output_lines() {
    let mut view = BgView::new(vec![
        entry("bg-a", "running", "cargo test"),
        entry("bg-b", "completed", "echo done"),
    ]);
    view.move_selection(-1);
    assert_eq!(view.selected_bg_id(), Some("bg-a"));

    // Arm cancel on bg-a, then refresh reports bg-a completed -> selection preserved, confirm cleared.
    view.handle_key(key(KeyCode::Char('c')), 5);
    assert_eq!(view.confirm_cancel_id.as_deref(), Some("bg-a"));
    view.apply_entries(vec![
        entry("bg-a", "completed", "cargo test"),
        entry("bg-b", "completed", "echo done"),
        entry("bg-c", "running", "tail -f app.log"),
    ]);
    assert_eq!(view.selected_bg_id(), Some("bg-a"));
    assert!(view.confirm_cancel_id.is_none());

    view.apply_output(
        "bg-a".into(),
        BgOutputChunk {
            content: "1: test result: ok".into(),
            total_lines: 1,
            offset: 1,
            limit: 200,
            has_more: false,
        },
    );
    let rendered = render_to_string(&view, 110, 18);
    assert!(rendered.contains("bg-a"), "{rendered}");
    assert!(rendered.contains("cargo test"), "{rendered}");
    assert!(rendered.contains("1: test result: ok"), "{rendered}");
    assert!(view.last_detail_lines.get() > 0);
}
