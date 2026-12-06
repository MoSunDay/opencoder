//! Shared loopback HTTP clients, built once at bootstrap.
//!
//! A `reqwest::Client` owns a connection pool and a TLS context, so building
//! one per request pays that allocation on every call and can never reuse a
//! pooled connection. Both profiles below only talk to loopback peers, so
//! they share one small pool configuration; they differ in the policies that
//! cannot be applied per request (redirect following, body decoding, retry).

use std::time::Duration;

/// Connect deadline for every loopback call. A loopback peer that cannot
/// accept within this window is down; waiting longer only holds a request.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Total deadline for short internal calls (status and small JSON RPC).
/// Applied per request so artifact downloads on the same client keep no total
/// deadline.
pub const BOUNDED_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Idle pooled connections are dropped after this window so a retired peer
/// cannot keep a socket open indefinitely.
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Loopback peers are few; a larger pool only pins descriptors.
const POOL_MAX_IDLE_PER_HOST: usize = 8;

/// Probe idle pooled connections so a silently dropped peer is detected
/// before the next request reuses its socket.
const TCP_KEEPALIVE: Duration = Duration::from_secs(30);

/// Deadline profile for one shared client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Connect deadline; loopback only, so a short value is safe.
    pub connect_timeout: Duration,
    /// Total request deadline. `None` keeps streamed responses unbounded.
    pub request_timeout: Option<Duration>,
}

/// Per-request policies that a caller cannot override on a single request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// Internal service calls: redirects and automatic body decoding stay at
    /// library defaults, matching the previous per-request behaviour.
    Internal,
    /// Ingress relay: never follow a redirect that carries the caller's
    /// credentials and never decode a body the caller receives byte-for-byte.
    Relay,
}

/// Limits shared by both profiles: only the connect phase is bounded, because
/// internal responses include artifact downloads and the relayed body is the
/// caller's own stream. Short calls add `BOUNDED_REQUEST_TIMEOUT` per request.
pub fn loopback_limits() -> Limits {
    Limits {
        connect_timeout: CONNECT_TIMEOUT,
        request_timeout: None,
    }
}

/// Build one shared client from an explicit deadline profile and policy.
pub fn client(limits: Limits, policy: Policy) -> reqwest::Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(limits.connect_timeout)
        .pool_idle_timeout(POOL_IDLE_TIMEOUT)
        .pool_max_idle_per_host(POOL_MAX_IDLE_PER_HOST)
        .tcp_keepalive(TCP_KEEPALIVE);
    if let Some(timeout) = limits.request_timeout {
        builder = builder.timeout(timeout);
    }
    if matches!(policy, Policy::Relay) {
        builder = builder
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never());
    }
    builder.build()
}

/// The two process-wide clients: `internal` for resource/TODO/status calls,
/// `relay` for forwarding ingress to a successor activation.
#[derive(Debug, Clone)]
pub struct Clients {
    pub internal: reqwest::Client,
    pub relay: reqwest::Client,
}

/// Build both process-wide clients. Called once at bootstrap.
pub fn shared() -> reqwest::Result<Clients> {
    Ok(Clients {
        internal: client(loopback_limits(), Policy::Internal)?,
        relay: client(loopback_limits(), Policy::Relay)?,
    })
}

