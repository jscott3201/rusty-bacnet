use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex as StdMutex};

use bacnet_encoding::apdu::decode_apdu;
use bacnet_encoding::npdu::decode_npdu;
use bacnet_objects::audit::AuditLogObject;
pub(super) use bacnet_objects::audit::test_support::HeldAuditStorage;
use bacnet_objects::clock::{ClockFrame, ClockReader};
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_objects::log_persistence::LockPolicy;
use bacnet_services::audit::AuditNotificationRequest;
use bacnet_types::constructed::{BACnetAuditNotification, BACnetRecipient};
use bacnet_types::enums::{AuditOperation, ServiceSupported};
use bacnet_types::primitives::{BACnetTimeStamp, Date, ObjectIdentifier, PropertyValue, Time};

use super::*;

struct FixedClock;

impl ClockReader for FixedClock {
    fn read_clock(&self) -> Option<ClockFrame> {
        Some(ClockFrame {
            local_date: Date {
                year: 124,
                month: 2,
                day: 29,
                day_of_week: 4,
            },
            local_time: Time {
                hour: 12,
                minute: 0,
                second: 30,
                hundredths: 0,
            },
            utc_offset: 0,
            daylight_savings_status: false,
        })
    }
}

pub(super) fn oid(object_type: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(object_type, instance).unwrap()
}

pub(super) fn notification(operation: AuditOperation) -> BACnetAuditNotification {
    BACnetAuditNotification {
        source_timestamp: Some(BACnetTimeStamp::Time(Time {
            hour: 12,
            minute: 0,
            second: 0,
            hundredths: 0,
        })),
        target_timestamp: None,
        // Deliberately conflicts with transport provenance. The server must
        // preserve it as peer-reported payload, never rewrite or authenticate it.
        source_device: BACnetRecipient::Device(oid(ObjectType::DEVICE, 999)),
        source_object: None,
        operation,
        source_comment: None,
        target_comment: None,
        invoke_id: Some(200),
        source_user_id: None,
        source_user_role: None,
        target_device: BACnetRecipient::Device(oid(ObjectType::DEVICE, 2)),
        target_object: None,
        target_property: None,
        target_priority: None,
        target_value: None,
        current_value: None,
        result: None,
    }
}

pub(super) fn request_bytes(notifications: Vec<BACnetAuditNotification>) -> Bytes {
    let mut bytes = BytesMut::new();
    AuditNotificationRequest { notifications }
        .try_encode(&mut bytes)
        .unwrap();
    bytes.freeze()
}

pub(super) fn database(
    persistence: Arc<HeldAuditStorage>,
    sink_instance: u32,
) -> Arc<RwLock<ObjectDatabase>> {
    database_with_device(persistence, sink_instance, Some(DeviceConfig::default()))
}

pub(super) fn database_with_device(
    persistence: Arc<HeldAuditStorage>,
    sink_instance: u32,
    device_config: Option<DeviceConfig>,
) -> Arc<RwLock<ObjectDatabase>> {
    let mut db = ObjectDatabase::new();
    db.set_clock_reader(Some(Arc::new(FixedClock)));
    if let Some(device_config) = device_config {
        db.add(Box::new(DeviceObject::new(device_config).unwrap()))
            .unwrap();
    }
    db.add(Box::new(
        AuditLogObject::new(sink_instance, "audit", 16, persistence, LockPolicy::Require).unwrap(),
    ))
    .unwrap();
    Arc::new(RwLock::new(db))
}

pub(super) fn confirmed_request(invoke_id: u8, service_request: Bytes) -> ConfirmedRequestPdu {
    ConfirmedRequestPdu {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: false,
        max_segments: None,
        max_apdu_length: 1476,
        invoke_id,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
        service_request,
    }
}

pub(super) async fn dispatch(
    db: &Arc<RwLock<ObjectDatabase>>,
    config: &ServerConfig,
    confirmed_request_tracker: &Arc<ConfirmedRequestTracker>,
    invoke_id: u8,
    source_mac: &[u8],
    source_network: Option<NpduAddress>,
    service_request: Bytes,
) -> Result<Apdu, tokio::sync::oneshot::error::RecvError> {
    dispatch_confirmed(
        db,
        config,
        confirmed_request_tracker,
        source_mac,
        source_network,
        confirmed_request(invoke_id, service_request),
    )
    .await
}

