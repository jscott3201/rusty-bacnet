//! `bacnet sc-check --connect` against a real hub (#2889): after an
//! inventory without errors it dials once and reports what TLS negotiated,
//! or the phase that failed with the connection doctor's hint, in text or
//! in the one JSON document, and exits 0, 5 on a failed dial, or 1 without
//! dialling when the inventory has errors.
#![cfg(feature = "sc-tls")]
#[allow(dead_code)]
mod support;

use std::path::PathBuf;

use bacnet_transport::sc_hub::{ScHub, ScHubHandshakeTimeouts, ScHubTlsConfig};
use rcgen::ExtendedKeyUsagePurpose::{ClientAuth, ServerAuth};
use rustls::pki_types::PrivatePkcs8KeyDer;
use serde_json::Value;
use support::sc::{Leaf, Site};
use support::{Files, Process, bounded, command};

async fn start_hub(tls: ScHubTlsConfig) -> (ScHub, String) {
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
    (hub, url)
}

/// This node's files.
struct Node {
    ca: PathBuf,
    cert: PathBuf,
    key: PathBuf,
}

impl Node {
    fn new(files: &Files, site: &Site, leaf: &Leaf) -> Self {
        Self {
            ca: files.write("site.pem", site.ca.pem()),
            cert: files.write("node.pem", leaf.cert.pem()),
            key: files.write("node.key", leaf.key.serialize_pem()),
        }
    }

    /// `sc-check --connect` to `url`, with every setting it needs.
    fn check(&self, url: &str) -> std::process::Command {
        let mut cmd = command();
        cmd.arg("sc-check")
            .arg("--connect")
            .arg("--sc-ca")
            .arg(&self.ca)
            .arg("--sc-cert")
            .arg(&self.cert)
            .arg("--sc-key")
            .arg(&self.key)
            .args(["--sc-url", url])
            .args(["--sc-vmac", "020000000042"])
            .args(["--sc-device-uuid", "00000000000000000000000000000042"]);
        cmd
    }
}

fn keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = value
        .as_object()
        .unwrap_or_else(|| panic!("not an object: {value}"))
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

/// The document's `connection`, which is there and null: indexing a
/// missing key would read as null too.
fn assert_no_connection(doc: &Value) {
    let document = doc.as_object().expect("a JSON object");
    assert!(document.contains_key("connection"), "{doc}");
    assert!(document["connection"].is_null(), "{doc}");
}

fn json(output: &std::process::Output, status: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(status),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty(), "JSON run wrote stderr");
    serde_json::from_slice(&output.stdout).expect("one JSON document")
}

