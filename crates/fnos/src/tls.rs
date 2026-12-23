//! 证书固定：飞牛默认用自签证书，所以只信任用户确认过指纹的那一张。

use std::sync::{Arc, Mutex};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, ring, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};

use crate::{Endpoint, Error, Result};

const MISMATCH: &str = "certificate pin mismatch";

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug)]
struct Pinned {
    /// None：只记录指纹，随后拒绝连接
    expected: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self, cert: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let got = hex(&Sha256::digest(cert));
        let ok = self.expected.as_deref() == Some(got.as_str());
        *self.seen.lock().unwrap() = Some(got);
        if ok { Ok(ServerCertVerified::assertion()) } else { Err(rustls::Error::General(MISMATCH.into())) }
    }

    // 对方必须证明持有该证书的私钥，否则指纹可以被照抄
    fn verify_tls12_signature(
        &self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

fn config(expected: Option<String>, seen: Arc<Mutex<Option<String>>>) -> Result<ClientConfig> {
    #[allow(deprecated)] // 只在局域网连接 NAS，不需要后量子算法，换来更简单的编译
    let provider = Arc::new(ring::default_provider());
    let verifier = Pinned { expected, seen, provider: provider.clone() };
    Ok(ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Network(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth())
}

pub(crate) fn client_config(endpoint: &Endpoint) -> Result<ClientConfig> {
    config(endpoint.cert_sha256.as_ref().map(|s| s.to_lowercase()), Arc::default())
}

/// 读取 NAS 当前证书的指纹，供用户首次连接时确认。不发送任何凭据。
pub async fn fetch_fingerprint(url: &str) -> Result<String> {
    let seen = Arc::new(Mutex::new(None));
    let http = reqwest::Client::builder()
        .tls_backend_preconfigured(config(None, seen.clone())?)
        .no_proxy()
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let result = http.get(url).send().await;
    if let Some(fp) = seen.lock().unwrap().take() {
        return Ok(fp);
    }
    Err(match result {
        Ok(_) => Error::Protocol("该地址没有使用 https".into()),
        Err(e) => Error::Network(root_cause(&e)),
    })
}

pub(crate) fn root_cause(e: &dyn std::error::Error) -> String {
    let mut cur = e;
    while let Some(next) = cur.source() {
        cur = next;
    }
    cur.to_string()
}

pub(crate) fn is_pin_mismatch(e: &dyn std::error::Error) -> bool {
    let mut cur = Some(e);
    while let Some(err) = cur {
        if err.to_string().contains(MISMATCH) {
            return true;
        }
        cur = err.source();
    }
    false
}
