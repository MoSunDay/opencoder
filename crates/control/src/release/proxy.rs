//! Loopback forwarding of the resource owner's management API.
//!
//! Contract (every path below keeps it): only `http://127.0.0.1` peers are
//! addressed, every forwarded request carries the service bearer credential,
//! `content-type` is forced to JSON, and only `content-type` /
//! `content-disposition` plus the declared `content-length` are relayed back.
//! Bodies are forwarded chunk by chunk under [`BODY_LIMIT`] instead of being
//! buffered whole: a peer that declares a larger `Content-Length` is refused
//! before a byte is relayed, and an undeclared transfer is cut off as soon as
//! the running count crosses the cap. In-flight memory per transfer is the
//! transport window plus one chunk, not the body. Failures map to 400 (request
//! body over its cap), 500 `resource service: …`, or 503 for the TODO owner.

use crate::AppState;
use axum::{
    body::{Body, Bytes, HttpBody},
    extract::{Request, State},
    http::header::CONTENT_LENGTH,
    middleware::Next,
    response::Response,
    BoxError,
};
use futures::{stream, Stream, StreamExt, TryStreamExt};
use opencoder_core::fleet::RpcReply;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

/// Byte budget of one forwarded body, on either leg.
const BODY_LIMIT: u64 = 48 * 1024 * 1024;

/// JSON bodies are small control messages. Buffering them under this cap keeps
/// the 400 rejection ahead of any upstream call, so only binary paths stream.
const JSON_LIMIT: usize = 16 * 1024;

/// Error text of the response-side cap; shared by the precheck and the stream.
const RESPONSE_TOO_LARGE: &str = "internal response is too large";

/// Error text of the request-side cap, kept identical to the buffered
/// `to_bytes` failure it replaced so the 400 mapping is unchanged.
const REQUEST_TOO_LARGE: &str = "length limit exceeded";

/// Running byte count of one forwarded body: a plain newtype so the budget
/// arithmetic stays a pure function with fixed-sample tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ByteCount(u64);

/// Adds one chunk to the running count. `None` once the total would exceed
/// `limit`; reaching the limit exactly still passes.
fn counted(count: ByteCount, chunk_len: usize, limit: u64) -> Option<ByteCount> {
    let total = count.0.checked_add(chunk_len as u64)?;
    (total <= limit).then_some(ByteCount(total))
}

/// Whether a peer's declared length fits the budget; undeclared passes here
/// and is left to the progressive count.
fn declared_within(length: Option<u64>, limit: u64) -> bool {
    length.is_none_or(|length| length <= limit)
}

/// Largest piece handed downstream. Larger transport frames are cut into
/// pieces of this size (zero-copy slices), which bounds what the writer keeps
/// queued per transfer and makes the cap bite mid-frame.
const CHUNK: usize = 64 * 1024;

/// Forwards `inner` under the byte budget: frames are cut into [`CHUNK`]
/// pieces that pass through as they arrive and are counted; the first piece
/// that would cross `limit` becomes an abort error carrying `too_large`, sets
/// the returned flag and ends the stream, so the upstream is dropped and the
/// receiver sees a closed connection instead of a truncated success. The second
/// return value is shared with the stream and tells the caller whether the
/// budget, not the peer, ended the transfer.
fn capped_chunks<S>(
    inner: S,
    limit: u64,
    too_large: &'static str,
) -> (impl Stream<Item = Result<Bytes, BoxError>>, Arc<AtomicBool>)
where
    S: Stream<Item = Result<Bytes, BoxError>> + Unpin,
{
    let exceeded = Arc::new(AtomicBool::new(false));
    let flagged = exceeded.clone();
    // State: the upstream, the running count, the latched flag and the rest of
    // a frame still waiting to be handed out in pieces.
    let chunks = stream::unfold(
        (inner, ByteCount(0), false, Bytes::new()),
        move |(mut inner, count, latched, mut pending)| {
            let flagged = flagged.clone();
            async move {
                if latched {
                    return None;
                }
                // The next upstream frame is pulled only once the previous one
                // has been handed out completely, keeping one frame in flight.
                let (piece, pending) = if pending.is_empty() {
                    match inner.next().await {
                        Some(Ok(bytes)) => {
                            let mut rest = bytes;
                            (rest.split_to(rest.len().min(CHUNK)), rest)
                        }
                        Some(Err(error)) => {
                            return Some((Err(error), (inner, count, true, Bytes::new())));
                        }
                        None => return None,
                    }
                } else {
                    (pending.split_to(pending.len().min(CHUNK)), pending)
                };
                match counted(count, piece.len(), limit) {
                    Some(total) => Some((Ok(piece), (inner, total, false, pending))),
                    None => {
                        flagged.store(true, Ordering::SeqCst);
                        Some((
                            Err(too_large_error(too_large)),
                            (inner, count, true, Bytes::new()),
                        ))
                    }
                }
            }
        },
    );
    (chunks, exceeded)
}

