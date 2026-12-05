//! `sc-check --connect`'s failure report: its JSON names and its text. A
//! real hub's report is covered from outside, in `tests/sc_check_connect.rs`.

use std::time::Duration;

use super::*;

fn failed(error: &Error) -> Connection {
    Connection {
        hub_url: "wss://hub.example.com:4443".into(),
        peer_chain_limit: 4,
        authentication_policy: "any-supported",
        hub_name_check: "required",
        hub_key_pins: 0,
        connected: false,
        tls: None,
        failure: Some(failure(error)),
    }
}

fn keys(value: &serde_json::Value) -> Vec<&str> {
    let mut keys: Vec<&str> = value
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

/// The JSON names a script reads, pinned: renaming one is a breaking
/// change to the report.
#[test]
fn a_failed_dial_keeps_its_json_names() {
    let connection = failed(&Error::Timeout(Duration::from_secs(10)));
    let json = serde_json::to_value(&connection).unwrap();
    assert_eq!(
        keys(&json),
        [
            "authentication_policy",
            "connected",
            "failure",
            "hub_key_pins",
            "hub_name_check",
            "hub_url",
            "peer_chain_limit",
            "tls"
        ]
    );
    assert_eq!(json["hub_name_check"], "required");
    assert_eq!(json["hub_key_pins"], 0);
    assert_eq!(json["hub_url"], "wss://hub.example.com:4443");
    assert_eq!(json["peer_chain_limit"], 4);
    assert_eq!(json["connected"], false);
    assert!(json["tls"].is_null());
    let failure = &json["failure"];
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
    // No Connect-Accept in time: the doctor puts it on the last phase.
    assert_eq!(failure["phase"], "connect");
    assert_eq!(failure["presented"], serde_json::json!([]));
    assert!(failure["error_code"].is_string() || failure["error_code"].is_null());
    let diagnosis = sc_doctor::diagnose(&sc_doctor::Fault::ConnectAcceptTimeout);
    assert_eq!(failure["summary"], diagnosis.summary);
    assert_eq!(failure["hint"], diagnosis.hint);
}

/// The text names the failed phase, marks each phase, and gives the
/// doctor's hint and the error's own text.
#[test]
fn a_failed_dial_reads_as_the_doctors_timeline() {
    let mut text = Vec::new();
    human(&failed(&Error::Timeout(Duration::from_secs(10))), &mut text).unwrap();
    let text = String::from_utf8(text).unwrap();
    assert!(
        text.starts_with("\nHub connection: wss://hub.example.com:4443 (peer chain limit 4)\n"),
        "{text}"
    );
    assert!(text.contains("  Failed at Connect: "), "{text}");
    assert!(
        text.contains(
            "  URL passed, DNS passed, TCP passed, TLS passed, WebSocket passed, Connect failed\n"
        ),
        "{text}"
    );
    assert!(text.contains("  Hint: "), "{text}");
    assert!(text.contains("  Detail: "), "{text}");
}

/// A failure the doctor cannot place has no phase and no timeline.
#[test]
fn an_unplaced_failure_has_no_phase() {
    let connection = failed(&Error::invalid_config("no such setting"));
    let json = serde_json::to_value(&connection).unwrap();
    assert!(json["failure"]["phase"].is_null());
    let mut text = Vec::new();
    human(&connection, &mut text).unwrap();
    let text = String::from_utf8(text).unwrap();
    assert!(text.contains("  Failed: "), "{text}");
    assert!(!text.contains(" passed"), "{text}");
    assert!(text.contains("no such setting"), "{text}");
}

/// Once connected, the peer chain limit and the hub's handshake signature
/// come from the session (#2902, #2904), each on a line of its own, and the
/// header no longer names the configured limit.
#[test]
fn a_connected_report_reads_the_limit_and_signature_from_the_session() {
    use bacnet_transport::sc::{
        ScCertificateAlgorithms, ScKeyExchangeGroup, ScKeyExchangePolicy, ScPeerChainLimit,
        ScSignatureScheme, ScTlsSession,
    };
    let session = ScTlsSession::for_tests(
        ScKeyExchangePolicy::PreferHybrid,
        Some(ScKeyExchangeGroup::X25519Mlkem768),
        ScCertificateAlgorithms::UNKNOWN,
    )
    .with_peer_chain_limit(ScPeerChainLimit::new(6).unwrap())
    .with_peer_signature_scheme(Some(ScSignatureScheme::EcdsaSecp384r1Sha384));
    let connection = Connection {
        hub_url: "wss://hub.example.com:4443".into(),
        // A configured value the session does not carry: never shown.
        peer_chain_limit: 9,
        authentication_policy: "any-supported",
        hub_name_check: "required",
        hub_key_pins: 0,
        connected: true,
        tls: Some(ScTlsReport::of(&session)),
        failure: None,
    };
    let mut text = Vec::new();
    human(&connection, &mut text).unwrap();
    let text = String::from_utf8(text).unwrap();
    assert!(
        text.starts_with("\nHub connection: wss://hub.example.com:4443\n  Connected"),
        "{text}"
    );
    assert!(
        text.contains("\n  Chain: 6 certificates at most from the peer, "),
        "{text}"
    );
    assert!(
        text.contains("\n  Signature: ecdsa_secp384r1_sha384, the peer's handshake signature\n"),
        "{text}"
    );
    assert!(
        !text.contains("limit 9") && !text.contains(" 9 certificates"),
        "{text}"
    );
    let json = serde_json::to_value(&connection).unwrap();
    assert_eq!(json["peer_chain_limit"], 9);
    assert_eq!(json["tls"]["peer_chain_limit"], 6);
    assert_eq!(
        json["tls"]["peer_signature_scheme"],
        "ecdsa_secp384r1_sha384"
    );
}

/// The hub check the dial ran under (#2855) is a line of its own only
/// when it is not the default, so a default report reads as before.
#[test]
fn a_hub_check_other_than_the_default_is_named() {
    let line = |check: &'static str, pins: usize| {
        let mut connection = failed(&Error::Timeout(Duration::from_secs(10)));
        connection.hub_name_check = check;
        connection.hub_key_pins = pins;
        let mut text = Vec::new();
        human(&connection, &mut text).unwrap();
        String::from_utf8(text)
            .unwrap()
            .lines()
            .find(|line| line.starts_with("  Hub name check"))
            .map(str::to_owned)
    };
    assert_eq!(line("required", 0), None);
    assert_eq!(
        line("off", 0).as_deref(),
        Some("  Hub name check off, 0 key pins")
    );
    assert_eq!(
        line("required", 1).as_deref(),
        Some("  Hub name check required, 1 key pin")
    );
}
