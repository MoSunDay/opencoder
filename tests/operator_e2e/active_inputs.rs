//! O8 — inputs admitted while an agent round is actively running: a steer
//! and a queue prompt posted mid-turn stay in the session durably — the
//! same `input_id` + payload replays to the same `admitted_seq` with no
//! duplicate row, the same `input_id` with a different payload is refused
//! (409), and after the in-flight turn ends BOTH pending inputs reach the
//! model exactly once: the steer is promoted into the next round and the
//! queued task drains as its own follow-up round.

use crate::support::fleet_proc::Fleet;
use crate::support::http_util::sse_read;
use crate::support::llm_stub::{LlmStub, Script};
use serde_json::json;
use std::time::{Duration, Instant};

const SESSION: &str = "agent-e2e-active-inputs-1";

/// User texts of every conversation round the stub served, in order. A
/// round is a model request without a `max_tokens` cap: the async title
/// side call (`harness/title.rs`, capped at 64 tokens) shares the stub but
/// is not a round, so it is filtered instead of racing its arrival.
fn rounds(stub: &LlmStub) -> Vec<Vec<String>> {
    stub.wait_for_requests(stub.request_count())
        .iter()
        .filter_map(|body| serde_json::from_str::<serde_json::Value>(body).ok())
        .filter(|request| request["max_tokens"].is_null())
        .map(|request| {
            request["messages"]
                .as_array()
                .map(|messages| {
                    messages
                        .iter()
                        .filter(|message| message["role"] == "user")
                        .filter_map(|message| message["content"].as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect()
}

/// Poll until at least `n` rounds are recorded (a round can trail the
/// execution fold, e.g. the follow-up drain after admission).
fn wait_for_rounds(stub: &LlmStub, n: usize) -> Vec<Vec<String>> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let recorded = rounds(stub);
        if recorded.len() >= n {
            return recorded;
        }
        assert!(
            Instant::now() < deadline,
            "only {n} rounds after 30s: {recorded:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn active_round_inputs_steer_queue_idempotent_and_promoted() {
    // The first round parks inside the stub; the promoted rounds read the
    // scripted reply and the stub's overflow default, so no extra call can
    // wedge the drain.
    let stub = LlmStub::spawn(vec![Script::Hold, Script::Text("round two reply".into())]);
    let tmp = tempfile::tempdir().unwrap();
    let fleet = Fleet::spawn_with_config(tmp.path(), stub.port(), json!({}), "op-active-inputs");
    fleet.wait_ready(&["operator", "dag", "agent"]);

    let (status, body) = fleet.http(
        "POST",
        "/api/sessions",
        &json!({"id": SESSION, "kind": "agent", "agent": "act",
                "node_id": fleet.node_id(), "prompt": "first task"}),
    );
    assert_eq!(status, 200, "create: {body}");
    assert!(SESSION.starts_with("agent-"), "agent lane id prefix");
    stub.wait_until_entered(); // the round is in flight (parked in the stub)

    // Steer mid-turn: idempotent retry, conflicting payload refused.
    let steer = json!({"prompt": "extra context", "input_id": "guidance", "delivery": "steer"});
    let (status, first) = fleet.http("POST", &format!("/api/sessions/{SESSION}/prompt"), &steer);
    assert_eq!(status, 200, "steer admit: {first}");
    assert_eq!(first["ok"], json!(true), "{first}");
    let steer_seq = first["admitted_seq"].as_i64().unwrap();
    let (status, retry) = fleet.http("POST", &format!("/api/sessions/{SESSION}/prompt"), &steer);
    assert_eq!(status, 200, "steer retry: {retry}");
    assert_eq!(retry["admitted_seq"], json!(steer_seq), "same row: {retry}");
    let (status, conflict) = fleet.http(
        "POST",
        &format!("/api/sessions/{SESSION}/prompt"),
        &json!({"prompt": "different payload", "input_id": "guidance", "delivery": "steer"}),
    );
    assert_eq!(status, 409, "input id reuse with a new payload: {conflict}");
    assert!(
        conflict["error"]
            .as_str()
            .is_some_and(|e| e.contains("already exists for session")),
        "{conflict}"
    );

    // A queued task lands while the same round is still parked.
    let queued = json!({"prompt": "second task", "input_id": "queued", "delivery": "queue"});
    let (status, qbody) = fleet.http("POST", &format!("/api/sessions/{SESSION}/prompt"), &queued);
    assert_eq!(status, 200, "queue admit: {qbody}");
    let queued_seq = qbody["admitted_seq"].as_i64().unwrap();

    stub.release();
    let doc = fleet.wait_idle(SESSION);
    assert_eq!(
        doc["execution"]["node_id"],
        fleet.node_id(),
        "node fold: {doc}"
    );

    // The transcript holds each prompt exactly once (no loss, no duplicates).
    let (status, detail) = fleet.http("GET", &format!("/api/sessions/{SESSION}"), &json!({}));
    assert_eq!(status, 200, "session read: {detail}");
    let user_texts: Vec<&str> = detail["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "user")
        .flat_map(|message| message["blocks"].as_array().unwrap())
        .filter_map(|block| block["text"].as_str())
        .collect();
    assert_eq!(user_texts.len(), 3, "user turns: {detail}");
    for prompt in ["first task", "extra context", "second task"] {
        assert_eq!(
            user_texts.iter().filter(|text| **text == prompt).count(),
            1,
            "{detail}"
        );
    }

    // Both pending inputs reached the model exactly once, in order: the
    // steer is promoted into the round after the in-flight one, the queued
    // task drains as its own follow-up round with the full history.
    let promoted = wait_for_rounds(&stub, 3);
    assert_eq!(
        promoted,
        vec![
            vec!["first task".to_string()],
            vec!["first task".into(), "extra context".into()],
            vec![
                "first task".into(),
                "extra context".into(),
                "second task".into()
            ],
        ],
        "round promotion: {promoted:?}"
    );

    // Post-completion retry of the same input id: same row, no new driver,
    // and after a settle window still no duplicate round.
    let (status, retry) = fleet.http("POST", &format!("/api/sessions/{SESSION}/prompt"), &queued);
    assert_eq!(status, 200, "queue retry: {retry}");
    assert_eq!(
        retry["admitted_seq"],
        json!(queued_seq),
        "same row: {retry}"
    );
    assert_eq!(
        retry["driver_ensured"],
        json!(false),
        "no drain re-kick: {retry}"
    );
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(wait_for_rounds(&stub, 3).len(), 3, "no duplicate round");

    // A plain follow-up still drains normally with the composed history.
    let (status, body) = fleet.http(
        "POST",
        &format!("/api/sessions/{SESSION}/prompt"),
        &json!({"prompt": "continue later", "input_id": "later"}),
    );
    assert_eq!(status, 200, "follow-up: {body}");
    fleet.wait_idle(SESSION);
    let later = wait_for_rounds(&stub, 4);
    assert_eq!(
        later.last(),
        Some(&vec![
            "first task".into(),
            "extra context".into(),
            "second task".into(),
            "continue later".into(),
        ]),
        "follow-up round: {later:?}"
    );
}

const IDLE_SESSION: &str = "agent-e2e-idle-admit-1";

/// O8b — inputs admitted while NO run is active after a hard interrupt:
/// the cancelled run keeps its transcript (prompt unanswered), a steer and
/// a queued prompt then land on the idle session, and the driver they
/// ensure must absorb the steer ALONE at the run-entry boundary and let the
/// queued row wait for its own follow-up round — one pending input per
/// provider submission, steer priority over queue, across a hard cancel.
#[test]
fn interrupt_then_idle_admitted_steer_queue_separate_rounds() {
    // Round #1 parks in the stub; the re-kicked run's two rounds read the
    // scripted replies. The hard-cancelled session skips title generation
    // (a cancelled drain must exit promptly), so no side call consumes a
    // script entry mid-scenario; overflow defaults cover any stray call.
    let stub = LlmStub::spawn(vec![
        Script::Hold,
        Script::Text("steer round reply".into()),
        Script::Text("queue round reply".into()),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let fleet = Fleet::spawn_with_config(tmp.path(), stub.port(), json!({}), "op-idle-admit");
    fleet.wait_ready(&["operator", "dag", "agent"]);

    let (status, body) = fleet.http(
        "POST",
        "/api/sessions",
        &json!({"id": IDLE_SESSION, "kind": "agent", "agent": "act",
                "node_id": fleet.node_id(), "prompt": "first task"}),
    );
    assert_eq!(status, 200, "create: {body}");
    stub.wait_until_entered(); // round #1 parked in the stub

    // Hard cancel: the in-flight round folds to `interrupted` and the
    // session goes idle with the prompt unanswered.
    let (status, body) = fleet.http(
        "POST",
        &format!("/api/sessions/{IDLE_SESSION}/interrupt"),
        &json!({}),
    );
    assert_eq!(status, 200, "interrupt: {body}");
    fleet.wait_status(IDLE_SESSION, "interrupted fold", 30, |doc| {
        doc["execution"]["status"] == "interrupted"
    });

    // Both pending inputs land while no run is active. The steer admission
    // ensures the driver; the queue admission rides it (one driver per
    // session, durable rows for whichever admission arrives first).
    let steer =
        json!({"prompt": "extra context", "input_id": "idle-guidance", "delivery": "steer"});
    let (status, first) = fleet.http(
        "POST",
        &format!("/api/sessions/{IDLE_SESSION}/prompt"),
        &steer,
    );
    assert_eq!(status, 200, "idle steer admit: {first}");
    let steer_seq = first["admitted_seq"].as_i64().unwrap();
    let (status, qbody) = fleet.http(
        "POST",
        &format!("/api/sessions/{IDLE_SESSION}/prompt"),
        &json!({"prompt": "second task", "input_id": "idle-queued", "delivery": "queue"}),
    );
    assert_eq!(status, 200, "idle queue admit: {qbody}");

    // Wait for the re-kicked run's first provider request. If both
    // admissions landed inside the previous run's teardown window, the
    // hard cancel makes the admission watcher decline to resurrect the
    // run — an idempotent retry is then the durable way in: same row, no
    // duplicate input, and it never fires the turn interrupt (a retry of
    // an existing steer row must not abort the round it should join).
    let deadline = Instant::now() + Duration::from_secs(20);
    while stub.request_count() < 2 {
        assert!(Instant::now() < deadline, "re-kick never started a run");
        let (status, retry) = fleet.http(
            "POST",
            &format!("/api/sessions/{IDLE_SESSION}/prompt"),
            &steer,
        );
        assert_eq!(status, 200, "re-kick: {retry}");
        assert_eq!(retry["admitted_seq"], json!(steer_seq), "same row: {retry}");
        std::thread::sleep(Duration::from_millis(100));
    }
    fleet.wait_idle(IDLE_SESSION);

    // Steer ALONE first, queued task ALONE after: the run-entry boundary
    // claims the steer into its own round; the queued row drains as the
    // follow-up round with the full history.
    let promoted = wait_for_rounds(&stub, 3);
    assert_eq!(
        promoted,
        vec![
            vec!["first task".to_string()],
            vec!["first task".into(), "extra context".into()],
            vec![
                "first task".into(),
                "extra context".into(),
                "second task".into()
            ],
        ],
        "idle-admit round separation: {promoted:?}"
    );

    // The transcript holds each prompt exactly once (no loss, no
    // duplicates across the cancel + re-kick).
    let (status, detail) = fleet.http("GET", &format!("/api/sessions/{IDLE_SESSION}"), &json!({}));
    assert_eq!(status, 200, "session read: {detail}");
    let user_texts: Vec<&str> = detail["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "user")
        .flat_map(|message| message["blocks"].as_array().unwrap())
        .filter_map(|block| block["text"].as_str())
        .collect();
    assert_eq!(user_texts.len(), 3, "user turns: {detail}");
    for prompt in ["first task", "extra context", "second task"] {
        assert_eq!(
            user_texts.iter().filter(|text| **text == prompt).count(),
            1,
            "{detail}"
        );
    }

    // Event contract on the wire: each pending input consumed exactly
    // once, the steer FIRST, and both runs closed with terminal frames.
    let frames = sse_read(
        &fleet.base,
        &format!("/api/executions/{IDLE_SESSION}/events"),
        crate::support::fleet_proc::TOKEN,
        0,
        None,
    );
    let kinds: Vec<&str> = frames.iter().map(|f| f.event.as_str()).collect();
    // The session's own first prompt is also consumed through the queue-pop
    // path, so `queue_consumed` fires once for it inside the cancelled run;
    // the scenario's queued row must add exactly one more, carrying its
    // prompt as the echo text.
    let queue_hits: Vec<usize> = frames
        .iter()
        .enumerate()
        .filter(|(_, f)| f.event == "queue_consumed")
        .map(|(i, _)| i)
        .collect();
    let row_hits: Vec<usize> = queue_hits
        .iter()
        .copied()
        .filter(|i| {
            frames[*i].data["text"]
                .as_str()
                .is_some_and(|t| t.contains("second task"))
        })
        .collect();
    let steer_at = kinds
        .iter()
        .position(|k| *k == "steer_consumed")
        .expect("steer consumed exactly once");
    assert_eq!(
        kinds.iter().filter(|k| **k == "steer_consumed").count(),
        1,
        "steer consumed once: {kinds:?}"
    );
    assert_eq!(
        row_hits.len(),
        1,
        "queued row consumed exactly once: {kinds:?}"
    );
    assert!(
        steer_at < row_hits[0],
        "steer must be consumed before the queued input, got {kinds:?}"
    );
    assert!(
        kinds.contains(&"done"),
        "terminal frames present, got {kinds:?}"
    );
}
