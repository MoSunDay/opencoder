//! Bounded HTTP/1.1 upstream keep-alive connection pool for the transparent L7
//! proxy. Connections are strictly keyed by `(orig_addr, tls_sni)` so TLS
//! identities and destination endpoints can never be mixed across requests.

use crate::l7::http_handler::ProxyBody;
use bytes::Bytes;
use http::header::CONNECTION;
use http::{Response, StatusCode, Version};
use http_body_util::BodyExt;
use hyper::body::{Body, Frame, Incoming, SizeHint};
use hyper::client::conn::http1::SendRequest;
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

pub const DEFAULT_MAX_IDLE_PER_KEY: usize = 8;
pub const DEFAULT_MAX_IDLE_TOTAL: usize = 256;
pub const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(60);

/// Strict pool isolation key: destination socket address plus optional TLS SNI.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PoolKey {
    pub orig_addr: SocketAddr,
    pub tls_sni: Option<String>,
}

impl PoolKey {
    pub fn new(orig_addr: SocketAddr, tls_sni: Option<String>) -> Self {
        Self {
            orig_addr,
            tls_sni: tls_sni.map(|s| s.to_ascii_lowercase()),
        }
    }
}

/// Point-in-time pool telemetry snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UpstreamPoolStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub stale_dropped: u64,
    pub total_idle: usize,
}

struct PooledEntry {
    sender: SendRequest<ProxyBody>,
    returned_at: Instant,
}

#[derive(Default)]
struct PoolInner {
    buckets: HashMap<PoolKey, VecDeque<PooledEntry>>,
    total_idle: usize,
}

/// Bounded per-key and global HTTP/1.1 keep-alive connection pool.
pub struct UpstreamPool {
    inner: Mutex<PoolInner>,
    max_idle_per_key: usize,
    max_idle_total: usize,
    idle_ttl: Duration,
    hits: AtomicU64,
    misses: AtomicU64,
    evictions: AtomicU64,
    stale_dropped: AtomicU64,
}

impl Default for UpstreamPool {
    fn default() -> Self {
        Self::new()
    }
}

impl UpstreamPool {
    pub fn new() -> Self {
        Self::with_limits(
            DEFAULT_MAX_IDLE_PER_KEY,
            DEFAULT_MAX_IDLE_TOTAL,
            DEFAULT_IDLE_TTL,
        )
    }

    /// Create a zero-capacity pool (every request opens a fresh upstream).
    pub fn disabled() -> Self {
        Self::with_limits(0, 0, Duration::ZERO)
    }

