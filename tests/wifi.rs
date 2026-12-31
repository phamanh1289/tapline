//! Pairing over Wi-Fi, debug apps and the watcher on the phone. The scripts for the phone run
//! in a real shell, with small stand-ins for Android's own commands. A phone runs Linux, so this does too.
#![cfg(target_os = "linux")]

use parking_lot::Mutex;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tapline::ca::CertAuthority;
use tapline::model::Event;
use tapline::proxy::{Engine, Options};
use tapline::sources::{Hub, Link, Pairing, android};

const ID: &str = "adb-R58M41-x1y2z3";

const ADB: &str = r#"#!/bin/sh
D="$(cd "$(dirname "$0")" && pwd)"; export D
echo "$*" >> "$D/log"
case "$1" in
  devices) echo "List of devices attached"; [ -f "$D/connected" ] && echo "adb-R58M41-x1y2z3._adb-tls-connect._tcp $(cat "$D/connected") model:Pixel_9"; exit 0;;
  mdns) echo "List of discovered mdns services"
    [ -f "$D/scanned" ] && printf '%s\t_adb-tls-pairing._tcp\t192.168.1.5:37199\n' "$(cat "$D/scanned")"
    [ -f "$D/near" ] && printf 'adb-R58M41-x1y2z3\t_adb-tls-connect._tcp\t192.168.1.5:40021\n'; exit 0;;
  pair) [ "$3" = "$(cat "$D/password")" ] || { echo "Failed: Wrong password"; exit 1; }
    rm -f "$D/scanned"; touch "$D/near"; echo "Successfully paired to $2 [guid=adb-R58M41-x1y2z3]"; exit 0;;
  connect) [ -f "$D/near" ] && { echo device > "$D/connected"; echo "connected to $2"; } || echo "failed to connect to $2"; exit 0;;
  disconnect) rm -f "$D/connected"; exit 0;;
esac
[ "$(cat "$D/connected" 2>/dev/null)" = device ] || { echo "error: device offline" >&2; exit 1; }
shift 2
case "$1" in
  push) cp "$2" "$D/tmp/${3##*/}"; exit;;
  shell) PATH="$D/bin:$PATH" exec sh -c "$(printf '%s' "$2" | sed "s#/data/local/tmp#$D/tmp#g; s#/data/data#$D/data#g; s#sleep 5#sleep 0.1#g")";;
esac
exit 0
"#;

