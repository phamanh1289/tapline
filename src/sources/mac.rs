//! macOS system proxy, login keychain and iOS Simulator.

use super::cmd::run;
use serde::{Deserialize, Serialize};
use std::path::Path;

const NETWORKSETUP: &str = "/usr/sbin/networksetup";

/// Proxy settings of one network service (Wi-Fi, Ethernet...) before we changed them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedProxy {
    pub service: String,
    pub web: ProxyState,
    pub secure: ProxyState,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProxyState {
    pub on: bool,
    pub host: String,
    pub port: u16,
}

pub fn parse_services(out: &str) -> Vec<String> {
    // The first line explains that an asterisk marks disabled services.
    out.lines().skip(1).filter(|l| !l.starts_with('*') && !l.trim().is_empty()).map(str::to_owned).collect()
}

pub fn parse_proxy(out: &str) -> ProxyState {
    let get = |key: &str| {
        out.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')).map(|v| v.trim().to_owned()).unwrap_or_default()
    };
    ProxyState { on: get("Enabled") == "Yes", host: get("Server"), port: get("Port").parse().unwrap_or(0) }
}

async fn ns(args: &[&str]) -> Result<String, String> {
    run(Path::new(NETWORKSETUP), args).await
}

pub async fn read_proxies() -> Result<Vec<SavedProxy>, String> {
    let mut saved = vec![];
    for service in parse_services(&ns(&["-listallnetworkservices"]).await?) {
        let web = parse_proxy(&ns(&["-getwebproxy", &service]).await?);
        let secure = parse_proxy(&ns(&["-getsecurewebproxy", &service]).await?);
        saved.push(SavedProxy { service, web, secure });
    }
    Ok(saved)
}

pub async fn set_proxies(services: &[SavedProxy], port: u16) -> Result<(), String> {
    let port = port.to_string();
    for s in services {
        ns(&["-setwebproxy", &s.service, "127.0.0.1", &port]).await?;
        ns(&["-setsecurewebproxy", &s.service, "127.0.0.1", &port]).await?;
    }
    Ok(())
}

pub async fn restore_proxies(saved: &[SavedProxy]) -> Result<(), String> {
    let mut result = Ok(());
    for s in saved {
        for (set, state, p) in [
            ("-setwebproxy", "-setwebproxystate", &s.web),
            ("-setsecurewebproxy", "-setsecurewebproxystate", &s.secure),
        ] {
            let r = async {
                if !p.host.is_empty() {
                    ns(&[set, &s.service, &p.host, &p.port.to_string()]).await?;
                }
                ns(&[state, &s.service, if p.on { "on" } else { "off" }]).await
            }
            .await;
            // Keep going: one failing service must not leave the others pointing at us.
            if let Err(e) = r {
                result = Err(e);
            }
        }
    }
    result
}

/// Asks macOS to trust the CA for this user. The system shows its own password prompt.
pub async fn trust_cert(pem: &Path) -> Result<(), String> {
    let keychain = super::cmd::home().join("Library/Keychains/login.keychain-db");
    let args = ["add-trusted-cert", "-r", "trustRoot", "-k", &keychain.to_string_lossy(), &pem.to_string_lossy()].map(str::to_owned);
    super::cmd::run_for(Path::new("/usr/bin/security"), &args, std::time::Duration::from_secs(180)).await.map(|_| ())
}

/// Whether this account already trusts the certificate.
pub async fn trusts_cert(pem: &Path) -> bool {
    let args = ["verify-cert", "-l", "-L", "-c", &pem.to_string_lossy()].map(str::to_owned);
    run(Path::new("/usr/bin/security"), &args).await.is_ok()
}

pub async fn untrust_cert(pem: &Path) -> Result<(), String> {
    let args = ["remove-trusted-cert".to_owned(), pem.to_string_lossy().into_owned()];
    super::cmd::run_for(Path::new("/usr/bin/security"), &args, std::time::Duration::from_secs(180)).await.map(|_| ())
}

/// Takes the certificate out of the keychain. Without that it stays there, although not trusted.
pub async fn forget_cert(pem: &Path) {
    use x509_parser::prelude::*;
    let Ok(text) = std::fs::read(pem) else { return };
    let Ok((_, file)) = parse_x509_pem(&text) else { return };
    let name = file.parse_x509().ok().and_then(|c| c.subject().iter_common_name().next()?.as_str().ok().map(str::to_owned));
    if let Some(name) = name.filter(|n| n.starts_with("Tapline CA ")) {
        let _ = run(Path::new("/usr/bin/security"), &["delete-certificate", "-c", &name]).await;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Simulator {
    pub udid: String,
    pub name: String,
    pub runtime: String,
}

pub fn parse_simulators(json: &str) -> Vec<Simulator> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let Some(runtimes) = v["devices"].as_object() else { return vec![] };
    runtimes
        .iter()
        .flat_map(|(runtime, devices)| {
            let runtime = runtime.rsplit('.').next().unwrap_or("").replacen('-', " ", 1).replace('-', ".");
            devices.as_array().into_iter().flatten().filter(|d| d["state"] == "Booted").filter_map(move |d| {
                Some(Simulator { udid: d["udid"].as_str()?.into(), name: d["name"].as_str()?.into(), runtime: runtime.clone() })
            })
        })
        .collect()
}

pub async fn simulators() -> Result<Vec<Simulator>, String> {
    run(Path::new("/usr/bin/xcrun"), &["simctl", "list", "devices", "booted", "-j"]).await.map(|o| parse_simulators(&o))
}

pub async fn trust_in_simulator(udid: &str, pem: &Path) -> Result<(), String> {
    run(Path::new("/usr/bin/xcrun"), &["simctl", "keychain", udid, "add-root-cert", &pem.to_string_lossy()]).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_networksetup() {
        let s = parse_services("An asterisk (*) denotes that a network service is disabled.\nWi-Fi\n*Bluetooth PAN\nUSB 10/100 LAN\n");
        assert_eq!(s, ["Wi-Fi", "USB 10/100 LAN"]);
        let p = parse_proxy("Enabled: Yes\nServer: corp\nPort: 3128\nAuthenticated Proxy Enabled: 0\n");
        assert_eq!(p, ProxyState { on: true, host: "corp".into(), port: 3128 });
        assert_eq!(parse_proxy("Enabled: No\nServer: \nPort: 0\n"), ProxyState::default());
    }

    #[test]
    fn parses_simctl() {
        let s = parse_simulators(r#"{"devices":{"com.apple.CoreSimulator.SimRuntime.iOS-26-1":[{"udid":"A","name":"iPhone 17","state":"Booted"},{"udid":"B","name":"x","state":"Shutdown"}]}}"#);
        assert_eq!(s, [Simulator { udid: "A".into(), name: "iPhone 17".into(), runtime: "iOS 26.1".into() }]);
    }
}
