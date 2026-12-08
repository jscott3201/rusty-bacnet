//! Tests of the connection doctor's diagnoses.

use super::*;
use bacnet_transport::sc::ScDisconnectCause;
use bacnet_types::enums::ErrorClass;
use bacnet_types::error::Error;

fn tls_fault(rejection: ScCertificateRejection) -> Fault {
    Fault::Tls(ScTlsFailure::PeerCertificate(rejection))
}

#[test]
fn faults_sort_from_connect_errors() {
    let timeout = Error::Timeout(Duration::from_secs(10));
    assert_eq!(Fault::from_error(&timeout), Fault::ConnectAcceptTimeout);
    let other = Error::invalid_config("TLS config error");
    assert!(matches!(Fault::from_error(&other), Fault::Other(_)));
    let tls = ScDisconnectCause::Tls(ScTlsFailure::PeerCertificate(
        ScCertificateRejection::UnknownIssuer,
    ));
    assert_eq!(
        Fault::from(tls),
        tls_fault(ScCertificateRejection::UnknownIssuer)
    );
    let alert = ScDisconnectCause::Tls(ScTlsFailure::AlertReceived(ScTlsAlert::UnknownCa));
    assert!(!Fault::from(alert).is_duplicate_vmac());
    let duplicate = Fault::Nak {
        class: ErrorClass::COMMUNICATION,
        code: ErrorCode::NODE_DUPLICATE_VMAC,
        reseeded: true,
    };
    assert!(duplicate.is_duplicate_vmac());
}

/// Each typed failure lands on its phase, with marks before and after.
#[test]
fn each_failure_lands_on_its_phase() {
    use ScWebSocketErrorKind as K;
    let cases = [
        (Fault::WebSocket(K::UnsupportedScheme), Some(Phase::Url)),
        (Fault::WebSocket(K::HostLookup), Some(Phase::Dns)),
        (Fault::WebSocket(K::TcpDial), Some(Phase::Tcp)),
        (Fault::WebSocket(K::TlsHandshake), Some(Phase::Tls)),
        (
            Fault::Tls(ScTlsFailure::AlertReceived(ScTlsAlert::UnknownCa)),
            Some(Phase::Tls),
        ),
        (
            Fault::WebSocket(K::WebSocketHandshake),
            Some(Phase::WebSocket),
        ),
        (Fault::WebSocket(K::HubSubprotocol), Some(Phase::WebSocket)),
        (Fault::WebSocket(K::TcpRefused), Some(Phase::Tcp)),
        (Fault::WebSocket(K::AddressUnreachable), Some(Phase::Tcp)),
        (Fault::WebSocket(K::WebSocketHeader), Some(Phase::WebSocket)),
        (
            Fault::WebSocket(K::UpgradeResponseSyntax),
            Some(Phase::WebSocket),
        ),
        (
            Fault::WebSocket(K::UpgradeResponseValue),
            Some(Phase::WebSocket),
        ),
        (
            Fault::WebSocket(K::HubSubprotocolMissing),
            Some(Phase::WebSocket),
        ),
        (Fault::WebSocket(K::StreamEnded), Some(Phase::Connect)),
        (Fault::WebSocketClosed(1001), Some(Phase::Connect)),
        (Fault::BadReply, Some(Phase::Connect)),
        (Fault::HeartbeatTimeout, Some(Phase::Connect)),
        (Fault::DialTimeout(None), None),
        (Fault::DialTimeout(Some(ScDialStage::Tls)), Some(Phase::Tls)),
        (
            Fault::DialTimeout(Some(ScDialStage::WebSocketUpgrade)),
            Some(Phase::WebSocket),
        ),
        (Fault::ConnectAcceptTimeout, Some(Phase::Connect)),
        (Fault::UpgradeRefused(502), Some(Phase::WebSocket)),
        (Fault::Other("x".into()), None),
    ];
    for (fault, phase) in cases {
        let diagnosis = diagnose(&fault);
        assert_eq!(diagnosis.failed, phase, "{fault:?}");
        match phase {
            Some(phase) => {
                let at = PHASES.iter().position(|p| *p == phase).unwrap();
                assert_eq!(diagnosis.marks[at], Mark::Failed, "{fault:?}");
                assert!(diagnosis.marks[..at].iter().all(|m| *m == Mark::Passed));
                assert!(
                    diagnosis.marks[at + 1..]
                        .iter()
                        .all(|m| *m == Mark::NotReached)
                );
            }
            None => assert_eq!(diagnosis.marks, [Mark::Unknown; 6]),
        }
    }
}

