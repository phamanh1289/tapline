//! Takes everything Tapline made off this computer.

use std::path::Path;

/// What Tapline keeps in its folder. Nothing else in there is touched.
const OURS: [&str; 13] = [
    "settings.json", "settings.invalid.json", "tapline-ca.pem", "tapline-ca.key", "pending.json", "phones.json", "api.json",
    "api.invalid.json", "mcp-token", "window.ron", "logs", "browsers", "platform-tools",
];

/// Called last, after devices and the system proxy were put back.
pub async fn run(dir: &Path, app: Option<&Path>) {
    let cert = dir.join("tapline-ca.pem");
    if cfg!(target_os = "macos") && crate::sources::mac::trusts_cert(&cert).await {
        let _ = crate::sources::mac::untrust_cert(&cert).await;
    }
    clear(dir);
    if let Some(app) = app.filter(|a| a.file_name().is_some_and(|n| n == "Tapline.app")) {
        let _ = std::fs::remove_dir_all(app);
    }
}

fn clear(dir: &Path) {
    for name in OURS {
        let path = dir.join(name);
        let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
    }
    // Only goes away when it is empty.
    let _ = std::fs::remove_dir(dir);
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
        clear(&dir);
        assert_eq!(std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect::<Vec<_>>(), ["notes.txt"]);
        std::fs::remove_file(dir.join("notes.txt")).unwrap();
        clear(&dir);
        assert!(!dir.exists());
    }
}
