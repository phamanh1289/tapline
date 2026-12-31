//! Outgoing connections, instrumented so each phase can be timed.

use crate::i18n::{tl, tr};
use hyper::rt::ReadBufCursor;
use hyper_util::client::legacy::connect::{Connected, Connection};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Attached to every response through hyper's connection extensions.
#[derive(Clone, Debug)]
pub struct ConnInfo {
    pub dns: Option<Duration>,
    pub connect: Duration,
    pub tls: Option<Duration>,
    pub addr: SocketAddr,
    pub tls_version: Option<String>,
    pub cipher: Option<String>,
    /// Set once the first request on this connection has been reported.
    pub used: Arc<AtomicBool>,
}

#[derive(Clone)]
pub struct Connector {
    tls: Arc<ClientConfig>,
}

impl Connector {
    pub fn new(tls: Arc<ClientConfig>) -> Self {
        Self { tls }
    }
}

enum Stream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

pub struct UpstreamIo {
    io: TokioIo<Stream>,
    h2: bool,
    info: ConnInfo,
}

pub async fn dial(host: &str, port: u16) -> io::Result<(TcpStream, Option<Duration>, Duration)> {
    let start = Instant::now();
    let (addrs, dns): (Vec<SocketAddr>, _) = match host.parse::<IpAddr>() {
        Ok(ip) => (vec![(ip, port).into()], None),
        Err(_) => {
            let mut found: Vec<_> = tokio::net::lookup_host((host, port))
                .await
                .map_err(|e| io::Error::new(e.kind(), tr!("Could not find host {} ({})", host, e)))?
                .collect();
            // Many office networks advertise IPv6 without routing it: try IPv4 first.
            found.sort_by_key(SocketAddr::is_ipv6);
            (found, Some(start.elapsed()))
        }
    };
    let start = Instant::now();
    let mut last = io::Error::new(io::ErrorKind::NotFound, tr!("Could not find host {}", host));
    for addr in addrs {
        match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(s)) => {
                let _ = s.set_nodelay(true);
                return Ok((s, dns, start.elapsed()));
            }
            Ok(Err(e)) => last = io::Error::new(e.kind(), tr!("Could not connect to {} ({})", addr, e)),
            Err(_) => {
                last = io::Error::new(io::ErrorKind::TimedOut, tr!("{} did not answer within 10 s", addr))
            }
        }
    }
    Err(last)
}

impl tower_service::Service<http::Uri> for Connector {
    type Response = UpstreamIo;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = io::Result<UpstreamIo>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, uri: http::Uri) -> Self::Future {
        let tls = self.tls.clone();
        Box::pin(async move {
            let https = uri.scheme_str() == Some("https");
            let host = uri.host().unwrap_or_default().trim_matches(['[', ']']).to_owned();
            let port = uri.port_u16().unwrap_or(if https { 443 } else { 80 });
            let (tcp, dns, connect) = dial(&host, port).await?;
            let mut info = ConnInfo {
                dns,
                connect,
                tls: None,
                addr: tcp.peer_addr()?,
                tls_version: None,
                cipher: None,
                used: Arc::default(),
            };
            if !https {
                return Ok(UpstreamIo { io: TokioIo::new(Stream::Plain(tcp)), h2: false, info });
            }
            let start = Instant::now();
            let name = ServerName::try_from(host).map_err(io::Error::other)?;
            let s = tokio::time::timeout(CONNECT_TIMEOUT, TlsConnector::from(tls).connect(name, tcp))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, tl("TLS handshake timed out")))??;
            info.tls = Some(start.elapsed());
            let session = s.get_ref().1;
            info.tls_version = session.protocol_version().map(|v| {
                format!("{v:?}").replace("TLSv1_", "TLS 1.")
            });
            info.cipher = session.negotiated_cipher_suite().map(|c| format!("{:?}", c.suite()));
            let h2 = session.alpn_protocol() == Some(b"h2");
            Ok(UpstreamIo { io: TokioIo::new(Stream::Tls(Box::new(s))), h2, info })
        })
    }
}

impl Connection for UpstreamIo {
    fn connected(&self) -> Connected {
        let c = Connected::new().extra(self.info.clone());
        if self.h2 { c.negotiated_h2() } else { c }
    }
}

impl hyper::rt::Read for UpstreamIo {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: ReadBufCursor<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl hyper::rt::Write for UpstreamIo {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

impl AsyncRead for Stream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Trusts the system store plus Mozilla's roots, as a phone or browser would.
pub fn root_store() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for cert in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(cert);
    }
    roots
}

pub fn client_config(roots: RootCertStore, verify: bool, alpn: &[&[u8]]) -> Arc<ClientConfig> {
    let builder = crate::tls_client_builder();
    let mut cfg = if verify {
        builder.with_root_certificates(roots).with_no_client_auth()
    } else {
        builder.dangerous().with_custom_certificate_verifier(Arc::new(AcceptAny)).with_no_client_auth()
    };
    cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Arc::new(cfg)
}

/// Used only when "Accept untrusted server certificates" is switched on.
#[derive(Debug)]
struct AcceptAny;

mod accept_any {
    use super::AcceptAny;
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::{DigitallySignedStruct, Error, SignatureScheme};

    impl ServerCertVerifier for AcceptAny {
        fn verify_server_cert(
            &self,
            _: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: UnixTime,
        ) -> Result<ServerCertVerified, Error> {
            Ok(ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            crate::tls_provider().signature_verification_algorithms.supported_schemes()
        }
    }
}
