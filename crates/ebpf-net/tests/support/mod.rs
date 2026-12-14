#![cfg(target_os = "linux")]
#![allow(dead_code)]

pub mod h2_probe;

use bytes::Bytes;
use http::{Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::ServerConfig;
use std::convert::Infallible;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;

pub struct TestCgroup {
    pub path: PathBuf,
}

impl TestCgroup {
    pub fn create(prefix: &str) -> Self {
        let id = ulid::Ulid::new().to_string().to_ascii_lowercase();
        let path = PathBuf::from(format!("/sys/fs/cgroup/{prefix}-{}", &id[id.len() - 10..]));
        std::fs::create_dir(&path).expect("create isolated test cgroup v2");
        Self { path }
    }
}

impl Drop for TestCgroup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.path);
    }
}

/// Spawn `curl` inside `cgroup` as `uid` with ALL proxy environment variables stripped.
pub fn run_curl_in_cgroup(cgroup: &Path, uid: u32, args: &[&str]) -> Output {
    let procs_path = cgroup.join("cgroup.procs");
    let mut cmd = Command::new("curl");
    cmd.args(args)
        .env_remove("HTTP_PROXY")
        .env_remove("HTTPS_PROXY")
        .env_remove("ALL_PROXY")
        .env_remove("NO_PROXY")
        .env_remove("http_proxy")
        .env_remove("https_proxy")
        .env_remove("all_proxy")
        .env_remove("no_proxy");
    unsafe {
        cmd.pre_exec(move || {
            let pid_bytes = format!("{}\n", libc::getpid());
            std::fs::write(&procs_path, pid_bytes)?;
            if uid != 0 {
                if libc::setgid(uid) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::setuid(uid) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    cmd.output().expect("spawn curl in test cgroup")
}

/// Write a world-readable (`0644`) public PEM file inside a `0755` dir for non-root curl `--cacert`.
pub fn write_readable_pem(dir: &Path, name: &str, pem: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, pem).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    p
}

/// Start a local HTTP/1.1 echo upstream bound on `127.0.0.2:0`.
pub async fn start_http1_upstream() -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.2:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let svc = service_fn(|req: Request<Incoming>| async move {
                    let body = format!("h1:{}", req.uri().path());
                    Ok::<_, Infallible>(
                        Response::builder()
                            .status(StatusCode::OK)
                            .body(Full::new(Bytes::from(body)))
                            .unwrap(),
                    )
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });
    (port, task)
}

/// Start a local HTTP/2 cleartext (h2c + gRPC) echo upstream bound on `127.0.0.2:0`.
pub async fn start_h2c_upstream() -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.2:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let svc = service_fn(|req: Request<Incoming>| async move {
                    let is_grpc = req
                        .headers()
                        .get("content-type")
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|v| v.starts_with("application/grpc"));
                    if req.uri().path().starts_with("/api/slow") {
                        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                    }
                    let body = format!("h2c:{}", req.uri().path());
                    let mut b = Response::builder().status(StatusCode::OK);
                    if is_grpc {
                        b = b
                            .header("content-type", "application/grpc")
                            .header("grpc-status", "0");
                    }
                    Ok::<_, Infallible>(b.body(Full::new(Bytes::from(body))).unwrap())
                });
                let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });
    (port, task)
}

