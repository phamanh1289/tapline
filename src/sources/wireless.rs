//! Pairs a phone over Wi-Fi with a QR code, the way Android Studio does, and finds it again.
//!
//! The code holds a made-up name and password. Once the phone has scanned it, it announces
//! itself under that name on the local network, and `adb pair` finishes with the password.

use crate::i18n::tl;
use super::cmd::{run, run_for};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Code {
    name: String,
    password: String,
}

impl Code {
    pub fn new() -> Self {
        Self { name: format!("studio-{}", random(10)), password: random(12) }
    }

    /// What the QR code says. The same words as in Android Studio, which the phone expects.
    pub fn text(&self) -> String {
        format!("WIFI:T:ADB;S:{};P:{};;", self.name, self.password)
    }
}

impl Default for Code {
    fn default() -> Self {
        Self::new()
    }
}

/// Letters and digits only: other characters have a meaning in the code.
fn random(n: usize) -> String {
    const SET: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = vec![0u8; n];
    fill(&mut bytes);
    bytes.iter().map(|b| SET[*b as usize % SET.len()] as char).collect()
}

fn fill(out: &mut [u8]) {
    crate::tls_provider().secure_random.fill(out).expect("the system has no random numbers");
}

/// A phone that was paired, found again by the name it announces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Paired {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub name: String,
    pub pairing: bool,
    pub address: String,
}

/// Phones that announce themselves on this network right now.
pub async fn services(adb: &Path) -> Result<Vec<Service>, String> {
    let out = run(adb, &["mdns", "services"]).await.map_err(|e| {
        if e.contains("unknown command") { tl("This adb is too old to find phones on Wi-Fi. Update Android platform tools").to_owned() } else { e }
    })?;
    Ok(parse_services(&out))
}

fn parse_services(out: &str) -> Vec<Service> {
    out.lines()
        .filter_map(|l| {
            // The name may contain spaces, so it is read from the end.
            let mut words = l.trim().rsplitn(3, char::is_whitespace);
            let (address, kind, name) = (words.next()?, words.next()?, words.next()?.trim());
            let pairing = kind.starts_with("_adb-tls-pairing");
            let known = pairing || kind.starts_with("_adb-tls-connect");
            (known && address.contains(':')).then(|| Service { name: name.into(), pairing, address: address.into() })
        })
        .collect()
}

