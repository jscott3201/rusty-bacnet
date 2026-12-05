use super::*;
use bacnet_types::error::RemoteError;

#[tokio::test]
async fn dcc_disable_rate_validation_before_start() {
    assert!(ServerConfig::default().dcc_disable_rate_limit.is_none());
    for limit in [
        DccDisableRateLimit {
            capacity: 0,
            ..Default::default()
        },
        DccDisableRateLimit {
            capacity: 65536,
            ..Default::default()
        },
        DccDisableRateLimit {
            capacity: u32::MAX,
            ..Default::default()
        },
        DccDisableRateLimit {
            refill_interval_ms: 0,
            ..Default::default()
        },
        DccDisableRateLimit {
            refill_interval_ms: 86_400_001,
            ..Default::default()
        },
        DccDisableRateLimit {
            refill_interval_ms: u64::MAX,
            ..Default::default()
        },
    ] {
        assert!(limit.validate().is_err());
        let started = Arc::new(AtomicBool::new(false));
        let config = ServerConfig {
            dcc_disable_rate_limit: Some(limit),
            ..Default::default()
        };
        let error = BACnetServer::start(config, ObjectDatabase::new(), never_start(&started))
            .await
            .map_err(Error::from)
            .err()
            .unwrap();
        assert!(
            matches!(error, Error::InvalidConfig(m) if m.to_string().contains("DCC disable rate"))
        );
        assert!(
            BACnetServer::generic_builder()
                .transport(never_start(&started))
                .dcc_disable_rate_limit(Some(limit))
                .build()
                .await
                .is_err()
        );
        assert!(!started.load(Ordering::Acquire));
        let error = BACnetServer::bip_builder()
            .dcc_disable_rate_limit(Some(limit))
            .build()
            .await
            .map_err(Error::from)
            .err()
            .unwrap();
        assert!(
            matches!(error, Error::InvalidConfig(m) if m.to_string().contains("DCC disable rate"))
        );
    }
    for limit in [
        DccDisableRateLimit {
            capacity: 1,
            refill_interval_ms: 1,
        },
        DccDisableRateLimit {
            capacity: 65535,
            refill_interval_ms: 86_400_000,
        },
    ] {
        assert!(limit.validate().is_ok());
    }
}

#[cfg(feature = "sc-tls")]
#[tokio::test]
async fn dcc_disable_rate_validation_before_sc_dial() {
    for limit in [
        DccDisableRateLimit {
            capacity: 0,
            ..Default::default()
        },
        DccDisableRateLimit {
            refill_interval_ms: u64::MAX,
            ..Default::default()
        },
    ] {
        let error = BACnetServer::sc_builder()
            .hub_url("not-a-websocket-url")
            .tls_config(crate::server::sc_builder::test_tls_config())
            .device_uuid(crate::server::sc_builder::TEST_DEVICE_UUID)
            .dcc_disable_rate_limit(Some(limit))
            .build()
            .await
            .map_err(Error::from)
            .err()
            .unwrap();
        assert!(
            matches!(error, Error::InvalidConfig(m) if m.to_string().contains("DCC disable rate"))
        );
    }
}

#[test]
fn dcc_source_restriction_configuration_bounds() {
    // #1157: an entry holds 1 to BACnetAddress::MAX_MAC_LEN octets, the
    // longest source address the network layer delivers (#1141).
    let longest = bacnet_types::constructed::BACnetAddress::MAX_MAC_LEN;
    for length in [0, longest + 1, 255, 256, 65536] {
        for source in [
            DccSource::Direct(vec![1; length]),
            DccSource::Routed {
                network: 7,
                address: vec![1; length],
            },
        ] {
            assert!(
                matches!(DccSourceRestriction::new(vec![source]),
                    Err(Error::InvalidConfig(m)) if m.to_string().contains("DCC source address")),
                "{length}-octet entry"
            );
        }
    }
    for network in [0, 65535] {
        assert!(
            DccSourceRestriction::new(vec![DccSource::Routed {
                network,
                address: vec![1]
            }])
            .is_err()
        );
    }
    // More entries than the cap is a limit reached, not a bad entry (#1833).
    assert!(matches!(
        DccSourceRestriction::new(vec![DccSource::Direct(vec![1]); 257]),
        Err(Error::LimitReached(m)) if m.to_string() == "DCC source restriction allows at most 256 entries"
    ));
    assert!(DccSourceRestriction::new(vec![DccSource::Direct(vec![1; longest]); 256]).is_ok());
    assert!(
        DccSourceRestriction::new(vec![
            DccSource::Routed {
                network: 65534,
                address: vec![1; longest],
            };
            256
        ])
        .is_ok()
    );
    for entries in [vec![], vec![DccSource::Direct(vec![1])]] {
        let restriction = DccSourceRestriction::new(entries).unwrap();
        assert!(
            restriction
                .validate_policy(DccPolicy::RequirePassword)
                .is_ok()
        );
        for policy in [DccPolicy::DenyAll, DccPolicy::LegacyPermissive] {
            assert!(restriction.validate_policy(policy).is_err());
        }
    }
}