/// Start a local HTTPS (TLS ALPN `h2` + `http/1.1`) upstream bound on `127.0.0.2:0`,
/// returning `(port, upstream_ca_pem, handle)`.
pub async fn start_https_upstream(sans: &[&str]) -> (u16, String, JoinHandle<()>) {
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "Test Upstream CA");
    let ca_key = KeyPair::generate().unwrap();
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let ca_pem = ca_cert.pem();

    let leaf_sans: Vec<String> = sans.iter().map(|s| (*s).to_owned()).collect();
    let leaf_params = CertificateParams::new(leaf_sans).unwrap();
    let leaf_key = KeyPair::generate().unwrap();
    let leaf_cert = leaf_params.signed_by(&leaf_key, &ca_cert, &ca_key).unwrap();

    let chain = vec![
        CertificateDer::from(leaf_cert.der().to_vec()),
        CertificateDer::from(ca_cert.der().to_vec()),
    ];
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der()));
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap();
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let acceptor = TlsAcceptor::from(Arc::new(cfg));

    let listener = TcpListener::bind("127.0.0.2:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(stream).await else {
                    return;
                };
                let is_h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2".as_slice());
                let svc = service_fn(|req: Request<Incoming>| async move {
                    if req.uri().path().starts_with("/api/slow") {
                        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                    }
                    let body = format!("tls:{}", req.uri().path());
                    Ok::<_, Infallible>(
                        Response::builder()
                            .status(StatusCode::OK)
                            .body(Full::new(Bytes::from(body)))
                            .unwrap(),
                    )
                });
                if is_h2 {
                    let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(tls), svc)
                        .await;
                } else {
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(tls), svc)
                        .await;
                }
            });
        }
    });
    (port, ca_pem, task)
}

/// Run any command inside `cgroup` as `uid` with all proxy env vars stripped.
pub fn run_cmd_in_cgroup(cgroup: &Path, uid: u32, bin: &str, args: &[&str]) -> Output {
    let procs_path = cgroup.join("cgroup.procs");
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .env_remove("HTTP_PROXY")
        .env_remove("HTTPS_PROXY")
        .env_remove("ALL_PROXY")
        .env_remove("http_proxy")
        .env_remove("https_proxy")
        .env_remove("all_proxy");
    unsafe {
        cmd.pre_exec(move || {
            let pid_bytes = format!("{}\n", libc::getpid());
            std::fs::write(&procs_path, pid_bytes)?;
            if uid != 0 && (libc::setgid(uid) != 0 || libc::setuid(uid) != 0) {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.output().expect("spawn command in test cgroup")
}

/// Detect the egress network interface routing toward `dst_ip` (e.g. `enp4s0`).
pub fn detect_egress_iface(dst_ip: &str) -> Option<String> {
    let out = Command::new("ip")
        .args(["route", "get", dst_ip])
        .output()
        .ok()?;
    let txt = String::from_utf8_lossy(&out.stdout);
    let mut parts = txt.split_whitespace();
    while let Some(tok) = parts.next() {
        if tok == "dev" {
            return parts.next().map(str::to_owned);
        }
    }
    None
}

pub fn py_sock(cgroup: &Path, uid: u32, code: &str) -> String {
    let out = run_cmd_in_cgroup(cgroup, uid, "python3", &["-c", code]);
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

pub fn tcp_code(host: &str, port: u16) -> String {
    format!(
        "import socket\ns=socket.socket(socket.AF_INET,socket.SOCK_STREAM)\ns.settimeout(1)\n\
         try:\n s.connect(('{host}',{port}))\n print('OK')\n\
         except OSError as e:\n print(f'ERR:{{e.errno}}')\nfinally:\n s.close()\n"
    )
}

pub fn udp_code(host: &str, port: u16) -> String {
    format!(
        "import socket\ns=socket.socket(socket.AF_INET,socket.SOCK_DGRAM)\ns.settimeout(1)\n\
         try:\n s.sendto(b'q',('{host}',{port}))\n print('OK')\n\
         except OSError as e:\n print(f'ERR:{{e.errno}}')\nfinally:\n s.close()\n"
    )
}

pub fn icmp_code(host: &str) -> String {
    format!(
        "import socket,struct\n\
         s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM,socket.IPPROTO_ICMP)\ns.settimeout(1)\n\
         pkt=struct.pack('!BBHHH',8,0,0,1,1)\n\
         try:\n s.sendto(pkt,('{host}',0))\n print('OK')\n\
         except OSError as e:\n print(f'ERR:{{e.errno}}')\nfinally:\n s.close()\n"
    )
}
