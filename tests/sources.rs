//! Runs the device workflow against a fake `adb` that keeps its state in files.
#![cfg(unix)]

use parking_lot::Mutex;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tapline::ca::CertAuthority;
use tapline::model::Event;
use tapline::proxy::{Engine, Options};
use tapline::sources::{CertState, Hub, Link};

const FAKE_ADB: &str = r#"#!/bin/sh
D="$(dirname "$0")"
echo "$*" >> "$D/log"
[ "$1" = devices ] && { echo "List of devices attached"; [ -f "$D/unplugged" ] || echo "emulator-5554 device model:sdk_gphone64"; exit 0; }
[ -f "$D/unplugged" ] && { echo "error: device not found" >&2; exit 1; }
[ -f "$D/slow" ] && sleep 0.15
shift 2
case "$1 $2" in
  "shell echo \"dark="*) echo "dark=Night mode: $(cat "$D/c-dark" 2>/dev/null || echo no)"; echo "font=$(cat "$D/c-font" 2>/dev/null || echo null)"; echo "airplane=disabled";;
  "shell cmd uimode night "*) echo "${2##* }" > "$D/c-dark";;
  "shell settings put system font_scale "*) [ -f "$D/denied" ] && { echo "java.lang.SecurityException" >&2; exit 255; }; echo "${2##* }" > "$D/c-font";;
  "shell dumpsys activity"*) echo "topResumedActivity=ActivityRecord{1 u0 vn.example.app/.Main t1}";;
  "shell am kill"*) touch "$D/killed";;
  "shell pidof"*) [ -f "$D/killed" ] || echo 4321;;
  "shell logcat"*) while [ ! -f "$D/crash" ]; do sleep 0.05; done; cat "$D/crash"; rm "$D/crash"; sleep 60;;
  "shell screenrecord"*) touch "$D/recording"; while [ -f "$D/recording" ]; do sleep 0.05; done;;
  "shell pkill -2 screenrecord") rm "$D/recording";;
  "pull "*) echo video > "$3";;
  "shell getprop ro.product.cpu.abilist") echo x86_64;;
  "shell getprop"*) printf 'Pixel_9\nGoogle\nsdk_gphone64\n16\n';;
  "shell settings get"*) cat "$D/proxy" 2>/dev/null || echo null;;
  "shell settings put"*) [ -f "$D/denied" ] && { echo "java.lang.SecurityException: WRITE_SECURE_SETTINGS" >&2; exit 255; }
     echo "$2" | awk '{print $NF}' > "$D/proxy";;
  "shell id"*) [ -f "$D/root" ] && echo 0 || echo 2000;;
  "root "*) [ -f "$D/rootable" ] && touch "$D/root" || echo "adbd cannot run as root in production builds";;
  "shell sh"*) echo tapline-ca-installed;;
  "shell command -v su") [ -f "$D/su" ] && echo /system/bin/su;;
  "shell su -c 'id -u'") [ -f "$D/su" ] && echo 0;;
  "shell su -c 'sh"*) [ -f "$D/su" ] && echo tapline-ca-installed;;
  "shell pm list packages -U"*) cat "$D/packages";;
  "reverse tcp:9796") echo "${3#tcp:}" > "$D/upstream";;
  "push "*tapline-relay*) cp "$2" "$D/relay"; chmod 755 "$D/relay";;
  "shell /data/local/tmp/tapline-relay-"*) exec "$D/relay" "$(cat "$D/device-port")" "$(cat "$D/upstream")";;
esac
exit 0
"#;

fn engine(dir: &Path) -> Engine {
    let ca = Arc::new(CertAuthority::load_or_create(dir).unwrap());
    Engine::new(ca, Options::default(), tokio::runtime::Handle::current(), Arc::new(|_| {}))
}

fn setup() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let adb = dir.path().join("adb");
    std::fs::write(&adb, FAKE_ADB).unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o755)).unwrap();
    let adb = adb.display().to_string();
    (dir, adb)
}

async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..400 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out: {what}");
}

fn link(hub: &Hub) -> Option<Link> {
    hub.view().devices.first().map(|d| d.link.clone())
}