#[tokio::test]
async fn dcc_source_restriction_builds_with_the_longest_entries() {
    // #1157: a server builds with 18-octet entries; one octet more never
    // reaches the builder, since the restriction refuses it.
    let longest = bacnet_types::constructed::BACnetAddress::MAX_MAC_LEN;
    let restriction = DccSourceRestriction::new(vec![
        DccSource::Direct(vec![0x2a; longest]),
        DccSource::Routed {
            network: 7,
            address: vec![0x2b; longest],
        },
    ])
    .unwrap();
    let mut server = BACnetServer::generic_builder()
        .transport(TestTransport::new())
        .dcc_policy(DccPolicy::RequirePassword)
        .dcc_password("required")
        .dcc_source_restriction(Some(restriction))
        .build()
        .await
        .unwrap();
    server.stop().await.unwrap();
    assert!(DccSourceRestriction::new(vec![DccSource::Direct(vec![0x2a; longest + 1])]).is_err());
}

#[tokio::test]
async fn dcc_source_restriction_rejected_before_start() {
    for policy in [DccPolicy::DenyAll, DccPolicy::LegacyPermissive] {
        let restriction = Some(DccSourceRestriction::new(vec![]).unwrap());
        let started = Arc::new(AtomicBool::new(false));
        let config = ServerConfig {
            dcc_policy: policy,
            dcc_source_restriction: restriction.clone(),
            ..Default::default()
        };
        let error = BACnetServer::start(config, ObjectDatabase::new(), never_start(&started))
            .await
            .map_err(Error::from)
            .err()
            .unwrap();
        assert!(
            matches!(error, Error::InvalidConfig(m) if m.to_string().contains("source restriction"))
        );
        assert!(
            BACnetServer::generic_builder()
                .transport(never_start(&started))
                .dcc_policy(policy)
                .dcc_source_restriction(restriction.clone())
                .build()
                .await
                .is_err()
        );
        assert!(!started.load(Ordering::Acquire));
        let error = BACnetServer::bip_builder()
            .dcc_policy(policy)
            .dcc_source_restriction(restriction)
            .build()
            .await
            .map_err(Error::from)
            .err()
            .unwrap();
        assert!(
            matches!(error, Error::InvalidConfig(m) if m.to_string().contains("source restriction"))
        );
    }
}

#[cfg(feature = "sc-tls")]
#[tokio::test]
async fn dcc_source_restriction_rejected_before_sc_dial() {
    for policy in [DccPolicy::DenyAll, DccPolicy::LegacyPermissive] {
        let error = BACnetServer::sc_builder()
            .hub_url("not-a-websocket-url")
            .tls_config(crate::server::sc_builder::test_tls_config())
            .device_uuid(crate::server::sc_builder::TEST_DEVICE_UUID)
            .dcc_policy(policy)
            .dcc_source_restriction(Some(DccSourceRestriction::new(vec![]).unwrap()))
            .build()
            .await
            .map_err(Error::from)
            .err()
            .unwrap();
        assert!(
            matches!(error, Error::InvalidConfig(m) if m.to_string().contains("source restriction"))
        );
    }
}

#[tokio::test]
async fn dcc_source_denied_enable_still_occupies_recovery() {
    let (mut server, _, mut started) = fixture_with_config(
        "source denial",
        ServerConfig {
            dcc_policy: DccPolicy::RequirePassword,
            dcc_password: Some("required".into()),
            dcc_source_restriction: Some(DccSourceRestriction::new(vec![]).unwrap()),
            ..Default::default()
        },
    )
    .await;
    server.comm_state.set_for_test(DccState::DisableInitiation);
    for id in 1..=2 {
        dispatch(&server, enable(id, Some("required")), source(id), None).await;
        observed(&mut started).await;
        assert_eq!(server.comm_state(), DccState::DisableInitiation);
        assert!(server.dcc_timer.lock().await.is_none());
        assert!(
            matches!(held_sends(&server).frames.lock().unwrap().last(), Some(Apdu::Error(e))
            if e.error_class == ErrorClass::SERVICES && e.error_code == ErrorCode::SERVICE_REQUEST_DENIED)
        );
    }
    assert_eq!(server.request_admission_counters().recovery_active, 2);
    assert_eq!(
        server.request_admission_counters().recovery_admitted_total,
        2
    );
    assert_eq!(server.dcc_outcome_counters().policy_denied_total, 2);
    server.stop().await.unwrap();
}

