//! Signals request an independent deployment job; they never stop this server.
use crate::AppState;
use anyhow::{ensure, Context, Result};
use std::{sync::Arc, time::Duration};

/// Total deadline for one delivery attempt: the host may be busy with a
/// deployment, so the bound is generous. It is applied on the request itself
/// because the shared client carries no total timeout (artifact downloads on
/// the same client must stay unbounded).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

pub struct SignalTask(Option<tokio::task::JoinHandle<()>>);

impl Drop for SignalTask {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

/// Validate the action against this server's own state, then post it to the
/// loopback host service. `client` is the shared internal client
/// (`AppState.http.internal`): pool and policy live on the state, only the
/// delivery deadline is applied per call.
pub async fn request(
    client: &reqwest::Client,
    state: &AppState,
    action: &str,
) -> Result<serde_json::Value> {
    ensure!(
        matches!(action, "deploy" | "rollback"),
        "unknown release action"
    );
    ensure!(
        !state
            .lifecycle
            .retiring
            .load(std::sync::atomic::Ordering::SeqCst),
        "this server is retiring"
    );
    let platform = state
        .lifecycle
        .platform
        .get()
        .context("versioned deployment is not configured")?;
    let url = reqwest::Url::parse(&platform.host_service)?;
    ensure!(
        url.scheme() == "http" && url.host_str() == Some("127.0.0.1"),
        "Host must be loopback HTTP"
    );
    let token = state
        .lifecycle
        .credential
        .get()
        .context("service credential unavailable")?;
    deliver(
        client,
        &platform.host_service,
        token,
        &platform.release_id,
        action,
        REQUEST_TIMEOUT,
    )
    .await
}

/// Post one action to the host service and return its JSON receipt. The
/// deadline bounds the whole call on the request; a non-success status is
/// reported with the host's body so the refusal reason reaches the log.
async fn deliver(
    client: &reqwest::Client,
    host_service: &str,
    token: &str,
    release_id: &str,
    action: &str,
    deadline: Duration,
) -> Result<serde_json::Value> {
    let response = client
        .post(format!(
            "{}/deployment-signal",
            host_service.trim_end_matches('/')
        ))
        .timeout(deadline)
        .bearer_auth(token)
        .json(&serde_json::json!({"action":action,"release_id":release_id}))
        .send()
        .await?;
    let status = response.status();
    let body: serde_json::Value = response.json().await?;
    ensure!(
        status.is_success(),
        "Host rejected {action}: {status}: {body}"
    );
    Ok(body)
}

pub fn start(state: Arc<AppState>) -> Result<SignalTask> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        // Install before the listener is advertised so neither signal can use
        // its default process-termination disposition on a ready server.
        let mut deploy = signal(SignalKind::user_defined2())?;
        let mut rollback = signal(SignalKind::user_defined1())?;
        Ok(SignalTask(Some(tokio::spawn(async move {
            loop {
                let action = tokio::select! {
                    value = deploy.recv() => { if value.is_none() { break; } "deploy" },
                    value = rollback.recv() => { if value.is_none() { break; } "rollback" },
                    _ = state.lifecycle.retired() => break,
                };
                match request(&state.http.internal, &state, action).await {
                    Ok(receipt) => tracing::info!(action, %receipt, "release signal accepted"),
                    Err(error) => {
                        tracing::error!(action, %error, "release signal failed; server remains serving")
                    }
                }
            }
        }))))
    }
    #[cfg(not(unix))]
    {
        let _ = state;
        Ok(SignalTask(None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::http::{self, Policy};
    use tokio::io::AsyncWriteExt;

    /// The client production injects: a connect deadline only, no total one,
    /// so any total timeout observed below must come from the request itself.
    fn internal_client() -> reqwest::Client {
        http::client(http::loopback_limits(), Policy::Internal).unwrap()
    }

    #[tokio::test]
    async fn deliver_bounds_a_silent_host_by_the_request_deadline() {
        let (port, peer) = http::tests::spawn_peer(|socket: tokio::net::TcpStream| async move {
            // Keep the accepted socket open without answering.
            let _held = socket;
            std::future::pending::<()>().await
        })
        .await;
        let started = std::time::Instant::now();
        let error = deliver(
            &internal_client(),
            &format!("http://127.0.0.1:{port}"),
            "signal-fixture",
            "r1",
            "deploy",
            Duration::from_millis(80),
        )
        .await
        .expect_err("a host that never answers must hit the deadline");
        assert!(
            error
                .downcast_ref::<reqwest::Error>()
                .is_some_and(reqwest::Error::is_timeout),
            "unexpected error: {error:#}"
        );
        assert!(
            started.elapsed() < http::CONNECT_TIMEOUT,
            "the request deadline, not the connect deadline, must fire"
        );
        peer.abort();
    }

    #[tokio::test]
    async fn deliver_waits_for_a_busy_host_within_the_request_deadline() {
        let (port, peer) =
            http::tests::spawn_peer(|mut socket: tokio::net::TcpStream| async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 17\r\n\r\n{\"accepted\":true}")
                    .await
                    .unwrap();
            })
            .await;
        let receipt = deliver(
            &internal_client(),
            &format!("http://127.0.0.1:{port}"),
            "signal-fixture",
            "r1",
            "deploy",
            REQUEST_TIMEOUT,
        )
        .await
        .unwrap();
        assert_eq!(receipt, serde_json::json!({"accepted":true}));
        peer.await.unwrap();
    }
}
