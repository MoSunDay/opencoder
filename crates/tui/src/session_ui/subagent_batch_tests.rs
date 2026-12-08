//! `build_subagent_blocks`: the concurrent batch equals the serial per-card
//! rebuild in content AND order, folds every card's spend once in transcript
//! order, and really overlaps the child reads — every read waits on a barrier
//! only a concurrent batch can satisfy, and the high-water mark of in-flight
//! reads pins the semaphore bound.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use opencoder_session::SessionEvent;
use opencoder_store::{
    Delivery, EventKind, SessionEventRecord, SessionFilter, SessionInput, SessionListItem,
    SessionMeta, SessionPatch, Store, SubagentStatus, SubagentTaskRecord,
};
use tokio::sync::Barrier;

use super::subagent_blocks::{
    build_subagent_block, build_subagent_blocks, push_subagent_block, CARD_CONCURRENCY,
};
use crate::chat::{ChatBlock, ChatView};

/// Child log stub. `events_after(child)` optionally waits on `gate`, then
/// answers the child's own persisted `LlmUsage` spend. Everything the card
/// builder never touches panics.
struct GatedChildStore {
    gate: Option<Arc<Barrier>>,
    /// Replays in flight right now / the highest ever observed.
    in_flight: AtomicUsize,
    high_water: AtomicUsize,
    spend: Vec<(String, u64)>,
}

impl GatedChildStore {
    fn new(gate: Option<Arc<Barrier>>, spend: Vec<(String, u64)>) -> Self {
        Self {
            gate,
            in_flight: AtomicUsize::new(0),
            high_water: AtomicUsize::new(0),
            spend,
        }
    }

