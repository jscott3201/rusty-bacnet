//! `--sc-hub-name-check` and `--sc-hub-key-pin` against a real hub (#2855).
//! The hub's certificate is from the site CA but names another host than
//! the one dialled. The default refuses it on the name; off lets it through
//! with a warning; a pin, taken from the hub's certificate file with offline
//! `sc-check`, must then match; and a pin never stands in for the name.
#![cfg(feature = "sc-tls")]
#[allow(dead_code)]
mod support;

use bacnet_transport::sc_hub::{ScHub, ScHubHandshakeTimeouts, ScHubTlsConfig};
use rcgen::ExtendedKeyUsagePurpose::{ClientAuth, ServerAuth};
use rustls::pki_types::PrivatePkcs8KeyDer;
use support::sc::{Leaf, Site, cli, read};
use support::{Files, Process, bounded, command, failure};

/// The line a `-v` run logs once the hub connection is up.
const CONNECTED: &str = "SC: hub connection over";
/// A pin no key here has.
const STRANGER: &str =
    "spki-sha256:abababababababababababababababababababababababababababababababab";

/// A hub whose certificate names `hub.elsewhere.example`, dialled at
/// 127.0.0.1.
async fn start_hub(site: &Site) -> (ScHub, String, Leaf) {
    let leaf = site.leaf("hub.elsewhere.example", ServerAuth, None);
    let tls = ScHubTlsConfig::from_der(
        vec![site.ca.der().clone()],
        vec![leaf.cert.der().clone()],
        PrivatePkcs8KeyDer::from(leaf.key.serialize_der()).into(),
    )
    .unwrap();
    let hub = bounded(ScHub::start_with_tls_config(
        "127.0.0.1:0",
        tls,
        [2, 0, 0, 0, 0, 9],
        [9; 16],
        ScHubHandshakeTimeouts::default(),
    ))
    .await
    .unwrap();
    let url = format!("wss://{}", hub.local_addr().unwrap());
    (hub, url, leaf)
}

/// The hub's pin as offline `sc-check` prints it from the certificate file.
async fn pin_of(files: &Files, leaf: &Leaf) -> String {
    let hub_pem = files.write("hub.pem", leaf.cert.pem());
    let mut cmd = command();
    cmd.args(["sc-check", "--json", "--sc-cert"]).arg(&hub_pem);
    let output = Process::spawn(&mut cmd).output().await;
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let pin = doc["inspection"]["certificates"][0]["spki_sha256"]
        .as_str()
        .unwrap_or_else(|| panic!("{doc}"))
        .to_owned();
    assert!(pin.starts_with("spki-sha256:"), "{pin}");
    pin
}

#[tokio::test]
async fn the_check_and_the_pins_reach_the_handshake() {
    let site = Site::new();
    let (mut hub, url, hub_leaf) = start_hub(&site).await;
    let files = Files::new();
    let ca = files.write("site.pem", site.ca.pem());
    let node = site.leaf("cli", ClientAuth, None);
    let pin = pin_of(&files, &hub_leaf).await;
    let run = async |flags: &[&str]| {
        let mut cmd = cli(&files, &url, &node);
        cmd.arg("--sc-ca").arg(&ca).arg("-v").args(flags);
        // No device answers the read; only the dial matters here.
        Process::spawn(read(&mut cmd)).output().await
    };

    // The default refuses the hub on the name, and says the setting did.
    for flags in [&[][..], &["--sc-hub-name-check", "required"]] {
        let refused = run(flags).await;
        failure(&refused, "(this node's hub name check is required)");
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(!stderr.contains(CONNECTED), "{flags:?}: {stderr}");
    }
    // A pin does not stand in for the name.
    let refused = run(&["--sc-hub-key-pin", &pin]).await;
    failure(&refused, "(this node's hub name check is required)");

    // Off with no pin: connected, warned before the dial and on it.
    let output = run(&["--sc-hub-name-check", "off"]).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(CONNECTED), "{stderr}");
    assert!(stderr.contains("Hub name check off:"), "{stderr}");
    assert!(stderr.contains("No key pin:"), "{stderr}");
    assert!(
        stderr.contains("hub name check off; the certificate does not name 127.0.0.1"),
        "{stderr}"
    );

    // Off with the hub's pin: connected, and the pin warning is gone.
    let output = run(&["--sc-hub-name-check", "off", "--sc-hub-key-pin", &pin]).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(CONNECTED), "{stderr}");
    assert!(!stderr.contains("No key pin:"), "{stderr}");
    assert!(stderr.contains("the hub's key matched a pin"), "{stderr}");

    // Off with another pin: refused on the key, which is named.
    let refused = run(&["--sc-hub-name-check", "off", "--sc-hub-key-pin", STRANGER]).await;
    failure(
        &refused,
        &format!("its key ({pin}) matches none of this node's 1 hub key pins"),
    );
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!stderr.contains(CONNECTED), "{stderr}");
    hub.stop().await;
}

