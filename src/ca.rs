//! Local certificate authority. The private key never leaves this machine and is
//! generated per install, so nobody else can decrypt traffic of a device that trusts it.

use parking_lot::Mutex;
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, PublicKeyData,
};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use time::{Duration, OffsetDateTime};

const MAX_CACHED_HOSTS: usize = 512;

pub struct CertAuthority {
    issuer: Issuer<'static, KeyPair>,
    ca_der: CertificateDer<'static>,
    ca_pem: String,
    spki_sha256_b64: String,
    pem_path: PathBuf,
    /// One key shared by all leaf certificates: generating a key per host would only cost time.
    leaf_key: KeyPair,
    cache: Mutex<HashMap<(String, bool), Arc<ServerConfig>>>,
}

fn other(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

impl CertAuthority {
    /// Loads the CA from `dir`, creating it on first run.
    pub fn load_or_create(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let (cert_path, key_path) = (dir.join("tapline-ca.pem"), dir.join("tapline-ca.key"));
        if !(cert_path.exists() && key_path.exists()) {
            let (cert, key) = generate_ca()?;
            write_private(&key_path, key.as_bytes())?;
            std::fs::write(&cert_path, cert)?;
        }
        let ca_pem = std::fs::read_to_string(&cert_path)?;
        let key = KeyPair::from_pem(&std::fs::read_to_string(&key_path)?).map_err(other)?;
        let spki = key.subject_public_key_info();
        let spki_sha256_b64 = b64(&Sha256::digest(&spki));
        let ca_der = pem_to_der(&ca_pem)?;
        // Chrome compares the hash of the full SubjectPublicKeyInfo; make sure key and cert match.
        let issuer = Issuer::from_ca_cert_der(&ca_der, key).map_err(other)?;
        Ok(Self {
            issuer,
            ca_der,
            ca_pem,
            spki_sha256_b64,
            pem_path: cert_path,
            leaf_key: KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(other)?,
            cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn pem(&self) -> &str {
        &self.ca_pem
    }
    pub fn der(&self) -> &[u8] {
        &self.ca_der
    }
    pub fn pem_path(&self) -> &Path {
        &self.pem_path
    }
    /// Value for Chrome's `--ignore-certificate-errors-spki-list`.
    pub fn spki_sha256(&self) -> &str {
        &self.spki_sha256_b64
    }

    pub fn fingerprint(&self) -> String {
        Sha256::digest(&self.ca_der).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
    }

    /// File name Android expects in its system store: OpenSSL's `subject_hash_old` plus `.0`.
    pub fn android_file_name(&self) -> io::Result<String> {
        use md5::Md5;
        let (_, cert) = x509_parser::parse_x509_certificate(&self.ca_der).map_err(other)?;
        let digest = Md5::digest(cert.subject().as_raw());
        let hash = u32::from_le_bytes([digest[0], digest[1], digest[2], digest[3]]);
        Ok(format!("{hash:08x}.0"))
    }

    /// TLS server config that impersonates `host`. Offers HTTP/2 only if the client asked for it.
    pub fn server_config(&self, host: &str, h2: bool) -> io::Result<Arc<ServerConfig>> {
        let key = (host.to_ascii_lowercase(), h2);
        if let Some(cfg) = self.cache.lock().get(&key) {
            return Ok(cfg.clone());
        }
        let leaf = self.issue(&key.0)?;
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.leaf_key.serialize_der()));
        let mut cfg = ServerConfig::builder_with_provider(crate::tls_provider())
            .with_safe_default_protocol_versions()
            .map_err(other)?
            .with_no_client_auth()
            .with_single_cert(vec![leaf, self.ca_der.clone()], key_der)
            .map_err(other)?;
        cfg.alpn_protocols =
            if h2 { vec![b"h2".to_vec(), b"http/1.1".to_vec()] } else { vec![b"http/1.1".to_vec()] };
        let cfg = Arc::new(cfg);
        let mut cache = self.cache.lock();
        if cache.len() >= MAX_CACHED_HOSTS {
            cache.clear();
        }
        cache.insert(key, cfg.clone());
        Ok(cfg)
    }

    fn issue(&self, host: &str) -> io::Result<CertificateDer<'static>> {
        let mut p = CertificateParams::new(vec![host.to_owned()]).map_err(other)?;
        // Common name is limited to 64 characters by X.509; browsers read the SAN anyway.
        p.distinguished_name.push(DnType::CommonName, host.chars().take(64).collect::<String>());
        let now = OffsetDateTime::now_utc();
        p.not_before = now - Duration::days(2);
        // Apple rejects leaf certificates valid for longer than 398 days.
        p.not_after = now + Duration::days(365);
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        p.use_authority_key_identifier_extension = true;
        let cert = p.signed_by(&self.leaf_key, &self.issuer).map_err(other)?;
        Ok(cert.der().clone())
    }
}

fn generate_ca() -> io::Result<(String, String)> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(other)?;
    let mut p = CertificateParams::default();
    let now = OffsetDateTime::now_utc();
    p.distinguished_name = rcgen::DistinguishedName::new();
    p.distinguished_name.push(DnType::CommonName, format!("Tapline CA {}", now.date()));
    p.distinguished_name.push(DnType::OrganizationName, "Tapline (local debugging)");
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    p.not_before = now - Duration::days(2);
    p.not_after = now + Duration::days(365 * 5);
    let cert = p.self_signed(&key).map_err(other)?;
    Ok((cert.pem(), key.serialize_pem()))
}

fn pem_to_der(pem: &str) -> io::Result<CertificateDer<'static>> {
    use rustls::pki_types::pem::PemObject;
    CertificateDer::from_pem_slice(pem.as_bytes()).map_err(other)
}

fn b64(data: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// Writes a file only the current user can read.
pub(crate) fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_and_matches_openssl() {
        let dir = tempfile::tempdir().unwrap();
        let a = CertAuthority::load_or_create(dir.path()).unwrap();
        let b = CertAuthority::load_or_create(dir.path()).unwrap();
        assert_eq!(a.pem(), b.pem());

        // Cross-check the Android hash and the Chrome SPKI hash against openssl when present.
        let run = |cmd: &str| {
            let out = std::process::Command::new("sh").args(["-c", cmd]).output().unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        if std::process::Command::new("openssl").arg("version").output().is_err() {
            return;
        }
        let pem = a.pem_path().display();
        let hash = run(&format!("openssl x509 -in '{pem}' -noout -subject_hash_old"));
        assert_eq!(a.android_file_name().unwrap(), format!("{hash}.0"));
        let spki = run(&format!(
            "openssl x509 -in '{pem}' -noout -pubkey | openssl pkey -pubin -outform der | openssl dgst -sha256 -binary | openssl base64"
        ));
        assert_eq!(a.spki_sha256(), spki);
    }
}