pub(super) async fn dispatch_confirmed(
    db: &Arc<RwLock<ObjectDatabase>>,
    config: &ServerConfig,
    confirmed_request_tracker: &Arc<ConfirmedRequestTracker>,
    source_mac: &[u8],
    source_network: Option<NpduAddress>,
    confirmed: ConfirmedRequestPdu,
) -> Result<Apdu, tokio::sync::oneshot::error::RecvError> {
    let network = Arc::new(NetworkLayer::new(BipTransport::new(
        Ipv4Addr::LOCALHOST,
        0,
        Ipv4Addr::BROADCAST,
    )));
    let (tx, rx) = oneshot::channel();
    BACnetServer::<BipTransport>::handle_confirmed_request(
        &RequestServices {
            db: Arc::clone(db),
            ..RequestServices::for_test(Arc::clone(&network), config.clone())
        },
        confirmed_request_tracker,
        &Arc::new(crate::server::request_tasks::RequestTasks::default()).spawner(),
        source_mac,
        source_network,
        confirmed,
        Some(tx),
    )
    .await;
    rx.await
        .map(|bytes| decode_apdu(decode_npdu(bytes).unwrap().payload).unwrap())
}

/// Wait until the Audit Log `log` has run every storage job it has queued
/// so far. A refused change spends its record numbers in memory at once,
/// and the image from memory that takes them to storage runs on the log's
/// writer after the request has been answered (#2921): read storage after
/// this, not straight after the answer. The guard is let go before the
/// wait.
///
/// The wait runs on Tokio's blocking pool, which holds paused time still
/// until it ends. The log's writer is a thread of its own: awaited on the
/// runtime, the wait leaves it idle, and paused time then leaps from timer
/// to timer (seconds of it per millisecond the writer takes), so a reply
/// deadline running meanwhile, such as a forward's three seconds, expires
/// before the test can answer it (#3088's held-forward test failed in CI
/// so).
pub(super) async fn audit_log_settled(db: &RwLock<ObjectDatabase>, log: ObjectIdentifier) {
    let wait = db
        .write()
        .await
        .get_mut(&log)
        .and_then(|object| object.durable_writes())
        .and_then(|writes| writes.settle_forgotten_writes())
        .expect("an Audit Log whose storage is open");
    tokio::task::spawn_blocking(move || wait.block())
        .await
        .expect("the wait ends");
}

pub(super) async fn count(db: &Arc<RwLock<ObjectDatabase>>, sink: ObjectIdentifier) -> (u64, u64) {
    let db = db.read().await;
    let object = db.get(&sink).unwrap();
    let PropertyValue::Unsigned(records) = object
        .read_property(PropertyIdentifier::RECORD_COUNT, None)
        .unwrap()
    else {
        unreachable!()
    };
    let PropertyValue::Unsigned(total) = object
        .read_property(PropertyIdentifier::TOTAL_RECORD_COUNT, None)
        .unwrap()
    else {
        unreachable!()
    };
    (records, total)
}

