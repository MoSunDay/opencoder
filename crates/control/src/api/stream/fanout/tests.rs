use super::*;
use opencoder_core::fleet::RpcReply;
use serde_json::json;
use std::time::Duration;
use tokio::sync::{mpsc::Receiver, Notify};

/// Cursors of every poll a mock page source has served.
type Calls = Arc<Mutex<Vec<i64>>>;

const FLOOR: Duration = Duration::from_millis(300);
const CAP: Duration = Duration::from_secs(1);
const MS: Duration = Duration::from_millis(1);

fn row(seq: i64) -> Value {
    json!({"seq": seq, "kind": "log", "data": {"n": seq}})
}

/// A node page: the rows plus the `finished` / `more` flags.
fn page(rows: Vec<i64>, finished: bool, more: bool) -> RpcReply {
    let events = rows.iter().map(|seq| row(*seq)).collect::<Vec<_>>();
    RpcReply::ok(json!({"events": events, "finished": finished, "more": more}))
}

/// The notice a poller makes of a page: rows past the cursor and the verdict.
fn served(rows: Vec<i64>, ended: bool) -> Notice {
    Notice::Page(Batch {
        rows: rows.into_iter().map(row).collect(),
        ended,
    })
}

/// A page source answering from `reply(cursor)` and recording every poll.
fn source(calls: &Calls, reply: impl Fn(i64) -> RpcReply + Send + Sync + 'static) -> PageFetch {
    let calls = Arc::clone(calls);
    Arc::new(move |cursor| {
        calls.lock().unwrap().push(cursor);
        let reply = reply(cursor);
        Box::pin(async move { reply })
    })
}

/// A page source that records the poll, then waits for `gate`.
fn hanging(calls: &Calls, gate: Arc<Notify>) -> PageFetch {
    let calls = Arc::clone(calls);
    Arc::new(move |cursor| {
        calls.lock().unwrap().push(cursor);
        let gate = Arc::clone(&gate);
        Box::pin(async move {
            gate.notified().await;
            page(vec![], false, false)
        })
    })
}

fn cursors(calls: &Calls) -> Vec<i64> {
    calls.lock().unwrap().clone()
}

async fn both<T>(a: &mut Receiver<T>, b: &mut Receiver<T>) -> (Option<T>, Option<T>) {
    (a.recv().await, b.recv().await)
}

/// Lets `duration` of paused time pass: the sleep relies on auto-advance,
/// which fires every pending timer up to the new time in order (no real
/// waiting), and the yields let the woken poller act on what fired.
async fn pass(duration: Duration) {
    tokio::time::sleep(duration).await;
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
}

fn key() -> StreamKey {
    StreamKey::Events("run-1".into())
}

#[tokio::test(start_paused = true)]
async fn viewers_of_one_stream_and_cursor_share_a_single_poll() {
    let registry = Registry::default();
    let lifecycle = Arc::new(Lifecycle::default());
    let leader = Arc::new(Mutex::new(Vec::new()));
    let follower = Arc::new(Mutex::new(Vec::new()));
    let mut first = registry.subscribe(
        lifecycle.clone(),
        key(),
        0,
        0,
        source(&leader, |cursor| match cursor {
            0 => page(vec![1, 2], false, false),
            2 => page(vec![3], false, false),
            _ => page(vec![], false, false),
        }),
    );
    let mut second = registry.subscribe(
        lifecycle,
        key(),
        0,
        0,
        source(&follower, |_| page(vec![], false, false)),
    );
    assert_eq!(registry.len(), 1, "one stream at one cursor is one group");
    assert!(cursors(&leader).is_empty(), "idle before round one");

    pass(FLOOR).await;
    assert_eq!(cursors(&leader), vec![0], "two viewers, one poll");
    let (a, b) = both(&mut first, &mut second).await;
    assert_eq!(a, Some(served(vec![1, 2], false)));
    assert_eq!(a, b, "both viewers receive the same page");

    // Rows keep the floor: the next round follows 300 ms later from the
    // cursor the shared page ended on.
    pass(FLOOR - MS).await;
    assert_eq!(cursors(&leader), vec![0]);
    pass(MS).await;
    assert_eq!(cursors(&leader), vec![0, 2]);
    let (a, b) = both(&mut first, &mut second).await;
    assert_eq!(a, Some(served(vec![3], false)));
    assert_eq!(a, b);

    // Rows again keep the floor; that round's page is empty.
    pass(FLOOR).await;
    assert_eq!(cursors(&leader), vec![0, 2, 3]);
    let (a, b) = both(&mut first, &mut second).await;
    assert_eq!(a, Some(served(vec![], false)));
    assert_eq!(a, b);

    // The empty page steps the round to the one second cap.
    pass(CAP - MS).await;
    assert_eq!(cursors(&leader), vec![0, 2, 3]);
    pass(MS).await;
    assert_eq!(cursors(&leader), vec![0, 2, 3, 3]);
    assert!(cursors(&follower).is_empty(), "the follower never polls");
}

