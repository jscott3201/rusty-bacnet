//! Typed source recipient provision, route configuration and atomic preflight.

use super::*;
use bacnet_objects::property_metadata::is_writable_property;
use bacnet_transport::link::BipLink;
use bacnet_types::enums::Reliability;
use std::net::{Ipv4Addr, SocketAddrV4};

const BROADCAST: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 255);

/// A B/IP node's builder with what a source binding needs beside it: the
/// Device, its database, the read-only server and the selected Reporter.
fn builder() -> NodeBuilder<BipLink> {
    Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, BROADCAST))
        .device(crate::identity::DeviceIdentity::new(123, 42).unwrap())
        .database(database())
        .server(read_only_server())
        .source_audit_reporter(selected())
}

fn destination() -> ObjectIdentifier {
    oid(ObjectType::DEVICE, 456)
}

fn address() -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 42), 0xbac1)
}

fn reliability(object: &dyn BACnetObject) -> PropertyValue {
    object
        .read_property(PropertyIdentifier::RELIABILITY, None)
        .unwrap()
}

// Move a builder-validated value into the existing counting fixture solely to
// observe preflight/start/send ordering. There is no generic public setter.
async fn configured_session(
    builder: NodeBuilder<Prebuilt<TestTransport>>,
    db: ObjectDatabase,
    selection: ObjectIdentifier,
) -> Node<TestTransport> {
    let mut checked = self::builder()
        .source_audit_device_binding(destination(), address())
        .build()
        .await
        .unwrap();
    let mut session = built(builder, db, selection).await;
    session.source_audit_bindings = std::mem::take(&mut checked.source_audit_bindings);
    session
}

#[tokio::test]
async fn source_bindings_validate_all_entries() {
    for (device, endpoint) in [
        (selected(), address()),
        (
            oid(ObjectType::DEVICE, ObjectIdentifier::MAX_INSTANCE),
            address(),
        ),
        (
            destination(),
            SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 47808),
        ),
        (
            destination(),
            SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 1), 47808),
        ),
        (destination(), SocketAddrV4::new(Ipv4Addr::BROADCAST, 47808)),
        (destination(), SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)),
    ] {
        assert!(
            builder()
                .source_audit_device_binding(device, endpoint)
                .build()
                .await
                .is_err()
        );
    }
    assert!(
        builder()
            .source_audit_device_binding(destination(), address())
            .source_audit_device_binding(destination(), address())
            .build()
            .await
            .is_err()
    );
    for instance in [0, ObjectIdentifier::MAX_INSTANCE - 1] {
        assert!(
            builder()
                .source_audit_device_binding(oid(ObjectType::DEVICE, instance), address())
                .build()
                .await
                .is_ok()
        );
    }
}

/// A binding only routes the source Reporter's records, so one without a
/// Reporter is refused by the build (#2617), where before it was taken and
/// did nothing; a provisioned recipient without a Reporter stays inert.
#[tokio::test]
async fn bindings_need_a_source_selection_and_provision_alone_stays_inert() {
    let refused = Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, BROADCAST))
        .device(crate::identity::DeviceIdentity::new(123, 42).unwrap())
        .database(database())
        .server(read_only_server())
        .source_audit_device_binding(destination(), address())
        .build()
        .await
        .map(drop)
        .unwrap_err();
    let refused = Error::from(refused).to_string();
    assert!(
        refused.contains("need source_audit_reporter()"),
        "{refused}"
    );
    let (builder, _peer, observed) = session();
    let mut session = builder.database(database()).build().await.unwrap();
    session.start().await.unwrap();
    assert!(!bacnet_objects::property_metadata::has_property(
        &session
            .database
            .as_ref()
            .unwrap()
            .read()
            .await
            .get(&oid(ObjectType::DEVICE, 123))
            .unwrap()
            .property_metadata(),
        PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT
    ));
    assert_eq!(observed.sends.load(Ordering::SeqCst), 0);
    session.stop().await.unwrap();
}

