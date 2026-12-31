//! Finds, downloads and installs a newer version from the releases on GitHub.

use crate::i18n::{tl, tr};
use crate::net::{self, Progress};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const PAGE: &str = "https://github.com/phamanh1289/tapline";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `latest.json`, which every release has next to its files.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Release {
    pub version: String,
    #[serde(default)]
    files: HashMap<String, Download>,
    /// Every version with what it changed, newest first.
    #[serde(default)]
    versions: Vec<Changes>,
}

/// What one version changed. Nothing is required, so that a list from the future can still be read.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Changes {
    pub version: String,
    date: String,
    en: Vec<String>,
    vi: Vec<String>,
}

impl Changes {
    pub fn lines(&self) -> &[String] {
        if crate::i18n::lang() == crate::i18n::Lang::Vi { &self.vi } else { &self.en }
    }
    pub fn date(&self) -> String {
        let parts: Vec<&str> = self.date.split('-').collect();
        match (crate::i18n::lang(), parts.as_slice()) {
            (crate::i18n::Lang::Vi, [y, m, d]) => format!("{d}/{m}/{y}"),
            _ => self.date.clone(),
        }
    }
}

/// The changes of this version and the ones before it, which are built in.
pub fn history() -> &'static [Changes] {
    #[derive(Deserialize)]
    struct File {
        versions: Vec<Changes>,
    }
    static ALL: std::sync::OnceLock<Vec<Changes>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| serde_json::from_str::<File>(include_str!("../release.json")).map(|f| f.versions).unwrap_or_default())
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Download {
    name: String,
    sha256: String,
}

impl Release {
    /// Everything that is new for someone who has `version`, newest first.
    pub fn since(&self, version: &str) -> Vec<&Changes> {
        self.versions.iter().filter(|c| parts(&c.version) > parts(version)).collect()
    }
}

/// The folder of the newest release, or of one version. Another place can be set for testing.
fn address(version: Option<&str>) -> String {
    std::env::var("TAPLINE_RELEASES").unwrap_or_else(|_| match version {
        // The newest one may be another by the time the button is clicked.
        Some(v) => format!("{PAGE}/releases/download/v{v}"),
        None => format!("{PAGE}/releases/latest/download"),
    })
}

fn parts(v: &str) -> Vec<u32> {
    v.trim_start_matches('v').split(['.', '-']).map_while(|p| p.parse().ok()).collect()
}

pub fn is_newer(version: &str, than: &str) -> bool {
    parts(version) > parts(than)
}

/// The newest release, or `None` when this is it.
pub async fn check() -> Result<Option<Release>, String> {
    let data = match net::get(&format!("{}/latest.json", address(None)), 256 * 1024, &Progress::default()).await {
        // Nothing was published yet.
        Err(e) if e == tr!("The server answered {}", 404) => return Ok(None),
        data => data?,
    };
    let r: Release = serde_json::from_slice(&data).map_err(|e| tr!("The list of versions could not be read: {}", e))?;
    Ok((parts(&r.version) > parts(VERSION)).then_some(r))
}

/// The application this program runs from.
pub fn running_app() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_owned)
}

/// The same, if Tapline may replace it.
pub fn installed_app() -> Option<PathBuf> {
    let app = running_app()?;
    // A build folder is updated from its source, and macOS runs quarantined apps from a read-only copy.
    let elsewhere = app.components().any(|c| ["AppTranslocation", "dist", "target"].iter().any(|n| c.as_os_str() == *n));
    (!elsewhere).then_some(app)
}

/// Downloads the release and puts it in place of `app`. It runs from the next start on.
pub async fn install(release: &Release, app: &Path, progress: &Progress) -> Result<(), String> {
    let file = release.files.get("macos").ok_or(tl("This version has no file for this computer"))?;
    if file.name.contains(['/', '\\', '?', '#']) {
        return Err(tl("This version has no file for this computer").into());
    }
    let zip = net::get(&format!("{}/{}", address(Some(&release.version)), file.name), 200 * 1024 * 1024, progress).await?;
    let sum: String = Sha256::digest(&zip).iter().map(|b| format!("{b:02x}")).collect();
    if !sum.eq_ignore_ascii_case(&file.sha256) {
        return Err(tl("The download is damaged. Try again").into());
    }
    let parent = app.parent().ok_or(tl("Tapline cannot be replaced here"))?;
    // On the same disk, so that the last step is only a rename.
    clean(parent);
    let work = parent.join(format!("{WORK}{}", std::process::id()));
    std::fs::create_dir(&work).map_err(|e| tr!("Tapline may not write to {}: {}", parent.display(), e))?;
    let out = swap(&zip, app, &work, &release.version).await;
    if app.exists() {
        let _ = std::fs::remove_dir_all(&work);
        return out;
    }
    out.map_err(|e| tr!("{}. The previous version is in {}", e, work.display()))
}

const WORK: &str = ".tapline-update-";

