//! Tapline: an HTTP(S) inspector for Android, iOS Simulator and web apps.

pub mod api;
pub mod body;
pub mod ca;
pub mod captures;
pub mod crash;
pub mod curl;
pub mod export;
pub mod filter;
pub mod har;
pub mod i18n;
pub mod insights;
pub mod jsonpath;
pub mod logs;
pub mod mcp;
pub mod model;
mod net;
pub mod playback;
pub mod proxy;
pub mod redact;
pub mod report;
pub mod rules;
pub mod session;
pub mod settings;
mod share;
pub mod sources;
pub mod sse;
pub mod store;
pub mod ui;
mod uninstall;
mod update;
pub mod watch;

use rustls::crypto::CryptoProvider;
use std::sync::{Arc, OnceLock};

/// `ring` is used because it builds without CMake or NASM. It lacks post-quantum key
/// exchange, which does not matter for a local debugging proxy.
#[allow(deprecated)]
pub(crate) fn tls_provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER.get_or_init(|| Arc::new(rustls::crypto::ring::default_provider())).clone()
}

pub(crate) fn tls_client_builder() -> rustls::ConfigBuilder<rustls::ClientConfig, rustls::WantsVerifier> {
    rustls::ClientConfig::builder_with_provider(tls_provider())
        .with_safe_default_protocol_versions()
        .expect("ring supports TLS 1.2 and 1.3")
}