fn too_large_error(message: &'static str) -> BoxError {
    std::io::Error::new(std::io::ErrorKind::ConnectionAborted, message).into()
}

/// A request body ready to forward: buffered JSON, or the incoming binary
/// body wrapped as a counted stream.
struct Outgoing {
    body: reqwest::Body,
    /// Declared `Content-Length` to repeat upstream so the framing matches the
    /// buffered path; `None` leaves the length to the client (chunked).
    content_length: Option<u64>,
    /// Set by the request stream when the running count crosses the cap.
    exceeded: Arc<AtomicBool>,
}

impl Outgoing {
    fn buffered(bytes: Vec<u8>) -> Self {
        Self {
            body: reqwest::Body::from(bytes),
            content_length: None,
            exceeded: Arc::default(),
        }
    }
}

/// Prepares the incoming body for forwarding.
///
/// A declared `Content-Length` above the path's cap is rejected here, before
/// anything reaches the resource owner. JSON paths then stay buffered under
/// [`JSON_LIMIT`] exactly as before. Binary paths stream: an undeclared
/// (chunked) upload is cut off as soon as it crosses [`BODY_LIMIT`], and a
/// body known to be empty is sent as `content-length: 0` like a buffered one.
/// The rejection is boxed: it is the rare outcome and the variant stays small.
async fn outgoing_request(request: Request, binary: bool) -> Result<Outgoing, Box<Response>> {
    let (parts, body) = request.into_parts();
    let declared = parts
        .headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let limit = if binary {
        BODY_LIMIT
    } else {
        JSON_LIMIT as u64
    };
    if declared.is_some_and(|length| length > limit) {
        return Err(Box::new(crate::api::error_400(REQUEST_TOO_LARGE)));
    }
    if !binary {
        return match axum::body::to_bytes(body, JSON_LIMIT).await {
            Ok(bytes) => Ok(Outgoing::buffered(bytes.to_vec())),
            Err(error) => Err(Box::new(crate::api::error_400(error.to_string()))),
        };
    }
    if declared == Some(0) || (declared.is_none() && body.size_hint().exact() == Some(0)) {
        return Ok(Outgoing::buffered(Vec::new()));
    }
    let (stream, exceeded) = capped_chunks(
        body.into_data_stream()
            .map_err(|error| -> BoxError { error.into() }),
        BODY_LIMIT,
        REQUEST_TOO_LARGE,
    );
    Ok(Outgoing {
        body: reqwest::Body::wrap_stream(stream),
        content_length: declared,
        exceeded,
    })
}

/// Forwards one request to the loopback service and returns its response as a
/// streamed body. Split from `forward` so loopback-peer tests can drive the
/// wire behaviour without an `AppState`.
async fn send(
    client: &reqwest::Client,
    token: &str,
    base: &str,
    method: reqwest::Method,
    path: &str,
    outgoing: Outgoing,
    bounded: bool,
) -> anyhow::Result<Response> {
    let url = reqwest::Url::parse(base)?;
    anyhow::ensure!(
        url.scheme() == "http" && url.host_str() == Some("127.0.0.1"),
        "internal service must use loopback HTTP"
    );
    // The client is shared process-wide (pool + policy live on the state);
    // only the bounded-call deadline is applied per request.
    let mut request = client
        .request(method, format!("{}{path}", base.trim_end_matches('/')))
        .bearer_auth(token)
        .header("content-type", "application/json")
        .body(outgoing.body);
    if let Some(length) = outgoing.content_length {
        request = request.header(CONTENT_LENGTH, length);
    }
    if bounded {
        request = request.timeout(super::http::BOUNDED_REQUEST_TIMEOUT);
    }
    let response = match request.send().await {
        Ok(response) => response,
        // The client only reports a closed connection for a request body it
        // had to abort; the flag tells which side cut it off.
        Err(_) if outgoing.exceeded.load(Ordering::SeqCst) => anyhow::bail!(REQUEST_TOO_LARGE),
        Err(error) => return Err(error.into()),
    };
    // Declared lengths above the cap are refused before a byte is relayed;
    // this precheck is what protects the owner from unbounded responses.
    let length = response.content_length();
    anyhow::ensure!(declared_within(length, BODY_LIMIT), "{RESPONSE_TOO_LARGE}");
    let mut builder = Response::builder().status(response.status().as_u16());
    for name in ["content-type", "content-disposition"] {
        if let Some(value) = response.headers().get(name) {
            builder = builder.header(name, value.clone());
        }
    }
    // Repeat the declared length so clients keep the download size; the
    // stream then has to deliver exactly that many bytes or be cut off.
    if let Some(length) = length {
        builder = builder.header(CONTENT_LENGTH, length);
    }
    let (chunks, _) = capped_chunks(
        response
            .bytes_stream()
            .map_err(|error| -> BoxError { error.into() }),
        BODY_LIMIT,
        RESPONSE_TOO_LARGE,
    );
    Ok(builder.body(Body::from_stream(chunks))?)
}