#[tokio::test(flavor = "multi_thread")]
async fn proxy_is_set_restored_and_survives_unplugging() {
    let (dir, adb) = setup();
    let file = |n: &str| dir.path().join(n);
    let read = |n: &str| std::fs::read_to_string(file(n)).unwrap_or_default().trim().to_owned();
    std::fs::write(file("proxy"), "corp.vn:3128\n").unwrap();
    let hub = Hub::new(engine(dir.path()), dir.path().into(), adb, || {});
    until("device appears", || link(&hub) == Some(Link::Off)).await;
    let d = hub.view().devices[0].clone();
    assert_eq!((d.name.as_str(), d.android.as_str(), d.is_emulator), ("Pixel 9", "16", true));

    hub.start_android("emulator-5554");
    until("on", || link(&hub) == Some(Link::On)).await;
    assert_eq!(read("proxy"), "127.0.0.1:9797");
    assert!(read("log").contains("reverse tcp:9797 tcp:"));
    assert!(read("pending.json").contains("corp.vn:3128"));

    std::fs::write(file("unplugged"), "").unwrap();
    until("waiting", || link(&hub) == Some(Link::Waiting)).await;
    std::fs::remove_file(file("unplugged")).unwrap();
    until("resumed", || link(&hub) == Some(Link::On)).await;
    assert_eq!(read("log").matches("reverse tcp:9797").count(), 2);

    hub.shut_down().await;
    assert_eq!(read("proxy"), "corp.vn:3128", "the original proxy is back");
    assert!(!read("pending.json").contains("emulator"));
}

