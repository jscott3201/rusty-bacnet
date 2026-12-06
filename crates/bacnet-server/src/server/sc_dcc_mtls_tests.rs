//! Standalone SC service-path evidence, not certificate-bound DCC principals.
use crate::server::*;
use bacnet_types::enums::EnableDisable;
const DISABLE: EnableDisable = EnableDisable::DISABLE;
const DISABLE_INITIATION: EnableDisable = EnableDisable::DISABLE_INITIATION;
const ENABLE: EnableDisable = EnableDisable::ENABLE;

#[path = "sc_dcc_mtls_support.rs"]
mod support;
use support::{Certificates, Outcome, PASSWORD, PEERS, bounded, run};

#[path = "sc_pics_tests.rs"]
mod pics;
#[path = "sc_policy_principal_tests.rs"]
mod policy_principal;
#[path = "sc_router_hub_tests.rs"]
mod router_hub;

#[tokio::test]
async fn sc_dcc_mtls_requires_client_and_server_trust() {
    run(async |f| {
        let certs = Certificates::new();
        f.hub(&certs).await;
        for (tls, expected) in [
            (&certs.missing, "CertificateRequired"),
            // The hub finds its CA by the issuer's name, and the signature
            // fails under the CA's key: the hub's alert for a bad signature.
            (&certs.namesake, "DecryptError"),
            // No trusted CA has the issuer's name.
            (&certs.stranger, "UnknownCA"),
            // The client refuses the hub's certificate itself.
            (&certs.wrong_server_trust, "UnknownIssuer"),
        ] {
            let tcp = bounded(tokio::net::TcpStream::connect(
                f.url.trim_start_matches("wss://"),
            ))
            .await
            .unwrap();
            let result = bounded(async {
                use tokio::io::AsyncReadExt;
                let mut tls = tokio_rustls::TlsConnector::from(tls.clone())
                    .connect(
                        tokio_rustls::rustls::pki_types::ServerName::try_from("127.0.0.1").unwrap(),
                        tcp,
                    )
                    .await?;
                // TLS 1.3's client-side Finished can precede the server's alert.
                tls.read(&mut [0; 1]).await
            })
            .await;
            // TLS1.3 client authentication rejection may surface during the
            // WebSocket upgrade. A completed error, never a deadline, is required.
            let error = result.expect_err("unauthenticated TLS endpoint was admitted");
            assert!(
                format!("{error:?}").contains(expected),
                "expected {expected}, got {error:?}"
            );
        }
        f.start(&certs, BACnetServer::sc_builder()).await;
        assert_eq!(
            f.server().dcc_outcome_counters(),
            DccOutcomeCounters::default()
        );
    })
    .await;
}

#[tokio::test]
async fn sc_dcc_mtls_default_denies_even_correct_password() {
    for configured in [false, true] {
        run(async |f| {
            let certs = Certificates::new();
            f.hub(&certs).await;
            // Intentionally no policy opt-in. DenyAll refuses before the
            // password is compared (#2938), so peer 0's six wrong passwords
            // spend nothing from the password throttle's default five.
            let mut builder = BACnetServer::sc_builder();
            if configured {
                builder = builder.dcc_password(PASSWORD);
            }
            f.start(&certs, builder).await;
            for mode in [ENABLE, DISABLE_INITIATION, DISABLE] {
                for password in [None, Some("wrong"), Some(PASSWORD)] {
                    f.dcc(0, mode, Some(1), password, None, Outcome::Policy)
                        .await;
                    assert_eq!(f.server().comm_state(), DccState::Enable);
                    assert!(f.server().dcc_timer.lock().await.is_none());
                }
            }
            // A second independently certified hub peer is equally unauthorized.
            f.dcc(
                1,
                DISABLE_INITIATION,
                None,
                Some(PASSWORD),
                None,
                Outcome::Policy,
            )
            .await;
            f.read_property(0).await;
            f.read_property(1).await;
        })
        .await;
    }
}

