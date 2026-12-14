//! Operator-scoped isolated CA & dynamic SNI leaf certificate generator for
//! `TlsInspectMode::MitmL7` deep HTTP/1.1 & HTTP/2 inspection.

use anyhow::{anyhow, Context, Result};
use rcgen::{BasicConstraints, Certificate, CertificateParams, DnType, IsCa, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

struct CachedLeaf {
    cert_der: CertificateDer<'static>,
    key_der: Vec<u8>,
}

/// Isolated CA authority kept solely in root daemon memory; only the public
/// `ca_cert_pem()` is exposed read-only to the Operator's trust store.
pub struct MitmCaAuthority {
    ca_cert: Certificate,
    ca_key: KeyPair,
    ca_cert_pem: String,
    ca_cert_der: CertificateDer<'static>,
    leaf_cache: Mutex<HashMap<String, CachedLeaf>>,
}

impl MitmCaAuthority {
    /// Generate a fresh ECDSA/RSA self-signed root CA for `label`.
    pub fn generate(label: &str) -> Result<Self> {
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.distinguished_name.push(
            DnType::CommonName,
            format!("OpenCoder Operator CA ({label})"),
        );
        params
            .distinguished_name
            .push(DnType::OrganizationName, "OpenCoder eBPF L7");

        let ca_key = KeyPair::generate().context("generate MITM CA keypair")?;
        let ca_cert = params
            .self_signed(&ca_key)
            .context("self-sign MITM CA certificate")?;
        let ca_cert_pem = ca_cert.pem();
        let ca_cert_der = CertificateDer::from(ca_cert.der().to_vec());

        Ok(Self {
            ca_cert,
            ca_key,
            ca_cert_pem,
            ca_cert_der,
            leaf_cache: Mutex::new(HashMap::new()),
        })
    }

    /// Public CA certificate in PEM format (safe to mount read-only for the Operator).
    pub fn ca_cert_pem(&self) -> &str {
        &self.ca_cert_pem
    }

    fn get_or_sign_leaf(
        &self,
        sni: &str,
    ) -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>)> {
        let key_name = sni.to_ascii_lowercase();
        if let Ok(cache) = self.leaf_cache.lock() {
            if let Some(hit) = cache.get(&key_name) {
                return Ok((
                    hit.cert_der.clone(),
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(hit.key_der.clone())),
                ));
            }
        }

        let mut leaf_params = CertificateParams::new(vec![key_name.clone()])
            .with_context(|| format!("build leaf cert params for '{key_name}'"))?;
        leaf_params
            .distinguished_name
            .push(DnType::CommonName, key_name.clone());
        let leaf_key = KeyPair::generate().context("generate leaf keypair")?;
        let leaf_cert = leaf_params
            .signed_by(&leaf_key, &self.ca_cert, &self.ca_key)
            .with_context(|| format!("sign leaf cert for '{key_name}'"))?;

        let cert_der = CertificateDer::from(leaf_cert.der().to_vec());
        let key_der = leaf_key.serialize_der();

        if let Ok(mut cache) = self.leaf_cache.lock() {
            if cache.len() >= 1024 {
                cache.clear();
            }
            cache.insert(
                key_name,
                CachedLeaf {
                    cert_der: cert_der.clone(),
                    key_der: key_der.clone(),
                },
            );
        }

        Ok((
            cert_der,
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der)),
        ))
    }

    /// Build a `rustls::ServerConfig` presenting a dynamically signed leaf certificate
    /// for `sni` and negotiating ALPN (`h2` and/or `http/1.1`).
    pub fn server_config_for_sni(
        &self,
        sni: &str,
        alpn_protocols: Vec<Vec<u8>>,
    ) -> Result<Arc<ServerConfig>> {
        let (leaf_cert, leaf_key) = self.get_or_sign_leaf(sni)?;
        let chain = vec![leaf_cert, self.ca_cert_der.clone()];
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut cfg = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| anyhow!("rustls server protocol versions: {e}"))?
            .with_no_client_auth()
            .with_single_cert(chain, leaf_key)
            .map_err(|e| anyhow!("rustls server single cert: {e}"))?;
        cfg.alpn_protocols = alpn_protocols;
        Ok(Arc::new(cfg))
    }
}

/// Build an upstream `rustls::ClientConfig` combining system native root CAs
/// with optional extra PEM trust anchors (e.g. for enterprise internal CAs or tests).
pub fn build_upstream_tls_config(
    extra_ca_pems: &[String],
    alpn_protocols: Vec<Vec<u8>>,
) -> Result<Arc<ClientConfig>> {
    let mut roots = RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    for cert in native.certs {
        let _ = roots.add(cert);
    }
    for pem in extra_ca_pems {
        let mut cursor = std::io::Cursor::new(pem.as_bytes());
        for cert in rustls_pemfile::certs(&mut cursor) {
            let der = cert.context("parse extra upstream CA PEM")?;
            roots
                .add(der)
                .map_err(|e| anyhow!("add extra upstream CA cert: {e}"))?;
        }
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| anyhow!("rustls client protocol versions: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    cfg.alpn_protocols = alpn_protocols;
    Ok(Arc::new(cfg))
}
