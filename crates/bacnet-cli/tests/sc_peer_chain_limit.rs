//! `--sc-peer-chain-limit` against a real hub (#2889): the limit reaches the
//! handshake, so a hub that presents more certificates than it allows is
//! refused on the count, and the default lets the same hub through.
#![cfg(feature = "sc-tls")]
#[allow(dead_code)]
mod support;

use bacnet_transport::sc_hub::{ScHub, ScHubHandshakeTimeouts, ScHubTlsConfig};
use rcgen::ExtendedKeyUsagePurpose::{ClientAuth, ServerAuth};
use rustls::pki_types::PrivatePkcs8KeyDer;
use support::sc::{Site, cli, read};
use support::{Files, Process, bounded, failure};

/// The line a `-v` run logs once the hub connection is up.
const CONNECTED: &str = "SC: hub connection over";

#[tokio::test]
async fn the_limit_reaches_the_handshake() {
    let site = Site::new();
    // The hub presents its own certificate and one more, another site's
    // CA, which the verifier has no use for: two certificates.
    let leaf = site.leaf("127.0.0.1", ServerAuth, None);
    let tls = ScHubTlsConfig::from_der(
        vec![site.ca.der().clone()],
        vec![leaf.cert.der().clone(), Site::new().ca.der().clone()],
        PrivatePkcs8KeyDer::from(leaf.key.serialize_der()).into(),
    )
    .unwrap();
    let mut hub = bounded(ScHub::start_with_tls_config(
        "127.0.0.1:0",
        tls,
        [2, 0, 0, 0, 0, 9],
        [9; 16],
        ScHubHandshakeTimeouts::default(),
    ))
    .await
    .unwrap();
    let url = format!("wss://{}", hub.local_addr().unwrap());
    let files = Files::new();
    let ca = files.write("site.pem", site.ca.pem());
    let node = site.leaf("cli", ClientAuth, None);
    let run = async |limit: Option<&str>| {
        let mut cmd = cli(&files, &url, &node);
        cmd.arg("--sc-ca").arg(&ca).arg("-v");
        if let Some(limit) = limit {
            cmd.args(["--sc-peer-chain-limit", limit]);
        }
        // No device answers the read; only the dial matters here.
        Process::spawn(read(&mut cmd)).output().await
    };

    let refused = run(Some("1")).await;
    failure(
        &refused,
        "the peer presented 2 certificates, more than this end's limit of 1",
    );
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!stderr.contains(CONNECTED), "{stderr}");

    // Each connection logs the limit it was made under (#2902).
    for (limit, logged) in [
        (None, "; chain 4 certificates"),
        (Some("2"), "; chain 2 certificates"),
    ] {
        let output = run(limit).await;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(CONNECTED), "{limit:?}: {stderr}");
        assert!(stderr.contains(logged), "{limit:?}: {stderr}");
    }
    hub.stop().await;
}