/// A hub that accepts the node: the connection report beside the
/// inventory, its JSON names pinned, the dial settings applied, and the
/// same report as text.
#[tokio::test]
async fn a_hub_that_accepts_is_reported_and_left() {
    let site = Site::new();
    let (mut hub, url) = start_hub(site.hub_tls_config()).await;
    let files = Files::new();
    let node = Node::new(&files, &site, &site.leaf("cli", ClientAuth, None));

    let output = Process::spawn(
        node.check(&url)
            .args(["--sc-key-exchange", "classical-only"])
            .args(["--sc-peer-chain-limit", "3", "--json"]),
    )
    .output()
    .await;
    let doc = json(&output, 0);
    assert_eq!(doc["outcome"], "completed");
    assert_eq!(doc["summary"]["errors"], 0);
    let connection = &doc["connection"];
    assert_eq!(
        keys(connection),
        [
            "connected",
            "failure",
            "hub_key_pins",
            "hub_name_check",
            "hub_url",
            "peer_chain_limit",
            "tls"
        ]
    );
    assert_eq!(connection["hub_url"], url.as_str());
    assert_eq!(connection["hub_name_check"], "required");
    assert_eq!(connection["hub_key_pins"], 0);
    assert_eq!(connection["peer_chain_limit"], 3);
    assert_eq!(connection["connected"], true);
    assert!(connection["failure"].is_null());
    let tls = &connection["tls"];
    assert_eq!(
        keys(tls),
        [
            "cipher_suite",
            "handshake",
            "hello_retry",
            "key_exchange_fips_fallback",
            "key_exchange_group",
            "key_exchange_kind",
            "key_exchange_policy",
            "key_exchange_policy_note",
            "key_pin",
            "leaf",
            "leaf_authentication",
            "peer_chain_limit",
            "peer_name",
            "peer_signature_scheme",
            "presented",
            "presented_omitted",
            "side",
            "tls_version"
        ]
    );
    // The hub's certificate names the dialled host (#2855).
    assert_eq!(tls["peer_name"], "matched");
    assert_eq!(tls["key_pin"], "none-set");
    assert_eq!(tls["side"], "dialled");
    assert_eq!(tls["tls_version"], "TLS 1.3");
    assert_eq!(tls["key_exchange_policy"], "classical-only");
    assert_eq!(tls["key_exchange_kind"], "classical");
    assert_eq!(keys(&tls["leaf"]), ["public_key", "signature"]);
    // The limit the session was made under, and the scheme the hub signed
    // its handshake with (#2902, #2904).
    assert_eq!(tls["peer_chain_limit"], 3);
    assert_eq!(tls["peer_signature_scheme"], "ecdsa_secp256r1_sha256");

    let output = Process::spawn(node.check(&url).args(["--format", "table"]))
        .output()
        .await;
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8_lossy(&output.stdout);
    let at = text
        .find("SC offline inspection")
        .expect("the inventory first");
    let connected = text
        .find(&format!(
            "\nHub connection: {url}\n  Connected, then disconnected.\n  TLS: TLS 1.3"
        ))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(at < connected, "{text}");
    assert!(text.contains("\n  Policy: prefer-hybrid"), "{text}");
    assert!(
        text.contains("\n  Chain: 4 certificates at most from the peer, "),
        "{text}"
    );
    assert!(
        text.contains("\n  Signature: ecdsa_secp256r1_sha256, the peer's handshake signature\n"),
        "{text}"
    );
    assert!(
        text.contains("\n  Identity: the certificate names the dialled host\n"),
        "{text}"
    );
    assert!(
        !text.contains("Hub name check"),
        "the default is not named: {text}"
    );

    // Each run disconnected: the hub has no client left.
    for _ in 0..200 {
        if hub.status().await.client_count == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(hub.status().await.client_count, 0);
    bounded(hub.stop()).await;
}

/// A hub the dial cannot accept: exit 5, the failed phase and the doctor's
/// hint, here for a chain longer than `--sc-peer-chain-limit`.
#[tokio::test]
async fn a_failed_dial_names_its_phase_and_exits_5() {
    let site = Site::new();
    // The hub presents its own certificate and another site's CA.
    let leaf = site.leaf("127.0.0.1", ServerAuth, None);
    let tls = ScHubTlsConfig::from_der(
        vec![site.ca.der().clone()],
        vec![leaf.cert.der().clone(), Site::new().ca.der().clone()],
        PrivatePkcs8KeyDer::from(leaf.key.serialize_der()).into(),
    )
    .unwrap();
    let (mut hub, url) = start_hub(tls).await;
    let files = Files::new();
    let node = Node::new(&files, &site, &site.leaf("cli", ClientAuth, None));

    let output = Process::spawn(
        node.check(&url)
            .args(["--sc-peer-chain-limit", "1", "--json"]),
    )
    .output()
    .await;
    let doc = json(&output, 5);
    assert_eq!(doc["summary"]["errors"], 0);
    let connection = &doc["connection"];
    assert_eq!(connection["connected"], false);
    assert!(connection["tls"].is_null());
    let failure = &connection["failure"];
    assert_eq!(
        keys(failure),
        [
            "detail",
            "error_code",
            "hint",
            "phase",
            "presented",
            "summary"
        ]
    );
    assert_eq!(failure["phase"], "tls");
    let detail = failure["detail"].as_str().unwrap();
    assert!(
        detail.contains("the peer presented 2 certificates, more than this end's limit of 1"),
        "{detail}"
    );
    let hint = failure["hint"].as_str().unwrap();
    assert!(hint.contains("--sc-peer-chain-limit"), "{hint}");

    let output =
        Process::spawn(
            node.check(&url)
                .args(["--sc-peer-chain-limit", "1", "--format", "table"]),
        )
        .output()
        .await;
    assert_eq!(output.status.code(), Some(5));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("\n  Failed at TLS: "), "{text}");
    assert!(
        text.contains("URL passed, DNS passed, TCP passed, TLS failed, WebSocket not reached"),
        "{text}"
    );
    assert!(text.contains("\n  Hint: "), "{text}");
    bounded(hub.stop()).await;
}