    fn high_water(&self) -> usize {
        self.high_water.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl Store for GatedChildStore {
    fn backend_name(&self) -> &'static str {
        "gated-child-stub"
    }
    async fn load_messages(&self, _: &str) -> Result<Vec<opencoder_core::Message>> {
        Ok(Vec::new())
    }
    async fn events_after(&self, id: &str, _: i64) -> Result<Vec<SessionEventRecord>> {
        let in_flight = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.high_water.fetch_max(in_flight, Ordering::SeqCst);
        if let Some(gate) = &self.gate {
            gate.wait().await;
        }
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        let total_tokens = self
            .spend
            .iter()
            .find(|(child, _)| child == id)
            .map(|(_, tokens)| *tokens)
            .unwrap_or(0);
        Ok(vec![SessionEventRecord {
            session_id: id.to_string(),
            kind: EventKind::Step,
            payload: serde_json::Value::String(
                serde_json::to_string(&SessionEvent::LlmUsage {
                    total_tokens,
                    input_tokens: 0,
                    output_tokens: 0,
                })
                .unwrap(),
            ),
            ts: 0,
            seq: None,
            sse_kind: Some("llm_usage".into()),
        }])
    }
    async fn create_session(&self, _: &SessionMeta) -> Result<()> {
        unimplemented!()
    }
    async fn get_session(&self, _: &str) -> Result<Option<SessionMeta>> {
        unimplemented!()
    }
    async fn list_sessions(&self, _: &SessionFilter) -> Result<Vec<SessionListItem>> {
        unimplemented!()
    }
    async fn update_session(&self, _: &str, _: &SessionPatch) -> Result<()> {
        unimplemented!()
    }
    async fn delete_session(&self, _: &str) -> Result<()> {
        unimplemented!()
    }
    async fn clear_other_sessions(&self, _: &str) -> Result<u64> {
        unimplemented!()
    }
    async fn append_message(&self, _: &str, _: &opencoder_core::Message) -> Result<i64> {
        unimplemented!()
    }
    async fn append_messages(&self, _: &str, _: &[opencoder_core::Message]) -> Result<Vec<i64>> {
        unimplemented!()
    }
    async fn last_message_seq(&self, _: &str) -> Result<i64> {
        unimplemented!()
    }
    async fn admit_input(&self, _: &SessionInput) -> Result<i64> {
        unimplemented!()
    }
    async fn pending_inputs(&self, _: &str, _: Delivery) -> Result<Vec<SessionInput>> {
        unimplemented!()
    }
    async fn promote_inputs(&self, _: &str, _: i64, _: Delivery) -> Result<Vec<i64>> {
        unimplemented!()
    }
    async fn promote_next_queued(&self, _: &str) -> Result<Option<i64>> {
        unimplemented!()
    }
    async fn claim_next_queue(&self, _: &str) -> Result<Option<(i64, SessionInput)>> {
        unimplemented!()
    }
    async fn delete_input(&self, _: i64) -> Result<()> {
        unimplemented!()
    }
    async fn swap_input_order(&self, _: &str, _: i64, _: i64) -> Result<()> {
        unimplemented!()
    }
    async fn append_events(&self, _: &[SessionEventRecord]) -> Result<Vec<i64>> {
        unimplemented!()
    }
    async fn last_event_seq(&self, _: &str) -> Result<i64> {
        unimplemented!()
    }
    async fn create_subagent_task(&self, _: &SubagentTaskRecord) -> Result<()> {
        unimplemented!()
    }
    async fn complete_subagent_task(&self, _: &str, _: &str, _: &str, _: bool) -> Result<()> {
        unimplemented!()
    }
    async fn list_subagent_tasks(&self, _: &str) -> Result<Vec<SubagentTaskRecord>> {
        unimplemented!()
    }
    async fn get_subagent_task(&self, _: &str) -> Result<Option<SubagentTaskRecord>> {
        unimplemented!()
    }
    async fn cancel_subagent_task(&self, _: &str, _: &str) -> Result<()> {
        unimplemented!()
    }
}

fn child(n: usize) -> String {
    format!("child-{n}")
}

/// Completed record `n` whose child spent `100 * n` tokens.
fn record(n: usize) -> SubagentTaskRecord {
    SubagentTaskRecord {
        task_id: format!("t{n}"),
        name: None,
        parent_session_id: "parent".into(),
        child_session_id: child(n),
        parent_message_id: Some(format!("a{n}")),
        agent: "explore".into(),
        prompt: "explore".into(),
        result: Some(format!("done {n}")),
        status: SubagentStatus::Completed,
        ok: Some(true),
        started_at: n as i64,
        completed_at: Some(n as i64 + 1),
    }
}

/// Ungated stub carrying the spend of records `1..=n`.
fn plain_store(n: usize) -> Arc<GatedChildStore> {
    Arc::new(GatedChildStore::new(
        None,
        (1..=n).map(|i| (child(i), 100 * i as u64)).collect(),
    ))
}

/// `(task id, replayed child spend)` of every subagent card, in order.
fn cards(blocks: &[ChatBlock]) -> Vec<(String, u64)> {
    blocks
        .iter()
        .map(|block| match block {
            ChatBlock::Subagent { id, view, .. } => (id.clone(), view.tokens_total),
            other => panic!("expected a subagent card, got {other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn batch_matches_the_serial_rebuild_in_content_order_and_token_fold() {
    const N: usize = 6;
    let stub = plain_store(N);
    let store: Arc<dyn Store> = stub.clone();
    let order: Vec<SubagentTaskRecord> = (1..=N).map(record).collect();

    let mut serial = Vec::with_capacity(N);
    for task in &order {
        serial.push(build_subagent_block(task, &store).await);
    }
    assert_eq!(
        stub.high_water(),
        1,
        "fixture: a serial build never overlaps"
    );
    let batch = build_subagent_blocks(order, &store).await;

    assert_eq!(cards(&batch), cards(&serial), "cards keep the record order");
    assert_eq!(
        cards(&batch),
        (1..=N)
            .map(|i| (format!("t{i}"), 100 * i as u64))
            .collect::<Vec<_>>(),
        "each card carries its OWN child's spend"
    );
    assert_eq!(
        batch, serial,
        "the batch is the serial rebuild, card for card"
    );

    let mut chat = ChatView::default();
    for block in &batch {
        push_subagent_block(&mut chat, block.clone());
    }
    assert_eq!(
        chat.tokens_total,
        100 * (1..=N as u64).sum::<u64>(),
        "every card's spend folds into the parent exactly once"
    );
}

#[tokio::test]
async fn batch_overlaps_the_child_reads_up_to_the_concurrency_bound() {
    // More cards than permits: the barrier needs a FULL wave, so the batch
    // can only pass when `CARD_CONCURRENCY` reads are in flight together —
    // and the semaphore lets exactly that many through before the next wave.
    const N: usize = 2 * CARD_CONCURRENCY;
    let stub = Arc::new(GatedChildStore::new(
        Some(Arc::new(Barrier::new(CARD_CONCURRENCY))),
        (1..=N).map(|i| (child(i), 100 * i as u64)).collect(),
    ));
    let store: Arc<dyn Store> = stub.clone();
    let order: Vec<SubagentTaskRecord> = (1..=N).map(record).collect();

    let batch = tokio::time::timeout(
        Duration::from_secs(30),
        build_subagent_blocks(order, &store),
    )
    .await
    .expect("a serial build can never satisfy the barrier: the batch must overlap the reads");

    assert_eq!(
        cards(&batch),
        (1..=N)
            .map(|i| (format!("t{i}"), 100 * i as u64))
            .collect::<Vec<_>>(),
        "two waves of concurrent reads still land in record order"
    );
    assert_eq!(
        stub.high_water(),
        CARD_CONCURRENCY,
        "exactly the semaphore bound of child reads run at once"
    );
}