#[tokio::test]
async fn authorized_routed_request_preserves_provenance_and_duplicate_is_silent() {
    let persistence = Arc::new(HeldAuditStorage::default());
    let sink = oid(ObjectType::AUDIT_LOG, 7);
    let db = database(persistence.clone(), 7);
    let contexts = Arc::new(StdMutex::new(Vec::new()));
    let observed = contexts.clone();
    let mut config = ServerConfig {
        audit_notification_sink: Some(sink),
        ..ServerConfig::default()
    };
    config.policy = Some(Arc::new(crate::FnPolicy::new().audit_notification(
        move |context| {
            observed.lock().unwrap().push(context.clone());
            true
        },
    )));
    let confirmed_request_tracker = Arc::new(ConfirmedRequestTracker::default());
    let routed = NpduAddress {
        network: 55,
        mac_address: MacAddr::from_slice(&[0xaa]),
    };
    let source_report = notification(AuditOperation::WRITE);
    let mut target_report = source_report.clone();
    target_report.source_timestamp = None;
    target_report.target_timestamp = Some(BACnetTimeStamp::Time(Time {
        hour: 12,
        minute: 0,
        second: 4,
        hundredths: 0,
    }));
    let bytes = request_bytes(vec![source_report, target_report]);

    let response = dispatch(
        &db,
        &config,
        &confirmed_request_tracker,
        9,
        &[0x10],
        Some(routed.clone()),
        bytes.clone(),
    )
    .await
    .unwrap();
    assert!(matches!(response, Apdu::SimpleAck(_)));
    assert_eq!(count(&db, sink).await, (1, 1));
    let context = contexts.lock().unwrap().first().unwrap().clone();
    assert_eq!(context.source_mac, MacAddr::from_slice(&[0x10]));
    assert_eq!(context.source_network, Some(routed));
    assert_eq!(context.invoke_id, 9);
    assert_eq!(context.audit_log_sink, sink);
    assert_eq!(
        context.request.notifications[0].source_device,
        BACnetRecipient::Device(oid(ObjectType::DEVICE, 999))
    );

    assert!(
        dispatch(
            &db,
            &config,
            &confirmed_request_tracker,
            9,
            &[0x10],
            context.source_network,
            bytes
        )
        .await
        .is_err()
    );
    assert_eq!(count(&db, sink).await, (1, 1));
    assert_eq!(contexts.lock().unwrap().len(), 1);

    let response = dispatch(
        &db,
        &config,
        &confirmed_request_tracker,
        9,
        &[0x10],
        None,
        request_bytes(vec![notification(AuditOperation::READ)]),
    )
    .await
    .unwrap();
    assert!(matches!(response, Apdu::SimpleAck(_)));
    assert_eq!(count(&db, sink).await, (2, 2));
    let contexts = contexts.lock().unwrap();
    assert_eq!(
        contexts.last().unwrap().source_mac,
        MacAddr::from_slice(&[0x10])
    );
    assert_eq!(contexts.last().unwrap().source_network, None);
}