#[tokio::test(flavor = "multi_thread")]
async fn cleans_up_after_a_crash() {
    let (dir, adb) = setup();
    std::fs::write(dir.path().join("proxy"), "127.0.0.1:9797\n").unwrap();
    std::fs::write(dir.path().join("pending.json"), r#"{"android":{"emulator-5554":""}}"#).unwrap();
    let _hub = Hub::new(engine(dir.path()), dir.path().into(), adb, || {});
    until("proxy cleared", || std::fs::read_to_string(dir.path().join("proxy")).unwrap().trim() == ":0").await;
    until("forgotten", || !std::fs::read_to_string(dir.path().join("pending.json")).unwrap().contains("emulator")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn explains_blocked_settings_and_installs_certificates() {
    let (dir, adb) = setup();
    let notices = Arc::new(Mutex::new(0));
    let n = notices.clone();
    let hub = Hub::new(engine(dir.path()), dir.path().into(), adb, move || *n.lock() += 1);
    until("device", || link(&hub).is_some()).await;
    std::fs::write(dir.path().join("denied"), "").unwrap();
    hub.start_android("emulator-5554");
    until("error", || matches!(link(&hub), Some(Link::Error(e)) if e.contains("Security settings"))).await;

    let cert = |h: &Hub| h.view().devices[0].cert;
    hub.install_cert_android("emulator-5554");
    until("needs user", || cert(&hub) == CertState::NeedsUser).await;
    std::fs::write(dir.path().join("rootable"), "").unwrap();
    hub.install_cert_android("emulator-5554");
    until("system", || cert(&hub) == CertState::System).await;
    assert!(*notices.lock() > 0);
}

/// Otherwise Tapline could never be removed from a computer that once saw such a phone.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_refuses_changes_owes_nothing() {
    let (dir, adb) = setup();
    let hub = Hub::new(engine(dir.path()), dir.path().into(), adb, || {});
    until("device", || link(&hub).is_some()).await;
    std::fs::write(dir.path().join("denied"), "").unwrap();
    let serial = "emulator-5554";
    hub.start_android(serial);
    until("error", || matches!(link(&hub), Some(Link::Error(_)))).await;
    hub.set_conditions(serial, &[("font", "1.3")]);
    until("tried", || hub.view().conditions.contains_key(serial)).await;
    assert!(!hub.view().conditions_changed.contains(serial));
    hub.shut_down().await;
    assert_eq!(hub.owes(), Vec::<String>::new());
}

/// The list of devices is not kept up to date after the first try, so it is asked for again.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_comes_back_is_put_back() {
    let (dir, adb) = setup();
    let hub = Hub::new(engine(dir.path()), dir.path().into(), adb, || {});
    until("device", || link(&hub).is_some()).await;
    hub.start_android("emulator-5554");
    until("on", || link(&hub) == Some(Link::On)).await;
    std::fs::write(dir.path().join("unplugged"), "").unwrap();
    until("gone", || link(&hub) == Some(Link::Waiting)).await;
    hub.shut_down().await;
    assert_eq!(hub.owes().len(), 1);
    std::fs::remove_file(dir.path().join("unplugged")).unwrap();
    hub.shut_down_again();
    hub.shut_down().await;
    assert!(hub.owes().is_empty());
}

/// Two quick clicks: the second must not be taken for what the phone had before.
#[tokio::test(flavor = "multi_thread")]
async fn quick_changes_do_not_lose_the_original() {
    let (dir, adb) = setup();
    let read = |n: &str| std::fs::read_to_string(dir.path().join(n)).unwrap_or_default().trim().to_owned();
    std::fs::write(dir.path().join("c-dark"), "no\n").unwrap();
    let hub = Hub::new(engine(dir.path()), dir.path().into(), adb, || {});
    until("device", || link(&hub).is_some()).await;
    std::fs::write(dir.path().join("slow"), "").unwrap();
    hub.set_conditions("emulator-5554", &[("font", "1.3")]);
    tokio::time::sleep(Duration::from_millis(250)).await;
    hub.set_conditions("emulator-5554", &[("dark", "yes")]);
    until("both", || read("c-dark") == "yes" && read("c-font") == "1.3").await;
    std::fs::remove_file(dir.path().join("slow")).unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    hub.shut_down().await;
    assert_eq!((read("c-dark").as_str(), read("c-font").as_str()), ("no", "1.0"));
}

/// A phone that is away keeps what it owes until it is back.
#[tokio::test(flavor = "multi_thread")]
async fn tells_what_could_not_be_put_back() {
    let (dir, adb) = setup();
    let hub = Hub::new(engine(dir.path()), dir.path().into(), adb, || {});
    until("device", || link(&hub).is_some()).await;
    let serial = "emulator-5554";
    hub.set_conditions(serial, &[("font", "1.3")]);
    until("changed", || hub.view().conditions.get(serial).is_some_and(|c| c.get("font").map(String::as_str) == Some("1.3"))).await;
    std::fs::write(dir.path().join("denied"), "").unwrap();
    hub.shut_down().await;
    assert_eq!(hub.owes().len(), 1);
    std::fs::remove_file(dir.path().join("denied")).unwrap();
    hub.shut_down_again();
    hub.shut_down().await;
    assert!(hub.owes().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn test_conditions_are_put_back() {
    let (dir, adb) = setup();
    let read = |n: &str| std::fs::read_to_string(dir.path().join(n)).unwrap_or_default().trim().to_owned();
    std::fs::write(dir.path().join("c-dark"), "auto\n").unwrap();
    let hub = Hub::new(engine(dir.path()), dir.path().into(), adb.clone(), || {});
    until("device", || link(&hub).is_some()).await;
    let serial = "emulator-5554";
    hub.set_conditions(serial, &[("dark", "yes"), ("font", "1.3")]);
    until("changed", || hub.view().conditions.get(serial).is_some_and(|c| c.get("font").map(String::as_str) == Some("1.3"))).await;
    assert_eq!(read("c-dark"), "yes");
    // A second change must not forget what the phone had at first.
    hub.set_conditions(serial, &[("dark", "no")]);
    until("changed again", || read("c-dark") == "no").await;
    assert!(read("pending.json").contains("auto") && hub.view().conditions_changed.contains(serial));
    hub.shut_down().await;
    assert_eq!((read("c-dark").as_str(), read("c-font").as_str()), ("auto", "1.0"));
    assert!(!read("pending.json").contains(serial));

    // Tapline was killed during a test: the next start repairs the phone.
    std::fs::write(dir.path().join("pending.json"), r#"{"conditions":{"emulator-5554":{"dark":"yes","font":"1;reboot"}}}"#).unwrap();
    let _hub = Hub::new(engine(dir.path()), dir.path().into(), adb, || {});
    until("repaired", || read("c-dark") == "yes").await;
    assert!(!read("log").contains("1;reboot"));
}

#[tokio::test(flavor = "multi_thread")]
async fn hears_of_crashes_records_and_ends_apps() {
    let (dir, adb) = setup();
    let events = Arc::new(Mutex::new(vec![]));
    let sink = events.clone();
    let ca = Arc::new(CertAuthority::load_or_create(dir.path()).unwrap());
    let engine = Engine::new(ca, Options::default(), tokio::runtime::Handle::current(), Arc::new(move |e| sink.lock().push(e)));
    let hub = Hub::new(engine, dir.path().into(), adb, || {});
    until("device", || link(&hub).is_some()).await;
    let serial = "emulator-5554";
    hub.start_android(serial);
    until("on", || link(&hub) == Some(Link::On)).await;
    let log = "1.1 9 9 E AndroidRuntime: FATAL EXCEPTION: main\n1.1 9 9 E AndroidRuntime: Process: vn.example.app, PID: 9\n1.1 9 9 E AndroidRuntime: java.lang.IllegalStateException: boom\n";
    std::fs::write(dir.path().join("crash.new"), log).unwrap();
    std::fs::rename(dir.path().join("crash.new"), dir.path().join("crash")).unwrap();
    until("crash", || events.lock().iter().any(|e| matches!(e, Event::Crash(c) if c.app == "vn.example.app" && c.title.ends_with("boom") && c.source.ends_with(serial)))).await;

    hub.toggle_recording(serial);
    until("recording", || dir.path().join("recording").exists() && hub.view().recording.contains_key(serial)).await;
    hub.toggle_recording(serial);
    until("video", || events.lock().iter().any(|e| matches!(e, Event::Recording(p) if std::fs::read_to_string(p).unwrap() == "video\n"))).await;
    assert!(hub.view().recording.is_empty());

    hub.end_in_background(serial);
    until("ended", || events.lock().iter().any(|e| matches!(e, Event::Notice(n) if !n.error && n.text.contains("ended vn.example.app")))).await;
}

/// A phone rooted with Magisk: adbd stays a normal user, `su` does the work.
#[tokio::test(flavor = "multi_thread")]
async fn uses_su_on_rooted_phones() {
    let (dir, adb) = setup();
    std::fs::write(dir.path().join("su"), "").unwrap();
    std::fs::write(dir.path().join("rootable"), "").unwrap();
    let hub = Hub::new(engine(dir.path()), dir.path().into(), adb, || {});
    until("device", || link(&hub).is_some()).await;
    hub.install_cert_android("emulator-5554");
    until("system", || hub.view().devices[0].cert == CertState::System).await;
    let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
    assert!(log.contains("su -c 'sh /data/local/tmp/tapline_ca.sh"));
    assert!(!log.lines().any(|l| l.ends_with(" root")), "adbd is not restarted when su works");
}

/// Runs the real relay binary; the test process plays an app on the device.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[tokio::test(flavor = "multi_thread")]
async fn inspects_only_the_chosen_app() {
    use tapline::model::Event;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let to = server.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = server.accept().await {
            tokio::spawn(async move {
                let mut b = [0u8; 4096];
                let _ = c.read(&mut b).await;
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nhi").await;
            });
        }
    });
    let (dir, adb) = setup();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let write = |n: &str, t: String| std::fs::write(dir.path().join(n), t).unwrap();
    let me: u32 = String::from_utf8(std::process::Command::new("id").arg("-u").output().unwrap().stdout).unwrap().trim().parse().unwrap();
    write("device-port", port.to_string());
    write("packages", format!("package:vn.demo.app uid:{me}\npackage:vn.other uid:54321\n"));

    let shown = Arc::new(Mutex::new(Vec::<String>::new()));
    let s = shown.clone();
    let ca = Arc::new(CertAuthority::load_or_create(dir.path()).unwrap());
    let apps = Arc::new(Mutex::new(vec![]));
    let a = apps.clone();
    let sink = move |e| if let Event::Started(f) = e {
        s.lock().push(f.url.clone());
        a.lock().push(f.source.app.clone());
    };
    let engine = Engine::new(ca, Options::default(), tokio::runtime::Handle::current(), Arc::new(sink));
    let hub = Hub::new(engine, dir.path().into(), adb, || {});
    until("device", || link(&hub) == Some(Link::Off)).await;
    hub.set_only_apps("emulator-5554", vec!["vn.demo.app".into()]);
    hub.start_android("emulator-5554");
    until("on", || link(&hub) == Some(Link::On)).await;

    let get = async |path: &str, connect: bool| {
        let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        if connect {
            c.write_all(format!("CONNECT {to} HTTP/1.1\r\nhost: {to}\r\n\r\n").as_bytes()).await.unwrap();
            let mut b = [0u8; 512];
            let n = c.read(&mut b).await.unwrap();
            assert!(b[..n].starts_with(b"HTTP/1.1 200"));
            c.write_all(format!("GET {path} HTTP/1.1\r\nhost: {to}\r\n\r\n").as_bytes()).await.unwrap();
        } else {
            c.write_all(format!("GET http://{to}{path} HTTP/1.1\r\nhost: {to}\r\nconnection: close\r\n\r\n").as_bytes()).await.unwrap();
        }
        let mut out = vec![];
        let _ = c.read_to_end(&mut out).await;
        assert!(out.ends_with(b"hi"), "{path} works: {}", String::from_utf8_lossy(&out));
    };
    let saw = |path: &str| shown.lock().iter().any(|u| u.ends_with(path));
    get("/mine", false).await;
    until("the chosen app is shown", || saw("/mine")).await;

    // Another app keeps working, encrypted or not, but nothing of it is shown.
    hub.set_only_apps("emulator-5554", vec!["vn.other".into()]);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    get("/hidden", false).await;
    get("/hidden-tunnel", true).await;
    let seen = shown.lock().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");

    // Ticking a second app shows it as well, without starting the relay again.
    let relays = || std::fs::read_to_string(dir.path().join("log")).unwrap().matches("shell /data/local/tmp/tapline-relay-").count();
    let before = relays();
    hub.set_only_apps("emulator-5554", vec!["vn.other".into(), "vn.demo.app".into()]);
    for _ in 0..40 {
        get("/both", false).await;
        if saw("/both") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(saw("/both") && relays() == before);
    assert_eq!(apps.lock().last().and_then(|a| a.clone()).as_deref(), Some("vn.demo.app"));

    // The chosen app is installed again and gets a new id, here in another user profile.
    write("packages", "package:vn.third uid:60000\n".into());
    hub.set_only_apps("emulator-5554", vec!["vn.third".into()]);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    write("packages", format!("package:vn.third uid:{}\n", me + 100_000));
    for _ in 0..40 {
        get("/reinstalled", false).await;
        if saw("/reinstalled") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(saw("/reinstalled"), "follows the new id");

    hub.set_only_apps("emulator-5554", vec![]);
    let log = || std::fs::read_to_string(dir.path().join("log")).unwrap();
    until("direct again", || log().trim_end().lines().rev().take(2).any(|l| l.contains("reverse tcp:9797"))).await;
    until("relay is gone", || std::net::TcpStream::connect(("127.0.0.1", port)).is_err()).await;
    hub.shut_down().await;
}

/// The system proxy carries every program; only the followed one may show up.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn follows_one_program_on_this_computer() {
    use tapline::model::{Event, Source, SourceKind};
    use tapline::proxy::OwnBrowser;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let to = server.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = server.accept().await {
            tokio::spawn(async move {
                let mut b = [0u8; 4096];
                let _ = c.read(&mut b).await;
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nhi").await;
            });
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let shown = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let s = shown.clone();
    let sink = move |e| if let Event::Started(f) = e { s.lock().push((f.source.key.to_string(), f.path.clone())) };
    let ca = Arc::new(CertAuthority::load_or_create(dir.path()).unwrap());
    let engine = Engine::new(ca, Options::default(), tokio::runtime::Handle::current(), Arc::new(sink));
    let proxy = engine.listen(Source::new("shared", "This computer", SourceKind::Shared), [127, 0, 0, 1].into(), 0).await.unwrap();
    // A copy of bash under another name, since its process name follows the file name.
    const GET: &str = r#"exec 3<>/dev/tcp/127.0.0.1/$0; printf 'GET http://%s HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n' "$1" >&3
while IFS= read -r line <&3; do :; done; printf %s "$line""#;
    let run = async |program: &std::path::Path, path: String| {
        let args = ["-c", GET, &proxy.port.to_string(), &format!("{to}{path}")];
        let out = tokio::process::Command::new(program).args(args).output().await.unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "hi", "{path}");
    };
    let (browser, other) = (dir.path().join("My Browser Helper"), dir.path().join("updater"));
    std::fs::copy("/bin/bash", &browser).unwrap();
    std::fs::copy("/bin/bash", &other).unwrap();

    let follow = |only| {
        let source = Source::new("browser:My Browser", "My Browser", SourceKind::Browser);
        engine.set_own_browser(Some(OwnBrowser { process: "My Browser".into(), source, only }));
    };
    follow(true);
    let many = (0..12).map(|i| run(&browser, format!("/page{i}")));
    futures_util::future::join_all(many).await;
    run(&other, "/other".into()).await;
    let seen = shown.lock().clone();
    assert_eq!(seen.len(), 12, "{seen:?}");
    assert!(seen.iter().all(|(k, _)| k == "browser:My Browser"), "{seen:?}");

    // With the system proxy on as well, the rest is shown under its own name.
    follow(false);
    run(&other, "/other".into()).await;
    let last = shown.lock().last().cloned().unwrap();
    assert_eq!(last, ("shared".to_owned(), "/other".to_owned()));
}