#[tokio::test]
async fn sc_dcc_mtls_exact_vmac_restriction_and_live_timer() {
    run(async |f| {
        let certs = Certificates::new();
        f.hub(&certs).await;
        let restriction =
            DccSourceRestriction::new(vec![DccSource::Direct(PEERS[0].to_vec())]).unwrap();
        f.start(
            &certs,
            BACnetServer::sc_builder()
                .dcc_policy(DccPolicy::RequirePassword)
                .dcc_password(PASSWORD)
                .dcc_source_restriction(Some(restriction)),
        )
        .await;
        f.dcc(
            0,
            DISABLE_INITIATION,
            Some(1),
            Some(PASSWORD),
            None,
            Outcome::Accepted,
        )
        .await;
        assert_eq!(f.server().comm_state(), DccState::DisableInitiation);
        let timer = f.server().dcc_timer.clone();
        let slot = bounded(timer.lock()).await;
        let task = slot.as_ref().unwrap();
        let id = task.id();
        // Hold the real live timer lock through the exchanges. Denials must
        // neither wait for it nor replace/cancel it, even for ENABLE/zero/longer.
        for duration in [None, Some(0), Some(1), Some(5)] {
            for mode in [ENABLE, DISABLE_INITIATION] {
                f.dcc(1, mode, duration, Some(PASSWORD), None, Outcome::Policy)
                    .await;
                assert_eq!(f.server().comm_state(), DccState::DisableInitiation);
                assert_eq!(slot.as_ref().unwrap().id(), id);
                assert!(!task.is_finished());
            }
        }
        // The excluded peer is refused before its password and the
        // deprecated DISABLE (#2938); the allowed one gets both answers.
        f.dcc(1, ENABLE, None, Some("wrong"), None, Outcome::Policy)
            .await;
        f.dcc(1, DISABLE, None, Some(PASSWORD), None, Outcome::Policy)
            .await;
        f.dcc(0, ENABLE, None, Some("wrong"), None, Outcome::Password)
            .await;
        f.dcc(0, DISABLE, None, Some(PASSWORD), None, Outcome::Deprecated)
            .await;
        // Routed origin must not be silently treated as this allowed direct VMAC.
        let routed = NpduAddress {
            network: 7,
            mac_address: MacAddr::from_slice(&[44]),
        };
        f.dcc(
            0,
            ENABLE,
            None,
            Some(PASSWORD),
            Some(routed),
            Outcome::Policy,
        )
        .await;
        assert_eq!(f.server().comm_state(), DccState::DisableInitiation);
        assert!(!task.is_finished());
        let old = task.abort_handle();
        drop(slot);
        f.read_property(1).await; // DISABLE_INITIATION still executes normal requests.
        f.dcc(0, ENABLE, None, Some(PASSWORD), None, Outcome::Accepted)
            .await;
        assert_eq!(f.server().comm_state(), DccState::Enable);
        assert!(old.is_finished());
        assert!(timer.lock().await.is_none());
        f.dcc(
            1,
            DISABLE_INITIATION,
            Some(5),
            Some(PASSWORD),
            None,
            Outcome::Policy,
        )
        .await;
        assert_eq!(f.server().comm_state(), DccState::Enable);
        assert!(timer.lock().await.is_none());
    })
    .await;
}

#[tokio::test]
async fn sc_dcc_mtls_empty_restriction_denies_trusted_peers() {
    run(async |f| {
        let certs = Certificates::new();
        f.hub(&certs).await;
        f.start(
            &certs,
            BACnetServer::sc_builder()
                .dcc_policy(DccPolicy::RequirePassword)
                .dcc_password(PASSWORD)
                .dcc_source_restriction(Some(DccSourceRestriction::new(vec![]).unwrap())),
        )
        .await;
        for peer in 0..2 {
            for mode in [ENABLE, DISABLE_INITIATION] {
                f.dcc(peer, mode, Some(1), Some(PASSWORD), None, Outcome::Policy)
                    .await;
                assert_eq!(f.server().comm_state(), DccState::Enable);
                assert!(f.server().dcc_timer.lock().await.is_none());
            }
            f.read_property(peer).await;
        }
    })
    .await;
}

