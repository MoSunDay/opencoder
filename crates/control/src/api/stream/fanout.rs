//! Shared page polling for SSE viewers; `super::sse` is the wiring layer.
//!
//! Viewers watching the same paged node query from the same cursor receive
//! identical pages, so one poller per `(stream, cursor)` group serves all of
//! them: the first subscriber spawns the poller, later subscribers attach a
//! sink, and every viewer keeps its own delivery cursor. The registry is
//! keyed by the poller's *current* cursor: a page that advances the cursor
//! re-keys the group, and a group landing on a cursor another group already
//! serves merges into it. A viewer therefore only attaches to a poller
//! positioned exactly at its own cursor, which is the rows the poller has
//! not fetched yet, so no viewer misses or repeats a row.
//!
//! Lifecycle: the poller exits on a terminal page (`finished` without
//! `more`), a non-200 page (one `error` notice), retirement, or once its
//! last sink closes. Every exit unregisters the group under the registry
//! lock, so an empty group never outlives its task and an attaching viewer
//! never lands on a poller that has already decided to stop.

use super::{poll_delay, PageFetch};
use crate::release::Lifecycle;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
        Arc, Mutex, MutexGuard,
    },
    time::Duration,
};

/// Relaxed safety-net poll interval once push notices are active for a stream.
pub(crate) const FALLBACK_POLL_CAP: Duration = Duration::from_secs(5);

/// Recover the guard even after an unrelated poller panic so a single task
/// failure cannot wedge the shared registry or trigger a double-panic abort
/// inside `Registered::drop`.
fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
use tokio::sync::mpsc;

/// Identifies the paged node query behind a stream; equal keys at equal
/// cursors yield equal pages, which is what makes sharing safe.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum StreamKey {
    Events(String),
    DagStep(String, String),
    DagInstance(String, String, usize),
}

impl StreamKey {
    pub fn execution_id(&self) -> &str {
        match self {
            Self::Events(id) | Self::DagStep(id, _) | Self::DagInstance(id, _, _) => id,
        }
    }
}

/// Registry key: one stream at the poller's current cursor.
#[derive(Clone, PartialEq, Eq, Hash)]
struct GroupKey {
    stream: StreamKey,
    cursor: i64,
}

/// One 200 page as the poller hands it out: the rows past the group cursor
/// (viewers filter again against their own cursor) and the node's terminal
/// verdict (`finished` without `more`).
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub(crate) rows: Vec<Value>,
    pub(crate) ended: bool,
}

impl Batch {
    /// Rows of `body` with `seq > cursor` plus its terminal verdict.
    pub(crate) fn from_page(body: &Value, cursor: i64) -> Batch {
        let rows = body["events"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter(|row| seq_of(row).is_some_and(|seq| seq > cursor))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let ended =
            body["finished"].as_bool().unwrap_or(false) && !body["more"].as_bool().unwrap_or(false);
        Batch { rows, ended }
    }

    /// The cursor once every row of the batch is delivered.
    pub(crate) fn cursor(&self, cursor: i64) -> i64 {
        self.rows.iter().filter_map(seq_of).max().unwrap_or(cursor)
    }
}

fn seq_of(row: &Value) -> Option<i64> {
    row["seq"].as_i64()
}

/// What a poller hands its viewers.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    Page(Batch),
    /// The body of a non-200 poll; the viewer emits one `error` frame.
    Error(Value),
}

/// Per-viewer queue bound in pages. A viewer that stops reading while pages
/// keep arriving is detached instead of buffering without limit: its queue
/// drains, then closes, and the viewer answers with `reconnect` at its own
/// cursor.
pub const VIEWER_QUEUE: usize = 16;

/// One poller's fan-out list. Sinks are only mutated under the registry
/// lock so attach, merge and detach are atomic with re-keying.
struct Group {
    /// Key the group is currently registered under.
    key: Mutex<GroupKey>,
    sinks: Mutex<Vec<mpsc::Sender<Notice>>>,
}

/// Per-execution push wakeup signal shared by all viewer groups of that execution.
struct ExecutionNotice {
    latest_seq: AtomicI64,
    push_enabled: AtomicBool,
    notify: tokio::sync::Notify,
}

impl ExecutionNotice {
    fn new() -> Self {
        Self {
            latest_seq: AtomicI64::new(0),
            push_enabled: AtomicBool::new(false),
            notify: tokio::sync::Notify::new(),
        }
    }
}