#[tokio::test(start_paused = true)]
async fn diverging_cursors_poll_separately_until_the_trailing_group_merges() {
    let registry = Registry::default();
    let lifecycle = Arc::new(Lifecycle::default());
    let trailing = Arc::new(Mutex::new(Vec::new()));
    let leading = Arc::new(Mutex::new(Vec::new()));
    let mut behind = registry.subscribe(
        lifecycle.clone(),
        key(),
        0,
        0,
        source(&trailing, |cursor| match cursor {
            0 => page((1..=9).collect(), false, false),
            _ => page(vec![], false, false),
        }),
    );
    let mut ahead = registry.subscribe(
        lifecycle,
        key(),
        9,
        1,
        source(&leading, |_| page(vec![], false, false)),
    );
    assert_eq!(registry.len(), 2, "different cursors are different groups");
    pass(FLOOR).await;
    assert_eq!(cursors(&trailing), vec![0]);
    // An empty first page: the group waits the cap, not the floor.
    pass(CAP - MS - FLOOR).await;
    assert!(
        cursors(&leading).is_empty(),
        "an empty first page waits the cap"
    );
    pass(MS).await;
    assert_eq!(cursors(&leading), vec![9]);
    let (a, b) = both(&mut behind, &mut ahead).await;
    assert_eq!(a, Some(served((1..=9).collect(), false)));
    assert_eq!(b, Some(served(vec![], false)));
    // The trailing page landed exactly on the leading cursor: one group now.
    assert_eq!(registry.len(), 1, "the caught-up group merges");

    pass(CAP).await;
    assert_eq!(cursors(&trailing), vec![0], "the merged poller stops");
    assert_eq!(cursors(&leading), vec![9, 9]);
    let (a, b) = both(&mut behind, &mut ahead).await;
    assert_eq!(a, b, "both viewers are served by the surviving group");
}

#[tokio::test(start_paused = true)]
async fn last_viewer_detaching_stops_the_poller() {
    let registry = Registry::default();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let viewer = registry.subscribe(
        Arc::new(Lifecycle::default()),
        key(),
        0,
        0,
        source(&calls, |cursor| page(vec![cursor + 1], false, false)),
    );
    pass(FLOOR).await;
    assert_eq!(cursors(&calls), vec![0]);
    drop(viewer);
    // The next round is already scheduled: waking it finds no viewer.
    pass(Duration::from_secs(10)).await;
    assert_eq!(cursors(&calls), vec![0], "no poll after the last detach");
    assert_eq!(registry.len(), 0, "the empty group is removed");
}