#[tokio::test]
async fn sc_dcc_mtls_global_burst_enable_exemption_and_uncharged_failures() {
    run(async |f| {
        let certs = Certificates::new();
        f.hub(&certs).await;
        f.start(
            &certs,
            BACnetServer::sc_builder()
                .dcc_policy(DccPolicy::RequirePassword)
                .dcc_password(PASSWORD)
                .dcc_disable_rate_limit(Some(DccDisableRateLimit::default()))
                .dcc_source_restriction(Some(
                    DccSourceRestriction::new(vec![
                        DccSource::Direct(PEERS[0].to_vec()),
                        DccSource::Direct(PEERS[1].to_vec()),
                        DccSource::Routed {
                            network: 8,
                            address: vec![45],
                        },
                    ])
                    .unwrap(),
                )),
        )
        .await;
        // Keep the actual 3/20s defaults. A short whole-case deadline prevents
        // scheduler delays/refills from turning this into ambiguous rate evidence.
        bounded(async {
            let before = f.server().dcc_outcome_counters();
            let (id, response) = f
                .exchange(
                    0,
                    ConfirmedServiceChoice::DEVICE_COMMUNICATION_CONTROL,
                    Bytes::new(),
                    None,
                )
                .await;
            // An empty DCC is missing its enable-disable (#1446).
            let Apdu::Reject(reject) = response else {
                panic!("expected malformed DCC Reject")
            };
            assert_eq!(
                (reject.invoke_id, reject.reject_reason),
                (id, RejectReason::MISSING_REQUIRED_PARAMETER)
            );
            assert_eq!(
                f.server().dcc_outcome_counters(),
                DccOutcomeCounters {
                    malformed_total: before.malformed_total + 1,
                    ..before
                }
            );
            f.dcc(
                0,
                DISABLE_INITIATION,
                Some(1),
                Some(PASSWORD),
                Some(NpduAddress {
                    network: 9,
                    mac_address: MacAddr::from_slice(&[45]),
                }),
                Outcome::Policy,
            )
            .await;
            for peer in 0..2 {
                f.dcc(
                    peer,
                    DISABLE_INITIATION,
                    None,
                    None,
                    None,
                    Outcome::Password,
                )
                .await;
                f.dcc(
                    peer,
                    DISABLE_INITIATION,
                    None,
                    Some("wrong"),
                    None,
                    Outcome::Password,
                )
                .await;
                f.dcc(
                    peer,
                    DISABLE,
                    None,
                    Some(PASSWORD),
                    None,
                    Outcome::Deprecated,
                )
                .await;
            }
            f.dcc(
                0,
                DISABLE_INITIATION,
                Some(1),
                Some(PASSWORD),
                None,
                Outcome::Accepted,
            )
            .await;
            f.dcc(1, ENABLE, None, Some(PASSWORD), None, Outcome::Accepted)
                .await;
            assert_eq!(f.server().comm_state(), DccState::Enable);
            f.dcc(
                1,
                DISABLE_INITIATION,
                Some(1),
                Some(PASSWORD),
                None,
                Outcome::Accepted,
            )
            .await;
            f.dcc(
                0,
                DISABLE_INITIATION,
                Some(1),
                Some(PASSWORD),
                None,
                Outcome::Accepted,
            )
            .await;
            let timer = f.server().dcc_timer.clone();
            let slot = timer.lock().await;
            let id = slot.as_ref().unwrap().id();
            let old = slot.as_ref().unwrap().abort_handle();
            for peer in 0..2 {
                for duration in [None, Some(0), Some(5)] {
                    f.dcc(
                        peer,
                        DISABLE_INITIATION,
                        duration,
                        Some(PASSWORD),
                        None,
                        Outcome::Policy,
                    )
                    .await;
                    assert_eq!(f.server().comm_state(), DccState::DisableInitiation);
                    assert_eq!(slot.as_ref().unwrap().id(), id);
                    assert!(!old.is_finished());
                }
            }
            // A routed claimed identity consumes the same depleted server budget.
            f.dcc(
                1,
                DISABLE_INITIATION,
                Some(5),
                Some(PASSWORD),
                Some(NpduAddress {
                    network: 8,
                    mac_address: MacAddr::from_slice(&[45]),
                }),
                Outcome::Policy,
            )
            .await;
            drop(slot);
            for peer in 0..2 {
                f.dcc(peer, ENABLE, None, Some(PASSWORD), None, Outcome::Accepted)
                    .await;
                assert_eq!(f.server().comm_state(), DccState::Enable);
                assert!(old.is_finished());
                assert!(timer.lock().await.is_none());
                f.dcc(
                    peer,
                    DISABLE_INITIATION,
                    Some(1),
                    Some(PASSWORD),
                    None,
                    Outcome::Policy,
                )
                .await;
                assert_eq!(f.server().comm_state(), DccState::Enable);
                assert!(timer.lock().await.is_none());
                f.read_property(peer).await;
            }
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn sc_dcc_mtls_failure_path_joins_fixture() {
    use futures_util::FutureExt;
    use std::panic::AssertUnwindSafe;
    let result = AssertUnwindSafe(run(async |f| {
        let certs = Certificates::new();
        f.hub(&certs).await;
        f.start(&certs, BACnetServer::sc_builder()).await;
        panic!("intentional fixture failure");
    }))
    .catch_unwind()
    .await;
    let panic = result.expect_err("injected failure must propagate after cleanup");
    assert_eq!(
        panic.downcast_ref::<&str>(),
        Some(&"intentional fixture failure")
    );
}

#[tokio::test]
async fn sc_dcc_mtls_routed_source_and_existing_duration_semantics() {
    run(async |f| {
        let certs = Certificates::new();
        f.hub(&certs).await;
        let routed = NpduAddress {
            network: 7,
            mac_address: MacAddr::from_slice(&[44]),
        };
        let restriction = DccSourceRestriction::new(vec![DccSource::Routed {
            network: 7,
            address: vec![44],
        }])
        .unwrap();
        f.start(
            &certs,
            BACnetServer::sc_builder()
                .dcc_policy(DccPolicy::RequirePassword)
                .dcc_password(PASSWORD)
                .dcc_source_restriction(Some(restriction)),
        )
        .await;
        for source in [
            None,
            Some(NpduAddress {
                network: 8,
                ..routed.clone()
            }),
            Some(NpduAddress {
                mac_address: MacAddr::from_slice(&[45]),
                ..routed.clone()
            }),
        ] {
            f.dcc(
                0,
                DISABLE_INITIATION,
                None,
                Some(PASSWORD),
                source,
                Outcome::Policy,
            )
            .await;
        }
        f.dcc(
            0,
            DISABLE_INITIATION,
            None,
            Some(PASSWORD),
            Some(routed.clone()),
            Outcome::Accepted,
        )
        .await;
        assert_eq!(f.server().comm_state(), DccState::DisableInitiation);
        assert!(f.server().dcc_timer.lock().await.is_none());
        // Matching routed claims through different TLS peers are not principals.
        f.dcc(
            1,
            ENABLE,
            Some(1),
            Some(PASSWORD),
            Some(routed.clone()),
            Outcome::Accepted,
        )
        .await;
        assert_eq!(f.server().comm_state(), DccState::Enable);
        assert!(f.server().dcc_timer.lock().await.is_some());
        f.dcc(
            0,
            DISABLE_INITIATION,
            Some(0),
            Some(PASSWORD),
            Some(routed),
            Outcome::Accepted,
        )
        .await;
        // Existing zero duration installs a zero-delay timer, rather than making
        // disable indefinite. Join it through the existing private ownership slot.
        let timer = f.server().dcc_timer.clone();
        let mut task = timer.lock().await.take().unwrap();
        let completed = tokio::time::timeout(Duration::from_secs(5), &mut task).await;
        if completed.is_err() {
            task.abort();
            let _ = task.await;
        }
        completed
            .expect("zero-duration timer did not finish")
            .unwrap();
        assert_eq!(f.server().comm_state(), DccState::Enable);
        f.read_property(0).await;
    })
    .await;
}
