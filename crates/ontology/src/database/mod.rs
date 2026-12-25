mod catalog;
mod entities;
mod freshness;
mod freshness_review;
pub(crate) mod model;
mod schema;
pub use schema::{SchemaPolicy, CONTRACT as SCHEMA_CONTRACT};
mod seeding;
mod store;
pub(crate) mod text_revision;
mod values;
mod vectors;

pub(crate) use freshness::FreshnessPolicyFields;
pub(crate) use store::Store;
pub(crate) use values::{intrinsic_complete_from_loaded, validate_structured_value};

use crate::error::AppError;
use opencoder_database::ConnectionLease;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc,
    },
};
use tokio::sync::Notify;

tokio::task_local! { pub(crate) static REQUEST_CONNECTION: ConnectionLease; }

#[derive(Clone)]
pub(crate) struct Database {
    pub db: opencoder_database::Database,
    #[cfg(test)]
    fallback: ConnectionLease,
    pub active: Arc<AtomicUsize>,
    pub changed: Arc<Notify>,
    graph_rev: Arc<AtomicU64>,
}

impl Database {
    pub async fn open(path: &Path, files: &Path, policy: SchemaPolicy) -> Result<Self, AppError> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let db = opencoder_database::Database::open(path).await?;
        let files = files.to_owned();
        // Inspect on the initialization connection. A pooled read transaction
        // before DDL could itself retain Turso's previous schema snapshot.
        db.write(move |connection| async move {
            if !schema::ready(&connection, &files, policy).await? {
                schema::bootstrap(&connection, &files, policy).await?;
            }
            Ok(())
        })
        .await?;
        Ok(Self {
            #[cfg(test)]
            fallback: db.connect().await?,
            db,
            active: Arc::new(AtomicUsize::new(0)),
            changed: Arc::new(Notify::new()),
            graph_rev: Arc::new(AtomicU64::new(1)),
        })
    }

    pub async fn store(&self) -> Store {
        #[cfg(test)]
        let connection = REQUEST_CONNECTION
            .try_with(Clone::clone)
            .unwrap_or_else(|_| self.fallback.clone());
        #[cfg(not(test))]
        let connection = REQUEST_CONNECTION
            .try_with(Clone::clone)
            .expect("ontology storage requires a leased request connection");
        Store {
            connection,
            include_pending: false,
        }
    }

    pub(crate) fn graph_revision(&self) -> u64 {
        self.graph_rev.load(Ordering::SeqCst)
    }

    pub(crate) fn bump_graph_revision(&self) -> u64 {
        self.graph_rev.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub async fn ping(&self) -> Result<(), AppError> {
        self.db
            .read(|connection| async move {
                opencoder_database::query_cached(&connection, "SELECT 1", ())
                    .await?
                    .next()
                    .await?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    pub async fn drained(&self) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.active.load(Ordering::SeqCst) == 0 {
                return;
            }
            changed.await;
        }
    }
}
