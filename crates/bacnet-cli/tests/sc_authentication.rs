//! `--sc-authentication` against real hubs (#2872): an ML-DSA node under
//! `ml-dsa-required` connects to an ML-DSA hub and the report names the
//! policy; a classical hub is refused with the hint that names both
//! policies; classical files are refused before any dial; and the pairing
//! with `--sc-key-exchange` is refused as a usage error.
#![cfg(feature = "sc-tls")]
#[allow(dead_code)]
mod support;

use std::path::PathBuf;

use bacnet_test_pki::{Ca, KeyAlg, Leaf, Spec, Usage};
use bacnet_transport::sc::{ScAuthenticationPolicy, ScKeyExchangePolicy};
use bacnet_transport::sc_hub::{ScHub, ScHubHandshakeTimeouts, ScHubTlsConfig};
use serde_json::Value;
use support::{Files, Process, bounded, command};

const NEVER_LOWER: &str = "A failed handshake is never by itself a reason to lower the policy.";

/// A site whose CA and every leaf have keys of one algorithm.
struct Site {
    ca: Ca,
    alg: KeyAlg,
}

impl Site {
    fn new(alg: KeyAlg) -> Self {
        Self {
            ca: Ca::root(Spec::new().key(alg)),
            alg,
        }
    }

    fn leaf(&self, name: &str, usage: Usage) -> Leaf {
        self.ca.leaf(Spec::names([name]).usage(usage).key(self.alg))
    }

    fn hub_tls(&self) -> ScHubTlsConfig {
        let hub = self.leaf("127.0.0.1", Usage::ServerAuth);
        ScHubTlsConfig::from_der(vec![self.ca.der()], hub.chain(), hub.key().der()).unwrap()
    }
}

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

/// An ML-DSA-65 hub under `hybrid-required` and `ml-dsa-required`.
async fn ml_dsa_hub(site: &Site) -> (ScHub, String) {
    let tls = site
        .hub_tls()
        .with_key_exchange_policy(ScKeyExchangePolicy::HybridRequired)
        .unwrap()
        .with_authentication_policy(ScAuthenticationPolicy::MlDsaRequired)
        .unwrap();
    start_hub(tls).await
}

/// This node's files.
struct Node {
    ca: PathBuf,
    cert: PathBuf,
    key: PathBuf,
}

impl Node {
    fn new(files: &Files, site: &Site) -> Self {
        let leaf = site.leaf("cli", Usage::ClientAuth);
        Self {
            ca: files.write("site.pem", site.ca.pem()),
            cert: files.write("node.pem", leaf.pem()),
            key: files.write("node.key", leaf.key().pem()),
        }
    }

    /// The command with this node's files and identity after `before`.
    fn command(&self, before: &[&str], url: &str) -> std::process::Command {
        let mut cmd = command();
        cmd.args(before)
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

    /// `sc-check --connect` to `url`.
    fn check(&self, url: &str) -> std::process::Command {
        self.command(&["sc-check", "--connect"], url)
    }
}

fn json(output: &std::process::Output, status: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(status),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("one JSON document")
}

const REQUIRED: [&str; 4] = [
    "--sc-key-exchange",
    "hybrid-required",
    "--sc-authentication",
    "ml-dsa-required",
];

/// The flag reaches the handshake: an ML-DSA-65 node dials an ML-DSA-65
/// hub under the policy, the files are reported as fitting it, and the
/// connection names the policy in JSON and in text. A CLI that dropped the
/// flag would report `any-supported`.
#[tokio::test]
async fn an_ml_dsa_node_connects_under_the_policy_and_reports_it() {
    let site = Site::new(KeyAlg::MlDsa65);
    let (mut hub, url) = ml_dsa_hub(&site).await;
    let files = Files::new();
    let node = Node::new(&files, &site);

    let output = Process::spawn(node.check(&url).args(REQUIRED).arg("--json"))
        .output()
        .await;
    let doc = json(&output, 0);
    assert_eq!(doc["summary"]["errors"], 0, "{doc}");
    let codes: Vec<&str> = doc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["code"].as_str().unwrap())
        .collect();
    assert!(codes.contains(&"authentication.fits_policy"), "{codes:?}");
    // The node's certificate is for client authentication alone, and the
    // TLS library verified its chain up to the site CA in that role.
    assert!(
        codes.contains(&"authentication.accepted_as_client"),
        "{codes:?}"
    );
    // With that verdict the certificate path is no longer unassessed; the
    // rest of the list stands.
    assert_eq!(
        doc["unassessed"],
        serde_json::json!([
            "issuer_authorization",
            "peer_name_matching",
            "revocation",
            "remote_acceptance"
        ]),
        "{doc}"
    );
    let connection = &doc["connection"];
    assert_eq!(connection["connected"], true, "{doc}");
    assert_eq!(connection["authentication_policy"], "ml-dsa-required");
    let tls = &connection["tls"];
    assert_eq!(tls["authentication_policy"], "ml-dsa-required");
    assert!(
        tls["authentication_policy_note"]
            .as_str()
            .unwrap()
            .starts_with("not the default"),
        "{tls}"
    );
    assert_eq!(tls["key_exchange_policy"], "hybrid-required");
    assert_eq!(tls["peer_signature_scheme"], "mldsa65");
    assert_eq!(tls["leaf"]["public_key"], "ML-DSA-65");