#[tokio::test]
async fn policy_decode_bounds_sink_and_persistence_fail_before_success_ack() {
    let sink = oid(ObjectType::AUDIT_LOG, 7);
    for authorizer in [
        None,
        Some(crate::FnPolicy::new().audit_notification(|_| false)),
        Some(crate::FnPolicy::new().audit_notification(|_| -> bool { panic!("denied panic") })),
    ] {
        let persistence = Arc::new(HeldAuditStorage::default());
        let db = database(Arc::clone(&persistence), 7);
        let before = persistence.snapshot();
        let config = ServerConfig {
            audit_notification_sink: Some(sink),
            policy: authorizer.map(|policy| Arc::new(policy) as Arc<dyn crate::ServerPolicy>),
            ..ServerConfig::default()
        };
        let response = dispatch(
            &db,
            &config,
            &Arc::new(ConfirmedRequestTracker::default()),
            1,
            &[1],
            None,
            request_bytes(vec![notification(AuditOperation::WRITE)]),
        )
        .await
        .unwrap();
        let Apdu::Error(error) = response else {
            panic!("expected error")
        };
        assert_eq!(error.error_class, ErrorClass::SERVICES);
        assert_eq!(error.error_code, ErrorCode::SERVICE_REQUEST_DENIED);
        assert_eq!(count(&db, sink).await, (0, 0));
        assert_eq!(persistence.snapshot(), before);
    }

    let persistence = Arc::new(HeldAuditStorage::default());
    let db = database(persistence.clone(), 7);
    let before = persistence.snapshot();
    persistence.fail.store(true, Ordering::Release);
    let config = ServerConfig {
        audit_notification_sink: Some(sink),
        policy: Some(Arc::new(
            crate::FnPolicy::new().audit_notification(|_| true),
        )),
        ..ServerConfig::default()
    };
    let response = dispatch(
        &db,
        &config,
        &Arc::new(ConfirmedRequestTracker::default()),
        2,
        &[1],
        None,
        request_bytes(vec![notification(AuditOperation::WRITE)]),
    )
    .await
    .unwrap();
    assert!(matches!(response, Apdu::Error(_)));
    // The number the failed batch took stays spent (#2921).
    assert_eq!(count(&db, sink).await, (0, 1));

    // A body that doesn't decode is rejected as a syntax fault (#1446); one
    // past the size bound is refused with an Error.
    for (malformed, rejected) in [
        (Bytes::from_static(b"bad"), true),
        (
            Bytes::from(vec![0; MAX_AUDIT_NOTIFICATION_BYTES + 1]),
            false,
        ),
    ] {
        let response = dispatch(
            &db,
            &config,
            &Arc::new(ConfirmedRequestTracker::default()),
            3,
            &[1],
            None,
            malformed,
        )
        .await
        .unwrap();
        if rejected {
            assert!(matches!(response, Apdu::Reject(_)), "{response:?}");
        } else {
            assert!(matches!(response, Apdu::Error(_)), "{response:?}");
        }
        assert_eq!(count(&db, sink).await, (0, 1));
    }

    let too_many = request_bytes(
        (0..=MAX_AUDIT_NOTIFICATIONS)
            .map(|_| notification(AuditOperation::WRITE))
            .collect(),
    );
    let response = dispatch(
        &db,
        &config,
        &Arc::new(ConfirmedRequestTracker::default()),
        4,
        &[1],
        None,
        too_many,
    )
    .await
    .unwrap();
    assert!(matches!(response, Apdu::Error(_)));
    assert_eq!(count(&db, sink).await, (0, 1));

    for configured_sink in [
        None,
        Some(oid(ObjectType::ANALOG_INPUT, 7)),
        Some(oid(ObjectType::AUDIT_LOG, 99)),
    ] {
        let config = ServerConfig {
            audit_notification_sink: configured_sink,
            policy: Some(Arc::new(
                crate::FnPolicy::new().audit_notification(|_| true),
            )),
            ..ServerConfig::default()
        };
        let response = dispatch(
            &db,
            &config,
            &Arc::new(ConfirmedRequestTracker::default()),
            5,
            &[1],
            None,
            request_bytes(vec![notification(AuditOperation::READ)]),
        )
        .await
        .unwrap();
        let Apdu::Error(error) = response else {
            panic!("expected error")
        };
        assert_eq!(error.error_class, ErrorClass::SERVICES);
        assert_eq!(error.error_code, ErrorCode::SERVICE_REQUEST_DENIED);
        assert_eq!(count(&db, sink).await, (0, 1));
    }
    // The spent number reaches storage with the image from memory that
    // answers the failure, which the log's writer runs after the answer.
    audit_log_settled(&db, sink).await;
    let mut before = before.expect("an image");
    before.total_record_count += 1;
    assert_eq!(persistence.snapshot(), Some(before));
}

#[tokio::test]
async fn disabled_sink_returns_service_request_denied_without_receiver_mutation() {
    let persistence = Arc::new(HeldAuditStorage::default());
    let sink = oid(ObjectType::AUDIT_LOG, 7);
    let db = database(Arc::clone(&persistence), 7);
    {
        let mut db = db.write().await;
        db.get_mut(&sink)
            .unwrap()
            .write_property(
                PropertyIdentifier::ENABLE,
                None,
                PropertyValue::Boolean(false),
                None,
            )
            .unwrap();
    }
    let durable_before = persistence.snapshot();
    let count_before = count(&db, sink).await;
    let config = ServerConfig {
        audit_notification_sink: Some(sink),
        policy: Some(Arc::new(
            crate::FnPolicy::new().audit_notification(|_| true),
        )),
        ..ServerConfig::default()
    };
    let response = dispatch(
        &db,
        &config,
        &Arc::new(ConfirmedRequestTracker::default()),
        6,
        &[1],
        None,
        request_bytes(vec![notification(AuditOperation::WRITE)]),
    )
    .await
    .unwrap();
    let Apdu::Error(error) = response else {
        panic!("expected error")
    };
    assert_eq!(error.error_class, ErrorClass::SERVICES);
    assert_eq!(error.error_code, ErrorCode::SERVICE_REQUEST_DENIED);
    assert_eq!(count(&db, sink).await, count_before);
    assert_eq!(persistence.snapshot(), durable_before);
}