#[test]
fn dcc_configured_validation_retains_decode_password_unknown_mode_precedence() {
    use crate::server::dcc_outcomes::DccOutcome;
    for policy in [
        DccPolicy::DenyAll,
        DccPolicy::RequirePassword,
        DccPolicy::LegacyPermissive,
    ] {
        let password = Some("required".to_owned());
        let validate = |data: &[u8]| {
            let check = |supplied: Option<&str>| {
                handlers::device_mgmt::unthrottled(password.as_deref(), supplied)
            };
            handlers::device_mgmt::validate_dcc(data, check, policy)
                .expect_err("each request here is refused")
        };
        // `[1]` announces one contents octet and holds none (#1374): the
        // request's Reject for a missing parameter (#1446).
        let failure = validate(&[0x19]);
        assert!(
            matches!(failure.error, Error::Remote(RemoteError::Reject { reason })
            if reason == RejectReason::MISSING_REQUIRED_PARAMETER)
        );
        assert!(matches!(failure.outcome, DccOutcome::Malformed));
        // The password is checked before the mode, so an unknown mode with
        // no password is a password failure.
        let failure = validate(&[0x19, 3]);
        assert!(
            matches!(failure.error, Error::Remote(RemoteError::Error { class, code })
            if class == ErrorClass::SECURITY && code == ErrorCode::PASSWORD_FAILURE)
        );
        assert!(matches!(failure.outcome, DccOutcome::PasswordFailure));
        // The peer's undefined mode, refused as out of range at the
        // enable-disable member, after any time-duration (#1833); it still
        // goes out as SERVICES / OTHER, not as a Reject.
        for (time_duration, at) in [(None, 0), (Some(5), 2), (Some(300), 3)] {
            let mut data = BytesMut::new();
            DeviceCommunicationControlRequest {
                time_duration,
                enable_disable: EnableDisable::from_raw(3),
                password: password.clone(),
            }
            .encode(&mut data)
            .unwrap();
            let failure = validate(&data);
            assert!(matches!(
                failure.error,
                Error::Decoding(refused)
                    if refused.kind == bacnet_types::error::DecodingKind::OutOfRange
                        && refused.label == "unknown EnableDisable value"
                        && refused.offset == at
            ));
            assert_eq!(
                bacnet_device_core::reply::error_fields(&failure.error),
                (ErrorClass::SERVICES, ErrorCode::OTHER)
            );
            assert!(matches!(failure.outcome, DccOutcome::Malformed));
        }
    }
}

pub(super) async fn legacy_fixture() -> (
    BACnetServer<TestTransport>,
    mpsc::Sender<ReceivedNpdu>,
    mpsc::UnboundedReceiver<oneshot::Receiver<()>>,
) {
    fixture_with_config(
        "recovery",
        ServerConfig {
            device: bacnet_objects::DeviceIdentity::default()
                .with_segmentation(Segmentation::SEGMENTED_BOTH),
            dcc_policy: DccPolicy::LegacyPermissive,
            ..Default::default()
        },
    )
    .await
}

#[tokio::test]
async fn dcc_require_password_rejected_before_start() {
    for password in [None, Some(String::new())] {
        let started = Arc::new(AtomicBool::new(false));
        let config = ServerConfig {
            dcc_policy: DccPolicy::RequirePassword,
            dcc_password: password.clone(),
            ..Default::default()
        };
        let error = BACnetServer::start(config, ObjectDatabase::new(), never_start(&started))
            .await
            .map_err(Error::from)
            .err()
            .unwrap();
        assert!(
            matches!(error, Error::InvalidConfig(m) if m.to_string().contains("nonempty dcc_password"))
        );
        let mut builder = BACnetServer::generic_builder()
            .transport(never_start(&started))
            .dcc_policy(DccPolicy::RequirePassword);
        if let Some(password) = &password {
            builder = builder.dcc_password(password);
        }
        assert!(builder.build().await.is_err());
        assert!(!started.load(Ordering::Acquire));
        let mut builder = BACnetServer::bip_builder().dcc_policy(DccPolicy::RequirePassword);
        if let Some(password) = &password {
            builder = builder.dcc_password(password);
        }
        assert!(builder.build().await.is_err());
    }
    for policy in [DccPolicy::DenyAll, DccPolicy::LegacyPermissive] {
        for password in [None, Some(String::new()), Some("x".repeat(100))] {
            assert!(policy.validate(&password).is_ok());
        }
    }
    let config = ServerConfig {
        dcc_password: Some("secret-sentinel".into()),
        ..Default::default()
    };
    let debug = format!("{config:?}");
    assert!(!debug.contains("secret-sentinel"));
    assert!(debug.contains("DenyAll"));
}

