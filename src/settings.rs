//! User settings, stored as readable JSON.

use crate::proxy::{Options, Throttle};
use crate::rules::Rule;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language: crate::i18n::Lang,
    pub theme: ThemeChoice,
    pub animations: bool,
    pub check_updates: bool,
    /// The version that ran last, to tell what is new after an update.
    pub last_version: String,
    pub port: u16,
    pub allow_lan: bool,
    pub excluded_hosts: Vec<String>,
    /// Turned off in the sidebar: captured but not shown.
    pub hosts_off: std::collections::BTreeSet<String>,
    pub max_body_mb: u32,
    pub memory_mb: u32,
    pub max_requests: u32,
    pub accept_invalid_certs: bool,
    pub auto_bypass: bool,
    pub adb_path: String,
    pub rules: Vec<Rule>,
    pub no_cache: bool,
    /// Serial numbers of devices to inspect as soon as they are connected.
    pub auto_devices: Vec<String>,
    /// Debug apps trust the certificate while they run, without installing it.
    pub trust_debug_apps: bool,
    /// Show requests over time below the list.
    pub activity: bool,
    /// The only apps inspected on a device, by serial number.
    #[serde(deserialize_with = "one_or_more")]
    pub only_apps: std::collections::HashMap<String, Vec<String>>,
    pub mcp: McpSettings,
    /// Not saved: a forgotten "Offline" would look like a broken app after a restart.
    #[serde(skip)]
    pub throttle: Throttle,
    /// Not saved either, for the same reason.
    #[serde(skip)]
    pub playback: Option<std::sync::Arc<crate::playback::Playback>>,
    /// Checks that responses of apps have to pass.
    pub checks: Vec<crate::watch::Watch>,
}

/// Access for AI assistants. Off until the user turns it on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpSettings {
    pub on: bool,
    pub port: u16,
    /// Hide tokens and passwords from the assistant.
    pub redact: bool,
    /// Let the assistant send requests, add and remove rules.
    pub allow_changes: bool,
}

impl Default for McpSettings {
    fn default() -> Self {
        Self { on: false, port: 9096, redact: true, allow_changes: false }
    }
}

/// Older versions knew a single app for each device.
fn one_or_more<'de, D: serde::Deserializer<'de>>(d: D) -> Result<std::collections::HashMap<String, Vec<String>>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Apps {
        One(String),
        More(Vec<String>),
    }
    let map = std::collections::HashMap::<String, Apps>::deserialize(d)?;
    Ok(map.into_iter().map(|(k, v)| (k, match v { Apps::One(a) => vec![a], Apps::More(a) => a })).collect())
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Default::default(),
            theme: ThemeChoice::System,
            animations: true,
            check_updates: true,
            last_version: String::new(),
            port: 9090,
            allow_lan: false,
            excluded_hosts: vec![],
            hosts_off: Default::default(),
            max_body_mb: 8,
            memory_mb: 256,
            max_requests: 5000,
            accept_invalid_certs: false,
            auto_bypass: true,
            adb_path: String::new(),
            rules: vec![],
            no_cache: false,
            auto_devices: vec![],
            trust_debug_apps: true,
            activity: true,
            only_apps: Default::default(),
            mcp: McpSettings::default(),
            throttle: Throttle::None,
            playback: None,
            checks: vec![],
        }
    }
}

impl Settings {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("settings.json");
        let Ok(text) = std::fs::read_to_string(&path) else { return Self::default() };
        serde_json::from_str(&text).unwrap_or_else(|e| {
            log::warn!("settings.json is invalid ({e}); keeping a copy and using defaults");
            let _ = std::fs::rename(&path, dir.join("settings.invalid.json"));
            Self::default()
        })
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        write_atomic(&dir.join("settings.json"), &serde_json::to_vec_pretty(self)?)
    }

    pub fn proxy_options(&self) -> Options {
        Options {
            excluded_hosts: self.excluded_hosts.clone(),
            max_body: self.max_body_mb as usize * 1024 * 1024,
            accept_invalid_certs: self.accept_invalid_certs,
            auto_bypass: self.auto_bypass,
            throttle: self.throttle,
            playback: self.playback.clone(),
            rules: self.rules.clone(),
            no_cache: self.no_cache,
        }
    }
}

/// Never leaves a half-written file behind.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(tmp, path)
}

pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("TAPLINE_HOME") {
        return dir.into();
    }
    directories::ProjectDirs::from("dev", "tapline", "Tapline")
        .map(|d| d.data_dir().to_owned())
        .unwrap_or_else(|| PathBuf::from(".tapline"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_partial_and_broken_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("settings.json"), r#"{"port": 7000, "only_apps": {"A": "vn.one", "B": ["vn.two", "vn.three"]}}"#).unwrap();
        let s = Settings::load(dir.path());
        assert_eq!((s.only_apps["A"].len(), s.only_apps["B"].len()), (1, 2), "the older form is still read");
        assert_eq!((s.port, s.max_requests), (7000, 5000));
        s.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), s);
        std::fs::write(dir.path().join("settings.json"), "{oops").unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
        assert!(dir.path().join("settings.invalid.json").exists());
    }
}