/// Removes what an update that was interrupted left behind.
pub fn clean(folder: &Path) {
    for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        // The only copy of the application may be in there.
        if e.file_name().to_string_lossy().starts_with(WORK) && folder.join("Tapline.app").exists() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

async fn swap(zip: &[u8], app: &Path, work: &Path, version: &str) -> Result<(), String> {
    let io = |e: std::io::Error| tr!("Could not install the new version: {}", e);
    let archive = work.join("new.zip");
    std::fs::write(&archive, zip).map_err(io)?;
    net::unzip(&archive, work).await?;
    let new = work.join("Tapline.app");
    let info = std::fs::read_to_string(new.join("Contents/Info.plist")).unwrap_or_default();
    if !new.join("Contents/MacOS/tapline").is_file() || !info.contains(&format!("<string>{version}</string>")) {
        return Err(tl("The download does not contain the new version").into());
    }
    if cfg!(target_os = "macos") {
        crate::sources::cmd::run(Path::new("/usr/bin/codesign"), &["--verify", "--deep", "--strict", &new.to_string_lossy()]).await?;
    }
    let old = work.join("old.app");
    std::fs::rename(app, &old).map_err(io)?;
    if let Err(e) = std::fs::rename(&new, app) {
        let _ = std::fs::rename(&old, app);
        return Err(io(e));
    }
    log::info!("installed {version}");
    Ok(())
}

/// Opens the application again as soon as this process has ended.
pub fn reopen_after_exit(app: &Path) {
    let script = "while kill -0 \"$0\" 2>/dev/null; do sleep 0.2; done; open \"$1\"";
    let mut sh = std::process::Command::new("/bin/sh");
    sh.arg("-c").arg(script).arg(std::process::id().to_string()).arg(app);
    // `open` passes these on, and they are for one run of a test only.
    sh.env_remove("TAPLINE_TRY_UPDATE").env_remove("TAPLINE_RELEASES");
    // On its own, so that it outlives this process.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut sh, 0);
    let _ = sh.spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_as_numbers() {
        assert!(parts("0.10.0") > parts("0.9.9") && parts("v1.0.0") > parts("0.10.0") && parts("1.0") < parts("1.0.1"));
        assert_eq!(parts("1.2.0"), parts("v1.2.0"));
    }

    #[test]
    fn every_version_tells_what_changed_in_both_languages() {
        let all = history();
        assert_eq!(all[0].version, VERSION, "add what changed to release.json");
        assert!(all.iter().all(|c| !c.en.is_empty() && c.en.len() == c.vi.len() && c.date.len() == 10));
        assert!(all.windows(2).all(|w| parts(&w[0].version) > parts(&w[1].version)));
    }

    /// Answers every request from a folder.
    async fn serve(dir: PathBuf) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = l.accept().await {
                let mut buf = vec![0; 4096];
                let n = c.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("/").trim_start_matches('/').to_owned();
                let out = match path.strip_prefix("moved/") {
                    Some(p) => format!("HTTP/1.1 302 Found\r\nlocation: /{p}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").into_bytes(),
                    None => match std::fs::read(dir.join(&path)) {
                        Ok(b) => [format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", b.len()).into_bytes(), b].concat(),
                        Err(_) => b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec(),
                    },
                };
                let _ = c.write_all(&out).await;
            }
        });
        port
    }

    fn app(at: &Path, version: &str) {
        std::fs::create_dir_all(at.join("Contents/MacOS")).unwrap();
        std::fs::write(at.join("Contents/MacOS/tapline"), format!("#!/bin/sh\n# {version}\n")).unwrap();
        let info = format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>tapline</string><key>CFBundleIdentifier</key><string>test.tapline</string><key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>");
        std::fs::write(at.join("Contents/Info.plist"), info).unwrap();
        if cfg!(target_os = "macos") {
            assert!(std::process::Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(at).status().unwrap().success());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn replaces_the_app_and_leaves_it_alone_when_something_is_wrong() {
        let (site, disk) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        app(&site.path().join("Tapline.app"), "99.1.0");
        let zipped = std::process::Command::new("zip").args(["-qr", "Tapline-macos.zip", "Tapline.app"]).current_dir(site.path()).status().unwrap();
        assert!(zipped.success());
        let sum: String = Sha256::digest(std::fs::read(site.path().join("Tapline-macos.zip")).unwrap()).iter().map(|b| format!("{b:02x}")).collect();
        let list = |sum: &str, v: &str| serde_json::json!({"version": v, "versions": [{"version": v, "date": "2027-01-02", "en": ["Faster"], "vi": ["Nhanh hơn"]}, {"version": "0.0.1", "date": "2026-01-01", "en": ["Old"], "vi": ["Cũ"]}], "files": {"macos": {"name": "Tapline-macos.zip", "sha256": sum}}}).to_string();
        std::fs::write(site.path().join("latest.json"), list(&sum, "99.1.0")).unwrap();
        let port = serve(site.path().to_owned()).await;
        // SAFETY: no other test reads this variable.
        unsafe { std::env::set_var("TAPLINE_RELEASES", format!("http://127.0.0.1:{port}/moved")) };

        let here = disk.path().join("Tapline.app");
        app(&here, "0.1.0");
        let version = || std::fs::read_to_string(here.join("Contents/MacOS/tapline")).unwrap().lines().last().unwrap()[2..].to_owned();
        let release = check().await.unwrap().expect("a newer version");
        let new = release.since(VERSION);
        assert_eq!((release.version.as_str(), new.len(), new[0].lines()), ("99.1.0", 1, &["Faster".to_owned()][..]));

        let bad: Release = serde_json::from_str(&list(&"0".repeat(64), "99.1.0")).unwrap();
        assert!(install(&bad, &here, &Progress::default()).await.unwrap_err().contains("damaged"));
        let other: Release = serde_json::from_str(&list(&sum, "99.2.0")).unwrap();
        assert!(install(&other, &here, &Progress::default()).await.unwrap_err().contains("does not contain"));
        assert_eq!(version(), "0.1.0");

        let progress = Progress::default();
        install(&release, &here, &progress).await.unwrap();
        assert_eq!((version().as_str(), progress.share()), ("99.1.0", Some(1.0)));
        assert_eq!(std::fs::read_dir(disk.path()).unwrap().count(), 1, "nothing is left behind");

        std::fs::write(site.path().join("latest.json"), list(&sum, VERSION)).unwrap();
        assert_eq!(check().await.unwrap(), None);
        assert!(net::get("http://example.com/x", 10, &Progress::default()).await.is_err(), "only https");
    }
}