/// The four certificate cases of the acceptance criteria each get their
/// own hint on the TLS phase, none of them a timeout.
#[test]
fn certificate_cases_each_get_their_own_hint() {
    let far = Some(Duration::from_secs(400 * 86_400));
    let faults = [
        tls_fault(ScCertificateRejection::UnknownIssuer),
        tls_fault(ScCertificateRejection::Expired { by: far }),
        tls_fault(ScCertificateRejection::NotYetValid { by: far }),
        tls_fault(ScCertificateRejection::BadSignature),
    ];
    let read: Vec<Diagnosis> = faults.iter().map(diagnose).collect();
    for diagnosis in &read {
        assert_eq!(diagnosis.failed, Some(Phase::Tls));
        assert!(!diagnosis.summary.contains("no answer"));
    }
    assert!(read[0].hint.contains("CA file"), "{}", read[0].hint);
    assert_eq!(read[1].summary, "hub certificate expired 400 days ago");
    assert!(read[1].hint.contains("renew"));
    assert_eq!(read[2].summary, "hub certificate valid only in 400 days");
    assert!(read[2].hint.contains("future"));
    assert!(read[3].hint.starts_with("Key mismatch"));
    let hints: std::collections::HashSet<_> = read.iter().map(|d| &d.hint).collect();
    assert_eq!(hints.len(), 4, "every case has its own hint");
}

#[test]
fn a_near_miss_on_the_validity_window_reads_as_clock_skew() {
    let near = Some(Duration::from_secs(3 * 3_600));
    let expired = diagnose(&tls_fault(ScCertificateRejection::Expired { by: near }));
    assert_eq!(expired.summary, "hub certificate expired 3 h ago");
    assert!(expired.hint.contains("clock"));
    let early = diagnose(&tls_fault(ScCertificateRejection::NotYetValid { by: near }));
    assert!(early.hint.contains("often clock skew"));
    // Just past the window: no longer called skew.
    let day = Some(SKEW_WINDOW + Duration::from_secs(1));
    let late = diagnose(&tls_fault(ScCertificateRejection::NotYetValid { by: day }));
    assert!(!late.hint.contains("clock skew"));
}

/// A refusal by this end's key-exchange policy lands on the TLS phase
/// with the shared hint: the cause can be forged, and nothing names a
/// lower policy as the remedy (#2871).
#[test]
fn a_key_exchange_refusal_gets_the_hint_that_never_lowers_the_policy() {
    use bacnet_transport::sc::{ScKeyExchangeFailure, ScKeyExchangePolicy};
    let policy = ScKeyExchangePolicy::HybridRequired;
    for failure in [
        ScKeyExchangeFailure::refused_offer(policy, ScTlsAlert::Other(40)),
        ScKeyExchangeFailure::no_common_group(policy),
        ScKeyExchangeFailure::outside_policy(policy, None),
    ] {
        let read = diagnose(&Fault::Tls(ScTlsFailure::KeyExchange(failure)));
        assert_eq!(read.failed, Some(Phase::Tls));
        assert_eq!(
            read.summary,
            "key exchange refused under policy hybrid-required"
        );
        assert_eq!(read.hint, bacnet_ops::sc_report::key_exchange_hint(failure));
        assert!(
            read.hint
                .contains("A station on the network path can cause")
        );
        assert!(read.hint.ends_with(bacnet_ops::sc_report::NEVER_LOWER));
        for lower in ["classical-only", "prefer-hybrid", "--sc-key-exchange"] {
            assert!(!read.hint.contains(lower), "{}", read.hint);
        }
    }
}