#[tokio::test(start_paused = true)]
async fn detaching_during_a_poll_does_not_schedule_another() {
    let registry = Registry::default();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let gate = Arc::new(Notify::new());
    let viewer = registry.subscribe(
        Arc::new(Lifecycle::default()),
        key(),
        0,
        0,
        hanging(&calls, Arc::clone(&gate)),
    );
    pass(FLOOR).await;
    assert_eq!(cursors(&calls), vec![0], "the in-flight poll started");
    drop(viewer);
    gate.notify_waiters();
    pass(Duration::from_secs(10)).await;
    assert_eq!(cursors(&calls), vec![0], "the finished poll is the last");
    assert_eq!(registry.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn poll_cadence_keeps_the_300ms_first_round_and_1s_idle_cap() {
    let registry = Registry::default();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut viewer = registry.subscribe(
        Arc::new(Lifecycle::default()),
        key(),
        0,
        0,
        source(&calls, |cursor| match cursor {
            0 => page(vec![1], false, false),
            _ => page(vec![], false, false),
        }),
    );
    // A first page with rows: the first round waits the floor.
    pass(FLOOR - MS).await;
    assert!(cursors(&calls).is_empty());
    pass(MS).await;
    assert_eq!(cursors(&calls), vec![0]);
    assert_eq!(viewer.recv().await, Some(served(vec![1], false)));
    // Rows again keep the floor; the page after them is empty.
    pass(FLOOR - MS).await;
    assert_eq!(cursors(&calls), vec![0]);
    pass(MS).await;
    assert_eq!(cursors(&calls), vec![0, 1]);
    // Each empty page waits the cap, and the ladder never grows past it.
    let mut expected = vec![0, 1];
    for _ in 0..3 {
        pass(CAP - MS).await;
        assert_eq!(
            cursors(&calls),
            expected,
            "one millisecond short of the cap"
        );
        pass(MS).await;
        expected.push(1);
        assert_eq!(cursors(&calls), expected);
    }
}

#[tokio::test(start_paused = true)]
async fn error_page_reaches_every_viewer_and_retires_the_group() {
    let registry = Registry::default();
    let lifecycle = Arc::new(Lifecycle::default());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut first = registry.subscribe(
        lifecycle.clone(),
        key(),
        0,
        0,
        source(&calls, |_| RpcReply::error(500, "boom")),
    );
    let mut second = registry.subscribe(
        lifecycle,
        key(),
        0,
        0,
        source(&calls, |_| page(vec![], false, false)),
    );
    pass(FLOOR).await;
    let (a, b) = both(&mut first, &mut second).await;
    assert_eq!(a, Some(Notice::Error(json!({"error": "boom"}))));
    assert_eq!(a, b);
    assert_eq!(first.recv().await, None, "closes after the error");
    assert_eq!(second.recv().await, None);
    assert_eq!(registry.len(), 0);
    pass(Duration::from_secs(10)).await;
    assert_eq!(cursors(&calls), vec![0], "no poll after the error page");
}

#[tokio::test(start_paused = true)]
async fn finished_page_closes_every_viewer_without_further_polls() {
    let registry = Registry::default();
    let lifecycle = Arc::new(Lifecycle::default());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut first = registry.subscribe(
        lifecycle.clone(),
        key(),
        0,
        0,
        source(&calls, |_| page(vec![7], true, false)),
    );
    let mut second = registry.subscribe(
        lifecycle,
        key(),
        0,
        0,
        source(&calls, |_| page(vec![], false, false)),
    );
    pass(FLOOR).await;
    let (a, b) = both(&mut first, &mut second).await;
    assert_eq!(a, Some(served(vec![7], true)));
    assert_eq!(a, b);
    assert_eq!(first.recv().await, None);
    assert_eq!(second.recv().await, None);
    assert_eq!(registry.len(), 0);
    pass(Duration::from_secs(10)).await;
    assert_eq!(cursors(&calls), vec![0]);
}

#[tokio::test(start_paused = true)]
async fn retirement_interrupts_a_hanging_poll_and_closes_the_group() {
    let registry = Registry::default();
    let lifecycle = Arc::new(Lifecycle::default());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut viewer = registry.subscribe(
        lifecycle.clone(),
        key(),
        0,
        0,
        hanging(&calls, Arc::new(Notify::new())),
    );
    pass(FLOOR).await;
    assert_eq!(cursors(&calls), vec![0]);
    lifecycle.retire();
    assert_eq!(viewer.recv().await, None, "the viewer is released at once");
    assert_eq!(registry.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn stalled_viewer_is_detached_at_the_queue_bound() {
    let registry = Registry::default();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let source = source(&calls, |cursor| page(vec![cursor + 1], false, false));
    let mut stalled =
        registry.subscribe(Arc::new(Lifecycle::default()), key(), 0, 0, source.clone());
    let mut reading = registry.subscribe(Arc::new(Lifecycle::default()), key(), 0, 0, source);
    // One page per round; only the second viewer keeps reading.
    let mut served = 0;
    for _ in 0..=VIEWER_QUEUE {
        pass(FLOOR).await;
        while reading.try_recv().is_ok() {
            served += 1;
        }
    }
    assert_eq!(cursors(&calls).len(), VIEWER_QUEUE + 1);
    assert_eq!(served, VIEWER_QUEUE + 1, "the live viewer keeps every page");
    let mut queued = 0;
    while stalled.try_recv().is_ok() {
        queued += 1;
    }
    assert_eq!(queued, VIEWER_QUEUE, "the bound is exactly the queue depth");
    assert_eq!(stalled.recv().await, None, "then the viewer is let go");
    assert_eq!(registry.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn groups_are_isolated_by_stream_key() {
    let registry = Registry::default();
    let lifecycle = Arc::new(Lifecycle::default());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut viewers = Vec::new();
    for stream in [
        StreamKey::Events("a".into()),
        StreamKey::Events("b".into()),
        StreamKey::DagStep("a".into(), "fetch".into()),
        StreamKey::DagInstance("a".into(), "fetch".into(), 2),
    ] {
        let source = source(&calls, |_| page(vec![1], true, false));
        viewers.push(registry.subscribe(lifecycle.clone(), stream, 0, 0, source));
    }
    assert_eq!(registry.len(), 4);
    pass(FLOOR).await;
    assert_eq!(cursors(&calls), vec![0; 4]);
    for viewer in &mut viewers {
        assert_eq!(viewer.recv().await, Some(served(vec![1], true)));
    }
    assert_eq!(registry.len(), 0, "every finished group is gone");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_subscribe_while_polling_never_misses_a_page() {
    // Drive real multi-threaded contention between `subscribe` and `poll`
    // across cursor advances, merges and terminal pages: every viewer must see
    // the exact tail `(start..=3]` without skipping a page or hitting premature
    // EOF from attaching to a just-unregistered group.
    for _ in 0..8 {
        let registry = Registry::default();
        let lifecycle = Arc::new(Lifecycle::default());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let fetch = source(&calls, |cursor| match cursor {
            0 => page(vec![1], false, false),
            1 => page(vec![2], false, false),
            2 => page(vec![3], true, false),
            _ => page(vec![], true, false),
        });
        let mut handles = Vec::new();
        for start in [0i64, 0, 1, 1, 2, 2] {
            let registry = registry.clone();
            let lifecycle = lifecycle.clone();
            let fetch = fetch.clone();
            handles.push(tokio::spawn(async move {
                let mut viewer = registry.subscribe(lifecycle, key(), start, 0, fetch);
                let mut seen = Vec::new();
                while let Some(notice) = viewer.recv().await {
                    match notice {
                        Notice::Page(batch) => {
                            for row in &batch.rows {
                                if let Some(seq) = row["seq"].as_i64() {
                                    seen.push(seq);
                                }
                            }
                            if batch.ended {
                                break;
                            }
                        }
                        Notice::Error(err) => panic!("unexpected error notice: {err}"),
                    }
                }
                let expected: Vec<i64> = ((start + 1)..=3).collect();
                assert_eq!(seen, expected, "viewer starting at {start}");
            }));
        }
        for handle in handles {
            handle.await.unwrap();
        }
        assert_eq!(registry.len(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn poisoned_registry_mutex_recovers_without_aborting_future_subscribers() {
    let registry = Registry::default();
    let cloned = registry.clone();
    let _ = std::thread::spawn(move || {
        let _guard = cloned.groups.lock().unwrap();
        panic!("intentional poison");
    })
    .join();
    assert!(registry.groups.is_poisoned());

    let lifecycle = Arc::new(Lifecycle::default());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let fetch = source(&calls, |_| page(vec![1], true, false));
    let mut viewer = registry.subscribe(lifecycle, key(), 0, 0, fetch);
    pass(FLOOR).await;
    assert_eq!(viewer.recv().await, Some(served(vec![1], true)));
    assert_eq!(viewer.recv().await, None);
    assert_eq!(registry.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn push_notice_wakes_immediately_relaxes_fallback_to_5s_and_cleans_up() {
    let registry = Registry::default();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let next_seq = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let seq_clone = next_seq.clone();
    let mut viewer = registry.subscribe(
        Arc::new(Lifecycle::default()),
        key(),
        0,
        1,
        source(&calls, move |cursor| {
            let latest = seq_clone.load(std::sync::atomic::Ordering::SeqCst);
            if latest > cursor {
                page((cursor + 1..=latest).collect(), false, false)
            } else {
                page(vec![], false, false)
            }
        }),
    );
    tokio::task::yield_now().await;
    assert_eq!(registry.notifier_len(), 1);

    // Push notice wakes immediately without waiting 300ms/1000ms.
    next_seq.store(1, std::sync::atomic::Ordering::SeqCst);
    registry.notify_execution(key().execution_id(), 1);
    assert_eq!(viewer.recv().await, Some(served(vec![1], false)));
    assert_eq!(cursors(&calls), vec![0]);

    // Push notice while push-enabled relaxes idle fallback to 5s (no poll at 4.9s).
    pass(Duration::from_millis(4900)).await;
    assert_eq!(cursors(&calls), vec![0], "must not poll before 5s fallback");
    pass(Duration::from_millis(100)).await;
    assert_eq!(cursors(&calls), vec![0, 1], "5s fallback fires safely");
    assert_eq!(viewer.recv().await, Some(served(vec![], false)));

    // Second push wakes immediately again.
    next_seq.store(2, std::sync::atomic::Ordering::SeqCst);
    registry.notify_execution(key().execution_id(), 2);
    assert_eq!(viewer.recv().await, Some(served(vec![2], false)));

    // Dropping the last viewer cleans up both groups and notifiers.
    drop(viewer);
    registry.notify_execution(key().execution_id(), 3);
    pass(Duration::from_millis(10)).await;
    assert_eq!(registry.len(), 0);
    assert_eq!(registry.notifier_len(), 0);
}