/// Live `(stream, cursor)` groups; clones share one map.
#[derive(Clone, Default)]
pub struct Registry {
    groups: Arc<Mutex<HashMap<GroupKey, Arc<Group>>>>,
    notifiers: Arc<Mutex<HashMap<String, Arc<ExecutionNotice>>>>,
}

/// Backstop for a poller that ends without unregistering (panic): its
/// registry entry is still freed when the task drops.
struct Registered {
    registry: Registry,
    group: Arc<Group>,
}

impl Drop for Registered {
    fn drop(&mut self) {
        let mut groups = lock_or_recover(&self.registry.groups);
        let key = lock_or_recover(&self.group.key).clone();
        unregister(&mut groups, &key, &self.group);
        cleanup_notifier(&self.registry.notifiers, &groups, key.stream.execution_id());
    }
}

/// Removes `group` only while it is still the group registered at `key`
/// (a re-keyed or merged group is no longer there) and shrinks idle capacity.
fn unregister(groups: &mut HashMap<GroupKey, Arc<Group>>, key: &GroupKey, group: &Arc<Group>) {
    if groups
        .get(key)
        .is_some_and(|registered| Arc::ptr_eq(registered, group))
    {
        groups.remove(key);
        if groups.capacity() > 64 && groups.len() * 4 < groups.capacity() {
            let target = groups.len().max(16);
            groups.shrink_to(target);
        }
    }
}

fn cleanup_notifier(
    notifiers: &Mutex<HashMap<String, Arc<ExecutionNotice>>>,
    groups: &HashMap<GroupKey, Arc<Group>>,
    exec_id: &str,
) {
    let still_watched = groups.keys().any(|k| k.stream.execution_id() == exec_id);
    if !still_watched {
        let mut map = lock_or_recover(notifiers);
        map.remove(exec_id);
        if map.capacity() > 64 && map.len() * 4 < map.capacity() {
            let target = map.len().max(16);
            map.shrink_to(target);
        }
    }
}

impl Registry {
    /// Attach a viewer that has delivered every row up to `cursor`, so the
    /// group's next page is exactly the viewer's next page. `empty_polls`
    /// seeds the cadence of a group this call creates; an attaching viewer
    /// inherits the running group's cadence.
    pub fn subscribe(
        &self,
        lifecycle: Arc<Lifecycle>,
        stream: StreamKey,
        cursor: i64,
        empty_polls: u32,
        fetch: PageFetch,
    ) -> mpsc::Receiver<Notice> {
        let (sink, viewer) = mpsc::channel(VIEWER_QUEUE);
        let exec_id = stream.execution_id().to_owned();
        let notice = {
            let mut map = lock_or_recover(&self.notifiers);
            map.entry(exec_id)
                .or_insert_with(|| Arc::new(ExecutionNotice::new()))
                .clone()
        };
        let key = GroupKey { stream, cursor };
        let (group, created) = {
            let mut groups = lock_or_recover(&self.groups);
            let (group, created) = match groups.get(&key) {
                Some(group) => (group.clone(), false),
                None => {
                    let group = Arc::new(Group {
                        key: Mutex::new(key.clone()),
                        sinks: Mutex::new(Vec::new()),
                    });
                    groups.insert(key, group.clone());
                    (group, true)
                }
            };
            // Attach under the registry lock (same groups -> sinks order as
            // `poll` and `prune`) so a viewer cannot land on a group whose
            // poller just advanced, merged, or unregistered it.
            lock_or_recover(&group.sinks).push(sink);
            (group, created)
        };
        if created {
            tokio::spawn(poll(
                self.clone(),
                group,
                notice,
                lifecycle,
                fetch,
                empty_polls,
            ));
        }
        viewer
    }

    /// Wake every SSE poller watching `execution_id` when a node pushes an
    /// `ExecutionEventNotice`. Safe to call even if no viewers are attached.
    pub fn notify_execution(&self, execution_id: &str, latest_seq: i64) {
        let notice = {
            let map = lock_or_recover(&self.notifiers);
            map.get(execution_id).cloned()
        };
        if let Some(notice) = notice {
            notice.push_enabled.store(true, Ordering::Release);
            notice.latest_seq.fetch_max(latest_seq, Ordering::Release);
            notice.notify.notify_waiters();
        }
    }

    #[cfg(test)]
    pub(crate) fn notifier_len(&self) -> usize {
        lock_or_recover(&self.notifiers).len()
    }