    let output = Process::spawn(node.check(&url).args(REQUIRED).args(["--format", "table"]))
        .output()
        .await;
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("Auth: ml-dsa-required [!] not the default"),
        "{text}"
    );
    assert!(text.contains("authentication.fits_policy"), "{text}");

    // The same hub and files without the flag: the default policy, and no
    // line for it.
    let output = Process::spawn(
        node.check(&url)
            .args(["--sc-key-exchange", "hybrid-required"])
            .arg("--json"),
    )
    .output()
    .await;
    let doc = json(&output, 0);
    assert_eq!(doc["connection"]["authentication_policy"], "any-supported");
    assert_eq!(
        doc["connection"]["tls"]["authentication_policy"],
        "any-supported"
    );
    assert!(doc["connection"]["tls"]["authentication_policy_note"].is_null());
    hub.stop().await;
}

/// A classical hub cannot answer an offer of ML-DSA schemes alone: the
/// dial fails in TLS, and both `sc-check --connect` and a one-shot command
/// print the hint that names both policies and never a lower one.
#[tokio::test]
async fn a_classical_hub_is_refused_with_the_hint() {
    let classical = Site::new(KeyAlg::P256);
    let (mut hub, url) = start_hub(classical.hub_tls()).await;
    let site = Site::new(KeyAlg::MlDsa65);
    let files = Files::new();
    let node = Node::new(&files, &site);

    let output = Process::spawn(node.check(&url).args(REQUIRED).arg("--json"))
        .output()
        .await;
    let doc = json(&output, 5);
    let connection = &doc["connection"];
    assert_eq!(connection["connected"], false, "{doc}");
    assert_eq!(connection["authentication_policy"], "ml-dsa-required");
    let failure = &connection["failure"];
    assert_eq!(failure["phase"], "tls", "{failure}");
    assert_eq!(
        failure["summary"],
        "authentication refused under policy ml-dsa-required"
    );
    let hint = failure["hint"].as_str().unwrap();
    assert!(
        hint.starts_with(
            "Authentication policy ml-dsa-required, with key-exchange policy hybrid-required: "
        ),
        "{hint}"
    );
    assert!(hint.contains("ML-DSA-65 or ML-DSA-87"), "{hint}");
    assert!(hint.ends_with(NEVER_LOWER), "{hint}");
    for lower in ["any-supported", "prefer-hybrid", "classical-only"] {
        assert!(!hint.contains(lower), "{hint}");
    }

    let mut read = node.command(&["--sc", "--json", "--timeout", "1000"], &url);
    read.args(REQUIRED)
        .args(["read", "2.0.0.0:1", "dev:123", "object-name"]);
    let output = Process::spawn(&mut read).output().await;
    hub.stop().await;
    support::failure(&output, "Authentication policy ml-dsa-required, with");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(NEVER_LOWER), "{stderr}");
    assert!(!stderr.contains("any-supported"), "{stderr}");
}

