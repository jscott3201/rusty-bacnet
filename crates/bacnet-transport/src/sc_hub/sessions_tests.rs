use super::*;
use crate::sc::{
    ScCertificateAlgorithms, ScHandshakeKind, ScKeyExchangeGroup as Group, ScKeyExchangePolicy,
    ScKeyPinOutcome, ScPeerNameOutcome, ScSignatureScheme, ScTlsSide,
};

fn session(key_exchange: Option<Group>) -> Arc<ScTlsSession> {
    Arc::new(ScTlsSession {
        side: ScTlsSide::Accepted,
        policy: ScKeyExchangePolicy::PreferHybrid,
        authentication: crate::sc::ScAuthenticationPolicy::AnySupported,
        fips_fallback: false,
        handshake: ScHandshakeKind::Full,
        hello_retry: Some(false),
        version: None,
        cipher_suite: None,
        key_exchange,
        leaf: ScCertificateAlgorithms::UNKNOWN,
        presented: Vec::new(),
        presented_omitted: 0,
        peer_name: ScPeerNameOutcome::NotChecked,
        key_pin: ScKeyPinOutcome::NoneSet,
        peer_chain_limit: crate::sc::ScPeerChainLimit::DEFAULT,
        peer_signature_scheme: Some(ScSignatureScheme::EcdsaSecp256r1Sha256),
    })
}

fn register(counts: &Arc<SessionCounts>, station: u8, group: Option<Group>) -> RegisteredSession {
    RegisteredSession::new(
        [station; 6],
        "127.0.0.1:47808".parse().unwrap(),
        session(group),
        counts,
    )
}

/// An entry is counted in when it is made and out when it is dropped,
/// under its own kind; a group of unknown kind is in neither count.
#[test]
fn the_counts_follow_the_entries() {
    let counts = Arc::new(SessionCounts::default());
    let hybrid_a = register(&counts, 1, Some(Group::X25519Mlkem768));
    let hybrid_b = register(&counts, 2, Some(Group::Secp256r1Mlkem768));
    let classical = register(&counts, 3, Some(Group::Secp256r1));
    let other = register(&counts, 4, Some(Group::from_code_point(0x6399)));
    let unnamed = register(&counts, 5, None);
    assert_eq!((counts.hybrid(), counts.classical()), (2, 1));

    drop(hybrid_a);
    assert_eq!((counts.hybrid(), counts.classical()), (1, 1));
    drop(other);
    drop(unnamed);
    assert_eq!((counts.hybrid(), counts.classical()), (1, 1));
    drop(classical);
    assert_eq!((counts.hybrid(), counts.classical()), (1, 0));

    // Removal by any route is a drop: a registry cleared at shutdown too.
    let mut registry = std::collections::HashMap::new();
    registry.insert(2u8, hybrid_b);
    registry.insert(6u8, register(&counts, 6, Some(Group::X25519)));
    assert_eq!((counts.hybrid(), counts.classical()), (1, 1));
    registry.clear();
    assert_eq!((counts.hybrid(), counts.classical()), (0, 0));
}

/// Registration logs the negotiated group with the client's VMAC, at debug.
#[test]
fn registration_logs_the_group_with_the_vmac() {
    let (log, _guard) = crate::log_capture::LogCapture::start();
    let counts = Arc::new(SessionCounts::default());
    let _hybrid = register(&counts, 0xab, Some(Group::X25519Mlkem768));
    let _unnamed = register(&counts, 0xcd, None);
    let lines: Vec<String> = log
        .matching("Hub: client 127.0.0.1:47808 (vmac=")
        .iter()
        .map(|event| {
            assert_eq!(event.level, tracing::Level::DEBUG);
            event.fields["message"].clone()
        })
        .collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].contains("vmac=[ab, ab, ab, ab, ab, ab]")
            && lines[0].contains("X25519MLKEM768 (hybrid)"),
        "{lines:?}"
    );
    assert!(
        lines[1].contains("vmac=[cd, cd, cd, cd, cd, cd]")
            && lines[1].contains("named no key-exchange group"),
        "{lines:?}"
    );
}
