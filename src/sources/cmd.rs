//! Running external tools and finding them when launched from Finder, where PATH is minimal.

use crate::i18n::{tl, tr};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;

pub async fn run<S: AsRef<OsStr>>(program: &Path, args: &[S]) -> Result<String, String> {
    run_for(program, args, Duration::from_secs(20)).await
}

pub async fn run_for<S: AsRef<OsStr>>(program: &Path, args: &[S], limit: Duration) -> Result<String, String> {
    let name = program.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = tokio::time::timeout(limit, cmd.output())
        .await
        .map_err(|_| tr!("{} did not answer within {} s", name, limit.as_secs()))?
        .map_err(|e| tr!("Could not run {}: {}", name, e))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let msg = if stderr.trim().is_empty() { stdout.trim() } else { stderr.trim() };
    Err(if msg.is_empty() { tr!("{} failed ({})", name, out.status) } else { msg.to_owned() })
}

/// Which program holds which local connection, asked from `lsof`. One lookup serves every
/// connection that arrived before it started, so a page that opens dozens costs one or two.
#[derive(Default)]
pub struct Processes(tokio::sync::Mutex<Option<(std::time::Instant, HashMap<u16, String>)>>);

impl Processes {
    pub async fn owner(&self, port: u16, our_port: u16) -> Option<String> {
        let asked = std::time::Instant::now();
        let mut last = self.0.lock().await;
        if last.as_ref().is_none_or(|(at, _)| *at < asked) {
            let lsof = ["/usr/sbin/lsof", "/usr/bin/lsof"].map(Path::new).into_iter().find(|p| p.is_file())?;
            let address = format!("-iTCP@127.0.0.1:{our_port}");
            let started = std::time::Instant::now();
            let args = ["-nP", "-a", &address, "-sTCP:ESTABLISHED", "+c", "0", "-F", "pcn"];
            let out = run_for(lsof, &args, Duration::from_secs(3)).await.unwrap_or_default();
            *last = Some((started, parse_lsof(&out, our_port)));
        }
        last.as_ref()?.1.get(&port).cloned()
    }
}

/// Reads `c<name>` followed by `n<from>-><to>` lines. Spaces may be printed as `\x20`.
fn parse_lsof(out: &str, our_port: u16) -> HashMap<u16, String> {
    let mut name = String::new();
    let mut found = HashMap::new();
    for line in out.lines() {
        if let Some(c) = line.strip_prefix('c') {
            name = c.replace("\\x20", " ");
        } else if let Some((from, to)) = line.strip_prefix('n').and_then(|n| n.split_once("->"))
            && to.rsplit(':').next().and_then(|p| p.parse().ok()) == Some(our_port)
            && let Some(port) = from.rsplit(':').next().and_then(|p| p.parse().ok())
        {
            found.insert(port, name.clone());
        }
    }
    found
}

/// Like [`run`], for commands that print binary data.
pub async fn run_bytes<S: AsRef<OsStr>>(program: &Path, args: &[S]) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(20), cmd.output()).await.map_err(|_| tl("No answer within 20 s").to_owned())?;
    let out = out.map_err(|e| e.to_string())?;
    if out.status.success() { Ok(out.stdout) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()) }
}

pub fn home() -> PathBuf {
    directories::BaseDirs::new().map(|d| d.home_dir().to_owned()).unwrap_or_default()
}

/// `ours` is the folder where Tapline keeps the adb it downloaded, used when there is no other.
pub fn find_adb(custom: &str, ours: &Path) -> Option<PathBuf> {
    let exe = if cfg!(windows) { "adb.exe" } else { "adb" };
    let mut places: Vec<PathBuf> = vec![];
    if !custom.trim().is_empty() {
        places.push(custom.trim().into());
        places.push(Path::new(custom.trim()).join(exe));
    }
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(sdk) = std::env::var_os(var) {
            places.push(Path::new(&sdk).join("platform-tools").join(exe));
        }
    }
    for sdk in ["Library/Android/sdk", "Android/Sdk", "AppData/Local/Android/Sdk"] {
        places.push(home().join(sdk).join("platform-tools").join(exe));
    }
    if let Some(path) = std::env::var_os("PATH") {
        places.extend(std::env::split_paths(&path).map(|p| p.join(exe)));
    }
    places.extend(["/opt/homebrew/bin/adb", "/usr/local/bin/adb"].map(PathBuf::from));
    places.push(ours.join("platform-tools").join(exe));
    places.into_iter().find(|p| p.is_file())
}

