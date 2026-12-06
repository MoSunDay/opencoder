pub mod http;
pub mod ingress;
pub(crate) mod ontology_schema;
pub(crate) mod outbox;
mod proxy;
mod relay;
pub mod resources;
pub mod signals;
pub mod todo_resources;
pub use proxy::{forward_resources, status};

use axum::{
    extract::{Request, State},
    middleware::Next,
    response::Response,
    Json,
};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex, OnceLock,
};
use std::{
    pin::Pin,
    task::{Context, Poll},
};

#[derive(Default)]
pub struct Lifecycle {
    pub outbox_started: AtomicBool,
    pub schedule_started: AtomicBool,
    pub catalog_started: AtomicBool,
    pub catalog_changed: tokio::sync::Notify,
    pub scheduler: crate::scheduler::telemetry::SchedulerTelemetry,
    pub retiring: AtomicBool,
    pub retirement: OnceLock<ingress::Retirement>,
    pub request_gate: Mutex<()>,
    pub listener_port: OnceLock<u16>,
    pub channels_retiring: AtomicBool,
    pub requests: AtomicUsize,
    pub changed: tokio::sync::Notify,
    pub credential: OnceLock<String>,
    pub platform: OnceLock<opencoder_core::fleet::release::PlatformConfig>,
    /// Node-channel Hello deadline in seconds. Unset keeps the production
    /// default; per-state so test injection cannot affect other states.
    pub hello_timeout_secs: OnceLock<u64>,
}

/// Default deadline the node channel waits for the first Hello frame.
pub const DEFAULT_HELLO_TIMEOUT_SECS: u64 = 10;

impl Lifecycle {
    pub fn retire(&self) {
        self.retiring.store(true, Ordering::SeqCst);
        self.changed.notify_waiters();
    }
    pub async fn retired(&self) {
        self.wait_for(&self.retiring).await;
    }
    pub fn retire_channels(&self) {
        self.channels_retiring.store(true, Ordering::SeqCst);
        self.changed.notify_waiters();
    }
    pub async fn channels_retired(&self) {
        self.wait_for(&self.channels_retiring).await;
    }
    /// Hello frame deadline. Tests shorten it per state; production uses
    /// [`DEFAULT_HELLO_TIMEOUT_SECS`].
    pub fn hello_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(
            self.hello_timeout_secs
                .get()
                .copied()
                .unwrap_or(DEFAULT_HELLO_TIMEOUT_SECS),
        )
    }
    async fn wait_for(&self, flag: &AtomicBool) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if flag.load(Ordering::SeqCst) {
                return;
            }
            changed.await;
        }
    }
    pub async fn drained(&self) {
        while self.requests.load(Ordering::SeqCst) != 0 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
}

struct RequestGuard(Arc<Lifecycle>);
impl Drop for RequestGuard {
    fn drop(&mut self) {
        self.0.requests.fetch_sub(1, Ordering::SeqCst);
    }
}

struct TrackedBody {
    body: axum::body::Body,
    _guard: RequestGuard,
}

impl http_body::Body for TrackedBody {
    type Data = axum::body::Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        Pin::new(&mut self.body).poll_frame(context)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.body.size_hint()
    }
}

/// Count complete response bodies, including SSE and artifact downloads.
/// Retirement has no deadline that can cut off an ordinary accepted request.
pub async fn track(
    State(state): State<Arc<crate::AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let successor = {
        let _gate = state.lifecycle.request_gate.lock().unwrap();
        let successor = (!relay::local(request.uri().path()))
            .then(|| {
                state
                    .lifecycle
                    .retirement
                    .get()
                    .and_then(|value| value.successor_port)
            })
            .flatten();
        if successor.is_none() {
            state.lifecycle.requests.fetch_add(1, Ordering::SeqCst);
        }
        successor
    };
    if let Some(port) = successor {
        return match relay::forward(&state.http.relay, port, request).await {
            Ok(response) => response,
            Err(error) => crate::api::error_500(format!("retired ingress relay: {error:#}")),
        };
    }
    let guard = RequestGuard(state.lifecycle.clone());
    let response = next.run(request).await;
    let (parts, body) = response.into_parts();
    Response::from_parts(
        parts,
        axum::body::Body::new(TrackedBody {
            body,
            _guard: guard,
        }),
    )
}

pub async fn retire(
    State(state): State<Arc<crate::AppState>>,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, &'static str)> {
    let request: ingress::Retirement = if body.is_empty() {
        Default::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| {
            (
                axum::http::StatusCode::BAD_REQUEST,
                "invalid retirement request",
            )
        })?
    };
    request
        .validate()
        .map_err(|error| (axum::http::StatusCode::BAD_REQUEST, error))?;
    if request.successor_port.is_some()
        && request.successor_port.as_ref() == state.lifecycle.listener_port.get()
    {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            "retirement cannot relay to itself",
        ));
    }
    // Retries preserve the first retirement frontier. Workers started after
    // that frontier cannot route a request to this retired activation.
    let _gate = state.lifecycle.request_gate.lock().unwrap();
    let _ = state.lifecycle.retirement.set(request);
    state.lifecycle.retire();
    Ok(Json(serde_json::json!({"retiring":true})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body::Body as _;

    struct Trailers(Option<axum::http::HeaderMap>);
    impl http_body::Body for Trailers {
        type Data = axum::body::Bytes;
        type Error = axum::Error;
        fn poll_frame(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
            Poll::Ready(
                self.0
                    .take()
                    .map(|headers| Ok(http_body::Frame::trailers(headers))),
            )
        }
    }

    #[tokio::test]
    async fn tracking_preserves_response_length_trailers_and_body_lifetime() {
        let lifecycle = Arc::new(Lifecycle::default());
        lifecycle.requests.store(1, Ordering::SeqCst);
        let body = TrackedBody {
            body: axum::body::Body::from("complete response"),
            _guard: RequestGuard(lifecycle.clone()),
        };
        assert_eq!(body.size_hint().exact(), Some(17));
        lifecycle.retire();
        assert_eq!(lifecycle.requests.load(Ordering::SeqCst), 1);
        drop(body);
        assert_eq!(lifecycle.requests.load(Ordering::SeqCst), 0);
        let mut trailers = axum::http::HeaderMap::new();
        trailers.insert("x-result", "durable".parse().unwrap());
        lifecycle.requests.store(1, Ordering::SeqCst);
        let mut body = TrackedBody {
            body: axum::body::Body::new(Trailers(Some(trailers))),
            _guard: RequestGuard(lifecycle.clone()),
        };
        let frame = futures::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(frame.into_trailers().unwrap()["x-result"], "durable");
        assert_eq!(lifecycle.requests.load(Ordering::SeqCst), 1);
        drop(body);
        lifecycle.drained().await;
        assert_eq!(lifecycle.requests.load(Ordering::SeqCst), 0);
    }
}