/// `sc-check --connect` takes both settings and reports what the dial
/// learned: the doctor's hint on a name miss, and the identity outcomes
/// when the check is off.
#[tokio::test]
async fn sc_check_connect_reports_the_hub_check() {
    let site = Site::new();
    let (mut hub, url, hub_leaf) = start_hub(&site).await;
    let files = Files::new();
    let node = site.leaf("cli", ClientAuth, None);
    let pin = pin_of(&files, &hub_leaf).await;
    let check = |flags: &[&str]| {
        let mut cmd = command();
        cmd.args(["sc-check", "--connect", "--json", "--sc-ca"])
            .arg(files.write("site.pem", site.ca.pem()))
            .arg("--sc-cert")
            .arg(files.write("node.pem", node.cert.pem()))
            .arg("--sc-key")
            .arg(files.write("node.key", node.key.serialize_pem()))
            .args(["--sc-url", &url])
            .args(["--sc-vmac", "020000000043"])
            .args(["--sc-device-uuid", "00000000000000000000000000000043"])
            .args(flags);
        cmd
    };
    let json = |output: &std::process::Output, status: i32| -> serde_json::Value {
        assert_eq!(
            output.status.code(),
            Some(status),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };

    let doc = json(&Process::spawn(&mut check(&[])).output().await, 5);
    let connection = &doc["connection"];
    assert_eq!(connection["hub_name_check"], "required");
    let failure = &connection["failure"];
    assert_eq!(failure["summary"], "hub certificate is for another host");
    let hint = failure["hint"].as_str().unwrap();
    assert!(hint.contains("never from a refused dial"), "{hint}");

    let off = ["--sc-hub-name-check", "off"];
    let doc = json(&Process::spawn(&mut check(&off)).output().await, 0);
    let connection = &doc["connection"];
    assert_eq!(connection["hub_name_check"], "off");
    assert_eq!(connection["hub_key_pins"], 0);
    assert_eq!(connection["tls"]["peer_name"], "not-matched");
    assert_eq!(connection["tls"]["key_pin"], "none-set");

    let pinned = ["--sc-hub-name-check", "off", "--sc-hub-key-pin", &pin];
    let doc = json(&Process::spawn(&mut check(&pinned)).output().await, 0);
    let connection = &doc["connection"];
    assert_eq!(connection["hub_key_pins"], 1);
    assert_eq!(connection["tls"]["key_pin"], "matched");

    let stranger = ["--sc-hub-name-check", "off", "--sc-hub-key-pin", STRANGER];
    let doc = json(&Process::spawn(&mut check(&stranger)).output().await, 5);
    let failure = &doc["connection"]["failure"];
    assert_eq!(failure["summary"], "hub key matches no pin");
    assert!(
        failure["hint"].as_str().unwrap().contains(&pin),
        "{failure}"
    );
    hub.stop().await;
}