#[test]
fn the_hubs_alerts_name_this_nodes_side() {
    let alert = |a| diagnose(&Fault::Tls(ScTlsFailure::AlertReceived(a)));
    assert!(
        alert(ScTlsAlert::UnsupportedCertificate)
            .hint
            .contains("client-authentication")
    );
    assert!(
        alert(ScTlsAlert::DecryptError)
            .hint
            .starts_with("Often a key mismatch")
    );
    assert!(
        alert(ScTlsAlert::CertificateExpired)
            .hint
            .contains("clocks")
    );
    assert!(
        alert(ScTlsAlert::UnknownCa)
            .summary
            .contains("this node's CA")
    );
    let incompatible = diagnose(&Fault::Tls(ScTlsFailure::PeerIncompatible));
    assert!(incompatible.hint.contains("TLS 1.3"));
}

/// The peer chain limit seen from each end (#2891). The hub's chain over
/// this node's limit names the count, the limit and the setting; this
/// node's chain over the hub's limit comes back as the hub's plain
/// bad-certificate alert, so that hint names the limit beside trust.
#[test]
fn a_chain_over_a_limit_is_named_from_either_end() {
    let limit = ScPeerChainLimit::new(3).unwrap();
    let ours = diagnose(&tls_fault(ScCertificateRejection::TooManyCertificates {
        presented: 7,
        limit,
    }));
    assert_eq!(ours.failed, Some(Phase::Tls));
    assert_eq!(
        ours.summary,
        "hub sent 7 certificates, more than this node's limit of 3"
    );
    for part in [
        "presented 7 certificates",
        "at most 3",
        "--sc-peer-chain-limit",
        "peer_chain_limit in the profile's [sc] table",
        "(default 4)",
    ] {
        assert!(ours.hint.contains(part), "{part}: {}", ours.hint);
    }
    let other = diagnose(&tls_fault(ScCertificateRejection::Other));
    assert_ne!(ours.hint, other.hint, "not the generic refusal");

    let theirs = diagnose(&Fault::Tls(ScTlsFailure::AlertReceived(
        ScTlsAlert::BadCertificate,
    )));
    assert_eq!(theirs.failed, Some(Phase::Tls));
    for part in [
        "may not trust it",
        "longer than the hub's",
        "4 certificates",
        "sc-check",
    ] {
        assert!(theirs.hint.contains(part), "{part}: {}", theirs.hint);
    }
}

/// The hub identity refusals (#2855): a name miss says the chain passed and
/// how to turn the check off with a pin taken from the hub's certificate
/// file, never from a refused dial; a pin miss shows the key presented and
/// says not to pin it unconfirmed.
#[test]
fn a_name_or_pin_miss_points_at_the_hubs_certificate_file() {
    let name = diagnose(&tls_fault(ScCertificateRejection::NameMismatch));
    assert_eq!(name.failed, Some(Phase::Tls));
    assert_eq!(name.summary, "hub certificate is for another host");
    for part in [
        "passed every other check",
        "Dial a name it carries",
        "--sc-hub-name-check off",
        "hub_name_check = \"off\"",
        "bacnet sc-check --sc-cert FILE (spki_sha256)",
        "never from a refused dial",
    ] {
        assert!(name.hint.contains(part), "{part}: {}", name.hint);
    }
    // The JSON carries the hint too, and has no Names line under it.
    assert!(!name.hint.contains("below"), "{}", name.hint);

    let presented = bacnet_transport::sc::ScKeyPin::from_sha256([0x5a; 32]);
    let pin = diagnose(&tls_fault(ScCertificateRejection::KeyNotPinned {
        presented,
    }));
    assert_eq!(pin.failed, Some(Phase::Tls));
    assert_eq!(pin.summary, "hub key matches no pin");
    for part in [
        "passed every other check",
        presented.to_string().as_str(),
        "bacnet sc-check --sc-cert FILE (spki_sha256)",
        "--sc-hub-key-pin",
        "hub_key_pins in the profile's [sc] table",
        "confirms it out of band",
    ] {
        assert!(pin.hint.contains(part), "{part}: {}", pin.hint);
    }
    let other = diagnose(&tls_fault(ScCertificateRejection::Other));
    assert_ne!(pin.hint, other.hint, "not the generic refusal");
}

