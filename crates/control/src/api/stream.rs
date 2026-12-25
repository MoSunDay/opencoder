use crate::AppState;
use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
};
use fanout::{Batch, Notice, StreamKey};
use opencoder_core::fleet::RpcReply;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::VecDeque, convert::Infallible, future::Future, pin::Pin, sync::Arc, time::Duration,
};

pub mod fanout;

/// Poll interval for the first re-fetch once the local queue drains.
const POLL_FLOOR: Duration = Duration::from_millis(300);
/// Poll interval cap after consecutive empty pages. Bounds the control
/// plane to node RPC rate of idle spectator streams while keeping new-event
/// visibility at one second.
const POLL_CAP: Duration = Duration::from_secs(1);

/// Poll interval after `empty_polls` consecutive pages delivered nothing
/// new: ramps from the floor to the cap. Any delivered frame resets the
/// ladder (see the unfold loop).
fn poll_delay(empty_polls: u32) -> Duration {
    if empty_polls == 0 {
        POLL_FLOOR
    } else {
        POLL_CAP
    }
}

#[derive(Deserialize)]
pub struct Cursor {
    pub after: Option<i64>,
}

/// One page fetch: cursor in, node reply out. Owned captures keep the unfold
/// state `'static` so every SSE endpoint shares the same paging loop.
type PageFetch = Arc<dyn Fn(i64) -> Pin<Box<dyn Future<Output = RpcReply> + Send>> + Send + Sync>;

/// Resume from the newest cursor supplied by the caller or EventSource.
fn cursor_after(query: &Cursor, headers: &HeaderMap) -> i64 {
    query.after.unwrap_or(0).max(
        headers
            .get("last-event-id")
            .and_then(|v| v.to_str().ok()?.parse::<i64>().ok())
            .unwrap_or(0),
    )
}

/// Turn a paged node query into an SSE stream. The caller already fetched
/// the first page; a non-200 page is returned as-is. The viewer replays
/// that page, then reads the shared poller of its `(stream, cursor)` group
/// (see [`fanout`]): frames flow in page order, a page reporting `finished`
/// without `more` ends the stream once the queue drains, a non-200 poll
/// becomes one `error` frame, and retirement ends with `reconnect` at the
/// viewer's cursor. The poller keeps the solo cadence: a re-fetch follows
/// [`poll_delay`] after each page is handed out, 300ms after rows and 1s
/// after an empty page.
fn sse(
    first: RpcReply,
    fetch: PageFetch,
    after: i64,
    stream: StreamKey,
    state: &AppState,
) -> Response {
    if first.status != 200 {
        return super::response(first);
    }
    let page = Batch::from_page(&first.body, after);
    // Join the group at the cursor the first page ends on; an empty first
    // page counts as one empty poll for a group this viewer creates.
    let empty_polls = u32::from(page.rows.is_empty());
    let lifecycle = state.lifecycle.clone();
    let pages = state.sse_groups.subscribe(
        lifecycle.clone(),
        stream,
        page.cursor(after),
        empty_polls,
        fetch,
    );
    let stream = futures::stream::unfold(
        (
            lifecycle,
            after,
            page.rows.into_iter().collect::<VecDeque<_>>(),
            page.ended,
            pages,
            false,
        ),
        |(lifecycle, mut cursor, mut queue, mut ended, mut pages, end_sent)| async move {
            if end_sent {
                return None;
            }
            loop {
                if lifecycle.retiring.load(std::sync::atomic::Ordering::SeqCst) {
                    let event = reconnect(cursor, Duration::from_millis(100), "release switch");
                    return Some((Ok(event), (lifecycle, cursor, queue, ended, pages, true)));
                }
                if let Some(frame) = queue.pop_front() {
                    let frame = normalize_frame(frame);
                    let seq = frame["seq"].as_i64().unwrap_or(cursor);
                    cursor = cursor.max(seq);
                    let event = json_sse_event(
                        Event::default()
                            .id(seq.to_string())
                            .event(frame["kind"].as_str().unwrap_or("status")),
                        &frame["data"],
                        "event",
                    );
                    return Some((
                        Ok::<_, Infallible>(event),
                        (lifecycle, cursor, queue, ended, pages, false),
                    ));
                }
                if ended {
                    let event = json_sse_event(
                        Event::default().event("stream_end"),
                        &serde_json::json!({"finished":true}),
                        "stream_end",
                    );
                    return Some((Ok(event), (lifecycle, cursor, queue, ended, pages, true)));
                }
                match pages.recv().await {
                    Some(Notice::Page(page)) => {
                        ended = page.ended;
                        queue.extend(
                            page.rows
                                .into_iter()
                                .filter(|row| row["seq"].as_i64().is_some_and(|seq| seq > cursor)),
                        );
                    }
                    Some(Notice::Error(body)) => {
                        let event = json_sse_event(Event::default().event("error"), &body, "error");
                        return Some((Ok(event), (lifecycle, cursor, queue, ended, pages, true)));
                    }
                    None => {
                        // The poller stopped without a verdict: either the
                        // release retired it (seen above) or this viewer was
                        // detached for falling behind; resume from the cursor.
                        let event = reconnect(cursor, Duration::from_secs(1), "stream lag");
                        return Some((Ok(event), (lifecycle, cursor, queue, ended, pages, true)));
                    }
                }
            }
        },
    );
    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(5)))
        .into_response()
}