async fn forward(
    state: &AppState,
    base: &str,
    method: reqwest::Method,
    path: &str,
    outgoing: Outgoing,
    bounded: bool,
) -> anyhow::Result<Response> {
    let token = state
        .lifecycle
        .credential
        .get()
        .ok_or_else(|| anyhow::anyhow!("service credential unavailable"))?;
    send(
        &state.http.internal,
        token,
        base,
        method,
        path,
        outgoing,
        bounded,
    )
    .await
}

pub async fn forward_resources(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    let binary = path == "/api/dag/binaries" || path.starts_with("/api/dag/binaries/");
    if !binary
        && !matches!(
            path,
            "/api/agents/nfs"
                | "/api/dag/workspace/nfs"
                | "/api/ontology/nfs"
                | "/api/project/todos/nfs"
        )
    {
        return next.run(request).await;
    }
    let todo = path == "/api/project/todos/nfs";
    let base = if todo {
        match opencoder_core::Config::load(&state.workdir) {
            Ok(config) => match config.project.todo_storage.nfs_service_url {
                Some(url) => url,
                None if state.lifecycle.platform.get().is_none() => return next.run(request).await,
                None => return unavailable("TODO resource service is not configured"),
            },
            Err(error) => return unavailable(&error.to_string()),
        }
    } else {
        let Some(platform) = state.lifecycle.platform.get() else {
            return next.run(request).await;
        };
        platform.resource_service.clone()
    };
    let path = request
        .uri()
        .path_and_query()
        .map(|path| path.as_str())
        .unwrap_or(path)
        .to_owned();
    let method = request.method().clone();
    let outgoing = match outgoing_request(request, binary).await {
        Ok(outgoing) => outgoing,
        Err(response) => return *response,
    };
    let exceeded = outgoing.exceeded.clone();
    match forward(&state, &base, method, &path, outgoing, todo).await {
        Ok(response) => response,
        Err(_) if exceeded.load(Ordering::SeqCst) => crate::api::error_400(REQUEST_TOO_LARGE),
        Err(error) if todo => unavailable(&format!("TODO resource service: {error:#}")),
        Err(error) => crate::api::error_500(format!("resource service: {error:#}")),
    }
}

fn unavailable(message: &str) -> Response {
    use axum::response::IntoResponse;
    (
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(serde_json::json!({"error":message})),
    )
        .into_response()
}

