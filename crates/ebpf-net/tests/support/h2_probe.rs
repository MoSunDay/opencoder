#![cfg(target_os = "linux")]
#![allow(dead_code)]

use bytes::Bytes;
use http::Request;
use http_body_util::{BodyExt, Empty};
use hyper_util::rt::{TokioExecutor, TokioIo};
use opencoder_ebpf_net::l7::build_upstream_tls_config;
use rustls::pki_types::ServerName;
use std::net::SocketAddr;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

/// Open ONE TCP connection (h2c or TLS ALPN `h2`) and dispatch two HTTP/2 streams
/// concurrently (`tokio::join!`): `/api/slow` (in-flight 60ms) + `/admin` (denied 403).
/// Returns `(slow_status, slow_body, admin_status)` proving per-stream isolation.
pub async fn run_single_conn_concurrent_h2(
    addr: SocketAddr,
    host: &str,
    ca_pem: Option<&str>,
) -> (u16, String, u16) {
    let tcp = TcpStream::connect(addr).await.expect("connect target");
    if let Some(pem) = ca_pem {
        let cfg = build_upstream_tls_config(&[pem.to_owned()], vec![b"h2".to_vec()]).unwrap();
        let sn = ServerName::try_from(host.to_owned()).unwrap();
        let tls = TlsConnector::from(cfg)
            .connect(sn, tcp)
            .await
            .expect("tls h2 handshake");
        assert_eq!(tls.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
        drive_two_streams(tls, "https", host).await
    } else {
        drive_two_streams(tcp, "http", host).await
    }
}

async fn drive_two_streams<IO>(io: IO, scheme: &str, host: &str) -> (u16, String, u16)
where
    IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut s1, conn) = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
        .handshake(TokioIo::new(io))
        .await
        .expect("http2 handshake");
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut s2 = s1.clone();

    let req1 = Request::builder()
        .method("GET")
        .uri(format!("{scheme}://{host}/api/slow"))
        .body(Empty::<Bytes>::new())
        .unwrap();
    let req2 = Request::builder()
        .method("GET")
        .uri(format!("{scheme}://{host}/admin"))
        .body(Empty::<Bytes>::new())
        .unwrap();

    let (res1, res2) = tokio::join!(s1.send_request(req1), s2.send_request(req2));
    let r1 = res1.expect("stream 1 must survive sibling 403");
    let st1 = r1.status().as_u16();
    let b1 = r1.into_body().collect().await.unwrap().to_bytes();
    let r2 = res2.expect("stream 2 returns 403");
    let st2 = r2.status().as_u16();
    (st1, String::from_utf8_lossy(&b1).into_owned(), st2)
}
