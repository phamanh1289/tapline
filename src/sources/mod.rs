//! Finds devices and browsers, routes their traffic through Tapline and puts every
//! setting back afterwards, also after a crash.

pub mod android;
pub mod cmd;
pub mod mac;
pub mod wireless;

use crate::i18n::{tl, tr};
use crate::model::{Event, Notice, Source, SourceKind};
use crate::proxy::{Engine, Listener, OwnBrowser};
use crate::settings::write_atomic;
use android::CertResult;
use mac::{SavedProxy, Simulator};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How often phones that were paired are looked for.
const RECONNECT: Duration = Duration::from_secs(5);
const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Link {
    #[default]
    Off,
    Working(&'static str),
    On,
    /// Capture is on but the cable is out; it resumes when the device returns.
    Waiting,
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CertState {
    #[default]
    Unknown,
    Installing,
    System,
    NeedsUser,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub serial: String,
    pub name: String,
    pub android: String,
    pub is_emulator: bool,
    /// adb's word: "device", "unauthorized", "offline".
    pub status: String,
    pub link: Link,
    pub cert: CertState,
}

impl Device {
    pub fn source_key(&self) -> String {
        format!("android:{}", self.serial)
    }
}

/// How far pairing a phone over Wi-Fi has come.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Pairing {
    #[default]
    Idle,
    /// Text of the QR code to scan.
    Waiting(String),
    Pairing,
    /// Paired; waiting for adb to connect.
    Connecting,
    /// Name of the phone.
    Done(String),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Browser {
    pub name: String,
    pub path: PathBuf,
    pub link: Link,
    /// On in the window the user already had, instead of one that Tapline opened.
    pub own: bool,
    /// Open right now. Unknown where that cannot be told.
    pub running: Option<bool>,
}

impl Browser {
    pub fn source_key(&self) -> String {
        format!("browser:{}", self.name)
    }
}

#[derive(Clone, Debug, Default)]
pub struct View {
    pub adb: Option<PathBuf>,
    pub adb_error: Option<String>,
    /// Tapline is getting adb from Google.
    pub adb_download: Option<Arc<crate::net::Progress>>,
    pub devices: Vec<Device>,
    pub browsers: Vec<Browser>,
    /// `None` when Xcode's simulator tools are not installed.
    pub simulators: Option<Vec<Simulator>>,
    /// The apps chosen on each device, by serial number. Devices without any show every app.
    pub only_apps: HashMap<String, Vec<String>>,
    /// Installed apps, once the list was opened.
    pub apps: HashMap<String, Arc<android::Apps>>,
    /// Test conditions of a device, once they were opened.
    pub conditions: HashMap<String, android::Conditions>,
    /// Devices with conditions that will be put back.
    pub conditions_changed: std::collections::HashSet<String>,
    /// When the recording of a screen started.
    pub recording: HashMap<String, std::time::Instant>,
    /// Model, version and app, for reports.
    pub facts: HashMap<String, Vec<(String, String)>>,
    /// Debug apps on each device that trust Tapline for as long as they run.
    pub trusting: HashMap<String, Vec<String>>,
    pub pairing: Pairing,
    /// Phones paired over Wi-Fi, which are connected again when they are on the network.
    pub paired: Vec<wireless::Paired>,
    pub system_proxy: Link,
    pub shared_port: u16,
    pub lan: bool,
}

/// Changes that must be undone, written to disk before they are made.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Pending {
    /// Serial number to the proxy the device had before.
    android: HashMap<String, String>,
    /// Serial number to the settings it had before a test.
    conditions: HashMap<String, android::Conditions>,
    system_proxy: Vec<SavedProxy>,
}

struct State {
    view: View,
    adb_setting: String,
    pending: Pending,
    /// Left over from a previous run that did not exit cleanly.
    stale: HashMap<String, String>,
    stale_conditions: HashMap<String, android::Conditions>,
    listeners: HashMap<String, Listener>,
    /// Dropping one stops the relay on that device.
    relays: HashMap<String, tokio::task::JoinHandle<()>>,
    /// Reads crashes from the log of each device that is on.
    crash_watch: HashMap<String, tokio::task::JoinHandle<()>>,
    /// Makes debug apps trust the certificate as they start.
    trust_watch: HashMap<String, tokio::task::JoinHandle<()>>,
    trust: bool,
    pairing: Option<tokio::task::JoinHandle<()>>,
    recorders: HashMap<String, tokio::sync::oneshot::Sender<()>>,
    browser_pids: HashMap<String, u32>,
    auto: Vec<String>,
}

struct Inner {
    engine: Engine,
    dir: PathBuf,
    state: Mutex<State>,
    closing: AtomicBool,
    /// Test settings change one after the other, so that none is mistaken for an original value.
    conditions: tokio::sync::Mutex<()>,
    /// Held while everything is put back, so that a second caller waits for it.
    ending: tokio::sync::Mutex<()>,
    changed: Box<dyn Fn() + Send + Sync>,
}

#[derive(Clone)]
pub struct Hub(Arc<Inner>);

impl Hub {
    pub fn new(engine: Engine, dir: PathBuf, adb_setting: String, changed: impl Fn() + Send + Sync + 'static) -> Self {
        let stale: Pending = std::fs::read(dir.join("pending.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let paired = std::fs::read(dir.join("phones.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let browsers = cmd::find_browsers()
            .into_iter()
            .map(|(name, path)| Browser { name, path, link: Link::Off, own: false, running: None })
            .collect();
        let hub = Self(Arc::new(Inner {
            engine,
            state: Mutex::new(State {
                view: View { adb: cmd::find_adb(&adb_setting, &dir), browsers, paired, ..Default::default() },
                adb_setting,
                pending: Pending { android: stale.android.clone(), conditions: stale.conditions.clone(), system_proxy: vec![] },
                stale: stale.android,
                stale_conditions: stale.conditions,
                listeners: HashMap::new(),
                relays: HashMap::new(),
                crash_watch: HashMap::new(),
                trust_watch: HashMap::new(),
                trust: true,
                pairing: None,
                recorders: HashMap::new(),
                browser_pids: HashMap::new(),
                auto: vec![],
            }),
            dir,
            closing: AtomicBool::new(false),
            conditions: Default::default(),
            ending: Default::default(),
            changed: Box::new(changed),
        }));
        let h = hub.clone();
        hub.spawn(async move {
            if !stale.system_proxy.is_empty() {
                match mac::restore_proxies(&stale.system_proxy).await {
                    Ok(()) => h.info(tl("Restored the system proxy left over from the last session")),
                    Err(e) => h.error(tr!("Could not restore the system proxy: {}", e)),
                }
                h.0.save_pending();
            }
            h.watch().await;
        });
        let h = hub.clone();
        hub.spawn(async move { h.follow_reinstalls().await });
        let h = hub.clone();
        hub.spawn(async move {
            while !h.0.closing.load(Ordering::Relaxed) {
                let any = { let s = h.0.state.lock(); !s.view.paired.is_empty() && !matches!(s.view.pairing, Pairing::Pairing | Pairing::Connecting) };
                if let (true, Ok(adb)) = (any, h.adb()) {
                    h.find_phones(&adb).await;
                }
                tokio::time::sleep(RECONNECT).await;
            }
        });
        hub
    }

    pub fn view(&self) -> View {
        self.0.state.lock().view.clone()
    }

    fn spawn(&self, f: impl Future<Output = ()> + Send + 'static) {
        self.0.engine.runtime().spawn(f);
    }
    fn info(&self, text: impl Into<String>) {
        self.0.engine.emit(Event::Notice(Notice { error: false, text: text.into() }));
    }
    fn error(&self, text: impl Into<String>) {
        self.0.engine.emit(Event::Notice(Notice { error: true, text: text.into() }));
    }

    fn edit(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.0.state.lock());
        (self.0.changed)();
    }
    fn edit_device(&self, serial: &str, f: impl FnOnce(&mut Device)) {
        self.edit(|s| {
            if let Some(d) = s.view.devices.iter_mut().find(|d| d.serial == serial) {
                f(d);
            }
        });
    }
    fn adb(&self) -> Result<PathBuf, String> {
        self.0.state.lock().view.adb.clone().ok_or_else(|| tl("adb was not found. Set its path in Settings").to_owned())
    }

    /// Opens the port used by the system proxy, terminals and devices on the network.
    pub fn open_shared_port(&self, port: u16, lan: bool) {
        let hub = self.clone();
        self.spawn(async move {
            hub.0.state.lock().listeners.remove("shared");
            // The old socket is released by the aborted task on its next poll.
            tokio::time::sleep(Duration::from_millis(50)).await;
            let ip = if lan { IpAddr::V4(Ipv4Addr::UNSPECIFIED) } else { LOCAL };
            let source = Source::new("shared", tl("This computer"), SourceKind::Shared);
            let mut result = hub.0.engine.listen(source.clone(), ip, port).await;
            if result.is_err() {
                result = hub.0.engine.listen(source, ip, 0).await;
                if let Ok(l) = &result {
                    hub.error(tr!("Port {} is in use, so Tapline listens on {} instead", port, l.port));
                }
            }
            match result {
                Ok(l) => hub.edit(|s| {
                    hub.0.engine.set_lan_proxy(lan.then_some(l.port));
                    (s.view.shared_port, s.view.lan) = (l.port, lan);
                    s.listeners.insert("shared".into(), l);
                }),
                Err(e) => hub.error(tr!("Could not open a proxy port: {}", e)),
            }
        });
    }

    /// Devices to inspect as soon as they are connected.
    pub fn set_auto(&self, serials: Vec<String>) {
        self.0.state.lock().auto = serials;
    }

    // -- Chosen apps only -----------------------------------------------------------------

    /// Restores the choices of the last session, before any device is turned on.
    pub fn restore_only_apps(&self, apps: HashMap<String, Vec<String>>) {
        self.0.state.lock().view.only_apps = apps;
    }

    /// Inspects some apps of a device, or all of them when the list is empty.
    pub fn set_only_apps(&self, serial: &str, packages: Vec<String>) {
        let (hub, serial) = (self.clone(), serial.to_owned());
        self.edit(|s| {
            if packages.is_empty() {
                s.view.only_apps.remove(&serial);
            } else {
                s.view.only_apps.insert(serial.clone(), packages);
            }
        });
        self.spawn(async move {
            let key = format!("android:{serial}");
            let (port, packages, relay) = {
                let s = hub.0.state.lock();
                let relay = s.relays.get(&serial).is_some_and(|r| !r.is_finished());
                (s.listeners.get(&key).map(|l| l.port), s.view.only_apps.get(&serial).cloned(), relay)
            };
            let (Some(port), Ok(adb)) = (port, hub.adb()) else { return };
            // With the relay running already, connections need not be interrupted.
            if let (true, Some(packages)) = (relay, &packages)
                && let Ok(apps) = android::find_apps(&adb, &serial, packages).await
            {
                // Another click may have come in between.
                if hub.0.state.lock().view.only_apps.get(&serial) == Some(packages) {
                    hub.not_installed(packages, &apps);
                    hub.0.engine.set_only_apps(&key, Some(apps));
                }
                return;
            }
            hub.route(&adb, &serial, port).await;
        });
    }

    fn not_installed(&self, wanted: &[String], found: &HashMap<u32, Arc<str>>) {
        for p in wanted.iter().filter(|p| !found.values().any(|f| f.as_ref() == p.as_str())) {
            self.error(tr!("{} is not installed on this device yet", p));
        }
    }

    pub fn load_apps(&self, serial: &str) {
        let (hub, serial) = (self.clone(), serial.to_owned());
        self.spawn(async move {
            let Ok(adb) = hub.adb() else { return };
            match android::apps(&adb, &serial).await {
                Ok(a) => hub.edit(|s| drop(s.view.apps.insert(serial, Arc::new(a)))),
                Err(e) => hub.error(tr!("Could not list the apps: {}", e)),
            }
        });
    }

    /// Connects the port on the device to ours: directly, or through the relay when only some
    /// apps are wanted. If the relay cannot run, every app is shown rather than none.
    async fn route(&self, adb: &Path, serial: &str, port: u16) {
        let key = format!("android:{serial}");
        let (packages, old) = {
            let mut s = self.0.state.lock();
            (s.view.only_apps.get(serial).cloned(), s.relays.remove(serial))
        };
        let had_relay = old.is_some();
        if let Some(old) = old {
            old.abort();
            let _ = old.await;
        }
        let Some(packages) = packages else {
            self.0.engine.set_only_apps(&key, None);
            if had_relay {
                self.reverse_directly(adb, serial, port).await;
            }
            self.guard(adb, serial, false).await;
            return;
        };
        let result = async {
            let apps = android::find_apps(adb, serial, &packages).await?;
            let child = android::start_relay(adb, serial, port).await?;
            Ok::<_, String>((apps, child))
        };
        match result.await {
            Ok((apps, mut child)) => {
                self.not_installed(&packages, &apps);
                self.0.engine.set_only_apps(&key, Some(apps));
                let (hub, name) = (self.clone(), serial.to_owned());
                let task = self.0.engine.runtime().spawn(async move {
                    // The relay runs until its input closes, and `wait` would close it.
                    let _input = child.stdin.take();
                    let _ = child.wait().await;
                    hub.relay_ended(name);
                });
                self.0.state.lock().relays.insert(serial.to_owned(), task);
                self.guard(adb, serial, true).await;
            }
            Err(e) => {
                self.0.engine.set_only_apps(&key, None);
                self.edit(|s| drop(s.view.only_apps.remove(serial)));
                self.reverse_directly(adb, serial, port).await;
                self.guard(adb, serial, false).await;
                self.error(tr!("Could not limit this device to the chosen apps, so all apps are shown: {}", e));
            }
        }
    }

    /// So the phone keeps its internet when this computer disappears.
    async fn guard(&self, adb: &Path, serial: &str, relay: bool) {
        let previous = self.0.state.lock().pending.android.get(serial).cloned().unwrap_or_default();
        if let Err(e) = android::guard(adb, serial, android::way_back(relay), &previous).await {
            log::warn!("no watcher on {serial}: {e}");
        }
    }

    async fn reverse_directly(&self, adb: &Path, serial: &str, port: u16) {
        // The relay needs a moment to let go of the port on the device.
        for _ in 0..10 {
            match android::reverse(adb, serial, port).await {
                Ok(()) => return,
                Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        }
        self.edit_device(serial, |d| d.link = Link::Error(tl("The connection was lost. Turn the device off and on again").into()));
    }

    /// Starts the relay again if it stopped while the device is still there. After unplugging,
    /// `resume` does that.
    fn relay_ended(&self, serial: String) {
        let hub = self.clone();
        self.spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let port = {
                let s = hub.0.state.lock();
                let on = s.view.devices.iter().any(|d| d.serial == serial && d.status == "device" && d.link == Link::On);
                let ended = s.relays.get(&serial).is_some_and(|r| r.is_finished());
                s.listeners.get(&format!("android:{serial}")).filter(|_| on && ended).map(|l| l.port)
            };
            if let (Some(port), Ok(adb), false) = (port, hub.adb(), hub.0.closing.load(Ordering::Relaxed)) {
                hub.route(&adb, &serial, port).await;
            }
        });
    }

    /// Installing an app anew gives it another id, so the id is looked up again when an
    /// unfamiliar app connects.
    async fn follow_reinstalls(&self) {
        loop {
            self.0.engine.unknown_app().await;
            let chosen: Vec<(String, Vec<String>)> = {
                let s = self.0.state.lock();
                s.relays.keys().filter_map(|k| Some((k.clone(), s.view.only_apps.get(k)?.clone()))).collect()
            };
            let Ok(adb) = self.adb() else { continue };
            for (serial, packages) in chosen {
                if let Ok(apps) = android::find_apps(&adb, &serial, &packages).await
                    && self.0.state.lock().view.only_apps.get(&serial) == Some(&packages)
                {
                    self.0.engine.set_only_apps(&format!("android:{serial}"), Some(apps));
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    // -- Phones over Wi-Fi ----------------------------------------------------------------

    /// Shows a new code and pairs the phone that scans it. The phone is inspected at once.
    pub fn start_pairing(&self) {
        let code = wireless::Code::new();
        self.edit(|s| s.view.pairing = Pairing::Waiting(code.text()));
        self.pair(move |hub, adb| async move {
            wireless::wait_for(&adb, &code, || hub.edit(|s| s.view.pairing = Pairing::Pairing)).await
        });
    }

    /// With the address and the six digits that the phone shows, where a QR code does not work.
    pub fn pair_with_code(&self, address: &str, code: &str) {
        let (address, code) = (address.trim().to_owned(), code.trim().to_owned());
        self.edit(|s| s.view.pairing = Pairing::Pairing);
        self.pair(move |_, adb| async move { wireless::pair(&adb, &address, &code).await });
    }

    pub fn stop_pairing(&self) {
        if let Some(t) = self.0.state.lock().pairing.take() {
            t.abort();
        }
        self.edit(|s| s.view.pairing = Pairing::Idle);
    }

    fn pair<F>(&self, work: impl FnOnce(Hub, PathBuf) -> F + Send + 'static)
    where
        F: Future<Output = Result<String, String>> + Send + 'static,
    {
        let hub = self.clone();
        let task = self.0.engine.runtime().spawn(async move {
            let result = async {
                let id = work(hub.clone(), hub.adb()?).await?;
                hub.edit(|s| s.view.pairing = Pairing::Connecting);
                hub.wait_for_phone(&id).await
            };
            let now = result.await.map_or_else(Pairing::Failed, Pairing::Done);
            hub.edit(|s| s.view.pairing = now);
        });
        if let Some(old) = self.0.state.lock().pairing.replace(task) {
            old.abort();
        }
    }

    async fn wait_for_phone(&self, id: &str) -> Result<String, String> {
        let adb = self.adb()?;
        let known: Vec<String> = self.0.state.lock().view.devices.iter().map(|d| d.serial.clone()).collect();
        for i in 0..40 {
            let device = self.0.state.lock().view.devices.iter().find(|d| {
                d.status == "device" && (wireless::is_phone(id, &d.serial) || (wireless::is_wireless(&d.serial) && !known.contains(&d.serial)))
            }).cloned();
            if let Some(d) = device {
                self.remember_phone(id, &d.name);
                if d.link == Link::Off {
                    self.start_android(&d.serial);
                }
                return Ok(d.name);
            }
            // adb connects by itself most of the time. This helps it along.
            if i % 6 == 5 && !id.is_empty() {
                let _ = wireless::connect(&adb, id).await;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        self.remember_phone(id, "");
        Err(tl("Paired, but the phone does not connect. Turn Wireless debugging off and on again on the phone").into())
    }

    fn remember_phone(&self, id: &str, name: &str) {
        if id.is_empty() {
            return;
        }
        self.edit(|s| {
            s.view.paired.retain(|p| p.id != id);
            s.view.paired.push(wireless::Paired { id: id.into(), name: name.into() });
        });
        self.save_phones();
    }

    pub fn forget_phone(&self, id: &str) {
        let serial = {
            let s = self.0.state.lock();
            s.view.devices.iter().find(|d| wireless::is_wireless(&d.serial) && wireless::is_phone(id, &d.serial)).map(|d| (d.serial.clone(), d.link == Link::On))
        };
        self.edit(|s| s.view.paired.retain(|p| p.id != id));
        self.save_phones();
        let hub = self.clone();
        self.spawn(async move {
            if let (Some((serial, on)), Ok(adb)) = (serial, hub.adb()) {
                if on {
                    let _ = hub.disable_android(&serial).await;
                    hub.edit_device(&serial, |d| d.link = Link::Off);
                }
                let _ = cmd::run(&adb, &["disconnect", &serial]).await;
            }
        });
    }

    fn save_phones(&self) {
        let data = serde_json::to_vec_pretty(&self.0.state.lock().view.paired).unwrap_or_default();
        if let Err(e) = write_atomic(&self.0.dir.join("phones.json"), &data) {
            log::warn!("could not write phones.json: {e}");
        }
    }

    /// Connects paired phones that are back on the network.
    async fn find_phones(&self, adb: &Path) {
        let missing: Vec<(String, Option<String>)> = {
            let s = self.0.state.lock();
            let with = |id: &str, status: &str| s.view.devices.iter().find(|d| d.status == status && wireless::is_phone(id, &d.serial)).map(|d| d.serial.clone());
            s.view.paired.iter().filter(|p| with(&p.id, "device").is_none()).map(|p| (p.id.clone(), with(&p.id, "offline"))).collect()
        };
        for (id, dead) in missing {
            // adb holds on to a connection that broke, and would not make a new one.
            if let Some(dead) = dead {
                let _ = cmd::run(adb, &["disconnect", &dead]).await;
            }
            let _ = wireless::connect(adb, &id).await;
        }
    }

    // -- HTTPS of debug apps --------------------------------------------------------------

    /// Whether debug apps are made to trust the certificate while they run.
    pub fn set_trust(&self, on: bool) {
        let devices: Vec<Device> = {
            let mut s = self.0.state.lock();
            if s.trust == on {
                return;
            }
            s.trust = on;
            s.view.devices.iter().filter(|d| d.link == Link::On).cloned().collect()
        };
        for d in devices {
            match self.adb() {
                Ok(adb) if on => self.watch_debug_apps(&adb, &d),
                _ => self.stop_trust(&d.serial),
            }
        }
    }

    fn stop_trust(&self, serial: &str) {
        self.edit(|s| {
            s.view.trusting.remove(serial);
            if let Some(w) = s.trust_watch.remove(serial) {
                w.abort();
            }
        });
    }

    fn watch_debug_apps(&self, adb: &Path, d: &Device) {
        if !self.0.state.lock().trust {
            return;
        }
        let (hub, adb, d) = (self.clone(), adb.to_owned(), d.clone());
        let serial = d.serial.clone();
        let task = self.0.engine.runtime().spawn(async move {
            loop {
                let _ = android::watch_debug_apps(&adb, &d.serial, |pid, name| {
                    let (hub, adb, d) = (hub.clone(), adb.clone(), d.clone());
                    hub.clone().spawn(async move { hub.trust_app(&adb, &d, pid, &name).await });
                })
                .await;
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
        if let Some(old) = self.0.state.lock().trust_watch.insert(serial, task) {
            old.abort();
        }
    }

    async fn trust_app(&self, adb: &Path, d: &Device, pid: u32, process: &str) {
        let package = process.split(':').next().unwrap_or("").to_owned();
        let wanted = |s: &State| {
            s.trust && s.trust_watch.contains_key(&d.serial) && s.view.only_apps.get(&d.serial).is_none_or(|o| o.contains(&package))
        };
        if !wanted(&self.0.state.lock()) {
            return;
        }
        let pem = self.0.engine.ca().pem_path().to_owned();
        match android::trust_in_app(adb, &d.serial, pid, &package, &pem).await {
            Ok(()) => {
                // What it refused before this moment works now.
                self.0.engine.reset_bypass_for(&d.source_key());
                self.edit(|s| {
                    if wanted(s) {
                        let list = s.view.trusting.entry(d.serial.clone()).or_default();
                        if !list.contains(&package) {
                            list.push(package.clone());
                        }
                    }
                });
            }
            Err(e) if e.is_empty() => {}
            Err(e) => self.error(tr!("{} needs the certificate on the phone after all: {}", package, e)),
        }
    }

    fn device_job<F>(&self, serial: &str, job: impl FnOnce(PathBuf, String) -> F)
    where
        F: Future<Output = Result<Option<Event>, String>> + Send + 'static,
    {
        match self.adb() {
            Ok(adb) => {
                let (hub, work) = (self.clone(), job(adb, serial.to_owned()));
                self.spawn(async move {
                    match work.await {
                        Ok(Some(e)) => hub.0.engine.emit(e),
                        Ok(None) => {}
                        Err(e) => hub.error(e),
                    }
                });
            }
            Err(e) => self.error(e),
        }
    }

    pub fn screenshot(&self, serial: &str) {
        self.device_job(serial, |adb, s| async move {
            android::screenshot(&adb, &s).await.map(|png| Some(Event::Screenshot(png.into())))
        });
    }

    pub fn restart_app(&self, serial: &str) {
        self.device_job(serial, |adb, s| async move {
            let package = android::restart_app(&adb, &s).await?;
            Ok(Some(Event::Notice(Notice { error: false, text: tr!("Restarted {}", package) })))
        });
    }

    pub fn open_link(&self, serial: &str, url: &str) {
        let url = url.to_owned();
        self.device_job(serial, |adb, s| async move { android::open_link(&adb, &s, &url).await.map(|()| None) });
    }

    /// A small picture of the screen for a step of the test session.
    pub fn step_picture(&self, serial: &str, step: u64) {
        self.device_job(serial, move |adb, s| async move {
            let png = android::screenshot(&adb, &s).await?;
            let jpeg = tokio::task::spawn_blocking(move || android::shrink(&png)).await.map_err(|e| e.to_string())??;
            Ok(Some(Event::StepPicture { step, jpeg: jpeg.into() }))
        });
    }

    pub fn load_facts(&self, serial: &str) {
        let hub = self.clone();
        self.device_job(serial, |adb, s| async move {
            let facts = android::facts(&adb, &s).await;
            hub.edit(|st| drop(st.view.facts.insert(s, facts)));
            Ok(None)
        });
    }

    pub fn load_conditions(&self, serial: &str) {
        let hub = self.clone();
        self.device_job(serial, |adb, s| async move {
            let now = android::conditions(&adb, &s).await?;
            hub.edit(|st| drop(st.view.conditions.insert(s, now)));
            Ok(None)
        });
    }

    /// Changes settings of a device for a test. What they were is written down first.
    pub fn set_conditions(&self, serial: &str, values: &[(&'static str, &'static str)]) {
        let (hub, values) = (self.clone(), values.to_vec());
        self.device_job(serial, |adb, s| async move {
            let _one = hub.0.conditions.lock().await;
            let before = android::conditions(&adb, &s).await?;
            {
                let mut st = hub.0.state.lock();
                let kept = st.pending.conditions.entry(s.clone()).or_default();
                for (k, _) in &values {
                    // A schedule for dark mode has no short name; "auto" is the nearest.
                    if let Some(v) = before.get(*k).cloned().or_else(|| (*k == "dark").then(|| "auto".to_owned())) {
                        kept.entry((*k).to_owned()).or_insert(v);
                    }
                }
                st.view.conditions_changed.insert(s.clone());
            }
            hub.0.save_pending();
            let mut result = Ok(());
            for (k, v) in values {
                result = result.and(android::set_condition(&adb, &s, k, v).await);
            }
            let now = android::conditions(&adb, &s).await?;
            // What the phone refused to change, or what is as before again, needs no putting back.
            hub.edit(|st| {
                if let Some(kept) = st.pending.conditions.get_mut(&s) {
                    kept.retain(|k, v| now.get(k) != Some(v));
                    if kept.is_empty() {
                        st.pending.conditions.remove(&s);
                        st.view.conditions_changed.remove(&s);
                    }
                }
                st.view.conditions.insert(s, now);
            });
            hub.0.save_pending();
            result.map(|()| None)
        });
    }

    pub fn reset_conditions(&self, serial: &str) {
        let hub = self.clone();
        self.device_job(serial, |adb, s| async move {
            hub.restore_conditions(&adb, &s).await?;
            let now = android::conditions(&adb, &s).await?;
            hub.edit(|st| drop(st.view.conditions.insert(s, now)));
            Ok(Some(Event::Notice(Notice { error: false, text: tl("The phone is back to its own settings").into() })))
        });
    }

    async fn restore_conditions(&self, adb: &Path, serial: &str) -> Result<(), String> {
        let _one = self.0.conditions.lock().await;
        let Some(old) = self.0.state.lock().pending.conditions.get(serial).cloned() else { return Ok(()) };
        let now = android::conditions(adb, serial).await.unwrap_or_default();
        for (k, v) in old.iter().filter(|(k, v)| now.get(*k) != Some(*v)) {
            android::set_condition(adb, serial, k, v).await?;
        }
        self.edit(|s| {
            s.pending.conditions.remove(serial);
            s.view.conditions_changed.remove(serial);
        });
        self.0.save_pending();
        Ok(())
    }

    pub fn end_in_background(&self, serial: &str) {
        self.device_job(serial, |adb, s| async move {
            let app = android::end_in_background(&adb, &s).await?;
            Ok(Some(Event::Notice(Notice { error: false, text: tr!("Android ended {} in the background and opened it again. The same screen and input should be there", app) })))
        });
    }

    pub fn clear_app(&self, serial: &str) {
        self.device_job(serial, |adb, s| async move {
            let app = android::clear_app(&adb, &s).await?;
            Ok(Some(Event::Notice(Notice { error: false, text: tr!("Cleared the data of {} and opened it again", app) })))
        });
    }

    /// Starts recording the screen, or stops and hands over the video.
    pub fn toggle_recording(&self, serial: &str) {
        if let Some(stop) = self.0.state.lock().recorders.remove(serial) {
            let _ = stop.send(());
            return;
        }
        let (stop, stopped) = tokio::sync::oneshot::channel();
        self.edit(|s| {
            s.recorders.insert(serial.to_owned(), stop);
            s.view.recording.insert(serial.to_owned(), std::time::Instant::now());
        });
        let hub = self.clone();
        self.device_job(serial, |adb, s| async move {
            let result = android::record(&adb, &s, stopped).await;
            hub.edit(|st| {
                st.recorders.remove(&s);
                st.view.recording.remove(&s);
            });
            result.map(|path| Some(Event::Recording(path)))
        });
    }

    /// Follows the log of a device for as long as it is on.
    fn watch_crashes(&self, adb: &Path, device: &Device) {
        let (hub, adb, d) = (self.clone(), adb.to_owned(), device.clone());
        let task = self.0.engine.runtime().spawn(async move {
            loop {
                let _ = android::watch_crashes(&adb, &d.serial, |c| hub.crashed(&d, c)).await;
                // Unplugged, or adb restarted.
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
        if let Some(old) = self.0.state.lock().crash_watch.insert(device.serial.clone(), task) {
            old.abort();
        }
    }

    fn crashed(&self, d: &Device, c: crate::crash::Found) {
        let only = self.0.state.lock().view.only_apps.get(&d.serial).cloned().unwrap_or_default();
        // "vn.app:push" is a second process of vn.app.
        if !only.is_empty() && !only.iter().any(|o| c.app.split(':').next() == Some(o)) {
            return;
        }
        self.0.engine.emit(Event::Crash(Box::new(crate::crash::Crash {
            at: time::OffsetDateTime::now_utc(),
            source: d.source_key().into(),
            device: d.name.as_str().into(),
            app: c.app,
            kind: c.kind,
            title: c.title,
            text: c.text,
        })));
        (self.0.changed)();
    }

    pub fn set_adb_path(&self, path: &str) {
        self.edit(|s| {
            s.adb_setting = path.to_owned();
            s.view.adb = cmd::find_adb(path, &self.0.dir);
            s.view.adb_error = None;
        });
    }

    /// Downloads Google's own copy of adb for people without Android Studio.
    pub fn fetch_adb(&self) {
        let progress = Arc::new(crate::net::Progress::default());
        self.edit(|s| s.view.adb_download = Some(progress.clone()));
        let hub = self.clone();
        self.0.engine.runtime().spawn(async move {
            let out = cmd::download_adb(&hub.0.dir, &progress).await;
            hub.edit(|s| {
                s.view.adb_download = None;
                s.view.adb = cmd::find_adb(&s.adb_setting, &hub.0.dir);
            });
            match out {
                Ok(version) => hub.info(tr!("adb {} is ready. Connect your phone", version)),
                Err(e) => hub.error(tr!("Could not get adb: {}", e)),
            }
        });
    }

    // -- Watching ---------------------------------------------------------------------

    async fn watch(&self) {
        let mut simctl = cfg!(target_os = "macos");
        loop {
            if self.0.closing.load(Ordering::Relaxed) {
                return;
            }
            let adb = self.0.state.lock().view.adb.clone();
            if let Some(adb) = adb {
                match android::list(&adb).await {
                    Ok(list) => self.sync_devices(&adb, list).await,
                    Err(e) if self.0.state.lock().view.adb_error.as_ref() == Some(&e) => {}
                    Err(e) => self.edit(|s| s.view.adb_error = Some(e)),
                }
            }
            if simctl {
                let sims = mac::simulators().await.ok();
                simctl = sims.is_some();
                if self.0.state.lock().view.simulators != sims {
                    self.edit(|s| s.view.simulators = sims);
                }
            }
            self.see_browsers().await;
            tokio::time::sleep(Duration::from_millis(2500)).await;
        }
    }

    /// Which browsers are open, so turning one on can use the window that is there.
    async fn see_browsers(&self) {
        if !can_follow() {
            return;
        }
        let names: Vec<String> = self.0.state.lock().view.browsers.iter().map(|b| b.name.clone()).collect();
        for name in names {
            let running = Some(is_running(&name).await);
            if self.0.state.lock().view.browsers.iter().any(|b| b.name == name && b.running != running) {
                self.edit(|s| s.view.browsers.iter_mut().filter(|b| b.name == name).for_each(|b| b.running = running));
            }
        }
    }

    async fn sync_devices(&self, adb: &Path, list: Vec<android::AdbDevice>) {
        let known = self.0.state.lock().view.devices.clone();
        let list = wireless::without_doubles(list, |s| known.iter().any(|k| k.serial == s && matches!(k.link, Link::On | Link::Waiting)));
        let mut next: Vec<Device> = vec![];
        let mut returned = vec![];
        for d in &list {
            let old = known.iter().find(|k| k.serial == d.serial);
            let mut dev = old.cloned().unwrap_or_else(|| Device { serial: d.serial.clone(), ..Default::default() });
            let online = d.status == "device";
            if online && (dev.android.is_empty() || dev.name.is_empty()) {
                (dev.name, dev.android) = android::describe(adb, d).await;
            }
            if dev.name.is_empty() {
                dev.name = if d.model.is_empty() { d.serial.clone() } else { d.model.clone() };
            }
            dev.is_emulator = d.is_emulator();
            if online && dev.link == Link::Waiting {
                returned.push(dev.clone());
            }
            // Over Wi-Fi a lost phone stays in the list for a while.
            if d.status == "offline" && dev.link == Link::On {
                dev.link = Link::Waiting;
            }
            dev.status = d.status.clone();
            next.push(dev);
        }
        // Keep devices that are being captured even while unplugged.
        for k in known.iter().filter(|k| !list.iter().any(|d| d.serial == k.serial)) {
            if matches!(k.link, Link::On | Link::Waiting) {
                next.push(Device { status: "disconnected".into(), link: Link::Waiting, ..k.clone() });
            }
        }
        {
            let mut guard = self.0.state.lock();
            let s = &mut *guard;
            // A click may have changed a link while adb was running; that wins.
            for d in &mut next {
                if let Some(cur) = s.view.devices.iter().find(|c| c.serial == d.serial)
                    && known.iter().any(|k| k.serial == d.serial && (&k.link, k.cert) != (&cur.link, cur.cert))
                {
                    (d.link, d.cert) = (cur.link.clone(), cur.cert);
                }
            }
            if s.view.devices != next || s.view.adb_error.is_some() {
                s.view.adb_error = None;
                s.view.devices = next;
                drop(guard);
                (self.0.changed)();
            }
        }
        for d in returned {
            self.resume(adb, &d).await;
        }
        let auto = self.0.state.lock().auto.clone();
        for d in list.iter().filter(|d| d.status == "device" && auto.contains(&d.serial)) {
            // Only on arrival, so turning a device off by hand is respected.
            let arrived = !known.iter().any(|k| k.serial == d.serial && k.status == "device");
            let off = self.0.state.lock().view.devices.iter().any(|v| v.serial == d.serial && v.link == Link::Off);
            if arrived && off {
                self.start_android(&d.serial);
            }
        }
        for d in list.iter().filter(|d| d.status == "device") {
            let previous = self.0.state.lock().stale.remove(&d.serial);
            if let Some(previous) = previous
                && android::disable(adb, &d.serial, &previous).await.is_ok()
            {
                self.0.forget_android(&d.serial);
                self.info(tl("Removed the proxy left on a device by the last session"));
            }
            let old = self.0.state.lock().stale_conditions.remove(&d.serial).is_some();
            if old && self.restore_conditions(adb, &d.serial).await.is_ok() {
                self.info(tl("Put back the settings a test left on a device"));
            }
        }
    }

    /// Reversed ports vanish when the cable is pulled or adbd restarts.
    async fn resume(&self, adb: &Path, d: &Device) {
        let port = self.0.state.lock().listeners.get(&d.source_key()).map(|l| l.port);
        let Some(port) = port else { return };
        self.stop_relay(&d.serial).await;
        let link = match android::enable(adb, &d.serial, port).await {
            Ok(_) => {
                self.route(adb, &d.serial, port).await;
                Link::On
            }
            Err(e) => Link::Error(e),
        };
        self.edit_device(&d.serial, |d| d.link = link);
    }

    async fn stop_relay(&self, serial: &str) {
        let relay = self.0.state.lock().relays.remove(serial);
        if let Some(r) = relay {
            r.abort();
            let _ = r.await;
        }
    }

    // -- Android ----------------------------------------------------------------------

    pub fn start_android(&self, serial: &str) {
        let (hub, serial) = (self.clone(), serial.to_owned());
        self.edit_device(&serial, |d| d.link = Link::Working(tl("Connecting")));
        self.spawn(async move {
            let link = match hub.enable_android(&serial).await {
                Ok(()) => Link::On,
                Err(e) => {
                    hub.0.state.lock().listeners.remove(&format!("android:{serial}"));
                    Link::Error(e)
                }
            };
            hub.edit_device(&serial, |d| d.link = link);
        });
    }

    async fn enable_android(&self, serial: &str) -> Result<(), String> {
        let adb = self.adb()?;
        let device = self.0.state.lock().view.devices.iter().find(|d| d.serial == serial).cloned();
        let device = device.ok_or(tl("The device is no longer connected"))?;
        self.0.engine.reset_bypass_for(&device.source_key());
        let source = Source::new(&device.source_key(), &device.name, SourceKind::Android).emulator(device.is_emulator);
        let listener = self.0.engine.listen(source, LOCAL, 0).await.map_err(|e| e.to_string())?;
        // Written first: if we crash in the next step, the device is still cleaned up later.
        self.0.state.lock().pending.android.entry(serial.to_owned()).or_default();
        self.0.save_pending();
        let previous = match android::enable(&adb, serial, listener.port).await {
            Ok(p) => p,
            Err(e) => {
                if android::disable(&adb, serial, "").await.is_ok() {
                    self.0.forget_android(serial);
                }
                return Err(e);
            }
        };
        self.0.state.lock().pending.android.insert(serial.to_owned(), previous);
        self.0.save_pending();
        let port = listener.port;
        self.0.state.lock().listeners.insert(device.source_key(), listener);
        self.route(&adb, serial, port).await;
        self.watch_crashes(&adb, &device);
        self.watch_debug_apps(&adb, &device);
        Ok(())
    }

    pub fn stop_android(&self, serial: &str) {
        let (hub, serial) = (self.clone(), serial.to_owned());
        self.edit_device(&serial, |d| d.link = Link::Working(tl("Disconnecting")));
        self.spawn(async move {
            let link = match hub.disable_android(&serial).await {
                Ok(()) => Link::Off,
                Err(e) => Link::Error(e),
            };
            hub.edit_device(&serial, |d| d.link = link);
        });
    }

    async fn disable_android(&self, serial: &str) -> Result<(), String> {
        let previous = self.0.state.lock().pending.android.get(serial).cloned().unwrap_or_default();
        self.stop_relay(serial).await;
        if let Some(w) = self.0.state.lock().crash_watch.remove(serial) {
            w.abort();
        }
        self.stop_trust(serial);
        let result = android::disable(&self.adb()?, serial, &previous).await;
        self.0.state.lock().listeners.remove(&format!("android:{serial}"));
        match result {
            Ok(()) => self.0.forget_android(serial),
            Err(_) => {
                // Retried automatically when the device is seen again.
                self.0.state.lock().stale.insert(serial.to_owned(), previous);
                return Err(tl("The device is unplugged. Its proxy is removed when you plug it in again").into());
            }
        }
        Ok(())
    }

    pub fn install_cert_android(&self, serial: &str) {
        let (hub, serial) = (self.clone(), serial.to_owned());
        self.edit_device(&serial, |d| d.cert = CertState::Installing);
        self.spawn(async move {
            let result = async {
                let ca = hub.0.engine.ca().clone();
                let name = ca.android_file_name().map_err(|e| e.to_string())?;
                let adb = hub.adb()?;
                let r = android::install_cert(&adb, &serial, ca.pem_path(), &name).await;
                // Switching adbd to root drops the reversed port.
                let port = hub.0.state.lock().listeners.get(&format!("android:{serial}")).map(|l| l.port);
                if let Some(port) = port {
                    if hub.0.state.lock().view.only_apps.contains_key(&serial) {
                        hub.route(&adb, &serial, port).await;
                    } else {
                        android::reverse(&adb, &serial, port).await?;
                    }
                }
                r
            }
            .await;
            let cert = match result {
                Ok(CertResult::System) => {
                    hub.0.engine.reset_bypass();
                    hub.info(tl("Certificate installed. Restart your app to pick it up"));
                    CertState::System
                }
                Ok(CertResult::NeedsUser) => CertState::NeedsUser,
                Err(e) => {
                    hub.error(tr!("Could not install the certificate: {}", e));
                    CertState::Unknown
                }
            };
            hub.edit_device(&serial, |d| d.cert = cert);
        });
    }

    pub fn check_cert_android(&self, serial: &str) {
        let (hub, serial) = (self.clone(), serial.to_owned());
        self.spawn(async move {
            let result = match hub.adb() {
                Ok(adb) => android::open_setup_page(&adb, &serial).await,
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                hub.error(tr!("Could not open the page on the device: {}", e));
            }
        });
    }

    // -- Browsers ---------------------------------------------------------------------

    pub fn open_browser(&self, name: &str, url: &str) {
        let (hub, name, url) = (self.clone(), name.to_owned(), url.trim().to_owned());
        self.edit_browser(&name, Link::Working(tl("Opening")));
        self.spawn(async move {
            if let Err(e) = hub.run_browser(&name, &url).await {
                hub.0.state.lock().listeners.remove(&format!("browser:{name}"));
                hub.edit_browser(&name, Link::Error(e));
            }
        });
    }

    fn edit_browser(&self, name: &str, link: Link) {
        self.edit(|s| {
            if let Some(b) = s.view.browsers.iter_mut().find(|b| b.name == name) {
                b.link = link;
            }
        });
    }

    async fn run_browser(&self, name: &str, url: &str) -> Result<(), String> {
        let found = self.0.state.lock().view.browsers.iter().find(|b| b.name == name).cloned();
        let browser = found.ok_or(tl("Browser not found"))?;
        let key = browser.source_key();
        let source = Source::new(&key, short_name(name), SourceKind::Browser);
        let listener = self.0.engine.listen(source, LOCAL, 0).await.map_err(|e| e.to_string())?;
        let profile = self.0.dir.join("browsers").join(name.replace(' ', "-").to_lowercase());
        std::fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
        let args = browser_args(listener.port, &profile, self.0.engine.ca().spki_sha256(), url);
        let mut child = tokio::process::Command::new(&browser.path)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| tr!("Could not start {}: {}", name, e))?;
        self.edit(|s| {
            s.listeners.insert(key.clone(), listener);
            if let Some(pid) = child.id() {
                s.browser_pids.insert(name.to_owned(), pid);
            }
        });
        self.edit_browser(name, Link::On);
        let _ = child.wait().await;
        self.edit(|s| {
            s.listeners.remove(&key);
            s.browser_pids.remove(name);
        });
        self.edit_browser(name, Link::Off);
        Ok(())
    }

    /// Inspects the browser as the user has it, with their logins and extensions. It reads the
    /// system proxy, so that is turned on; other programs are passed on without being shown.
    pub fn follow_browser(&self, name: &str, url: &str) {
        let (hub, name, url) = (self.clone(), name.to_owned(), url.trim().to_owned());
        self.edit_browser(&name, Link::Working(tl("Allow the certificate if the Mac asks")));
        self.spawn(async move {
            let link = match hub.enable_own_browser(&name, &url).await {
                Ok(()) => Link::On,
                Err(e) => Link::Error(e),
            };
            hub.edit(|s| {
                for b in &mut s.view.browsers {
                    b.own = b.name == name && link == Link::On;
                }
            });
            hub.edit_browser(&name, link);
        });
    }

    async fn enable_own_browser(&self, name: &str, url: &str) -> Result<(), String> {
        let (key, everything) = {
            let s = self.0.state.lock();
            let b = s.view.browsers.iter().find(|b| b.name == name).ok_or(tl("Browser not found"))?;
            (b.source_key(), s.view.system_proxy == Link::On)
        };
        let pem = self.0.engine.ca().pem_path().to_owned();
        if !mac::trusts_cert(&pem).await {
            mac::trust_cert(&pem).await.map_err(|e| tr!("The Mac does not trust the certificate yet: {}", e))?;
            self.0.engine.reset_bypass();
        }
        let source = Source::new(&key, short_name(name), SourceKind::Browser);
        self.0.engine.set_own_browser(Some(OwnBrowser { process: name.to_owned(), source, only: !everything }));
        if !everything && let Err(e) = self.enable_system_proxy().await {
            self.0.engine.set_own_browser(None);
            return Err(e);
        }
        let open = Path::new("/usr/bin/open");
        if !url.is_empty() {
            cmd::run(open, &["-a", name, &web_address(url)]).await.map_err(|e| e.to_string())?;
        } else if is_running(name).await {
            self.0.engine.emit(Event::Notice(Notice { error: false, text: tr!("Watching your {}. Reload a page to see its requests", name) }));
        } else {
            cmd::run(open, &["-a", name]).await.map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Quits the browser and opens it again with its tabs, so it reads the trusted
    /// certificates anew. `again` adds the certificate once more before that.
    pub fn restart_browser(&self, name: &str, again: bool) {
        let (hub, name) = (self.clone(), name.to_owned());
        self.edit_browser(&name, Link::Working(if again { tl("Allow the certificate if the Mac asks") } else { tl("Restarting") }));
        self.spawn(async move {
            let key = hub.0.state.lock().view.browsers.iter().find(|b| b.name == name).map(|b| b.source_key()).unwrap_or_default();
            let result = async {
                if again {
                    let pem = hub.0.engine.ca().pem_path().to_owned();
                    mac::trust_cert(&pem).await.map_err(|e| tr!("The Mac does not trust the certificate yet: {}", e))?;
                    hub.edit_browser(&name, Link::Working(tl("Restarting")));
                }
                // The same as Quit: windows and tabs are remembered.
                let _ = cmd::run(Path::new("/usr/bin/pkill"), &["-TERM", "-x", &name]).await;
                for _ in 0..60 {
                    if !is_running(&name).await {
                        hub.0.engine.reset_bypass_for(&key);
                        return cmd::run(Path::new("/usr/bin/open"), &["-a", &name, "--args", "--restore-last-session"]).await.map(|_| ());
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                Err(tr!("{} did not quit. Quit it yourself and open it again", name))
            };
            // It is still being watched either way.
            if let Err(e) = result.await {
                hub.error(e);
            }
            hub.edit_browser(&name, Link::On);
        });
    }

    fn unfollow_browser(&self, name: &str) {
        let (hub, name) = (self.clone(), name.to_owned());
        self.edit_browser(&name, Link::Working(tl("Disconnecting")));
        self.spawn(async move {
            let everything = hub.0.state.lock().view.system_proxy == Link::On;
            let result = if everything { Ok(()) } else { hub.disable_system_proxy().await };
            hub.0.engine.set_own_browser(None);
            hub.edit(|s| s.view.browsers.iter_mut().for_each(|b| b.own = false));
            hub.edit_browser(&name, result.map_or_else(Link::Error, |()| Link::Off));
        });
    }

    /// The browser being followed in the user's own window, if any.
    fn followed(&self) -> Option<Browser> {
        self.0.state.lock().view.browsers.iter().find(|b| b.own).cloned()
    }

    /// Asks the browser window we opened to quit. Other browser windows are untouched.
    pub fn close_browser(&self, name: &str) {
        if self.followed().is_some_and(|b| b.name == name) {
            return self.unfollow_browser(name);
        }
        let pid = self.0.state.lock().browser_pids.get(name).copied();
        if let Some(pid) = pid {
            self.spawn(async move { terminate(pid).await });
        }
    }

    // -- This computer ----------------------------------------------------------------

    pub fn set_system_proxy(&self, on: bool) {
        let hub = self.clone();
        self.edit(|s| s.view.system_proxy = Link::Working(if on { tl("Turning on") } else { tl("Turning off") }));
        self.spawn(async move {
            // A browser that is being followed uses the same proxy: then only what is shown changes.
            let result = if let Some(b) = hub.followed() {
                let source = Source::new(&b.source_key(), short_name(&b.name), SourceKind::Browser);
                hub.0.engine.set_own_browser(Some(OwnBrowser { process: b.name, source, only: !on }));
                Ok(())
            } else if on {
                hub.enable_system_proxy().await
            } else {
                hub.disable_system_proxy().await
            };
            hub.edit(|s| {
                s.view.system_proxy = match result {
                    Ok(()) if on => Link::On,
                    Ok(()) => Link::Off,
                    Err(e) => Link::Error(e),
                }
            });
        });
    }

    async fn enable_system_proxy(&self) -> Result<(), String> {
        let port = self.0.state.lock().view.shared_port;
        if port == 0 {
            return Err(tl("The proxy port is not open yet").into());
        }
        let mut saved = mac::read_proxies().await?;
        for s in &mut saved {
            for p in [&mut s.web, &mut s.secure] {
                // Our own leftovers are not worth restoring.
                if p.host == "127.0.0.1" && p.port == port {
                    *p = Default::default();
                }
            }
        }
        self.0.state.lock().pending.system_proxy = saved.clone();
        self.0.save_pending();
        let result = mac::set_proxies(&saved, port).await;
        if result.is_err() {
            let _ = self.disable_system_proxy().await;
        }
        result
    }

    async fn disable_system_proxy(&self) -> Result<(), String> {
        let saved = self.0.state.lock().pending.system_proxy.clone();
        mac::restore_proxies(&saved).await?;
        self.0.state.lock().pending.system_proxy.clear();
        self.0.save_pending();
        Ok(())
    }

    pub fn trust_on_mac(&self, trust: bool) {
        let hub = self.clone();
        self.spawn(async move {
            let pem = hub.0.engine.ca().pem_path().to_owned();
            let result = if trust { mac::trust_cert(&pem).await } else { mac::untrust_cert(&pem).await };
            match result {
                Ok(()) if trust => {
                    hub.0.engine.reset_bypass();
                    hub.info(tl("This Mac now trusts the Tapline certificate"));
                }
                Ok(()) => hub.info(tl("This Mac no longer trusts the Tapline certificate")),
                Err(e) => hub.error(tr!("Could not change certificate trust: {}", e)),
            }
        });
    }

    pub fn trust_in_simulator(&self, sim: &Simulator) {
        let (hub, sim) = (self.clone(), sim.clone());
        self.spawn(async move {
            match mac::trust_in_simulator(&sim.udid, hub.0.engine.ca().pem_path()).await {
                Ok(()) => hub.info(tr!("{} now trusts the Tapline certificate", sim.name)),
                Err(e) => hub.error(tr!("Could not install the certificate: {}", e)),
            }
        });
    }

    /// Phones and services that still have settings from Tapline.
    pub fn owes(&self) -> Vec<String> {
        let s = self.0.state.lock();
        let serials: std::collections::BTreeSet<&String> = s.pending.android.keys().chain(s.pending.conditions.keys()).collect();
        let name = |serial: &str| s.view.devices.iter().find(|d| d.serial == serial).map_or(serial.to_owned(), |d| d.name.clone());
        let mut out: Vec<String> = serials.into_iter().map(|x| name(x)).collect();
        if !s.pending.system_proxy.is_empty() {
            out.push(tl("System proxy").into());
        }
        out
    }

    /// Waits until the browser windows that Tapline opened have closed, and ends them if they do not.
    pub async fn browsers_ended(&self) {
        let pids: Vec<u32> = self.0.state.lock().browser_pids.values().copied().collect();
        if cfg!(windows) || pids.is_empty() {
            return;
        }
        let kill = Path::new("/bin/kill");
        for pid in pids {
            let pid = pid.to_string();
            let mut tries = 0;
            while cmd::run(kill, &["-0", &pid]).await.is_ok() {
                if tries == 25 {
                    let _ = cmd::run(kill, &["-KILL", &pid]).await;
                    break;
                }
                tries += 1;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }

    /// Allows another [`Hub::shut_down`], for what did not work the first time.
    pub fn shut_down_again(&self) {
        self.0.closing.store(false, Ordering::Relaxed);
    }

    /// Undoes every change. Called on exit, so it is bounded in time.
    pub async fn shut_down(&self) {
        let _one = self.0.ending.lock().await;
        if self.0.closing.swap(true, Ordering::Relaxed) {
            return;
        }
        let changed: Vec<String> = self.0.state.lock().pending.conditions.keys().cloned().collect();
        let (mut serials, seen, pids, proxied) = {
            let s = self.0.state.lock();
            let seen: Vec<String> = s.view.devices.iter().filter(|d| d.status == "device").map(|d| d.serial.clone()).collect();
            (s.pending.android.keys().cloned().collect::<Vec<_>>(), seen, s.browser_pids.values().copied().collect::<Vec<_>>(), !s.pending.system_proxy.is_empty())
        };
        let work = async {
            if proxied {
                let _ = self.disable_system_proxy().await;
            }
            if let Ok(adb) = self.adb() {
                for s in &changed {
                    let _ = self.restore_conditions(&adb, s).await;
                }
            }
            for pid in pids {
                terminate(pid).await;
            }
            // Asked again, because the list on screen is not kept up to date any more after a first try.
            let here = match self.adb() {
                Ok(adb) => cmd::run_for(&adb, &["devices", "-l"], Duration::from_secs(3)).await.map_or(seen, |out| {
                    android::parse_devices(&out).into_iter().filter(|d| d.status == "device").map(|d| d.serial).collect()
                }),
                Err(_) => vec![],
            };
            serials.retain(|s| here.contains(s));
            let jobs = serials.iter().map(|s| self.disable_android(s));
            futures_util::future::join_all(jobs).await;
        };
        let _ = tokio::time::timeout(Duration::from_secs(8), work).await;
    }
}

impl Inner {
    fn save_pending(&self) {
        let data = serde_json::to_vec_pretty(&self.state.lock().pending).unwrap_or_default();
        if let Err(e) = write_atomic(&self.dir.join("pending.json"), &data) {
            log::warn!("could not write pending.json: {e}");
        }
    }
    fn forget_android(&self, serial: &str) {
        self.state.lock().pending.android.remove(serial);
        self.save_pending();
    }
}

async fn terminate(pid: u32) {
    let pid = pid.to_string();
    let _ = if cfg!(windows) {
        cmd::run(Path::new("taskkill"), &["/PID", &pid, "/T"]).await
    } else {
        cmd::run(Path::new("/bin/kill"), &["-TERM", &pid]).await
    };
}

/// Only the Mac has a system proxy that Tapline can switch, which is how a browser that is
/// already open gets here.
pub fn can_follow() -> bool {
    cfg!(target_os = "macos") || std::env::var_os("TAPLINE_PREVIEW_MAC").is_some()
}

async fn is_running(name: &str) -> bool {
    cmd::run(Path::new("/usr/bin/pgrep"), &["-x", name]).await.is_ok()
}

fn short_name(browser: &str) -> &str {
    browser.strip_prefix("Google ").or(browser.strip_prefix("Microsoft ")).unwrap_or(browser)
}

/// What was typed as a full address. Never starts with a dash, so it cannot be taken for a flag.
fn web_address(typed: &str) -> String {
    match typed {
        "" => "about:blank".to_owned(),
        u if u.contains("://") => u.to_owned(),
        u if u.starts_with("localhost") || u.starts_with("127.") => format!("http://{u}"),
        u => format!("https://{u}"),
    }
}

fn browser_args(port: u16, profile: &Path, spki: &str, url: &str) -> Vec<String> {
    let mut args = vec![
        format!("--proxy-server=http://127.0.0.1:{port}"),
        // Without this Chrome skips the proxy for localhost, where dev servers run.
        "--proxy-bypass-list=<-loopback>".into(),
        // Trusts our CA in this window only; nothing is added to the keychain.
        format!("--ignore-certificate-errors-spki-list={spki}"),
        format!("--user-data-dir={}", profile.display()),
        "--test-type".into(), // hides the warning bar about the flag above
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-background-networking".into(),
        "--disable-component-update".into(),
        "--disable-sync".into(),
    ];
    args.push(web_address(url));
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_addresses_are_never_flags() {
        let last = |u| browser_args(1, Path::new("/p"), "x", u).pop().unwrap();
        assert_eq!(last("localhost:3000"), "http://localhost:3000");
        assert_eq!(last("example.vn"), "https://example.vn");
        assert_eq!(last("--no-sandbox"), "https://--no-sandbox");
        assert_eq!(last(""), "about:blank");
    }
}