    /// Number of live groups; an inspection hook for the unit tests.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        lock_or_recover(&self.groups).len()
    }
}

/// One group's loop: wait [`poll_delay`], fetch one page past the group
/// cursor, fan it out under the registry lock, then re-key or merge. The
/// cadence matches a solo stream: a page with rows keeps the floor, a page
/// without rows steps to the cap.
async fn poll(
    registry: Registry,
    group: Arc<Group>,
    notice: Arc<ExecutionNotice>,
    lifecycle: Arc<Lifecycle>,
    fetch: PageFetch,
    mut empty_polls: u32,
) {
    let _registered = Registered {
        registry: registry.clone(),
        group: group.clone(),
    };
    loop {
        // Detached viewers drop their receiver; an abandoned group never
        // polls again.
        if !prune(&registry, &group) {
            return;
        }
        // Arm the waiter BEFORE inspecting `latest_seq` so a push notice that
        // arrived during the previous fetch or races this check is never lost.
        let woken = notice.notify.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        let current_cursor = lock_or_recover(&group.key).cursor;
        if notice.latest_seq.load(Ordering::Acquire) <= current_cursor {
            let wait = if notice.push_enabled.load(Ordering::Acquire) {
                FALLBACK_POLL_CAP
            } else {
                poll_delay(empty_polls)
            };
            tokio::select! {
                _ = &mut woken => {}
                _ = tokio::time::sleep(wait) => {}
                _ = lifecycle.retired() => return,
            }
        }
        // A viewer that left during the wait releases this round as well.
        if !prune(&registry, &group) {
            return;
        }
        let cursor = lock_or_recover(&group.key).cursor;
        let reply = tokio::select! {
            reply = fetch(cursor) => reply,
            _ = lifecycle.retired() => return,
        };
        // Fan-out, re-key and merge happen under the registry lock: a viewer
        // either attaches before the page is handed out or finds the group
        // at its new cursor.
        let mut groups = lock_or_recover(&registry.groups);
        let mut sinks = lock_or_recover(&group.sinks);
        sinks.retain(|sink| !sink.is_closed());
        if sinks.is_empty() {
            unregister(&mut groups, &lock_or_recover(&group.key), &group);
            return;
        }
        if reply.status != 200 {
            for sink in sinks.drain(..) {
                let _ = sink.try_send(Notice::Error(reply.body.clone()));
            }
            unregister(&mut groups, &lock_or_recover(&group.key), &group);
            return;
        }
        let page = Batch::from_page(&reply.body, cursor);
        empty_polls = if page.rows.is_empty() {
            empty_polls.saturating_add(1)
        } else {
            0
        };
        let notice = Notice::Page(page.clone());
        sinks.retain(|sink| match sink.try_send(notice.clone()) {
            Ok(()) => true,
            // Closed: the viewer left. Full: a stalled viewer is detached so
            // it resumes from its own cursor (see `VIEWER_QUEUE`).
            Err(_) => false,
        });
        if page.ended {
            unregister(&mut groups, &lock_or_recover(&group.key), &group);
            return;
        }
        let advanced = page.cursor(cursor);
        if advanced > cursor {
            let mut key = lock_or_recover(&group.key);
            let next = GroupKey {
                stream: key.stream.clone(),
                cursor: advanced,
            };
            unregister(&mut groups, &key, &group);
            match groups.get(&next) {
                // Another group already polls from here: hand the viewers
                // over; their channels stay open, and this poller exits at once.
                Some(target) => {
                    lock_or_recover(&target.sinks).extend(sinks.drain(..));
                    return;
                }
                None => {
                    *key = next.clone();
                    groups.insert(next, group.clone());
                }
            }
        }
    }
}

/// Drops closed sinks and reports whether any viewer remains. Both locks
/// are held together (registry before group) so the "no viewer" decision and
/// the unregistration are one step for attaching viewers.
fn prune(registry: &Registry, group: &Arc<Group>) -> bool {
    let mut groups = lock_or_recover(&registry.groups);
    let mut sinks = lock_or_recover(&group.sinks);
    sinks.retain(|sink| !sink.is_closed());
    if sinks.is_empty() {
        let key = lock_or_recover(&group.key).clone();
        unregister(&mut groups, &key, group);
        cleanup_notifier(&registry.notifiers, &groups, key.stream.execution_id());
        return false;
    }
    true
}

#[cfg(test)]
mod tests;
