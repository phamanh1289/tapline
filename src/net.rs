//! Downloads for Tapline itself: updates and adb. Certificates are always checked here,
//! whatever the settings say about development servers.

use crate::i18n::{tl, tr};
use crate::proxy::upstream::{self, Connector};
use crate::sources::cmd;
use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Bytes received and bytes expected, for a progress bar. Expected is 0 while unknown.
#[derive(Debug, Default)]
pub struct Progress(AtomicU64, AtomicU64);

impl Progress {
    /// Between 0 and 1, if the size is known.
    pub fn share(&self) -> Option<f32> {
        let all = self.1.load(Ordering::Relaxed);
        (all > 0).then(|| (self.0.load(Ordering::Relaxed) as f32 / all as f32).min(1.0))
    }
}

/// Only https, except from this computer, which the tests use.
fn is_safe(url: &http::Uri) -> bool {
    url.scheme_str() == Some("https") || url.scheme_str() == Some("http") && matches!(url.host(), Some("127.0.0.1" | "localhost"))
}

pub async fn get(url: &str, max: usize, progress: &Progress) -> Result<Vec<u8>, String> {
    let tls = upstream::client_config(upstream::root_store(), true, &[b"http/1.1"]);
    let client: Client<_, Empty<Bytes>> = Client::builder(TokioExecutor::new()).build(Connector::new(tls));
    let mut url = url.to_owned();
    for _ in 0..6 {
        let uri: http::Uri = url.parse().map_err(|e| tr!("Invalid URL: {}", e))?;
        if !is_safe(&uri) {
            return Err(tl("The download is not on a secure address").into());
        }
        let request = http::Request::get(uri.clone()).header("user-agent", concat!("Tapline/", env!("CARGO_PKG_VERSION"))).body(Empty::new()).expect("a valid request");
        let wait = tokio::time::timeout(Duration::from_secs(30), client.request(request));
        let response = wait.await.map_err(|_| tl("The server did not answer").to_owned())?.map_err(|e| crate::proxy::error_chain(&e))?;
        let status = response.status();
        let head = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
        if status.is_redirection() && let Some(to) = head("location") {
            // Relative addresses are not used by the servers that Tapline downloads from.
            url = if to.starts_with('/') { format!("{}://{}{to}", uri.scheme_str().unwrap_or("https"), uri.authority().map_or("", |a| a.as_str())) } else { to };
            continue;
        }
        if !status.is_success() {
            return Err(tr!("The server answered {}", status.as_u16()));
        }
        progress.1.store(head("content-length").and_then(|n| n.parse().ok()).unwrap_or(0), Ordering::Relaxed);
        let (mut body, mut out) = (response.into_body(), vec![]);
        loop {
            let next = tokio::time::timeout(Duration::from_secs(30), body.frame()).await.map_err(|_| tl("The download stopped").to_owned())?;
            let Some(frame) = next else { return Ok(out) };
            if let Ok(data) = frame.map_err(|e| crate::proxy::error_chain(&e))?.into_data() {
                if out.len() + data.len() > max {
                    return Err(tl("The download is larger than it should be").into());
                }
                out.extend_from_slice(&data);
                progress.0.store(out.len() as u64, Ordering::Relaxed);
            }
        }
    }
    Err(tl("Too many redirects").into())
}

/// Unpacks a zip file with the tool that comes with each system. `ditto` keeps signatures intact.
pub async fn unzip(zip: &Path, to: &Path) -> Result<(), String> {
    let (zip, to) = (zip.to_string_lossy(), to.to_string_lossy());
    let (tool, args): (&str, Vec<&str>) = if cfg!(target_os = "macos") {
        ("/usr/bin/ditto", vec!["-x", "-k", &zip, &to])
    } else if cfg!(windows) {
        ("tar", vec!["-xf", &zip, "-C", &to])
    } else {
        ("unzip", vec!["-q", &zip, "-d", &to])
    };
    cmd::run_for(Path::new(tool), &args, Duration::from_secs(120)).await.map(|_| ())
}