/// Classical files under the policy never reach a hub: offline the
/// inventory names the file that is outside the policy and exits 1, and
/// with `--connect` nothing is dialled.
#[tokio::test]
async fn classical_files_are_refused_before_any_dial() {
    let site = Site::new(KeyAlg::P256);
    let files = Files::new();
    let node = Node::new(&files, &site);

    let mut offline = command();
    offline
        .args(["--sc-authentication", "ml-dsa-required", "sc-check"])
        .arg("--sc-ca")
        .arg(&node.ca)
        .arg("--sc-cert")
        .arg(&node.cert)
        .arg("--sc-key")
        .arg(&node.key)
        .arg("--json");
    let output = Process::spawn(&mut offline).output().await;
    let doc = json(&output, 1);
    let outside: Vec<&Value> = doc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|diagnostic| diagnostic["code"] == "authentication.outside_policy")
        .collect();
    assert_eq!(outside.len(), 1, "{doc}");
    assert_eq!(outside[0]["severity"], "error");
    assert!(
        outside[0]["message"]
            .as_str()
            .unwrap()
            .contains("ml-dsa-required"),
        "{doc}"
    );
    // The TLS library refuses the chain under the policy too, and the two
    // sort with the inventory's diagnostics: identity, then peer trust.
    let order: Vec<(&str, &str)> = doc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["role"].as_str().unwrap_or("none"),
                diagnostic["code"].as_str().unwrap(),
            )
        })
        .collect();
    let place = |code| order.iter().position(|(_, found)| *found == code);
    let refused = place("authentication.not_accepted").expect("an acceptance row");
    let outside = place("authentication.outside_policy").unwrap();
    assert_eq!(order[refused].0, "identity", "{order:?}");
    assert_eq!(order[outside].0, "peer_trust", "{order:?}");
    assert!(refused < outside, "{order:?}");
    let roles: Vec<&str> = order.iter().map(|(role, _)| *role).collect();
    let rank = |role: &&str| {
        ["identity", "peer_trust", "private_key", "none"]
            .iter()
            .position(|known| known == role)
    };
    assert!(roles.is_sorted_by_key(rank), "{order:?}");
    assert!(doc["connection"].is_null(), "{doc}");

    // A port nothing listens on: with errors in the inventory it is never
    // dialled, so the exit is the inventory's 1 and not a failed dial's 5.
    let output = Process::spawn(node.check("wss://127.0.0.1:9").args(REQUIRED).arg("--json"))
        .output()
        .await;
    let doc = json(&output, 1);
    assert!(doc["connection"].is_null(), "{doc}");
}

/// `ml-dsa-required` without `hybrid-required` is a usage error that names
/// the flag to add, before any file is read: the files here do not exist.
#[tokio::test]
async fn the_pairing_is_a_usage_error_that_names_the_flag() {
    for key_exchange in [None, Some("prefer-hybrid"), Some("classical-only")] {
        let mut cmd = command();
        cmd.args(["--sc", "--sc-url", "wss://127.0.0.1:9"])
            .args(["--sc-ca", "/no/ca.pem", "--sc-cert", "/no/node.pem"])
            .args(["--sc-key", "/no/node.key"])
            .args(["--sc-authentication", "ml-dsa-required"]);
        if let Some(key_exchange) = key_exchange {
            cmd.args(["--sc-key-exchange", key_exchange]);
        }
        cmd.args(["read", "2.0.0.0:1", "dev:123", "object-name"]);
        let output = Process::spawn(&mut cmd).output().await;
        assert_eq!(output.status.code(), Some(2), "{key_exchange:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(
                "--sc-authentication ml-dsa-required needs --sc-key-exchange hybrid-required"
            ),
            "{stderr}"
        );
        assert!(!stderr.contains("/no/ca.pem"), "{stderr}");
    }
}