/// Serialize a JSON SSE payload without panicking on malformed frames.
fn json_sse_event(builder: Event, payload: &impl serde::Serialize, label: &'static str) -> Event {
    match builder.json_data(payload) {
        Ok(event) => event,
        Err(error) => {
            tracing::warn!(%error, label, "SSE JSON serialization failed; emitting error frame");
            Event::default().event("error").data(format!(
                r#"{{"error":"sse serialization failed ({label})"}}"#
            ))
        }
    }
}

/// `reconnect` frame: the client resumes from `cursor` (EventSource sends
/// it back as `Last-Event-ID`) after `retry`.
fn reconnect(cursor: i64, retry: Duration, reason: &'static str) -> Event {
    Event::default()
        .event("reconnect")
        .id(cursor.to_string())
        .retry(retry)
        .data(reason)
}

/// The generic execution stream uses `{seq, kind, data}` rows. V3 scheduler
/// events are intentionally typed index rows, so adapt them at the transport
/// boundary without changing the paged API or copying execution bodies.
fn normalize_frame(mut frame: Value) -> Value {
    if frame.get("kind").is_none() && frame.get("event_type").is_some() {
        let kind = frame["event_type"].clone();
        let data = frame.clone();
        frame["kind"] = kind;
        frame["data"] = data;
    }
    frame
}

pub async fn events(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<Cursor>,
    headers: HeaderMap,
) -> Response {
    let after = cursor_after(&query, &headers);
    let first = super::executions::events_id(&state, &id, after).await;
    let key = StreamKey::Events(id.clone());
    let fetch: PageFetch = {
        let state = state.clone();
        Arc::new(move |cursor| {
            let state = state.clone();
            let id = id.clone();
            Box::pin(async move { super::executions::events_id(&state, &id, cursor).await })
        })
    };
    sse(first, fetch, after, key, &state)
}

/// One DAG step's event stream (`/api/dag/runs/:id/steps/:step/events`).
/// The node resolves the step's event source (child session for agent steps,
/// filtered run session otherwise), so the paging loop is the run-level one.
pub async fn dag_step_events(
    State(state): State<Arc<AppState>>,
    Path((id, step)): Path<(String, String)>,
    Query(query): Query<Cursor>,
    headers: HeaderMap,
) -> Response {
    let after = cursor_after(&query, &headers);
    let first = super::executions::dag_step_events_id(&state, &id, &step, after).await;
    let key = StreamKey::DagStep(id.clone(), step.clone());
    let fetch: PageFetch = {
        let state = state.clone();
        Arc::new(move |cursor| {
            let state = state.clone();
            let id = id.clone();
            let step = step.clone();
            Box::pin(async move {
                super::executions::dag_step_events_id(&state, &id, &step, cursor).await
            })
        })
    };
    sse(first, fetch, after, key, &state)
}

/// One selected dynamic instance uses the same bounded, replayable SSE transport.
pub async fn dag_instance_events(
    State(state): State<Arc<AppState>>,
    Path((id, step, index)): Path<(String, String, usize)>,
    Query(query): Query<Cursor>,
    headers: HeaderMap,
) -> Response {
    let after = cursor_after(&query, &headers);
    let key = StreamKey::DagInstance(id.clone(), step.clone(), index);
    let fetch: PageFetch = {
        let state = state.clone();
        Arc::new(move |cursor| {
            let state = state.clone();
            let id = id.clone();
            let step = step.clone();
            Box::pin(async move {
                super::executions::for_id(&state, &id, |execution| {
                    opencoder_core::fleet::NodeOperation::DagInstanceEvents {
                        execution,
                        step,
                        index,
                        after: cursor,
                    }
                })
                .await
            })
        })
    };
    let first = fetch(after).await;
    sse(first, fetch, after, key, &state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_delay_ramps_on_empty_pages_and_caps_at_one_second() {
        assert_eq!(poll_delay(0), POLL_FLOOR);
        assert_eq!(poll_delay(1), POLL_CAP, "an empty page steps to the cap");
        assert_eq!(
            poll_delay(9),
            POLL_CAP,
            "the ladder never grows past the cap"
        );
    }

    #[test]
    fn json_sse_event_degrades_on_serialization_error_without_panicking() {
        struct FailingSerialize;
        impl serde::Serialize for FailingSerialize {
            fn serialize<S: serde::Serializer>(&self, _s: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("boom"))
            }
        }
        let _ev = json_sse_event(Event::default().event("delta"), &FailingSerialize, "delta");
    }
}