#[tokio::test]
async fn missing_or_invalid_device_apdu_timeout_is_operational_problem_without_mutation() {
    let sink = oid(ObjectType::AUDIT_LOG, 7);
    for device_config in [
        None,
        Some(DeviceConfig {
            identity: bacnet_objects::DeviceIdentity::default().with_apdu_segment_timeout_ms(5000),
            apdu_timeout: 0,
            ..DeviceConfig::default()
        }),
    ] {
        let persistence = Arc::new(HeldAuditStorage::default());
        let db = database_with_device(Arc::clone(&persistence), 7, device_config);
        let before = persistence.snapshot();
        let config = ServerConfig {
            audit_notification_sink: Some(sink),
            policy: Some(Arc::new(
                crate::FnPolicy::new().audit_notification(|_| true),
            )),
            ..ServerConfig::default()
        };
        let response = dispatch(
            &db,
            &config,
            &Arc::new(ConfirmedRequestTracker::default()),
            7,
            &[1],
            None,
            request_bytes(vec![notification(AuditOperation::WRITE)]),
        )
        .await
        .unwrap();
        let Apdu::Error(error) = response else {
            panic!("expected error")
        };
        assert_eq!(error.error_class, ErrorClass::DEVICE);
        assert_eq!(error.error_code, ErrorCode::OPERATIONAL_PROBLEM);
        assert_eq!(count(&db, sink).await, (0, 0));
        assert_eq!(persistence.snapshot(), before);
    }
}

#[test]
fn executed_service_truth_includes_confirmed_and_unconfirmed_receipt() {
    assert!(EXECUTED_CONFIRMED.contains(&ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION));
    assert!(
        EXECUTED_UNCONFIRMED.contains(&UnconfirmedServiceChoice::UNCONFIRMED_AUDIT_NOTIFICATION)
    );
    assert!(
        bacnet_objects::device::EXECUTED_SERVICES
            .contains(&ServiceSupported::CONFIRMED_AUDIT_NOTIFICATION)
    );
    assert!(
        bacnet_objects::device::EXECUTED_SERVICES
            .contains(&ServiceSupported::UNCONFIRMED_AUDIT_NOTIFICATION)
    );
}

#[test]
fn generic_and_bip_builders_store_the_same_explicit_receiver_policy() {
    let sink = oid(ObjectType::AUDIT_LOG, 7);
    let generic = BACnetServer::<BipTransport>::generic_builder()
        .audit_notification_sink(sink)
        .policy(
            crate::FnPolicy::new()
                .audit_notification(|_| true)
                .unconfirmed_audit_notification(|_| true),
        );
    assert_eq!(generic.config.audit_notification_sink, Some(sink));
    assert!(generic.config.policy.is_some());
    assert!(generic.config.policy.is_some());

    let bip = BACnetServer::<BipTransport>::bip_builder()
        .audit_notification_sink(sink)
        .policy(
            crate::FnPolicy::new()
                .audit_notification(|_| true)
                .unconfirmed_audit_notification(|_| true),
        );
    assert_eq!(bip.config.audit_notification_sink, Some(sink));
    assert!(bip.config.policy.is_some());
    assert!(bip.config.policy.is_some());
}

#[cfg(feature = "sc-tls")]
#[test]
fn sc_builder_exposes_the_same_explicit_receiver_policy() {
    let sink = oid(ObjectType::AUDIT_LOG, 7);
    let sc = BACnetServer::<
        bacnet_transport::sc::ScTransport<bacnet_transport::sc_tls::TlsWebSocket>,
    >::sc_builder()
    .audit_notification_sink(sink)
    .policy(
        crate::FnPolicy::new()
            .audit_notification(|_| true)
            .unconfirmed_audit_notification(|_| true),
    );
    assert_eq!(sc.config.audit_notification_sink, Some(sink));
    assert!(sc.config.policy.is_some());
    assert!(sc.config.policy.is_some());
}

#[path = "audit_notification_receipt_tests.rs"]
mod receipt_tests;

#[path = "audit_notification_staging_tests.rs"]
mod staging_tests;