/// An inventory with errors stops before the dial: exit 1, and no
/// connection in the report.
#[tokio::test]
async fn an_inventory_with_errors_is_not_dialled() {
    let site = Site::new();
    let files = Files::new();
    let expired = site.leaf("cli", ClientAuth, Some((2000, 2001)));
    let node = Node::new(&files, &site, &expired);
    // Nothing listens there: a dial would fail with exit 5, not 1.
    let url = "wss://127.0.0.1:9";
    let doc = json(
        &Process::spawn(node.check(url).arg("--json")).output().await,
        1,
    );
    assert!(doc["summary"]["errors"].as_u64().unwrap() > 0);
    assert_no_connection(&doc);
    let output = Process::spawn(node.check(url).args(["--format", "table"]))
        .output()
        .await;
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("Hub connection: not dialled, since the inventory has errors"),
        "{text}"
    );
}

/// Without `--connect` the document carries the key all the same, null.
#[tokio::test]
async fn an_offline_report_carries_a_null_connection() {
    let site = Site::new();
    let files = Files::new();
    let node = Node::new(&files, &site, &site.leaf("cli", ClientAuth, None));
    let mut cmd = command();
    cmd.args(["sc-check", "--json", "--sc-cert"])
        .arg(&node.cert)
        .arg("--sc-ca")
        .arg(&node.ca)
        .arg("--sc-key")
        .arg(&node.key);
    let doc = json(&Process::spawn(&mut cmd).output().await, 0);
    assert_eq!(doc["outcome"], "completed");
    assert_no_connection(&doc);
}

/// `--connect` needs the dial's settings, takes only those, and does not
/// take `--at-unix`; offline, the dial's settings point at `--connect`.
#[tokio::test]
async fn connect_takes_the_dial_settings_and_nothing_else() {
    let site = Site::new();
    let files = Files::new();
    let node = Node::new(&files, &site, &site.leaf("cli", ClientAuth, None));
    let usage = async |cmd: &mut std::process::Command, expected: &str| {
        let output = Process::spawn(cmd).output().await;
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected), "{stderr}");
    };
    let mut missing = command();
    missing
        .args(["sc-check", "--connect", "--sc-cert"])
        .arg(&node.cert)
        .arg("--sc-ca")
        .arg(&node.ca);
    usage(
        &mut missing,
        "missing: --sc-key, --sc-url, --sc-vmac, --sc-device-uuid",
    )
    .await;
    for flag in [
        vec!["--sc"],
        vec!["--timeout", "1000"],
        vec!["--sc-failover-url", "wss://127.0.0.1:10"],
        vec!["--sc-reconnect"],
    ] {
        usage(
            node.check("wss://127.0.0.1:9").args(&flag),
            &format!("{} is not used by sc-check --connect", flag[0]),
        )
        .await;
    }
    usage(
        node.check("wss://127.0.0.1:9").args(["--at-unix", "0"]),
        "cannot be used with",
    )
    .await;
    let mut offline = command();
    offline
        .args(["sc-check", "--sc-cert"])
        .arg(&node.cert)
        .args(["--sc-peer-chain-limit", "3"]);
    usage(&mut offline, "add --connect to dial the hub").await;
}
