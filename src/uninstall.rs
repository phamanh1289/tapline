//! Takes everything Tapline made off this computer.

use crate::sources::mac;
use std::path::Path;

/// What Tapline keeps in its folder. Nothing else in there is touched.
const OURS: [&str; 19] = [
    "settings.json", "settings.invalid.json", "tapline-ca.pem", "tapline-ca.key", "pending.json", "phones.json", "api.json",
    "api.invalid.json", "mcp-token", "window.ron", "logs", "browsers", "platform-tools",
    // Left by something that was interrupted.
    "platform-tools.new", "settings.tmp", "api.tmp", "pending.tmp", "phones.tmp", "mcp-token.tmp",
];

/// Called last, after devices and the system proxy were put back.
pub async fn run(dir: &Path, app: Option<&Path>) {
    let cert = dir.join("tapline-ca.pem");
    if cfg!(target_os = "macos") {
        if mac::trusts_cert(&cert).await {
            let _ = mac::untrust_cert(&cert).await;
        }
        mac::forget_cert(&cert).await;
    }
    // Only the copy of adb that is about to be deleted. Android Studio uses its own.
    let adb = dir.join("platform-tools").join(if cfg!(windows) { "adb.exe" } else { "adb" });
    if adb.is_file() {
        let _ = crate::sources::cmd::run(&adb, &["kill-server"]).await;
    }
    for _ in 0..10 {
        if clear(dir) {
            break;
        }
        // A browser that was just closed may still be writing.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
    if let Some(folder) = app.and_then(Path::parent) {
        crate::update::clean(folder);
    }
    if let Some(app) = app.filter(|a| a.file_name().is_some_and(|n| n == "Tapline.app")) {
        let _ = std::fs::remove_dir_all(app);
    }
}

/// Whether all of it is gone.
fn clear(dir: &Path) -> bool {
    for name in OURS {
        let path = dir.join(name);
        let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
    }
    // Only goes away when it is empty.
    let _ = std::fs::remove_dir(dir);
    OURS.iter().all(|name| !dir.join(name).exists())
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
        assert!(clear(&dir));
        assert_eq!(std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect::<Vec<_>>(), ["notes.txt"]);
        std::fs::remove_file(dir.join("notes.txt")).unwrap();
        assert!(clear(&dir));
        assert!(!dir.exists());
    }
}