/// A TLS failure the library did not narrow down reads like one with no
/// reason at all; an unsupported signature algorithm is not a key mismatch.
#[test]
fn unexplained_tls_and_unsupported_algorithms_get_their_own_hints() {
    let plain = diagnose(&Fault::WebSocket(ScWebSocketErrorKind::TlsHandshake));
    let other = diagnose(&Fault::Tls(ScTlsFailure::Other));
    assert_eq!((other.failed, &other.hint), (Some(Phase::Tls), &plain.hint));
    let algorithm = diagnose(&tls_fault(
        ScCertificateRejection::UnsupportedSignatureAlgorithm,
    ));
    let mismatch = diagnose(&tls_fault(ScCertificateRejection::BadSignature));
    assert_eq!(algorithm.failed, Some(Phase::Tls));
    assert!(algorithm.hint.contains("Ed25519"), "{}", algorithm.hint);
    assert_ne!(algorithm.hint, mismatch.hint);
}

#[test]
fn a_proxy_and_a_duplicate_vmac_get_their_hints() {
    let upgrade = diagnose(&Fault::WebSocket(ScWebSocketErrorKind::WebSocketHandshake));
    assert!(upgrade.hint.contains("proxy"));
    let refused = diagnose(&Fault::UpgradeRefused(502));
    assert!(refused.summary.contains("HTTP 502"), "{}", refused.summary);
    assert!(refused.hint.contains("HTTP 502"), "{}", refused.hint);
    assert!(refused.hint.contains("proxy"), "{}", refused.hint);
    let subprotocol = diagnose(&Fault::WebSocket(ScWebSocketErrorKind::HubSubprotocol));
    assert!(subprotocol.hint.contains("Sec-WebSocket-Protocol"));
    // A missing header reads apart from a wrong value (#2438).
    let missing = diagnose(&Fault::WebSocket(
        ScWebSocketErrorKind::HubSubprotocolMissing,
    ));
    assert!(missing.hint.contains("without a Sec-WebSocket-Protocol"));
    assert_ne!(missing.summary, subprotocol.summary);
    let refused = diagnose(&Fault::WebSocket(ScWebSocketErrorKind::TcpRefused));
    assert!(refused.summary.contains("refused"), "{}", refused.summary);
    // #2463: no route, and an upgrade answer with a bad header.
    let unreachable = diagnose(&Fault::WebSocket(ScWebSocketErrorKind::AddressUnreachable));
    assert!(unreachable.summary.contains("no route"));
    let header = diagnose(&Fault::WebSocket(ScWebSocketErrorKind::WebSocketHeader));
    assert!(
        header.hint.contains("Sec-WebSocket-Accept"),
        "{}",
        header.hint
    );
    assert!(header.hint.contains("proxy"), "{}", header.hint);
    // A bad version or status code is not a parse failure (#2463).
    let value = diagnose(&Fault::WebSocket(
        ScWebSocketErrorKind::UpgradeResponseValue,
    ));
    assert!(
        value.summary.contains("version or status"),
        "{}",
        value.summary
    );
    assert_ne!(
        value.summary,
        diagnose(&Fault::WebSocket(
            ScWebSocketErrorKind::UpgradeResponseSyntax
        ))
        .summary
    );
    let closed = diagnose(&Fault::WebSocketClosed(1001));
    assert!(closed.summary.contains("status 1001"), "{}", closed.summary);
    assert!(closed.hint.contains("going away"), "{}", closed.hint);
    let duplicate = diagnose(&Fault::Nak {
        class: ErrorClass::COMMUNICATION,
        code: ErrorCode::NODE_DUPLICATE_VMAC,
        reseeded: true,
    });
    assert_eq!(duplicate.failed, Some(Phase::Connect));
    assert_eq!(duplicate.summary, "duplicate VMAC");
    assert!(duplicate.hint.contains("new random VMAC"));
    let other = diagnose(&Fault::Nak {
        class: ErrorClass::COMMUNICATION,
        code: ErrorCode::NOT_A_BACNET_SC_HUB,
        reseeded: false,
    });
    assert_eq!(other.summary, "the hub refused the Connect-Request");
    // A BACnet/SC connection code read off the wire shows by name (#2434).
    let named = diagnose(&Fault::Nak {
        class: ErrorClass::COMMUNICATION,
        code: ErrorCode::from_raw(163),
        reseeded: false,
    });
    assert!(
        named.hint.contains("HTTP_TEMPORARY_UNAVAILABLE") && !named.hint.contains("163"),
        "{}",
        named.hint
    );
}