/// Shared with sibling modules that also drive a raw loopback peer.
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::future::Future;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Accept one request, drain its headers, then run `respond`.
    pub(crate) async fn spawn_peer<R, F, Fut>(respond: F) -> (u16, tokio::task::JoinHandle<R>)
    where
        R: Send + 'static,
        F: FnOnce(tokio::net::TcpStream) -> Fut + Send + 'static,
        Fut: Future<Output = R> + Send + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut byte = [0; 1];
            while !request.ends_with(b"\r\n\r\n") {
                assert_eq!(socket.read(&mut byte).await.unwrap(), 1);
                request.push(byte[0]);
            }
            respond(socket).await
        });
        (port, task)
    }

    fn short_limits(request_timeout: Option<Duration>) -> Limits {
        Limits {
            connect_timeout: Duration::from_secs(1),
            request_timeout,
        }
    }

    async fn body_of(response: reqwest::Response) -> (u16, String) {
        let status = response.status().as_u16();
        (status, response.text().await.unwrap())
    }

    #[tokio::test]
    async fn internal_policy_applies_the_configured_request_timeout() {
        let (port, peer) = spawn_peer(|mut socket: tokio::net::TcpStream| async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            // The caller has already given up, so a closed socket is expected.
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .await;
        })
        .await;
        let client = client(
            short_limits(Some(Duration::from_millis(50))),
            Policy::Internal,
        )
        .unwrap();
        let error = client
            .get(format!("http://127.0.0.1:{port}/status"))
            .send()
            .await
            .expect_err("a deadline shorter than the peer delay must fire");
        assert!(error.is_timeout(), "unexpected error: {error}");
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn internal_policy_without_request_timeout_completes_a_slow_response() {
        let (port, peer) = spawn_peer(|mut socket: tokio::net::TcpStream| async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .await
                .unwrap();
        })
        .await;
        let client = client(short_limits(None), Policy::Internal).unwrap();
        let response = client
            .get(format!("http://127.0.0.1:{port}/export"))
            .send()
            .await
            .unwrap();
        assert_eq!(body_of(response).await, (200, "ok".to_owned()));
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn relay_policy_preserves_redirect_status_and_encoded_body() {
        let (port, peer) = spawn_peer(|mut socket: tokio::net::TcpStream| async move {
            socket
                .write_all(
                    b"HTTP/1.1 307 Temporary Redirect\r\nContent-Encoding: gzip\r\n\
                     Content-Length: 5\r\nLocation: http://127.0.0.1:1/private\r\n\
                     Connection: close\r\n\r\nbytes",
                )
                .await
                .unwrap();
        })
        .await;
        let client = client(short_limits(None), Policy::Relay).unwrap();
        let response = client
            .get(format!("http://127.0.0.1:{port}/download"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status().as_u16(),
            307,
            "redirects are not followed"
        );
        assert_eq!(
            response.headers()["content-encoding"],
            "gzip",
            "encoded bodies are passed through"
        );
        assert_eq!(body_of(response).await.1, "bytes");
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn internal_client_reuses_one_pooled_connection_for_sequential_requests() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let mut connections = 0usize;
            let mut done = std::pin::pin!(done_rx);
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (mut socket, _) = accepted.unwrap();
                        connections += 1;
                        // Serve every request on this connection until it closes.
                        loop {
                            let mut request = Vec::new();
                            let mut byte = [0; 1];
                            loop {
                                match socket.read(&mut byte).await {
                                    Ok(0) | Err(_) => break,
                                    Ok(_) => {
                                        request.push(byte[0]);
                                        if request.ends_with(b"\r\n\r\n") {
                                            break;
                                        }
                                    }
                                }
                            }
                            if request.is_empty() {
                                break;
                            }
                            if socket
                                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                    _ = &mut done => break,
                }
            }
            connections
        });
        let client = client(short_limits(None), Policy::Internal).unwrap();
        for _ in 0..3 {
            let response = client
                .get(format!("http://127.0.0.1:{port}/export"))
                .send()
                .await
                .unwrap();
            assert_eq!(body_of(response).await, (200, "ok".to_owned()));
        }
        // Dropping the client closes its pooled connections, so the peer's
        // read loop reaches EOF instead of waiting for the idle reaper.
        drop(client);
        done_tx.send(()).unwrap();
        assert_eq!(
            task.await.unwrap(),
            1,
            "sequential calls to one peer must reuse a pooled connection"
        );
    }

    #[tokio::test]
    async fn shared_clients_both_reach_a_loopback_peer() {
        let (port, peer) = spawn_peer(|mut socket: tokio::net::TcpStream| async move {
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .await
                .unwrap();
        })
        .await;
        let (second_port, second_peer) =
            spawn_peer(|mut socket: tokio::net::TcpStream| async move {
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                    .await
                    .unwrap();
            })
            .await;
        let clients = shared().unwrap();
        let url = format!("http://127.0.0.1:{port}/export");
        assert_eq!(
            body_of(clients.internal.get(&url).send().await.unwrap()).await,
            (200, "ok".to_owned())
        );
        let url = format!("http://127.0.0.1:{second_port}/api/health");
        assert_eq!(
            body_of(clients.relay.get(&url).send().await.unwrap()).await,
            (200, "ok".to_owned())
        );
        peer.await.unwrap();
        second_peer.await.unwrap();
    }
}
