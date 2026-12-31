//! Android devices and emulators over adb.
//!
//! `adb reverse` makes a port on the device lead to this computer through the USB cable
//! (or the emulator's channel), so no Wi-Fi setup is needed and nothing listens on the LAN.

use crate::i18n::{tl, tr};
use std::collections::HashMap;
use std::sync::Arc;
use super::cmd::{run, run_for};
use crate::proxy::app_id;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncBufReadExt;

/// Port the device sees. Any free port works; it only exists on the device's loopback.
pub const DEVICE_PORT: u16 = 9797;

#[derive(Clone, Debug, PartialEq)]
pub struct AdbDevice {
    pub serial: String,
    pub status: String,
    pub model: String,
}

impl AdbDevice {
    pub fn is_emulator(&self) -> bool {
        self.serial.starts_with("emulator-") || self.model.starts_with("sdk") || self.model.contains("Emulator")
    }
}

pub fn parse_devices(out: &str) -> Vec<AdbDevice> {
    out.lines()
        .filter(|l| !l.starts_with("List of") && !l.starts_with('*'))
        .filter_map(|l| {
            // Names of phones on Wi-Fi may contain spaces, but always end the same.
            const WIFI: &str = "._adb-tls-connect._tcp";
            let end = l.find(WIFI).map(|i| i + WIFI.len()).or_else(|| l.find(char::is_whitespace))?;
            let (serial, rest) = l.split_at(end);
            let mut words = rest.trim_start_matches('.').split_whitespace();
            let status = words.next()?;
            let model = words.find_map(|w| w.strip_prefix("model:")).unwrap_or("").replace('_', " ");
            Some(AdbDevice { serial: serial.into(), status: status.into(), model })
        })
        .collect()
}

pub async fn list(adb: &Path) -> Result<Vec<AdbDevice>, String> {
    run(adb, &["devices", "-l"]).await.map(|o| parse_devices(&o))
}

/// Port on the device that leads to this computer while the relay sits on [`DEVICE_PORT`].
const RELAY_PORT: u16 = 9796;

