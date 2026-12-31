//! Takes everything Tapline made off this computer.

use crate::sources::{cmd, mac};
use std::path::{Path, PathBuf};

/// What Tapline keeps in its folder. Nothing else in there is touched.
const OURS: [&str; 19] = [
    "settings.json", "settings.invalid.json", "tapline-ca.pem", "tapline-ca.key", "pending.json", "phones.json", "api.json",
    "api.invalid.json", "mcp-token", "window.ron", "logs", "browsers", "platform-tools",
    // Left by something that was interrupted.
    "platform-tools.new", "settings.tmp", "api.tmp", "pending.tmp", "phones.tmp", "mcp-token.tmp",
];

/// Called after devices, browsers and the system proxy were put back. Returns what is still there.
pub async fn run(dir: &Path, app: Option<&Path>) -> Vec<PathBuf> {
    let cert = dir.join("tapline-ca.pem");
    if cfg!(target_os = "macos") {
        if mac::trusts_cert(&cert).await {
            let _ = mac::untrust_cert(&cert).await;
        }
        mac::forget_cert(&cert).await;
        end_own_adb(dir).await;
    }
    for _ in 0..10 {
        if clear(dir).is_empty() {
            break;
        }
        // A browser that was just closed may still be writing.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
    let mut left = clear(dir);
    if let Some(folder) = app.and_then(Path::parent) {
        crate::update::clean(folder);
    }
    // Asked before, because it cannot be found any more once a part of it is gone.
    let running = crate::update::running_app();
    if let Some(app) = app.filter(|a| a.file_name().is_some_and(|n| n == "Tapline.app")) {
        let _ = std::fs::remove_dir_all(app);
    }
    // Also when it has another name or runs from a place that is not ours to change.
    left.extend(running.filter(|a| a.exists()).map(|a| {
        // A read-only copy that macOS made. The real one is where the user put it.
        if a.to_string_lossy().contains("/AppTranslocation/") { PathBuf::from("Tapline.app") } else { a }
    }));
    left
}

/// Ends the adb server if it runs from the copy that is about to be deleted. Another one,
/// such as that of Android Studio, is left alone.
async fn end_own_adb(dir: &Path) {
    let ours = dir.join("platform-tools").join("adb");
    let Ok(pid) = cmd::run(Path::new("/usr/sbin/lsof"), &["-t", "-nP", "-iTCP:5037", "-sTCP:LISTEN"]).await else { return };
    let Ok(program) = cmd::run(Path::new("/bin/ps"), &["-ww", "-o", "comm=", "-p", pid.trim()]).await else { return };
    if Path::new(program.trim()) == ours {
        let _ = cmd::run(&ours, &["kill-server"]).await;
    }
}

/// Deletes what is ours and returns what could not be deleted.
pub fn clear(dir: &Path) -> Vec<PathBuf> {
    for name in OURS {
        let path = dir.join(name);
        let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
    }
    // Only goes away when it is empty.
    let _ = std::fs::remove_dir(dir);
    OURS.iter().map(|name| dir.join(name)).filter(|p| p.exists()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_its_own_files_only() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("data");
        std::fs::create_dir_all(dir.join("browsers/chrome")).unwrap();
        std::fs::write(dir.join("settings.json"), "{}").unwrap();
        std::fs::write(dir.join("notes.txt"), "mine").unwrap();
        assert!(clear(&dir).is_empty());
        assert_eq!(std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect::<Vec<_>>(), ["notes.txt"]);
        std::fs::remove_file(dir.join("notes.txt")).unwrap();
        assert!(clear(&dir).is_empty());
        assert!(!dir.exists());
    }
}