#[tokio::test]
async fn recipient_preserves_all_source_preflight_failures_and_retry() {
    for case in [
        "no database",
        "no device",
        "lower device",
        "identity mismatch",
        "wrong selection type",
        "missing reporter",
        "no capability",
        "capability mismatch",
        "conflicting source",
        "unknown source",
    ] {
        let (builder, _peer, observed) = session();
        let mut db = database();
        let expected = match case {
            // A Reporter without a database is the build's refusal now:
            // the stock database the start would build has no recipient.
            "no database" => "give it with database()",
            "no device" => {
                db.remove(&oid(ObjectType::DEVICE, 123)).unwrap();
                "concrete local Device"
            }
            // A lower Device is the local Device (#1204), so identity 123 is
            // a mismatch.
            "lower device" => {
                let lower = oid(ObjectType::DEVICE, 50);
                let mut other = crate::identity::DeviceIdentity::new(50, 42)
                    .unwrap()
                    .build_database()
                    .unwrap();
                db.add(other.remove(&lower).unwrap().unwrap()).unwrap();
                "must match identity"
            }
            "identity mismatch" => "must match identity",
            "wrong selection type" => "must be an Audit Reporter",
            "missing reporter" => "absent from the database",
            "no capability" | "capability mismatch" => {
                db.add(Box::new(ForeignReporter {
                    oid: selected(),
                    source: Some(false),
                    capability: (case == "capability mismatch")
                        .then(|| AuditReporterObject::new(3, "Wrong identity").unwrap()),
                }))
                .unwrap();
                "lacks the Audit Reporter capability"
            }
            _ => {
                db.add(Box::new(ForeignReporter {
                    oid: target(),
                    source: (case == "conflicting source").then_some(true),
                    capability: None,
                }))
                .unwrap();
                if case == "conflicting source" {
                    "conflicting source"
                } else {
                    "cannot determine"
                }
            }
        };
        let builder = builder.device(
            crate::identity::DeviceIdentity::new(
                if case == "identity mismatch" {
                    456
                } else {
                    123
                },
                42,
            )
            .unwrap(),
        );
        let selection = match case {
            "wrong selection type" => destination(),
            "missing reporter" => oid(ObjectType::AUDIT_REPORTER, 99),
            _ => selected(),
        };
        if case == "no database" {
            let refused = builder
                .source_audit_reporter(selection)
                .build()
                .await
                .map(drop)
                .unwrap_err();
            let refused = Error::from(refused).to_string();
            assert!(refused.contains(expected), "{refused}");
            assert_eq!(observed.starts.load(Ordering::SeqCst), 0);
            continue;
        }
        let mut session = configured_session(builder, db, selection).await;
        let bindings = session.source_audit_bindings.clone();
        // Reuses pointer/source/deletion assertions and exact start/send counters.
        rejected(&mut session, &observed, expected).await;
        assert_eq!(session.source_audit_bindings, bindings);
        // A node starts once its settings are right: the next one.
        let (builder, _peer, observed) = super::session();
        let mut session = configured_session(builder, database(), selected()).await;
        session.start().await.unwrap();
        session.stop().await.unwrap();
        assert_eq!(session.source_audit_bindings, bindings);
        assert_eq!(observed.starts.load(Ordering::SeqCst), 1);
        assert_eq!(observed.sends.load(Ordering::SeqCst), 0);
        assert_eq!(session.active_leases(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn retained_config_sets_availability_without_clearing_failure_or_sending() {
    for configured in [false, true] {
        let (builder, _peer, observed) = session();
        let db = database();
        let reporter = db.get(&selected()).unwrap().audit_reporter().unwrap();
        let status = reporter.status_internal();
        status.set_configured(configured);
        // Existing failures must not be cleared by static configuration.
        status.complete_delivery(status.begin_delivery(), false);
        let expected = PropertyValue::Enumerated(Reliability::COMMUNICATION_FAILURE.to_raw());
        let epoch = status.begin_delivery();
        let auditing_failure_epoch = status.auditing_failure_epoch();
        let mut session = configured_session(builder, db, selected()).await;
        let bindings = session.source_audit_bindings.clone();
        session.start().await.unwrap();
        tokio::time::advance(Duration::from_secs(60)).await;
        tokio::task::yield_now().await;
        assert_eq!(session.source_audit_bindings, bindings);
        assert_eq!(observed.sends.load(Ordering::SeqCst), 0);
        assert_eq!(session.active_leases(), 0);
        {
            let db = session.database.as_ref().unwrap().read().await;
            assert_eq!(reliability(db.get(&selected()).unwrap()), expected);
        }
        let weak = Arc::downgrade(session.database.as_ref().unwrap());
        session.stop().await.unwrap();
        assert_eq!(session.source_audit_bindings, bindings);
        assert_eq!(session.active_leases(), 0);
        drop(session);
        assert!(weak.upgrade().is_none());
        assert_eq!(observed.starts.load(Ordering::SeqCst), 1);
        assert_eq!(observed.stops.load(Ordering::SeqCst), 1);
        assert_eq!(observed.sends.load(Ordering::SeqCst), 0);
        assert_eq!(status.begin_delivery(), epoch);
        assert_eq!(status.auditing_failure_epoch(), auditing_failure_epoch);
    }
}

#[tokio::test(start_paused = true)]
async fn drop_without_stop_adds_no_recipient_work_or_retained_database() {
    let (builder, _peer, observed) = session();
    let mut session = configured_session(builder, database(), selected()).await;
    session.start().await.unwrap();
    let weak = Arc::downgrade(session.database.as_ref().unwrap());
    let coordinator = session.coordinator();
    drop(session);
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(60)).await;
    crate::session::eventually::eventually(
        Duration::from_secs(2),
        "the dropped session lets go of the database",
        async || weak.upgrade().is_none(),
    )
    .await;
    assert_eq!(coordinator.active_count().unwrap(), 0);
    assert_eq!(observed.sends.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn direct_bip_ipv4_start_stop_silently() {
    for confirmed in [false, true] {
        let peer = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let std::net::SocketAddr::V4(address) = peer.local_addr().unwrap() else {
            panic!("IPv4 peer required");
        };
        let mut db = database();
        db.get_mut(&selected())
            .unwrap()
            .audit_reporter_mut()
            .expect("an Audit Reporter")
            .configure(
                AuditLevel::AUDIT_ALL,
                bacnet_types::bitstring::AuditOperationFlags::from_bits(0xff).unwrap(),
                confirmed,
                None,
                bacnet_types::bitstring::BACnetPriorityFilter::all(),
                None,
            )
            .unwrap();
        let reporter = db.get(&selected()).unwrap().audit_reporter().unwrap();
        let original = std::ptr::from_ref(reporter);
        let status = reporter.status_internal();
        let initial_delivery = status.begin_delivery();
        let configuration_error =
            PropertyValue::Enumerated(Reliability::CONFIGURATION_ERROR.to_raw());
        assert_eq!(reliability(reporter), configuration_error);
        let mut session = builder()
            .database(db)
            .source_audit_device_binding(destination(), address)
            .build()
            .await
            .unwrap();
        let bindings = session.source_audit_bindings.clone();
        session.start().await.unwrap();
        assert!(session.server().is_some());
        assert_eq!(session.source_audit_bindings, bindings);
        {
            let db = session.database.as_ref().unwrap().read().await;
            assert!(source(&db, selected()));
            assert!(!source(&db, target()));
            let reporter = db.get(&selected()).unwrap().audit_reporter().unwrap();
            assert!(std::ptr::eq(original, reporter));
            assert!(Arc::ptr_eq(&status, &reporter.status_internal()));
            assert_eq!(
                reliability(reporter),
                PropertyValue::Enumerated(Reliability::NO_FAULT_DETECTED.to_raw())
            );
            let device = db.get(&oid(ObjectType::DEVICE, 123)).unwrap();
            assert!(bacnet_objects::property_metadata::has_property(
                &device.property_metadata(),
                PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT
            ));
            assert!(
                device
                    .read_property(PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT, None)
                    .is_ok()
            );
            assert!(
                bacnet_objects::property_metadata::required_properties(&device.property_metadata())
                    .any(|required| required == PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT)
            );
            assert!(is_writable_property(
                device,
                PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT
            ));
            // Served beside the recipient, both required (#2960).
            for property in [
                PropertyIdentifier::AUDIT_LEVEL,
                PropertyIdentifier::AUDITABLE_OPERATIONS,
            ] {
                assert!(
                    bacnet_objects::property_metadata::required_properties(
                        &device.property_metadata()
                    )
                    .any(|required| required == property)
                );
                assert!(is_writable_property(device, property));
                assert!(device.read_property(property, None).is_ok());
            }
        }
        let mut bytes = [0; 2048];
        assert!(
            tokio::time::timeout(Duration::from_millis(30), peer.recv_from(&mut bytes))
                .await
                .is_err()
        );
        assert_eq!(session.active_leases(), 0);
        session.stop().await.unwrap();
        assert_eq!(session.source_audit_bindings, bindings);
        drop(session);
        assert!(
            matches!(peer.try_recv_from(&mut bytes), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
        );
        assert_eq!(status.begin_delivery(), initial_delivery);
    }
}

/// How many times a node reads its link's B/IP broadcast endpoint as it
/// starts with no source Audit Reporter selected (its ingress, server and
/// Network Port each read it once): the reads the test below allows beside
/// the source Audit's one, as it plans its routes. (Before #2617 PR 5b it
/// ran on a client-only session, whose ingress alone read it besides: 2.)
async fn reads_without_source() -> usize {
    let (builder, _peer, observed) = session();
    let mut node = builder.database(database()).build().await.unwrap();
    node.start().await.unwrap();
    let reads = observed.bip_reads.load(Ordering::SeqCst);
    node.stop().await.unwrap();
    reads
}

#[tokio::test]
async fn source_post_start_broadcast_fact_invalidates_device_route_without_callbacks() {
    let unsourced = reads_without_source().await;
    let (builder, _peer, observed) = session();
    let mut session = built(builder, database(), selected()).await;
    session
        .source_audit_bindings
        .push((destination(), "192.168.1.255:47808".parse().unwrap()));
    session.start().await.unwrap();
    assert_eq!(observed.bip_reads.load(Ordering::SeqCst), unsourced + 1);
    {
        let mut db = session.database.as_ref().unwrap().write().await;
        let reporter = db.get(&selected()).unwrap().audit_reporter().unwrap();
        assert_eq!(
            reliability(reporter),
            PropertyValue::Enumerated(Reliability::CONFIGURATION_ERROR.to_raw())
        );
        let mut bytes = bytes::BytesMut::new();
        bacnet_encoding::constructed::encode_recipient(
            &mut bytes,
            &bacnet_types::constructed::BACnetRecipient::Address(
                bacnet_types::constructed::BACnetAddress {
                    network_number: 0,
                    mac_address: bacnet_types::MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]),
                },
            ),
        )
        .unwrap();
        assert!(
            db.get_mut(&oid(ObjectType::DEVICE, 123))
                .unwrap()
                .write_property(
                    PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT,
                    None,
                    PropertyValue::ApplicationData(bytes.to_vec()),
                    None
                )
                .is_err()
        );
    }
    assert_eq!(observed.bip_reads.load(Ordering::SeqCst), unsourced + 1);
    assert_eq!(observed.sends.load(Ordering::SeqCst), 0);
    session.stop().await.unwrap();
}

#[tokio::test]
async fn source_post_start_address_rejection_joins_ingress_and_is_terminal() {
    let (builder, _peer, observed) = session();
    let mut db = database();
    db.get_mut(&oid(ObjectType::DEVICE, 123))
        .unwrap()
        .device_authority_internal()
        .unwrap()
        .provision_audit_recipient(bacnet_types::constructed::BACnetRecipient::Address(
            bacnet_types::constructed::BACnetAddress {
                network_number: 0,
                mac_address: bacnet_types::MacAddr::from_slice(&[192, 168, 1, 255, 0xBA, 0xC0]),
            },
        ))
        .unwrap();
    let mut session = built(builder, db, selected()).await;
    let refused = session.start().await.unwrap_err();
    assert_eq!(observed.starts.load(Ordering::SeqCst), 1);
    assert_eq!(
        observed.stops.load(Ordering::SeqCst),
        1,
        "post-start failure must join ingress before returning"
    );
    assert!(!session.is_running());
    assert_eq!(
        session.lifecycle.load(Ordering::Acquire),
        Lifecycle::Stopped as u8
    );
    assert!(session.client().is_err() && session.server().is_none());
    assert_eq!(session.active_leases(), 0);
    // The terminal start hands the database back (#2766).
    let db = refused.into_parts().1.expect("the database comes back");
    assert!(!source(&db, selected()));
    assert!(session.start().await.unwrap_err().database().is_none());
}

/// The link's broadcast address is no route at any port (#2348), as the
/// server's Device bindings refuse it: a binding to it at another port
/// leaves the Device unresolved once the started link's broadcast endpoint
/// is known, and a recipient write naming it is refused at run time with the
/// value unchanged.
#[tokio::test]
async fn source_refuses_the_link_broadcast_address_at_any_port() {
    let other_port = || bacnet_types::MacAddr::from_slice(&[192, 168, 1, 255, 0xBA, 0xC1]);
    let (builder, _peer, observed) = session();
    let mut session = built(builder, database(), selected()).await;
    session
        .source_audit_bindings
        .push((destination(), "192.168.1.255:47809".parse().unwrap()));
    session.start().await.unwrap();
    {
        let db = session.database.as_ref().unwrap().read().await;
        let reporter = db.get(&selected()).unwrap().audit_reporter().unwrap();
        assert_eq!(
            reliability(reporter),
            PropertyValue::Enumerated(Reliability::CONFIGURATION_ERROR.to_raw())
        );
    }
    assert_eq!(observed.sends.load(Ordering::SeqCst), 0);
    session.stop().await.unwrap();

    let (builder, _peer, observed) = self::session();
    let mut session = configured_session(builder, database(), selected()).await;
    session.start().await.unwrap();
    let mut bytes = bytes::BytesMut::new();
    bacnet_encoding::constructed::encode_recipient(
        &mut bytes,
        &bacnet_types::constructed::BACnetRecipient::Address(
            bacnet_types::constructed::BACnetAddress {
                network_number: 0,
                mac_address: other_port(),
            },
        ),
    )
    .unwrap();
    {
        let mut db = session.database.as_ref().unwrap().write().await;
        let device = db.get_mut(&oid(ObjectType::DEVICE, 123)).unwrap();
        let before = device
            .read_property(PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT, None)
            .unwrap();
        assert!(
            device
                .write_property(
                    PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT,
                    None,
                    PropertyValue::ApplicationData(bytes.to_vec()),
                    None
                )
                .is_err()
        );
        assert_eq!(
            device
                .read_property(PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT, None)
                .unwrap(),
            before
        );
    }
    assert_eq!(observed.sends.load(Ordering::SeqCst), 0);
    session.stop().await.unwrap();
}
