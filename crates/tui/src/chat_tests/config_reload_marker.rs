use super::super::*;

/// `ConfigReloadApplied` is the runner's verdict for a mid-turn `/config`
/// save whose display the UI already committed when it queued it: `error:
/// None` adds nothing and clears the transient "saved" notice shown at queue
/// time; `error: Some` clears the notice too and only appends the refusal
/// marker, leaving the display on the saved state until the turn-boundary
/// reload retries.
#[test]
fn config_reload_applied_only_marks_a_refusal() {
    let mut v = ChatView {
        pending_config_notice: Some(ratatui::text::Line::from("[/config] saved \u{2192} x")),
        ..Default::default()
    };
    v.apply(&SessionEvent::ConfigReloadApplied { error: None });
    assert!(
        !v.blocks.iter().any(|b| matches!(b, ChatBlock::Marker(_))),
        "an applied reload adds no marker: the save was announced when it was queued"
    );
    assert!(
        v.pending_config_notice.is_none(),
        "an applied reload clears the transient save notice"
    );
    assert!(
        crate::model_session_switch::pending_notice_lines(&v).is_empty(),
        "nothing transient is left to render"
    );

    v.apply(&SessionEvent::ConfigReloadApplied {
        error: Some("store is locked".to_string()),
    });
    let markers: Vec<String> = v
        .blocks
        .iter()
        .filter_map(|b| match b {
            ChatBlock::Marker(lines) => Some(
                lines
                    .iter()
                    .flat_map(|line| line.spans.iter())
                    .map(|span| span.content.as_ref())
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    assert_eq!(markers.len(), 1, "exactly one marker: {markers:?}");
    assert!(
        markers[0].contains("[/config] request-boundary reload failed: store is locked"),
        "{}",
        markers[0]
    );
    assert!(
        markers[0].contains(
            "the runtime keeps the previous config until the turn-boundary reload retries"
        ),
        "{}",
        markers[0]
    );
    assert!(
        v.pending_config_notice.is_none(),
        "a refusal also clears the transient save notice"
    );
}