/// A configured DCC or ReinitializeDevice password over 20 characters could
/// never be sent, so the server refuses it before start; 20 multi-octet
/// characters are within the limit (#2060).
#[tokio::test]
async fn configured_password_over_twenty_characters_rejected_before_start() {
    let too_long = "é".repeat(21);
    for (config, name) in [
        (
            ServerConfig {
                dcc_password: Some(too_long.clone()),
                ..Default::default()
            },
            "dcc_password",
        ),
        (
            ServerConfig {
                reinit_password: Some(too_long.clone()),
                ..Default::default()
            },
            "reinit_password",
        ),
    ] {
        let started = Arc::new(AtomicBool::new(false));
        let error = BACnetServer::start(config, ObjectDatabase::new(), never_start(&started))
            .await
            .map_err(Error::from)
            .err()
            .unwrap();
        assert!(
            matches!(&error, Error::InvalidConfig(m) if m.to_string() == format!("{name} exceeds the 20-character limit")),
            "{error:?}"
        );
        assert!(!started.load(Ordering::Acquire));
    }
    let fits = "é".repeat(20);
    let config = ServerConfig {
        dcc_password: Some(fits.clone()),
        reinit_password: Some(fits),
        ..Default::default()
    };
    config.validate_dcc_config().unwrap();
}

/// An empty DCC or ReinitializeDevice password could never match, since a
/// request's empty password decodes as none, so the server refuses it before
/// start in every policy (#2094).
#[tokio::test]
async fn configured_empty_password_rejected_before_start() {
    for policy in [DccPolicy::DenyAll, DccPolicy::LegacyPermissive] {
        for name in ["dcc_password", "reinit_password"] {
            let mut config = ServerConfig {
                dcc_policy: policy,
                ..Default::default()
            };
            match name {
                "dcc_password" => config.dcc_password = Some(String::new()),
                _ => config.reinit_password = Some(String::new()),
            }
            let started = Arc::new(AtomicBool::new(false));
            let error = BACnetServer::start(config, ObjectDatabase::new(), never_start(&started))
                .await
                .map_err(Error::from)
                .err()
                .unwrap();
            assert!(
                matches!(&error, Error::InvalidConfig(m) if m.to_string() == format!("{name} is empty; leave it unset for no password")),
                "{error:?}"
            );
            assert!(!started.load(Ordering::Acquire));
        }
    }
    assert!(
        BACnetServer::bip_builder()
            .reinit_password("")
            .build()
            .await
            .is_err()
    );
}

#[cfg(feature = "sc-tls")]
#[tokio::test]
async fn dcc_require_password_rejected_before_sc_dial() {
    for password in [None, Some("")] {
        let mut builder = BACnetServer::sc_builder()
            .hub_url("not-a-websocket-url")
            .tls_config(crate::server::sc_builder::test_tls_config())
            .device_uuid(crate::server::sc_builder::TEST_DEVICE_UUID)
            .dcc_policy(DccPolicy::RequirePassword);
        if let Some(password) = password {
            builder = builder.dcc_password(password);
        }
        let error = Error::from(builder.build().await.err().unwrap());
        assert!(
            matches!(error, Error::InvalidConfig(m) if m.to_string().contains("nonempty dcc_password"))
        );
    }
}

#[tokio::test]
async fn dcc_default_recovery_admission_does_not_authorize_enable() {
    for password in [None, Some("required")] {
        let (mut server, _tx, mut started) = fixture_with_config(
            "default deny",
            ServerConfig {
                dcc_password: password.map(str::to_owned),
                ..Default::default()
            },
        )
        .await;
        server.comm_state.set_for_test(DccState::DisableInitiation);
        for id in 1..=2 {
            dispatch(&server, enable(id, password), source(id), None).await;
            observed(&mut started).await;
            assert_eq!(server.comm_state(), DccState::DisableInitiation);
            assert!(server.dcc_timer.lock().await.is_none());
            assert!(
                matches!(held_sends(&server).frames.lock().unwrap().last(), Some(Apdu::Error(e))
                if e.error_class == ErrorClass::SERVICES && e.error_code == ErrorCode::SERVICE_REQUEST_DENIED)
            );
        }
        let counters = server.request_admission_counters();
        assert_eq!(counters.recovery_admitted_total, 2);
        assert_eq!(counters.recovery_active, 2);
        server.stop().await.unwrap();
    }
}
