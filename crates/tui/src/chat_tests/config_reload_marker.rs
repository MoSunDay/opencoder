use super::super::*;

/// `ConfigReloadApplied` is the runner's verdict for a mid-turn `/config`
/// save whose display the UI already committed when it queued it: `error:
/// None` adds nothing (the "saved" marker went out at queue time), `error:
/// Some` only appends the refusal marker — the display stays on the saved
/// state until the turn-boundary reload retries.
#[test]
fn config_reload_applied_only_marks_a_refusal() {
    let mut v = ChatView::default();
    v.apply(&SessionEvent::ConfigReloadApplied { error: None });
    assert!(
        !v.blocks.iter().any(|b| matches!(b, ChatBlock::Marker(_))),
        "an applied reload adds no marker: the save marker went out when it was queued"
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
}