#[derive(Clone, Debug, PartialEq)]
pub struct AppInfo {
    pub package: String,
    /// User id without the profile part.
    pub id: u32,
    /// Installed by the user, not part of the system.
    pub added: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Apps {
    pub on_screen: Option<String>,
    pub list: Vec<AppInfo>,
}

/// Lines like `package:vn.example.app uid:10234`, with several ids when there is a work profile.
fn parse_packages(out: &str) -> Vec<(String, u32)> {
    out.lines()
        .filter_map(|l| {
            let (package, uid) = l.trim().strip_prefix("package:")?.split_once(" uid:")?;
            let uid: u32 = uid.split(',').next()?.trim().parse().ok()?;
            Some((package.to_owned(), app_id(uid)))
        })
        .collect()
}

pub async fn apps(adb: &Path, serial: &str) -> Result<Apps, String> {
    let all = parse_packages(&shell(adb, serial, "pm list packages -U").await?);
    let added = parse_packages(&shell(adb, serial, "pm list packages -U -3").await?);
    let mut list: Vec<AppInfo> = all
        .into_iter()
        .map(|(package, id)| AppInfo { added: added.iter().any(|(p, _)| *p == package), package, id })
        .collect();
    list.sort_by(|a, b| a.package.cmp(&b.package));
    let screen = shell(adb, serial, "dumpsys activity activities | grep ResumedActivity").await.unwrap_or_default();
    let on_screen = parse_foreground(&screen).filter(|p| list.iter().any(|a| a.package == *p));
    Ok(Apps { on_screen, list })
}

/// The app's user id, or `None` when it is not installed.
pub async fn find_apps(adb: &Path, serial: &str, packages: &[String]) -> Result<HashMap<u32, Arc<str>>, String> {
    // The argument filters by substring; an invalid name must not reach the shell.
    if let Some(bad) = packages.iter().find(|p| !is_package(p)) {
        return Err(tr!("{} is not an app name", bad));
    }
    let filter = if let [one] = packages { format!(" {one}") } else { String::new() };
    let out = shell(adb, serial, &format!("pm list packages -U{filter}")).await?;
    Ok(parse_packages(&out).into_iter().filter(|(p, _)| packages.contains(p)).map(|(p, id)| (id, p.into())).collect())
}

fn is_package(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_'))
}

/// Starts the program that names the app behind each connection, in place of the plain
/// reversed port. It runs until the returned process is dropped. See relay/relay.c.
pub async fn start_relay(adb: &Path, serial: &str, host_port: u16) -> Result<tokio::process::Child, String> {
    let abis = shell(adb, serial, "getprop ro.product.cpu.abilist").await?;
    let binaries: [(&str, &[u8]); 4] = [
        ("arm64-v8a", include_bytes!("../../assets/relay/arm64-v8a")),
        ("armeabi-v7a", include_bytes!("../../assets/relay/armeabi-v7a")),
        ("x86_64", include_bytes!("../../assets/relay/x86_64")),
        ("x86", include_bytes!("../../assets/relay/x86")),
    ];
    let (abi, binary) = abis
        .trim()
        .split(',')
        .find_map(|a| binaries.into_iter().find(|(b, _)| *b == a.trim()))
        .ok_or_else(|| tr!("Unsupported processor: {}", abis.trim()))?;
    let hash: String = Sha256::digest(binary).iter().take(5).map(|b| format!("{b:02x}")).collect();
    let remote = format!("/data/local/tmp/tapline-relay-{hash}");
    if !shell(adb, serial, &format!("[ -x {remote} ] && echo present")).await.is_ok_and(|o| o.contains("present")) {
        let local = std::env::temp_dir().join(format!("tapline-relay-{abi}-{hash}"));
        std::fs::write(&local, binary).map_err(|e| e.to_string())?;
        run(adb, &["-s", serial, "push", &local.to_string_lossy(), &remote]).await?;
        shell(adb, serial, &format!("chmod 755 {remote}")).await?;
    }
    run(adb, &["-s", serial, "reverse", &format!("tcp:{RELAY_PORT}"), &format!("tcp:{host_port}")]).await?;
    let _ = run(adb, &["-s", serial, "reverse", "--remove", &format!("tcp:{DEVICE_PORT}")]).await;
    let mut child = tokio::process::Command::new(adb)
        .args(["-s", serial, "shell", &format!("{remote} {DEVICE_PORT} {RELAY_PORT}")])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut line = String::new();
    if let Some(out) = child.stdout.take() {
        let mut out = tokio::io::BufReader::new(out);
        let _ = tokio::time::timeout(Duration::from_secs(8), out.read_line(&mut line)).await;
    }
    match line.trim() {
        "ready" => Ok(child),
        "" => Err(tl("the helper on the device did not start").into()),
        e => Err(e.to_owned()),
    }
}

/// What to call a device: the emulator's AVD name, or brand and model.
pub async fn describe(adb: &Path, d: &AdbDevice) -> (String, String) {
    let script = "getprop ro.boot.qemu.avd_name; getprop ro.product.manufacturer; getprop ro.product.model; getprop ro.build.version.release";
    let out = shell(adb, &d.serial, script).await.unwrap_or_default();
    let mut lines = out.lines().map(str::trim);
    let mut next = || lines.next().unwrap_or("").to_owned();
    let (avd, brand, model, release) = (next(), next(), next(), next());
    let name = if !avd.is_empty() {
        avd.replace('_', " ")
    } else if model.is_empty() {
        if d.model.is_empty() { d.serial.clone() } else { d.model.clone() }
    } else if model.to_lowercase().starts_with(&brand.to_lowercase()) {
        model
    } else {
        let mut b = brand.chars();
        let brand = b.next().map(|c| c.to_uppercase().collect::<String>() + b.as_str()).unwrap_or_default();
        format!("{brand} {model}")
    };
    (name, release)
}

pub async fn shell(adb: &Path, serial: &str, cmd: &str) -> Result<String, String> {
    run(adb, &["-s", serial, "shell", cmd]).await
}

fn our_proxy() -> String {
    format!("127.0.0.1:{DEVICE_PORT}")
}

pub async fn current_proxy(adb: &Path, serial: &str) -> Result<String, String> {
    let v = shell(adb, serial, "settings get global http_proxy").await?;
    Ok(match v.trim() {
        "null" | ":0" => String::new(),
        v => v.to_owned(),
    })
}

pub async fn reverse(adb: &Path, serial: &str, host_port: u16) -> Result<(), String> {
    let (device, host) = (format!("tcp:{DEVICE_PORT}"), format!("tcp:{host_port}"));
    run(adb, &["-s", serial, "reverse", &device, &host]).await.map(|_| ())
}

/// Points the device at us and returns the proxy it had before.
pub async fn enable(adb: &Path, serial: &str, host_port: u16) -> Result<String, String> {
    let previous = current_proxy(adb, serial).await?;
    reverse(adb, serial, host_port).await?;
    let result = shell(adb, serial, &format!("settings put global http_proxy {}", our_proxy())).await;
    if let Err(e) = result {
        return Err(explain(&e));
    }
    if current_proxy(adb, serial).await? != our_proxy() {
        return Err(tl("The device ignored the proxy setting").into());
    }
    Ok(if previous == our_proxy() { String::new() } else { previous })
}

/// Leaves a small watcher on the phone. When this computer is gone for a while, it takes the
/// proxy away, so the phone is not left without internet. `port` is the one that leads here.
pub async fn guard(adb: &Path, serial: &str, port: u16, previous: &str) -> Result<(), String> {
    let previous = if is_host_port(previous) { previous } else { ":0" };
    let token = format!("{:x}", time::OffsetDateTime::now_utc().unix_timestamp_nanos());
    let ours = our_proxy();
    // It only counts absences after it has seen the port, in case the list cannot be read.
    let script = format!(
        "echo {token} > {GUARD}; setsid sh -c 'n=-1; while sleep 5; do \
        [ \"$(cat {GUARD} 2>/dev/null)\" = {token} ] || exit; \
        if cat /proc/net/tcp /proc/net/tcp6 2>/dev/null | grep -qE \":{port:04X} 0+:0000 0A\"; then n=0; \
        elif [ $n -ge 0 ]; then n=$((n+1)); fi; \
        if [ $n -ge 4 ]; then rm -f {GUARD}; \
        [ \"$(settings get global http_proxy)\" = {ours} ] && settings put global http_proxy {previous}; exit; fi; \
        done' </dev/null >/dev/null 2>&1 &"
    );
    shell(adb, serial, &script).await.map(|_| ())
}

const GUARD: &str = "/data/local/tmp/tapline-guard";
/// Ports on the device: with only some apps chosen, the relay stands in between.
pub fn way_back(relay: bool) -> u16 {
    if relay { RELAY_PORT } else { DEVICE_PORT }
}

// -- HTTPS of debuggable apps without an installed certificate ------------------------------

/// Calls `started` with process id and name for each debuggable app, first those that run
/// already and then every one that starts. Returns when the connection ends.
pub async fn watch_debug_apps(adb: &Path, serial: &str, mut started: impl FnMut(u32, String)) -> Result<(), String> {
    // `run-as` refuses apps that are not debuggable, which is the question here.
    let script = "ps -A -o PID,USER,NAME | while read -r p u n; do case $u in u0_a*) run-as \"${n%%:*}\" true </dev/null 2>/dev/null && echo \"$p $n\";; esac; done; \
        logcat -b events -v raw -T 1 am_proc_start:I '*:S' | while IFS=, read -r u p i n r; do \
        [ \"$i\" -ge 10000 ] 2>/dev/null && run-as \"${n%%:*}\" true </dev/null 2>/dev/null && echo \"$p $n\"; done";
    let mut child = tokio::process::Command::new(adb)
        .args(["-s", serial, "shell", script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let out = child.stdout.take().ok_or(tl("no output"))?;
    let mut lines = tokio::io::BufReader::new(out).lines();
    while let Ok(Some(l)) = lines.next_line().await {
        if let Some((pid, name)) = l.trim().split_once(' ')
            && let Ok(pid) = pid.parse()
            && is_package(name.split(':').next().unwrap_or(""))
        {
            started(pid, name.to_owned());
        }
    }
    Ok(())
}

/// Makes a running debuggable app trust the certificate until its process ends. See agent/trust.c.
pub async fn trust_in_app(adb: &Path, serial: &str, pid: u32, package: &str, pem: &Path) -> Result<(), String> {
    if !is_package(package) {
        return Err(tl("Unexpected app name").into());
    }
    // One of the two on a 64-bit phone, depending on the app's own libraries.
    let exe = shell(adb, serial, &format!("run-as {package} readlink /proc/{pid}/exe; getprop ro.product.cpu.abilist")).await?;
    let narrow = exe.contains("app_process32");
    let binaries: [(&str, bool, &[u8]); 4] = [
        ("arm64-v8a", false, include_bytes!("../../assets/agent/arm64-v8a")),
        ("armeabi-v7a", true, include_bytes!("../../assets/agent/armeabi-v7a")),
        ("x86_64", false, include_bytes!("../../assets/agent/x86_64")),
        ("x86", true, include_bytes!("../../assets/agent/x86")),
    ];
    let abis = exe.lines().last().unwrap_or("").trim();
    let (_, _, library) = abis
        .split(',')
        .find_map(|a| binaries.into_iter().find(|(b, n, _)| *b == a.trim() && (!narrow || *n)))
        .ok_or_else(|| tr!("Unsupported processor: {}", abis))?;
    let library = push_once(adb, serial, "tapline-agent", library).await?;
    let ca = push_once(adb, serial, "tapline-ca", &std::fs::read(pem).map_err(|e| e.to_string())?).await?;
    // The app may only load libraries from its own folder, so they are handed over with
    // `run-as`. It is asked again until it has started far enough to answer.
    let so = library.rsplit('/').next().unwrap_or("");
    let script = format!(
        "d=/data/data/{package}/code_cache; k=tapline-{pid}.pem; \
        run-as {package} sh -c 'mkdir -p code_cache; [ -f code_cache/{so}.so ]' || \
        cat {library} | run-as {package} sh -c 'cat > code_cache/{so}.tmp && chmod 500 code_cache/{so}.tmp && mv -f code_cache/{so}.tmp code_cache/{so}.so'; \
        cat {ca} | run-as {package} sh -c \"cat > code_cache/$k\"; \
        i=0; r=; while [ $i -lt 40 ] && [ -d /proc/{pid} ]; do \
        [ $((i % 4)) = 0 ] && e=$(am attach-agent {pid} $d/{so}.so=$d/$k 2>&1); sleep 0.2; \
        r=$(run-as {package} cat code_cache/$k.result 2>/dev/null); [ \"$r\" = ok ] && break; i=$((i+1)); done; \
        run-as {package} sh -c \"rm -f code_cache/$k code_cache/$k.result\"; echo \"result:${{r:-$e}}\""
    );
    let out = run_for(adb, &["-s", serial, "shell", &script], Duration::from_secs(40)).await?;
    match out.split_once("result:").map(|(_, r)| r.trim()) {
        Some("ok") => Ok(()),
        // It ended while we were at it, which is no failure of anybody.
        Some("") | None => Err(String::new()),
        Some(e) => Err(e.lines().next().unwrap_or(e).to_owned()),
    }
}

/// Copies a file to the device unless the same one is there already.
async fn push_once(adb: &Path, serial: &str, name: &str, data: &[u8]) -> Result<String, String> {
    let hash: String = Sha256::digest(data).iter().take(5).map(|b| format!("{b:02x}")).collect();
    let remote = format!("/data/local/tmp/{name}-{hash}");
    if !shell(adb, serial, &format!("[ -f {remote} ] && echo present")).await.is_ok_and(|o| o.contains("present")) {
        let local = std::env::temp_dir().join(format!("{name}-{hash}"));
        std::fs::write(&local, data).map_err(|e| e.to_string())?;
        run(adb, &["-s", serial, "push", &local.to_string_lossy(), &remote]).await?;
        shell(adb, serial, &format!("chmod 644 {remote}")).await?;
    }
    Ok(remote)
}

/// Restores the previous proxy, unless someone changed it in the meantime.
pub async fn disable(adb: &Path, serial: &str, previous: &str) -> Result<(), String> {
    let _ = shell(adb, serial, &format!("rm -f {GUARD}")).await;
    if current_proxy(adb, serial).await? == our_proxy() {
        // ":0" takes effect at once; deleting the key would need a reboot.
        let value = if is_host_port(previous) { previous } else { ":0" };
        shell(adb, serial, &format!("settings put global http_proxy {value}")).await?;
    }
    for port in [DEVICE_PORT, RELAY_PORT] {
        let _ = run(adb, &["-s", serial, "reverse", "--remove", &format!("tcp:{port}")]).await;
    }
    Ok(())
}

/// The value ends up in a device shell command, so only plain `host:port` is accepted.
fn is_host_port(s: &str) -> bool {
    s.split_once(':').is_some_and(|(h, p)| {
        !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')) && p.parse::<u16>().is_ok()
    })
}

fn explain(e: &str) -> String {
    if e.contains("WRITE_SECURE_SETTINGS") || e.contains("SecurityException") {
        return tl("The phone blocked the change. On Xiaomi, Oppo and Vivo, turn on \"USB debugging (Security settings)\" in Developer options").into();
    }
    e.lines().next().unwrap_or(e).to_owned()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CertResult {
    /// Trusted by every app until the emulator restarts.
    System,
    /// Copied to Downloads; the user finishes in Settings.
    NeedsUser,
}

/// Installs the CA as a system certificate where root is available, otherwise copies it
/// to the device and opens the right settings screen.
pub async fn install_cert(adb: &Path, serial: &str, pem: &Path, android_name: &str) -> Result<CertResult, String> {
    let pem = pem.to_string_lossy();
    let mut failed = None;
    for root in [Root::Already, Root::Su, Root::SuUser, Root::Adbd] {
        if !root.works(adb, serial).await {
            continue;
        }
        let (cert, script) = (format!("/data/local/tmp/{android_name}"), "/data/local/tmp/tapline_ca.sh");
        let local = std::env::temp_dir().join("tapline_ca.sh");
        std::fs::write(&local, include_str!("install_ca.sh")).map_err(|e| e.to_string())?;
        run(adb, &["-s", serial, "push", &pem, &cert]).await?;
        run(adb, &["-s", serial, "push", &local.to_string_lossy(), script]).await?;
        let out = shell(adb, serial, &root.command(&format!("sh {script} {cert}"))).await;
        let _ = shell(adb, serial, &format!("rm -f {script} {cert}")).await;
        match out {
            Ok(o) if o.contains("tapline-ca-installed") => return Ok(CertResult::System),
            Ok(e) | Err(e) => failed = Some(e.trim().to_owned()),
        }
    }
    if let Some(e) = failed {
        return Err(e);
    }
    run(adb, &["-s", serial, "push", &pem, "/sdcard/Download/tapline-ca.crt"]).await?;
    let _ = shell(adb, serial, "am start -a android.settings.SECURITY_SETTINGS").await;
    Ok(CertResult::NeedsUser)
}

/// Opens the setup page through the reversed port, where it checks the certificate itself.
pub async fn open_setup_page(adb: &Path, serial: &str) -> Result<(), String> {
    let url = format!("http://127.0.0.1:{DEVICE_PORT}/?usb");
    shell(adb, serial, &format!("am start -a android.intent.action.VIEW -d '{url}'")).await.map(|_| ())
}

pub async fn screenshot(adb: &Path, serial: &str) -> Result<Vec<u8>, String> {
    super::cmd::run_bytes(adb, &["-s", serial, "exec-out", "screencap", "-p"]).await
}

/// The same picture, small enough for a report.
pub fn shrink(png: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(png).map_err(|e| tr!("The device sent an unreadable screenshot: {}", e))?;
    let img = img.thumbnail(720, 1280).to_rgb8();
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 78).encode_image(&img).map_err(|e| e.to_string())?;
    Ok(out)
}

/// What a tester has to name in a bug report anyway.
pub async fn facts(adb: &Path, serial: &str) -> Vec<(String, String)> {
    let script = "getprop ro.product.manufacturer; getprop ro.product.model; getprop ro.build.version.release; getprop ro.build.version.sdk; \
        getprop persist.sys.locale; getprop ro.product.locale; wm size | tail -1; wm density | tail -1";
    let out = shell(adb, serial, script).await.unwrap_or_default();
    let l: Vec<&str> = out.lines().map(str::trim).collect();
    let at = |i: usize| l.get(i).copied().unwrap_or("");
    let mut facts = vec![(tl("Device").to_owned(), format!("{} {}", at(0), at(1)).trim().to_owned()), ("Android".to_owned(), format!("{} (API {})", at(2), at(3)))];
    facts.push((tl("Language").into(), if at(4).is_empty() { at(5) } else { at(4) }.to_owned()));
    let value = |i: usize| at(i).rsplit(": ").next().unwrap_or("").to_owned();
    facts.push((tl("Screen").into(), format!("{}, {} dpi", value(6), value(7))));
    if let Ok(package) = foreground(adb, serial).await {
        let out = shell(adb, serial, &format!("dumpsys package {package} | grep -E 'versionName|versionCode'")).await.unwrap_or_default();
        let get = |k: &str| out.split_whitespace().find_map(|w| w.strip_prefix(k)).unwrap_or("?").to_owned();
        facts.insert(0, (tl("App").into(), format!("{package} {} ({})", get("versionName="), get("versionCode="))));
    }
    facts.retain(|(_, v)| !v.trim().is_empty());
    facts
}

async fn foreground(adb: &Path, serial: &str) -> Result<String, String> {
    let out = shell(adb, serial, "dumpsys activity activities | grep ResumedActivity").await?;
    parse_foreground(&out).ok_or_else(|| tl("No app is on screen").to_owned())
}

// -- Conditions to test under ---------------------------------------------------------

/// Settings a tester changes, with how to read and write them. Values are kept so
/// everything can be put back.
const CONDITIONS: [(&str, &str, &str); 7] = [
    ("dark", "cmd uimode night", "cmd uimode night"),
    ("font", "settings get system font_scale", "settings put system font_scale"),
    ("window_anim", "settings get global window_animation_scale", "settings put global window_animation_scale"),
    ("transition_anim", "settings get global transition_animation_scale", "settings put global transition_animation_scale"),
    ("animator", "settings get global animator_duration_scale", "settings put global animator_duration_scale"),
    ("touches", "settings get system show_touches", "settings put system show_touches"),
    ("airplane", "cmd connectivity airplane-mode", "cmd connectivity airplane-mode"),
];

pub type Conditions = std::collections::BTreeMap<String, String>;

pub async fn conditions(adb: &Path, serial: &str) -> Result<Conditions, String> {
    let script = CONDITIONS.map(|(k, get, _)| format!("echo \"{k}=$({get} 2>/dev/null | head -1)\"")).join("; ");
    Ok(parse_conditions(&shell(adb, serial, &script).await?))
}

fn parse_conditions(out: &str) -> Conditions {
    out.lines()
        .filter_map(|l| {
            let (k, v) = l.trim().split_once('=')?;
            let (k, ..) = CONDITIONS.iter().find(|c| c.0 == k)?;
            // "Night mode: yes"; settings that were never touched are "null".
            let v = v.rsplit(": ").next().unwrap_or("").trim();
            let v = match (*k, v) {
                ("airplane", "enabled") => "enable",
                ("airplane", "disabled") => "disable",
                ("touches", "null") => "0",
                (_, "null") => "1.0",
                (_, v) => v,
            };
            is_condition(v).then(|| ((*k).to_owned(), v.to_owned()))
        })
        .collect()
}

/// The value becomes part of a shell command, also when it comes from a file after a crash.
fn is_condition(v: &str) -> bool {
    !v.is_empty() && v.len() < 16 && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_'))
}

pub async fn set_condition(adb: &Path, serial: &str, key: &str, value: &str) -> Result<(), String> {
    let (.., put) = CONDITIONS.iter().find(|c| c.0 == key).ok_or(tl("Unknown setting"))?;
    if !is_condition(value) {
        return Err(tl("Unexpected value").into());
    }
    shell(adb, serial, &format!("{put} {value}")).await.map(|_| ()).map_err(|e| explain(&e))
}

/// Leaves the app, lets Android take its process and comes back, as when memory runs low.
/// What the user typed and where they were should still be there.
pub async fn end_in_background(adb: &Path, serial: &str) -> Result<String, String> {
    let package = foreground(adb, serial).await?;
    shell(adb, serial, "input keyevent KEYCODE_HOME").await?;
    let running = async || shell(adb, serial, &format!("pidof {package}")).await.is_ok_and(|o| !o.trim().is_empty());
    let mut alive = true;
    for _ in 0..8 {
        // It has to save its state first, which takes a moment after it leaves the screen.
        tokio::time::sleep(Duration::from_millis(600)).await;
        shell(adb, serial, &format!("am kill {package}")).await?;
        alive = running().await;
        if !alive {
            break;
        }
    }
    shell(adb, serial, &format!("monkey -p {package} -c android.intent.category.LAUNCHER 1")).await?;
    if alive { Err(tr!("Android kept {} running, probably because of a service in the foreground", package)) } else { Ok(package) }
}

pub async fn clear_app(adb: &Path, serial: &str) -> Result<String, String> {
    let package = foreground(adb, serial).await?;
    let out = shell(adb, serial, &format!("pm clear {package}")).await?;
    if !out.contains("Success") {
        return Err(tr!("The data of {} could not be cleared: {}", package, out.trim()));
    }
    shell(adb, serial, &format!("monkey -p {package} -c android.intent.category.LAUNCHER 1")).await?;
    Ok(package)
}

// -- Screen recording -------------------------------------------------------------------

const RECORDING: &str = "/data/local/tmp/tapline-recording.mp4";
/// Android's own limit.
pub const RECORDING_LIMIT: Duration = Duration::from_secs(180);

/// Records until `stop`, then copies the video to this computer.
pub async fn record(adb: &Path, serial: &str, stop: tokio::sync::oneshot::Receiver<()>) -> Result<std::path::PathBuf, String> {
    let mut child = tokio::process::Command::new(adb)
        .args(["-s", serial, "shell", &format!("screenrecord --time-limit {} {RECORDING}", RECORDING_LIMIT.as_secs())])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let ended = tokio::select! { r = child.wait() => Some(r), _ = stop => None };
    if let Some(Ok(status)) = ended
        && !status.success()
    {
        return Err(tl("This device cannot record its screen").into());
    }
    if ended.is_none() {
        // An interrupt lets it finish the file; anything harder leaves it unreadable.
        shell(adb, serial, "pkill -2 screenrecord").await?;
        let _ = tokio::time::timeout(Duration::from_secs(8), child.wait()).await;
    }
    let to = std::env::temp_dir().join(format!("tapline-{}.mp4", time::OffsetDateTime::now_utc().unix_timestamp()));
    run_for(adb, &["-s", serial, "pull", RECORDING, &to.to_string_lossy()], Duration::from_secs(120)).await?;
    let _ = shell(adb, serial, &format!("rm -f {RECORDING}")).await;
    Ok(to)
}

// -- Crashes ----------------------------------------------------------------------------

/// Reports crashes and freezes until the connection ends.
pub async fn watch_crashes(adb: &Path, serial: &str, mut found: impl FnMut(crate::crash::Found)) -> Result<(), String> {
    // From now on: old crashes are not news.
    let script = "logcat -b crash,system -v epoch -T $(date +%s).000 AndroidRuntime:E ActivityManager:E DEBUG:F '*:S'";
    let mut child = tokio::process::Command::new(adb)
        .args(["-s", serial, "shell", script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let out = child.stdout.take().ok_or(tl("no output"))?;
    let mut lines = tokio::io::BufReader::new(out).split(b'\n');
    let mut reader = crate::crash::Reader::default();
    loop {
        // Nothing marks the end of a crash, but its lines arrive together.
        match tokio::time::timeout(Duration::from_millis(700), lines.next_segment()).await {
            Err(_) => reader.finish().into_iter().for_each(&mut found),
            Ok(Ok(Some(l))) => reader.line(&String::from_utf8_lossy(&l)).into_iter().for_each(&mut found),
            Ok(_) => {
                reader.finish().into_iter().for_each(&mut found);
                return Ok(());
            }
        }
    }
}

/// Package name from `dumpsys activity activities`.
fn parse_foreground(out: &str) -> Option<String> {
    let line = out.lines().find(|l| l.contains("ResumedActivity"))?;
    let component = line.split_whitespace().find(|w| w.contains('/'))?;
    let package = component.split('/').next()?;
    // It goes into a shell command next.
    is_package(package).then(|| package.to_owned())
}

/// Stops and starts the app on screen, and returns its package name.
pub async fn restart_app(adb: &Path, serial: &str) -> Result<String, String> {
    let package = foreground(adb, serial).await?;
    shell(adb, serial, &format!("am force-stop {package}")).await?;
    shell(adb, serial, &format!("monkey -p {package} -c android.intent.category.LAUNCHER 1")).await?;
    Ok(package)
}

pub async fn open_link(adb: &Path, serial: &str, url: &str) -> Result<(), String> {
    let quoted = url.replace('\'', r"'\''");
    let out = shell(adb, serial, &format!("am start -a android.intent.action.VIEW -d '{quoted}'")).await?;
    if out.contains("Error") { Err(tl("No app on the device opens this link").into()) } else { Ok(()) }
}

/// Ways to run a command as root, in the order they are tried.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Root {
    /// adbd already runs as root.
    Already,
    /// `su` of Magisk, KernelSU and similar. The phone asks the user the first time.
    Su,
    /// `su` of emulator images, which takes a user instead of options.
    SuUser,
    /// Restarts adbd as root. Last, because it drops every reversed port.
    /// Play Store images and retail phones do not allow it.
    Adbd,
}

impl Root {
    /// `cmd` must not contain single quotes.
    fn command(self, cmd: &str) -> String {
        match self {
            Self::Already | Self::Adbd => cmd.to_owned(),
            Self::Su => format!("su -c '{cmd}'"),
            Self::SuUser => format!("su 0 {cmd}"),
        }
    }

    async fn works(self, adb: &Path, serial: &str) -> bool {
        match self {
            Self::Already => {}
            Self::Su | Self::SuUser => {
                if !shell(adb, serial, "command -v su").await.is_ok_and(|o| o.contains("su")) {
                    return false;
                }
            }
            Self::Adbd => {
                if !run(adb, &["-s", serial, "root"]).await.is_ok_and(|o| !o.contains("cannot")) {
                    return false;
                }
                let _ = run(adb, &["-s", serial, "wait-for-device"]).await;
            }
        }
        shell(adb, serial, &self.command("id -u")).await.is_ok_and(|o| o.trim() == "0")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_adb_output() {
        let out = "* daemon started successfully\nList of devices attached\nemulator-5554          device product:sdk_gphone64_arm64 model:sdk_gphone64_arm64 device:emu64a transport_id:1\nR58M123       unauthorized usb:1-1 transport_id:3\n\n";
        let d = parse_devices(out);
        assert_eq!(d.len(), 2);
        assert!(d[0].is_emulator() && !d[1].is_emulator());
        assert_eq!(d[1].status, "unauthorized");
    }

    #[test]
    fn reads_app_ids() {
        let out = "package:vn.example.app uid:10234\npackage:com.work uid:1010300,10300\nbroken\n";
        assert_eq!(parse_packages(out), [("vn.example.app".to_owned(), 10234), ("com.work".to_owned(), 10300)]);
        assert!(is_package("com.example.shop") && !is_package("a;reboot") && !is_package(""));
    }

    #[test]
    fn finds_the_app_on_screen() {
        let out = "  topResumedActivity=ActivityRecord{1f u0 vn.example.shop.dev/vn.example.MainActivity t12}";
        assert_eq!(parse_foreground(out).as_deref(), Some("vn.example.shop.dev"));
        assert_eq!(parse_foreground("ResumedActivity: x u0 a;reboot/b"), None);
    }

    #[test]
    fn reads_test_conditions() {
        let c = parse_conditions("dark=Night mode: no\nfont=1.3\nwindow_anim=null\ntouches=null\nairplane=disabled\nother=1\nanimator=1;reboot\n");
        let list: Vec<_> = c.iter().map(|(k, v)| format!("{k} {v}")).collect();
        assert_eq!(list, ["airplane disable", "dark no", "font 1.3", "touches 0", "window_anim 1.0"]);
    }

    #[test]
    fn rejects_shell_text_in_proxy_values() {
        assert!(is_host_port("proxy.corp-1.vn:3128"));
        for bad in ["", ":0", "a:1;reboot", "$(x):1", "a b:1"] {
            assert!(!is_host_port(bad), "{bad}");
        }
    }
}