pub async fn status(State(state): State<Arc<AppState>>) -> Response {
    let result = async {
        let Some(platform) = state.lifecycle.platform.get() else {
            return Ok(serde_json::json!({"enabled":false}));
        };
        let bytes = tokio::fs::read(platform.state_dir.join("release-state.json")).await?;
        let release: serde_json::Value = serde_json::from_slice(&bytes)?;
        let response = forward(&state,&platform.host_service,reqwest::Method::GET,"/status",Outgoing::buffered(Vec::new()),false).await?;
        anyhow::ensure!(response.status().is_success(), "host status query failed");
        // The host status is a small JSON document that has to be parsed
        // whole, so this one caller collects the forwarded stream instead of
        // relaying it. Its own 16 MiB cap is tighter than `BODY_LIMIT`, so the
        // document size is bounded twice; nothing else is buffered.
        let host: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024).await?)?;
        Ok::<_,anyhow::Error>(serde_json::json!({"instance_release":platform.release_id,"release":release,"host":host,"signal_protocol":if cfg!(unix) { 1 } else { 0 },"retirement_protocol":if cfg!(target_os="linux") { 2 } else { 1 },"retiring":state.lifecycle.retiring.load(std::sync::atomic::Ordering::SeqCst)}))
    }.await;
    match result {
        Ok(value) => crate::api::response(RpcReply::ok(value)),
        Err(error) => crate::api::error_500(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        http::{Method, StatusCode},
        middleware::from_fn_with_state,
        Router,
    };
    use opencoder_core::fleet::release::PlatformConfig;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const TOKEN: &str = "proxy-test-token";

    fn client() -> reqwest::Client {
        crate::release::http::shared().unwrap().internal
    }

    fn base(port: u16) -> String {
        format!("http://127.0.0.1:{port}")
    }

    fn request(method: Method, headers: &[(&str, String)], body: Body) -> Request {
        let mut request = Request::builder().method(method).uri("/api/dag/binaries");
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        request.body(body).unwrap()
    }

    async fn text(response: Response) -> (StatusCode, Vec<u8>) {
        let status = response.status();
        (
            status,
            axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
    }

    /// Accepts one request, hands its head and `Content-Length`-framed body to
    /// `respond`, and returns what `respond` produced.
    async fn spawn_request_peer<R, F, Fut>(respond: F) -> (u16, tokio::task::JoinHandle<R>)
    where
        R: Send + 'static,
        F: FnOnce(tokio::net::TcpStream, String, Vec<u8>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = R> + Send + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            let mut byte = [0; 1];
            while !raw.ends_with(b"\r\n\r\n") {
                assert_eq!(socket.read(&mut byte).await.unwrap(), 1);
                raw.push(byte[0]);
            }
            let head = String::from_utf8(raw.clone()).unwrap();
            let length = head
                .to_ascii_lowercase()
                .split("\r\n")
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let at = raw.len();
            raw.resize(at + length, 0);
            socket.read_exact(&mut raw[at..]).await.unwrap();
            let body = raw.split_off(at);
            respond(socket, head, body).await
        });
        (port, task)
    }

    async fn outgoing(method: Method, headers: &[(&str, String)], body: Body) -> Outgoing {
        outgoing_request(request(method, headers, body), true)
            .await
            .unwrap()
    }

    /// Drives a binary download through `send` exactly as the middleware does
    /// for a request without a body, refusing to hang.
    async fn download(port: u16) -> anyhow::Result<Response> {
        tokio::time::timeout(
            Duration::from_secs(10),
            send(
                &client(),
                TOKEN,
                &base(port),
                Method::GET,
                "/api/dag/binaries/tool/versions/1/binary.bin",
                Outgoing::buffered(Vec::new()),
                false,
            ),
        )
        .await
        .expect("the forwarded call must not hang")
    }

    /// A real state whose resource owner is a bound-but-unaccepted listener, so
    /// tests can prove whether a request reached it.
    async fn state_with_listener() -> (tempfile::TempDir, Arc<AppState>, tokio::net::TcpListener) {
        let root = tempfile::tempdir().unwrap();
        let _scope = opencoder_core::config::scoped_config_home(root.path().join("config"));
        let state = crate::new_state(root.path().join("work"), root.path().join("data"), None)
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        state.lifecycle.credential.set(TOKEN.into()).unwrap();
        state
            .lifecycle
            .platform
            .set(PlatformConfig {
                release_id: "proxy-test".into(),
                state_dir: root.path().join("release-state"),
                host_service: "http://127.0.0.1:1".into(),
                resource_service: format!("http://{}", listener.local_addr().unwrap()),
            })
            .unwrap();
        (root, state, listener)
    }

    #[test]
    fn counter_passes_exactly_the_cap_and_refuses_one_byte_over() {
        assert_eq!(
            counted(ByteCount(0), BODY_LIMIT as usize, BODY_LIMIT),
            Some(ByteCount(BODY_LIMIT))
        );
        assert_eq!(counted(ByteCount(BODY_LIMIT), 1, BODY_LIMIT), None);
        assert_eq!(
            counted(ByteCount(BODY_LIMIT - 1), 1, BODY_LIMIT),
            Some(ByteCount(BODY_LIMIT))
        );
        assert_eq!(
            counted(ByteCount(BODY_LIMIT / 2), 7, BODY_LIMIT),
            Some(ByteCount(BODY_LIMIT / 2 + 7))
        );
        assert_eq!(
            counted(ByteCount(0), BODY_LIMIT as usize + 1, BODY_LIMIT),
            None
        );
        assert_eq!(counted(ByteCount(u64::MAX), 1, u64::MAX), None);
        assert!(declared_within(None, BODY_LIMIT));
        assert!(declared_within(Some(BODY_LIMIT), BODY_LIMIT));
        assert!(!declared_within(Some(BODY_LIMIT + 1), BODY_LIMIT));
    }

    #[tokio::test]
    async fn bounded_stream_forwards_chunks_then_latches_the_cap_error() {
        let chunks = stream::iter(vec![
            Ok(Bytes::from_static(b"ab")),
            Ok(Bytes::from_static(b"cd")),
            Ok(Bytes::from_static(b"ef")),
            Ok(Bytes::from_static(b"gh")),
        ]);
        let (stream, exceeded) = capped_chunks(chunks, 5, RESPONSE_TOO_LARGE);
        let mut items = Vec::new();
        let mut stream = std::pin::pin!(stream);
        while let Some(item) = stream.next().await {
            items.push(
                item.map(|bytes| bytes.to_vec())
                    .map_err(|error| error.to_string()),
            );
        }
        assert_eq!(
            items,
            vec![
                Ok(b"ab".to_vec()),
                Ok(b"cd".to_vec()),
                Err(RESPONSE_TOO_LARGE.to_owned())
            ]
        );
        assert!(exceeded.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn large_frames_are_cut_into_chunks_before_counting() {
        let frame = Bytes::from(vec![1u8; 200_000]);
        let (stream, exceeded) = capped_chunks(
            stream::iter(vec![Ok(frame)]),
            BODY_LIMIT,
            RESPONSE_TOO_LARGE,
        );
        let sizes = stream
            .map(|item| item.unwrap().len())
            .collect::<Vec<_>>()
            .await;
        assert_eq!(
            sizes,
            vec![64 * 1024, 64 * 1024, 64 * 1024, 200_000 - 3 * 64 * 1024]
        );
        assert!(!exceeded.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn small_body_forwards_unchanged_with_auth_and_declared_length() {
        let payload = vec![7u8; 3 * CHUNK + 5];
        let wire = payload.clone();
        let (port, peer) = spawn_request_peer(move |mut socket, head, body| async move {
            let head = head.to_ascii_lowercase();
            assert!(
                head.starts_with("post /api/dag/binaries/x?y=1 http/1.1\r\n"),
                "{head}"
            );
            for expected in [
                format!("authorization: bearer {TOKEN}\r\n"),
                "content-type: application/json\r\n".to_owned(),
                format!("content-length: {}\r\n", wire.len()),
            ] {
                assert!(head.contains(&expected), "{head} lacks {expected}");
            }
            assert_eq!(body, wire);
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Disposition: attachment\r\nContent-Length: 2\r\n\r\nok",
                )
                .await
                .unwrap();
        })
        .await;
        let outgoing = outgoing(
            Method::POST,
            &[("content-length", payload.len().to_string())],
            Body::from(payload),
        )
        .await;
        let response = tokio::time::timeout(
            Duration::from_secs(10),
            send(
                &client(),
                TOKEN,
                &base(port),
                Method::POST,
                "/api/dag/binaries/x?y=1",
                outgoing,
                false,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "application/json");
        assert_eq!(response.headers()["content-disposition"], "attachment");
        assert_eq!(response.headers()[CONTENT_LENGTH], "2");
        assert_eq!(text(response).await.1, b"ok");
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn undeclared_response_streams_through_without_a_length_header() {
        let expected: Vec<u8> = (0..200_000u32).map(|value| value as u8).collect();
        let wire = expected.clone();
        let (port, peer) = crate::release::http::tests::spawn_peer(|mut socket| async move {
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n\
                     Transfer-Encoding: chunked\r\n\r\n",
                )
                .await
                .unwrap();
            for piece in wire.chunks(64 * 1024) {
                socket
                    .write_all(format!("{:x}\r\n", piece.len()).as_bytes())
                    .await
                    .unwrap();
                socket.write_all(piece).await.unwrap();
                socket.write_all(b"\r\n").await.unwrap();
            }
            socket.write_all(b"0\r\n\r\n").await.unwrap();
        })
        .await;
        let response = download(port).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!response.headers().contains_key(CONTENT_LENGTH));
        assert_eq!(text(response).await.1, expected);
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn declared_response_above_the_cap_is_refused_before_relay() {
        let (port, peer) = crate::release::http::tests::spawn_peer(|mut socket| async move {
            // The body never arrives: a missing precheck would hang the call.
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                        BODY_LIMIT + 1
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        })
        .await;
        let error = download(port)
            .await
            .expect_err("a declared length above the cap must fail before relay");
        assert_eq!(error.to_string(), RESPONSE_TOO_LARGE);
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn undeclared_response_crossing_the_cap_aborts_mid_stream() {
        let (port, peer) = crate::release::http::tests::spawn_peer(|mut socket| async move {
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n\
                     Transfer-Encoding: chunked\r\n\r\n",
                )
                .await
                .unwrap();
            let piece = vec![0x5a; CHUNK];
            // One chunk more than the cap: the proxy must stop before it.
            for _ in 0..=(BODY_LIMIT / CHUNK as u64) {
                if socket
                    .write_all(format!("{:x}\r\n", CHUNK).as_bytes())
                    .await
                    .is_err()
                {
                    break;
                }
                if socket.write_all(&piece).await.is_err() {
                    break;
                }
                if socket.write_all(b"\r\n").await.is_err() {
                    break;
                }
            }
        })
        .await;
        let response = download(port).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let mut forwarded = 0u64;
        let mut failure = None;
        let mut stream = response.into_body().into_data_stream();
        while let Some(item) = stream.next().await {
            match item {
                Ok(bytes) => forwarded += bytes.len() as u64,
                Err(error) => failure = Some(error.to_string()),
            }
        }
        assert_eq!(forwarded, BODY_LIMIT);
        assert_eq!(failure.as_deref(), Some(RESPONSE_TOO_LARGE));
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn declared_request_above_the_cap_is_refused_before_forwarding() {
        let (_root, state, listener) = state_with_listener().await;
        let app = Router::new()
            .fallback(|| async { StatusCode::NOT_FOUND })
            .layer(from_fn_with_state(state, forward_resources));
        let request = request(
            Method::POST,
            &[("content-length", (BODY_LIMIT + 1).to_string())],
            Body::empty(),
        );
        let response = tokio::time::timeout(
            Duration::from_secs(10),
            tower::ServiceExt::oneshot(app, request),
        )
        .await
        .unwrap()
        .unwrap();
        let (status, body) = text(response).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({"error": REQUEST_TOO_LARGE})
        );
        // Nothing was forwarded: the owner never sees a connection.
        assert!(
            tokio::time::timeout(Duration::from_millis(200), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn undeclared_request_crossing_the_cap_is_cut_off_and_mapped_to_400() {
        let (_root, state, listener) = state_with_listener().await;
        let owner = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            // Drain until the proxy closes the connection, keeping only the count.
            let mut received = 0usize;
            let mut buffer = [0; 64 * 1024];
            loop {
                match socket.read(&mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => received += n,
                }
            }
            received
        });
        let app = Router::new()
            .fallback(|| async { StatusCode::NOT_FOUND })
            .layer(from_fn_with_state(state, forward_resources));
        let piece = vec![0xa5; CHUNK];
        let stream = stream::iter(
            (0..BODY_LIMIT / CHUNK as u64 + 1).map(move |_| Ok::<_, std::io::Error>(piece.clone())),
        );
        let request = request(Method::POST, &[], Body::from_stream(stream));
        let response = tokio::time::timeout(
            Duration::from_secs(20),
            tower::ServiceExt::oneshot(app, request),
        )
        .await
        .expect("the oversized upload must be cut off, not waited on")
        .unwrap();
        let (status, body) = text(response).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({"error": REQUEST_TOO_LARGE})
        );
        let received = tokio::time::timeout(Duration::from_secs(10), owner)
            .await
            .unwrap()
            .unwrap();
        // Headers plus at most one cap's worth of body reached the owner.
        assert!(
            received > 0 && received <= BODY_LIMIT as usize + 4096,
            "{received}"
        );
    }
}