/// A refusal under the authentication policy lands on the TLS phase with
/// the shared hint, which names both policies and the ML-DSA files as the
/// fix, never a lower policy (#2872).
#[test]
fn an_authentication_refusal_names_both_policies_and_the_fix() {
    use bacnet_transport::sc::{
        ScAuthenticationCertificateFault as CertificateFault, ScAuthenticationFailure,
        ScAuthenticationPolicy, ScKeyExchangePolicy,
    };
    let policy = ScAuthenticationPolicy::MlDsaRequired;
    for failure in [
        ScAuthenticationFailure::refused_offer(
            policy,
            ScKeyExchangePolicy::HybridRequired,
            ScTlsAlert::Other(40),
        ),
        ScAuthenticationFailure::peer_certificate(policy, CertificateFault::SignatureAlgorithm),
        ScAuthenticationFailure::handshake_signature(policy),
        ScAuthenticationFailure::no_common_scheme(policy),
        ScAuthenticationFailure::outside_policy(policy),
    ] {
        let read = diagnose(&Fault::Tls(ScTlsFailure::Authentication(failure)));
        assert_eq!(read.failed, Some(Phase::Tls));
        assert_eq!(
            read.summary,
            "authentication refused under policy ml-dsa-required"
        );
        assert_eq!(
            read.hint,
            bacnet_ops::sc_report::authentication_hint(failure)
        );
        assert!(
            read.hint.starts_with(
                "Authentication policy ml-dsa-required, with key-exchange policy hybrid-required: "
            ),
            "{}",
            read.hint
        );
        assert!(
            read.hint.contains("ML-DSA-65 or ML-DSA-87"),
            "{}",
            read.hint
        );
        assert!(read.hint.ends_with(bacnet_ops::sc_report::NEVER_LOWER));
        for lower in ["any-supported", "prefer-hybrid", "classical-only"] {
            assert!(!read.hint.contains(lower), "{}", read.hint);
        }
    }
}

/// A handshake message past the TLS library's bound is its own diagnosis:
/// the hub's chain is too long for large ML-DSA certificates, and the fix
/// is a shorter chain or ML-DSA-65, not a setting on this node (#2872).
#[test]
fn an_oversized_handshake_message_points_at_the_hubs_chain() {
    let read = diagnose(&Fault::Tls(ScTlsFailure::HandshakeMessageTooLarge));
    assert_eq!(read.failed, Some(Phase::Tls));
    assert_eq!(
        read.summary,
        "hub sent a handshake message too large to take"
    );
    for part in [
        "certificate chain is longer than the TLS library takes",
        "ML-DSA-87",
        "four certificates or fewer",
        "ML-DSA-65",
        "No setting on this node raises the bound",
    ] {
        assert!(read.hint.contains(part), "{part}: {}", read.hint);
    }
    let plain = diagnose(&Fault::Tls(ScTlsFailure::Other));
    assert_ne!(read.hint, plain.hint);
}