/// Waits until a phone has scanned the code, then pairs with it. Returns its lasting name.
pub async fn wait_for(adb: &Path, code: &Code, mut found: impl FnMut()) -> Result<String, String> {
    loop {
        if let Some(s) = services(adb).await?.into_iter().find(|s| s.pairing && s.name == code.name) {
            found();
            return pair(adb, &s.address, &code.password).await;
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
}

pub async fn pair(adb: &Path, address: &str, password: &str) -> Result<String, String> {
    let out = run_for(adb, &["pair", address, password], Duration::from_secs(30)).await.unwrap_or_else(|e| e);
    // "Successfully paired to 192.168.1.5:37199 [guid=adb-R58M41-x1y2z3]"
    match out.split_once("Successfully paired") {
        Some((_, rest)) => Ok(rest.split_once("[guid=").and_then(|(_, g)| g.split(']').next()).unwrap_or("").to_owned()),
        None => Err(match out.trim() {
            "" => tl("The phone did not answer").into(),
            e if e.to_lowercase().contains("wrong") => tl("The code is wrong or has expired").into(),
            e => e.lines().last().unwrap_or(e).to_owned(),
        }),
    }
}

/// Connects to a paired phone that is on the network. adb usually does this by itself.
pub async fn connect(adb: &Path, id: &str) -> Result<(), String> {
    let list = services(adb).await?;
    let service = list.iter().find(|s| !s.pairing && s.name == id).ok_or(tl("The phone is not on this network"))?;
    // By name first: adb then calls the device the same every time.
    let mut last = String::new();
    for target in [format!("{id}._adb-tls-connect._tcp"), service.address.clone()] {
        let out = run(adb, &["connect", &target]).await?;
        if out.contains("connected to") && !out.contains("failed") {
            return Ok(());
        }
        last = out.trim().to_owned();
    }
    Err(last)
}

/// Whether a device in adb's list is the phone with this lasting name, over Wi-Fi or by cable.
pub fn is_phone(id: &str, serial: &str) -> bool {
    // The name is adb-<serial>-<random>.
    let cable = id.strip_prefix("adb-").and_then(|r| r.rsplit_once('-')).map(|(c, _)| c);
    !id.is_empty() && (serial.starts_with(id) || Some(serial) == cable)
}

pub fn is_wireless(serial: &str) -> bool {
    serial.contains("._adb-tls-connect.") || (serial.contains(':') && !serial.starts_with("emulator"))
}

/// The same phone may be there twice, by cable and over Wi-Fi. Keeps the one in use.
pub fn without_doubles(mut list: Vec<super::android::AdbDevice>, in_use: impl Fn(&str) -> bool) -> Vec<super::android::AdbDevice> {
    let mut drop = vec![];
    for cable in list.iter().filter(|d| d.status == "device" && !is_wireless(&d.serial)) {
        for air in list.iter().filter(|d| d.serial.starts_with(&format!("adb-{}-", cable.serial))) {
            drop.push(if in_use(&air.serial) && !in_use(&cable.serial) { cable.serial.clone() } else { air.serial.clone() });
        }
    }
    list.retain(|d| !drop.contains(&d.serial));
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::android::parse_devices;

    #[test]
    fn reads_what_the_network_offers() {
        let out = "List of discovered mdns services\n\
            studio-abc123\t_adb-tls-pairing._tcp\t192.168.1.5:37199\n\
            adb-R58M41-x1y2z3\t_adb-tls-connect._tcp.\t192.168.1.5:40021\n\
            adb-0A1 (2)\t_adb-tls-connect._tcp\t192.168.1.9:40000\n\
            emulator\t_adb._tcp\t10.0.0.1:5555\n";
        let s = parse_services(out);
        let short: Vec<_> = s.iter().map(|s| (s.name.as_str(), s.pairing, s.address.as_str())).collect();
        assert_eq!(short, [("studio-abc123", true, "192.168.1.5:37199"), ("adb-R58M41-x1y2z3", false, "192.168.1.5:40021"), ("adb-0A1 (2)", false, "192.168.1.9:40000")]);
    }

    #[test]
    fn codes_are_unguessable_and_plain() {
        let (a, b) = (Code::new(), Code::new());
        assert_ne!(a, b);
        let t = a.text();
        assert!(t.starts_with("WIFI:T:ADB;S:studio-") && t.ends_with(";;") && t.matches(';').count() == 4, "{t}");
    }

    #[test]
    fn one_phone_is_shown_once() {
        let list = || parse_devices("R58M41 device model:SM_S911B\nadb-R58M41-x1y2z3._adb-tls-connect._tcp device model:SM_S911B\nadb-77 (2)._adb-tls-connect._tcp device model:Pixel\n");
        assert_eq!(list()[2].serial, "adb-77 (2)._adb-tls-connect._tcp");
        let left = |used: &str| without_doubles(list(), |s| s == used).into_iter().map(|d| d.serial.chars().take(8).collect::<String>()).collect::<Vec<_>>();
        assert_eq!(left(""), ["R58M41", "adb-77 ("]);
        assert_eq!(left("adb-R58M41-x1y2z3._adb-tls-connect._tcp"), ["adb-R58M", "adb-77 ("]);
        assert!(is_phone("adb-R58M41-x1y2z3", "R58M41") && is_phone("adb-R58M41-x1y2z3", "adb-R58M41-x1y2z3._adb-tls-connect._tcp"));
        assert!(!is_phone("adb-R58M41-x1y2z3", "R58M4") && !is_phone("", "R58M41"));
        assert!(is_wireless("192.168.1.5:40021") && !is_wireless("emulator-5554") && !is_wireless("R58M41"));
    }
}