/// Gets the platform tools from Google and returns the version of adb in them.
pub async fn download_adb(dir: &Path, progress: &crate::net::Progress) -> Result<String, String> {
    let system = if cfg!(target_os = "macos") { "darwin" } else if cfg!(windows) { "windows" } else { "linux" };
    let from = std::env::var("TAPLINE_ADB_URL").unwrap_or_else(|_| format!("https://dl.google.com/android/repository/platform-tools-latest-{system}.zip"));
    let zip = crate::net::get(&from, 200 * 1024 * 1024, progress).await?;
    let io = |e: std::io::Error| e.to_string();
    // Unpacked next to its final place, so that a half-finished copy is never used.
    let work = dir.join("platform-tools.new");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(io)?;
    let archive = work.join("tools.zip");
    std::fs::write(&archive, zip).map_err(io)?;
    let exe = if cfg!(windows) { "adb.exe" } else { "adb" };
    let ready = async {
        crate::net::unzip(&archive, &work).await?;
        let adb = work.join("platform-tools").join(exe);
        if cfg!(target_os = "macos") {
            // Google's own signature, by the id of its team at Apple.
            let google = "-R=anchor apple generic and certificate leaf[subject.OU] = \"EQHXZ8M8AV\"";
            run(Path::new("/usr/bin/codesign"), &["--verify", "--strict", google, &adb.to_string_lossy()]).await.map_err(|_| tl("The download is not signed by Google").to_owned())?;
        }
        let out = run(&adb, &["version"]).await?;
        let version = out.lines().find_map(|l| l.strip_prefix("Version ")).unwrap_or("").split('-').next().unwrap_or("").to_owned();
        let to = dir.join("platform-tools");
        let _ = std::fs::remove_dir_all(&to);
        std::fs::rename(work.join("platform-tools"), &to).map_err(io)?;
        Ok(version)
    }
    .await;
    let _ = std::fs::remove_dir_all(&work);
    ready
}

/// Chromium-based browsers that accept a per-launch proxy and certificate.
pub fn find_browsers() -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = vec![];
    let mut add = |name: &str, path: PathBuf| {
        if path.is_file() && !found.iter().any(|(n, _)| n == name) {
            found.push((name.to_owned(), path));
        }
    };
    if cfg!(target_os = "macos") {
        for name in ["Google Chrome", "Microsoft Edge", "Brave Browser", "Chromium", "Vivaldi"] {
            for root in [PathBuf::from("/Applications"), home().join("Applications")] {
                add(name, root.join(format!("{name}.app/Contents/MacOS/{name}")));
            }
        }
    } else if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
            let Some(root) = std::env::var_os(var).map(PathBuf::from) else { continue };
            add("Google Chrome", root.join(r"Google\Chrome\Application\chrome.exe"));
            add("Microsoft Edge", root.join(r"Microsoft\Edge\Application\msedge.exe"));
        }
    } else if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for (name, exe) in [
                ("Google Chrome", "google-chrome"),
                ("Chromium", "chromium"),
                ("Chromium", "chromium-browser"),
                ("Microsoft Edge", "microsoft-edge"),
                ("Brave Browser", "brave-browser"),
            ] {
                add(name, dir.join(exe));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_its_own_adb_only_when_there_is_no_other() {
        let (ours, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir(ours.path().join("platform-tools")).unwrap();
        for at in [ours.path().join("platform-tools/adb"), other.path().join("adb")] {
            std::fs::write(at, "").unwrap();
        }
        assert_eq!(find_adb(&other.path().to_string_lossy(), ours.path()), Some(other.path().join("adb")));
    }

    #[test]
    fn reads_programs_from_lsof() {
        let out = "p501\ncGoogle\\x20Chrome\\x20H\nf23\nn127.0.0.1:52344->127.0.0.1:9090\nf24\nn127.0.0.1:52345->127.0.0.1:9090\np77\nctapline\nf9\nn127.0.0.1:9090->127.0.0.1:52344\n";
        let m = parse_lsof(out, 9090);
        assert_eq!(m.len(), 2);
        assert_eq!(m[&52345], "Google Chrome H");
    }
}
