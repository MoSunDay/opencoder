//! Session-row creation timing. The default is LAZY: a session built with a
//! store writes nothing until its first record, and that record materializes
//! the row (a plain TUI startup relies on this - no write transaction sits on
//! its first-frame path). Front-ends that do need the durable row before the
//! first message call `SessionState::ensure_session_row`: the row is created
//! once, idempotently, and the listing reports it as carrying no user message
//! until one is persisted - which is what keeps it out of `/task`.
//! Either way the row starts untitled (no user text exists yet); the first
//! persisted user message backfills `title` through the regular persist path.

mod support;

use std::sync::Arc;

use opencoder_core::{Config, Message};
use opencoder_llm::{ChatStream, MockChatClient};
use opencoder_session::resume;
use opencoder_store::{SessionFilter, Store};

use support::{agent_with, memory_store};

/// `(rows listed for id, has_user_message)`; `None` when the id is not listed.
async fn listed(store: &Arc<dyn Store>, id: &str) -> Option<(usize, bool)> {
    let items = store
        .list_sessions(&SessionFilter::default())
        .await
        .unwrap();
    let matched: Vec<_> = items.iter().filter(|s| s.id == id).collect();
    matched.first().map(|s| (matched.len(), s.has_user_message))
}

#[tokio::test]
async fn ensure_session_row_is_idempotent_and_hidden_until_first_user_message() {
    let store = memory_store().await;
    let mock: Arc<dyn ChatStream> = Arc::new(MockChatClient::new());
    let (_dir, session) = agent_with(mock);
    let id = session.id.clone();
    let mut session = session.with_store(store.clone());

    // Before the call nothing is persisted (construction stays lazy).
    assert!(store.get_session(&id).await.unwrap().is_none());

    session.ensure_session_row().await.unwrap();
    session.ensure_session_row().await.unwrap();

    let meta = store.get_session(&id).await.unwrap().expect("row exists");
    assert_eq!(meta.agent.as_deref(), Some("act"));
    assert_eq!(meta.model.as_deref(), Some(session.config.model.as_str()));
    // Created before any user text: the row starts untitled.
    assert_eq!(meta.title, None);
    // One row, not one per call, and no user message yet.
    assert_eq!(listed(&store, &id).await, Some((1, false)));
    assert_eq!(store.load_messages(&id).await.unwrap().len(), 0);

    // The first user message flips the flag through the regular persist path
    // and backfills the title the eager row could not derive yet.
    session.record(Message::user("u1", "hello")).await;

    assert_eq!(listed(&store, &id).await, Some((1, true)));
    assert_eq!(store.load_messages(&id).await.unwrap().len(), 1);
    let meta = store.get_session(&id).await.unwrap().expect("row exists");
    assert_eq!(meta.title.as_deref(), Some("hello"));

    // Later user messages never rewrite the (first-user-text) title.
    session.record(Message::user("u2", "second")).await;
    let meta = store.get_session(&id).await.unwrap().expect("row exists");
    assert_eq!(meta.title.as_deref(), Some("hello"));
}

/// A non-user message persisted first neither consumes the pending title nor
/// flips the visibility flag; the first user text then backfills both.
#[tokio::test]
async fn title_backfill_waits_for_the_first_user_text() {
    let store = memory_store().await;
    let mock: Arc<dyn ChatStream> = Arc::new(MockChatClient::new());
    let (_dir, session) = agent_with(mock);
    let id = session.id.clone();
    let mut session = session.with_store(store.clone());
    session.ensure_session_row().await.unwrap();

    session.record(Message::assistant("a1")).await;

    assert_eq!(listed(&store, &id).await, Some((1, false)));
    assert_eq!(store.get_session(&id).await.unwrap().unwrap().title, None);

    session.record(Message::user("u1", "real prompt")).await;

    assert_eq!(listed(&store, &id).await, Some((1, true)));
    assert_eq!(
        store
            .get_session(&id)
            .await
            .unwrap()
            .unwrap()
            .title
            .as_deref(),
        Some("real prompt")
    );
}

/// Without a store there is nothing to create: the call is a no-op that must
/// not flip the created flag, so a later `with_store` + ensure still writes.
#[tokio::test]
async fn ensure_session_row_without_store_defers_to_the_first_store() {
    let mock: Arc<dyn ChatStream> = Arc::new(MockChatClient::new());
    let (_dir, mut session) = agent_with(mock);
    let id = session.id.clone();

    session.ensure_session_row().await.unwrap();

    let store = memory_store().await;
    let mut session = session.with_store(store.clone());
    session.ensure_session_row().await.unwrap();
    assert!(store.get_session(&id).await.unwrap().is_some());
}

/// Resuming an eagerly created, never-used row keeps the title pending: the
/// first user message after the resume backfills it. Once the row carries a
/// title, a later resume never rewrites it.
#[tokio::test]
async fn resumed_empty_startup_row_still_backfills_its_title() {
    let store = memory_store().await;
    let mock: Arc<dyn ChatStream> = Arc::new(MockChatClient::new());
    let (_dir, session) = agent_with(mock);
    let id = session.id.clone();
    let workdir = session.working_dir.clone();
    let mut session = session.with_store(store.clone());
    session.ensure_session_row().await.unwrap();
    assert_eq!(store.get_session(&id).await.unwrap().unwrap().title, None);

    let reopen = || {
        resume(
            store.clone(),
            &id,
            Config::default(),
            Arc::new(MockChatClient::new()) as Arc<dyn ChatStream>,
            workdir.clone(),
        )
    };
    let mut resumed = reopen().await.unwrap();
    assert_eq!(listed(&store, &id).await, Some((1, false)));

    resumed.record(Message::user("u1", "after resume")).await;

    assert_eq!(listed(&store, &id).await, Some((1, true)));
    assert_eq!(
        store
            .get_session(&id)
            .await
            .unwrap()
            .unwrap()
            .title
            .as_deref(),
        Some("after resume")
    );

    let mut titled = reopen().await.unwrap();
    titled.record(Message::user("u2", "later")).await;
    assert_eq!(
        store
            .get_session(&id)
            .await
            .unwrap()
            .unwrap()
            .title
            .as_deref(),
        Some("after resume"),
        "a titled row is not pending again"
    );
}

/// Plain TUI startup is lazy: a session built with a store but never
/// `ensure`d writes nothing until its first record, and that record
/// materializes exactly one row - visible (it carries the user message) and
/// titled. Startup therefore has no write transaction to wait on, even when
/// another process holds the store's write lock.
#[tokio::test]
async fn plain_startup_stays_lazy_until_the_first_record() {
    let store = memory_store().await;
    let mock: Arc<dyn ChatStream> = Arc::new(MockChatClient::new());
    let (_dir, session) = agent_with(mock);
    let id = session.id.clone();
    let mut session = session.with_store(store.clone());

    assert!(store.get_session(&id).await.unwrap().is_none());
    assert_eq!(listed(&store, &id).await, None);

    session.record(Message::user("u1", "first prompt")).await;

    assert_eq!(listed(&store, &id).await, Some((1, true)));
    let meta = store.get_session(&id).await.unwrap().expect("row exists");
    assert_eq!(meta.title.as_deref(), Some("first prompt"));
    assert_eq!(meta.agent.as_deref(), Some("act"));
    assert_eq!(meta.model.as_deref(), Some(session.config.model.as_str()));
}
