//! `--sc-key-exchange` against a real hub (#2871): the policy reaches the
//! handshake, the result is printed with decoded names, and a refusal
//! prints the hint that never offers a lower policy.
#![cfg(feature = "sc-tls")]
#[allow(dead_code)]
mod support;

use bacnet_transport::sc::ScKeyExchangePolicy;
use bacnet_transport::sc_hub::{ScHub, ScHubHandshakeTimeouts};
use rcgen::ExtendedKeyUsagePurpose::ClientAuth;
use support::sc::{Site, cli, read, with_fixture};
use support::{Files, Process, bounded, failure};

/// The line a `-v` run logs once the hub connection is up.
fn connection_line(stderr: &str) -> &str {
    stderr
        .lines()
        .find(|line| line.contains("SC: hub connection over"))
        .unwrap_or_else(|| panic!("no hub connection line in: {stderr}"))
}

/// The default prefers a hybrid and gets one from our hub; `classical-only`
/// ends on a classical group against the same hub, and says so with its
/// marker. A CLI that dropped the option would report a hybrid both times.
#[tokio::test]
async fn the_policy_reaches_the_handshake_and_the_result_is_printed() {
    with_fixture(async |fixture| {
        let site = Site::new();
        fixture.start(&site).await;
        let files = Files::new();
        let ca = files.write("site.pem", site.ca.pem());
        let leaf = site.leaf("cli", ClientAuth, None);
        let run = async |policy: Option<&str>| {
            let mut cmd = cli(&files, &fixture.url, &leaf);
            cmd.arg("--sc-ca").arg(&ca).arg("-v");
            if let Some(policy) = policy {
                cmd.args(["--sc-key-exchange", policy]);
            }
            let output = Process::spawn(read(&mut cmd)).output().await;
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            assert!(output.status.success(), "{policy:?}: {stderr}");
            stderr
        };

        let stderr = run(None).await;
        let line = connection_line(&stderr);
        assert!(
            line.contains("TLS 1.3 · TLS_AES_256_GCM_SHA384 · X25519MLKEM768 (hybrid)"),
            "{line}"
        );
        assert!(
            line.contains("full handshake, no HelloRetryRequest"),
            "{line}"
        );
        assert!(line.contains("policy prefer-hybrid;"), "{line}");
        assert!(
            line.contains("(leaf only; the path above it is not judged)"),
            "{line}"
        );

        let stderr = run(Some("classical-only")).await;
        let line = connection_line(&stderr);
        assert!(line.contains("x25519 (classical)"), "{line}");
        assert!(
            line.contains("policy classical-only [!] not the default"),
            "{line}"
        );

        let stderr = run(Some("hybrid-required")).await;
        let line = connection_line(&stderr);
        assert!(line.contains("X25519MLKEM768 (hybrid)"), "{line}");
        assert!(
            line.contains("policy hybrid-required [!] not the default, and outside the standard's"),
            "{line}"
        );
    })
    .await;
}

/// `hybrid-required` against a hub that has no hybrid is refused, with the
/// typed cause and the hint: the cause can be forged, and the failure is no
/// reason to lower the policy. Nothing printed names a lower policy.
#[tokio::test]
async fn a_refusal_prints_the_hint_and_offers_no_lower_policy() {
    let site = Site::new();
    let tls = site
        .hub_tls_config()
        .with_key_exchange_policy(ScKeyExchangePolicy::ClassicalOnly)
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
    let leaf = site.leaf("cli", ClientAuth, None);
    let mut cmd = cli(&files, &url, &leaf);
    cmd.arg("--sc-ca")
        .arg(&ca)
        .args(["--sc-key-exchange", "hybrid-required"]);
    let output = Process::spawn(read(&mut cmd)).output().await;
    hub.stop().await;
    failure(&output, "Key-exchange policy hybrid-required:");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("A station on the network path can cause the same failure"),
        "{stderr}"
    );
    assert!(
        stderr.contains("A failed handshake is never by itself a reason to lower the policy."),
        "{stderr}"
    );
    // The typed cause, from the transport.
    assert!(stderr.contains("before any server certificate"), "{stderr}");
    for lower in ["classical-only", "prefer-hybrid"] {
        assert!(!stderr.contains(lower), "{stderr}");
    }
}

/// What the MCP server's session resource and the high-level client read:
/// `Client::sc_link` over a live hub connection reports the policy the
/// TLS configuration was given and the group it led to.
#[tokio::test]
async fn the_ops_client_reports_its_hub_connection() {
    use bacnet_client::client::BACnetClient;
    use std::sync::Arc;
    with_fixture(async |fixture| {
        let site = Site::new();
        fixture.start(&site).await;
        let leaf = site.leaf("ops", ClientAuth, None);
        for (policy, group, kind, noted) in [
            (
                ScKeyExchangePolicy::PreferHybrid,
                "X25519MLKEM768",
                "hybrid",
                false,
            ),
            (
                ScKeyExchangePolicy::ClassicalOnly,
                "x25519",
                "classical",
                true,
            ),
        ] {
            let tls = site.client(&leaf).with_key_exchange_policy(policy).unwrap();
            let low = bounded(
                BACnetClient::sc_builder()
                    .hub_url(&fixture.url)
                    .tls_config(tls)
                    .vmac([2, 0, 0, 0, 0, 0x77])
                    .device_uuid([0x77; 16])
                    .build(),
            )
            .await
            .unwrap();
            let low = Arc::new(low);
            let client = bacnet_ops::Client::new(
                Arc::clone(&low),
                Arc::new(bacnet_ops::limits::RequestLimits::new(50)),
            );
            let link = client.sc_link().expect("an SC client has a link report");
            assert!(link.connected);
            assert_eq!(link.hub, Some("primary"));
            assert_eq!(link.key_exchange_policy, Some(policy.as_str()));
            assert_eq!(link.key_exchange_policy_note.is_some(), noted);
            let tls = link.tls.expect("a connected link has a session");
            assert_eq!(tls.side, "dialled");
            assert_eq!(tls.key_exchange_group.as_deref(), Some(group));
            assert_eq!(tls.key_exchange_kind, kind);
            assert_eq!(tls.tls_version.as_deref(), Some("TLS 1.3"));
            assert_eq!(tls.leaf.public_key, "ECDSA P-256");
            drop(client);
            let mut low = Arc::try_unwrap(low).ok().expect("the last handle");
            bounded(low.stop()).await.unwrap();
        }
    })
    .await;
}

/// A name that is none of the three is refused at parse time, listing them.
#[tokio::test]
async fn an_unknown_policy_name_lists_the_three() {
    let site = Site::new();
    let files = Files::new();
    let leaf = site.leaf("cli", ClientAuth, None);
    let mut cmd = cli(&files, "wss://127.0.0.1:1", &leaf);
    cmd.args(["--sc-key-exchange", "classical"]);
    let output = Process::spawn(read(&mut cmd)).output().await;
    failure(
        &output,
        "'classical' is not a key-exchange policy: use prefer-hybrid, classical-only, \
         hybrid-required",
    );
}