/// Android's commands, as far as the scripts use them.
const COMMANDS: [(&str, &str); 6] = [
    ("getprop", r#"case "$1" in ro.product.cpu.abilist) echo x86_64,x86;; ro.boot*) echo;; *manufacturer) echo Google;; *model) echo Pixel 9;; *release) echo 16;; esac"#),
    ("settings", r#"case "$1" in get) cat "$D/proxy" 2>/dev/null || echo null;; put) echo "$4" > "$D/proxy";; esac"#),
    ("ps", r#"echo "  PID USER NAME"; echo "$(cat "$D/pid") u0_a1 vn.example.debug"; echo "$(cat "$D/pid") u0_a2 vn.shop.release"; echo "1 root init""#),
    // Only debuggable apps let anybody in.
    ("run-as", r#"[ "$1" = vn.example.debug ] || { echo "run-as: package not debuggable: $1" >&2; exit 1; }; shift; cd "$D/data/vn.example.debug" && exec "$@""#),
    ("logcat", r#"case "$*" in *events*) while sleep 0.05; do [ -f "$D/start" ] && { cat "$D/start"; rm "$D/start"; }; done;; *) sleep 60;; esac"#),
    // An app that has only just started cannot answer yet.
    ("am", r#"echo "$2 $3" >> "$D/attached"; n=$(wc -l < "$D/attached"); [ "$n" -ge 2 ] || { echo "Error: no process"; exit 1; }
so=${3%%=*}; pem=${3#*=}; [ -r "$so" ] && grep -q "BEGIN CERTIFICATE" "$pem" && echo ok > "$pem.result""#),
];

struct Phone {
    dir: tempfile::TempDir,
    app: std::process::Child,
}

impl Drop for Phone {
    fn drop(&mut self) {
        let _ = self.app.kill();
        let _ = self.app.wait();
    }
}

impl Phone {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let script = |path: &str, text: &str| {
            std::fs::write(d.join(path), text).unwrap();
            std::fs::set_permissions(d.join(path), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        for sub in ["bin", "tmp", "data/vn.example.debug", "home"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        script("adb", ADB);
        for (name, text) in COMMANDS {
            script(&format!("bin/{name}"), &format!("#!/bin/sh\n{text}\n"));
        }
        let app = std::process::Command::new("sleep").arg("120").spawn().unwrap();
        std::fs::write(d.join("pid"), app.id().to_string()).unwrap();
        Self { dir, app }
    }
    fn path(&self) -> &Path {
        self.dir.path()
    }
    fn write(&self, name: &str, text: &str) {
        // Appears complete: the stand-ins look for it all the time.
        std::fs::write(self.path().join("new"), text).unwrap();
        std::fs::rename(self.path().join("new"), self.path().join(name)).unwrap();
    }
    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path().join(name)).unwrap_or_default().trim().to_owned()
    }
    fn hub(&self) -> (Hub, Arc<Mutex<Vec<Event>>>) {
        let events = Arc::new(Mutex::new(vec![]));
        let sink = events.clone();
        let home = self.path().join("home");
        let ca = Arc::new(CertAuthority::load_or_create(&home).unwrap());
        let engine = Engine::new(ca, Options::default(), tokio::runtime::Handle::current(), Arc::new(move |e| sink.lock().push(e)));
        (Hub::new(engine, home, self.path().join("adb").display().to_string(), || {}), events)
    }
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..600 {
        if ok() {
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
async fn scanning_the_code_is_all_there_is_to_do() {
    let phone = Phone::new();
    let (hub, events) = phone.hub();
    hub.start_pairing();
    let Pairing::Waiting(text) = hub.view().pairing else { panic!("no code") };
    // The phone reads both parts from the code and announces itself by the name.
    let part = |k: &str| text.split(';').find_map(|p| p.split_once(k).map(|(_, v)| v.to_owned())).unwrap();
    phone.write("password", &part("P:"));
    phone.write("scanned", &part("S:"));
    until("paired", || hub.view().pairing == Pairing::Done("Google Pixel 9".into())).await;
    until("inspected", || link(&hub) == Some(Link::On)).await;
    assert_eq!(phone.read("proxy"), "127.0.0.1:9797");
    assert!(phone.read("home/phones.json").contains(ID));

    // The debug app that ran already trusts us, the other one was left alone.
    let serial = hub.view().devices[0].serial.clone();
    until("trusted", || hub.view().trusting.get(&serial).is_some_and(|l| l == &["vn.example.debug"])).await;
    let left: Vec<_> = std::fs::read_dir(phone.path().join("data/vn.example.debug/code_cache")).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
    assert!(left.len() == 1 && left[0].ends_with(".so"), "{left:?}");
    // It is opened again, as another process.
    let mut second = std::process::Command::new("sleep").arg("60").spawn().unwrap();
    phone.write("start", &format!("[0,{},10001,vn.example.debug,activity,x]\n[0,77,10002,vn.shop.release,activity,x]\n", second.id()));
    until("second start", || phone.read("attached").contains(&second.id().to_string())).await;
    let _ = (second.kill(), second.wait());
    assert!(!phone.read("attached").contains("77 "), "only debug apps");
    assert!(!events.lock().iter().any(|e| matches!(e, Event::Notice(n) if n.error)));

    // Out of reach, and back: nobody has to do anything.
    std::fs::remove_file(phone.path().join("near")).unwrap();
    phone.write("connected", "offline");
    until("lost", || link(&hub) == Some(Link::Waiting)).await;
    phone.write("proxy", ":0");
    phone.write("near", "");
    until("back", || link(&hub) == Some(Link::On) && phone.read("proxy") == "127.0.0.1:9797").await;
    hub.shut_down().await;
    assert_eq!(phone.read("proxy"), ":0");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_code_is_explained() {
    let phone = Phone::new();
    phone.write("password", "123456");
    let (hub, _) = phone.hub();
    hub.pair_with_code("192.168.1.5:37199", "000000");
    until("refused", || matches!(hub.view().pairing, Pairing::Failed(_))).await;
    assert_eq!(hub.view().pairing, Pairing::Failed("The code is wrong or has expired".into()));
    hub.pair_with_code(" 192.168.1.5:37199 ", "123456");
    until("paired", || matches!(hub.view().pairing, Pairing::Done(_))).await;
    hub.stop_pairing();
    assert_eq!(hub.view().pairing, Pairing::Idle);
    hub.forget_phone(ID);
    until("forgotten", || hub.view().paired.is_empty() && phone.read("log").contains("disconnect adb-R58M41")).await;
    hub.shut_down().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_phone_gets_its_network_back() {
    let phone = Phone::new();
    phone.write("connected", "device");
    let (adb, serial) = (phone.path().join("adb"), "x");
    let port = android::way_back(true);
    let here = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    phone.write("proxy", "127.0.0.1:9797");
    android::guard(&adb, serial, port, "proxy.office:3128").await.unwrap();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(phone.read("proxy"), "127.0.0.1:9797", "untouched while we are there");
    drop(here);
    until("restored", || phone.read("proxy") == "proxy.office:3128").await;
    assert!(!phone.path().join("tmp/tapline-guard").exists());

    // Turned off in the normal way, it ends without touching anything.
    let here = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    phone.write("proxy", "127.0.0.1:9797");
    android::guard(&adb, serial, port, "").await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    android::disable(&adb, serial, "other:1").await.unwrap();
    drop(here);
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(phone.read("proxy"), "other:1");
}