    pub fn with_limits(max_idle_per_key: usize, max_idle_total: usize, idle_ttl: Duration) -> Self {
        Self {
            inner: Mutex::new(PoolInner::default()),
            max_idle_per_key,
            max_idle_total,
            idle_ttl,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            evictions: AtomicU64::new(0),
            stale_dropped: AtomicU64::new(0),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.max_idle_per_key > 0 && self.max_idle_total > 0 && !self.idle_ttl.is_zero()
    }

    /// Pop the most recently used idle connection for `key` and verify it is
    /// still open and ready before handing it to the caller.
    pub async fn checkout_ready(&self, key: &PoolKey) -> Option<SendRequest<ProxyBody>> {
        if !self.is_enabled() {
            self.misses.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        loop {
            let candidate = {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                pop_mru(&mut inner, key)
            };
            let Some(mut entry) = candidate else {
                self.misses.fetch_add(1, Ordering::Relaxed);
                return None;
            };
            if entry.returned_at.elapsed() >= self.idle_ttl || entry.sender.is_closed() {
                self.stale_dropped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            if entry.sender.ready().await.is_ok() {
                self.hits.fetch_add(1, Ordering::Relaxed);
                return Some(entry.sender);
            }
            self.stale_dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Return a healthy HTTP/1.1 sender to the pool, respecting per-key and
    /// global capacity caps.
    pub fn checkin(&self, key: PoolKey, sender: SendRequest<ProxyBody>) {
        if !self.is_enabled() || sender.is_closed() {
            return;
        }
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        prune_expired_bucket(&mut inner, &key, now, self.idle_ttl, &self.stale_dropped);

        let mut evicted_key = 0usize;
        if let Some(bucket) = inner.buckets.get_mut(&key) {
            while bucket.len() >= self.max_idle_per_key {
                if bucket.pop_front().is_some() {
                    evicted_key += 1;
                }
            }
        }
        if evicted_key > 0 {
            inner.total_idle = inner.total_idle.saturating_sub(evicted_key);
            self.evictions
                .fetch_add(evicted_key as u64, Ordering::Relaxed);
        }

        while inner.total_idle >= self.max_idle_total {
            if !evict_globally_oldest(&mut inner) {
                break;
            }
            self.evictions.fetch_add(1, Ordering::Relaxed);
        }

        inner
            .buckets
            .entry(key)
            .or_default()
            .push_back(PooledEntry {
                sender,
                returned_at: now,
            });
        inner.total_idle += 1;
    }

    pub fn record_stale_drop(&self) {
        self.stale_dropped.fetch_add(1, Ordering::Relaxed);
    }

    pub fn stats(&self) -> UpstreamPoolStats {
        let total_idle = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .total_idle;
        UpstreamPoolStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            evictions: self.evictions.load(Ordering::Relaxed),
            stale_dropped: self.stale_dropped.load(Ordering::Relaxed),
            total_idle,
        }
    }
}

fn pop_mru(inner: &mut PoolInner, key: &PoolKey) -> Option<PooledEntry> {
    let entry = inner.buckets.get_mut(key)?.pop_back()?;
    inner.total_idle = inner.total_idle.saturating_sub(1);
    if inner.buckets.get(key).is_some_and(VecDeque::is_empty) {
        inner.buckets.remove(key);
    }
    Some(entry)
}

fn prune_expired_bucket(
    inner: &mut PoolInner,
    key: &PoolKey,
    now: Instant,
    idle_ttl: Duration,
    stale_dropped: &AtomicU64,
) {
    let mut remove_bucket = false;
    if let Some(bucket) = inner.buckets.get_mut(key) {
        while let Some(front) = bucket.front() {
            let expired = now.saturating_duration_since(front.returned_at) >= idle_ttl
                || front.sender.is_closed();
            if expired {
                bucket.pop_front();
                inner.total_idle = inner.total_idle.saturating_sub(1);
                stale_dropped.fetch_add(1, Ordering::Relaxed);
            } else {
                break;
            }
        }
        remove_bucket = bucket.is_empty();
    }
    if remove_bucket {
        inner.buckets.remove(key);
    }
}

fn evict_globally_oldest(inner: &mut PoolInner) -> bool {
    let oldest_key = inner
        .buckets
        .iter()
        .filter_map(|(k, q)| q.front().map(|e| (k, e.returned_at)))
        .min_by_key(|(_, ts)| *ts)
        .map(|(k, _)| k.clone());

    let Some(key) = oldest_key else {
        return false;
    };
    if let Some(bucket) = inner.buckets.get_mut(&key) {
        if bucket.pop_front().is_some() {
            inner.total_idle = inner.total_idle.saturating_sub(1);
            if bucket.is_empty() {
                inner.buckets.remove(&key);
            }
            return true;
        }
    }
    false
}

/// Returns `true` iff the HTTP response permits persistent connection reuse.
pub fn response_keeps_alive<B>(resp: &Response<B>) -> bool {
    if resp.status() == StatusCode::SWITCHING_PROTOCOLS {
        return false;
    }
    let mut has_close = false;
    let mut has_keep_alive = false;
    for value in resp.headers().get_all(CONNECTION) {
        if let Ok(text) = value.to_str() {
            for token in text.split(',') {
                let trimmed = token.trim();
                if trimmed.eq_ignore_ascii_case("close") {
                    has_close = true;
                } else if trimmed.eq_ignore_ascii_case("keep-alive") {
                    has_keep_alive = true;
                }
            }
        }
    }
    if has_close {
        return false;
    }
    match resp.version() {
        Version::HTTP_11 => true,
        Version::HTTP_10 => has_keep_alive,
        _ => false,
    }
}

struct ReturnSlot {
    pool: Arc<UpstreamPool>,
    key: PoolKey,
    sender: SendRequest<ProxyBody>,
}

/// Response body wrapper that returns an HTTP/1.1 `SendRequest` to its
/// `UpstreamPool` only once the response stream finishes cleanly.
pub struct PooledResponseBody {
    inner: Incoming,
    return_slot: Option<ReturnSlot>,
}

impl Body for PooledResponseBody {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Ready(None) => {
                if let Some(slot) = this.return_slot.take() {
                    slot.pool.checkin(slot.key, slot.sender);
                }
                Poll::Ready(None)
            }
            Poll::Ready(Some(Err(err))) => {
                this.return_slot = None;
                Poll::Ready(Some(Err(err)))
            }
            other => other,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for PooledResponseBody {
    fn drop(&mut self) {
        if let Some(slot) = self.return_slot.take() {
            if self.inner.is_end_stream() {
                slot.pool.checkin(slot.key, slot.sender);
            }
        }
    }
}

/// Attach `sender` to `resp`'s body lifecycle so it is checked back into `pool`
/// only after the response body completes without error and keep-alive holds.
pub fn wrap_pooled_response(
    resp: Response<Incoming>,
    pool: Arc<UpstreamPool>,
    key: PoolKey,
    sender: SendRequest<ProxyBody>,
) -> Response<ProxyBody> {
    if !pool.is_enabled() || !response_keeps_alive(&resp) {
        return resp.map(|b| b.boxed());
    }
    if resp.body().is_end_stream() {
        pool.checkin(key, sender);
        return resp.map(|b| b.boxed());
    }
    let slot = ReturnSlot { pool, key, sender };
    resp.map(move |inner| {
        PooledResponseBody {
            inner,
            return_slot: Some(slot),
        }
        .boxed()
    })
}
