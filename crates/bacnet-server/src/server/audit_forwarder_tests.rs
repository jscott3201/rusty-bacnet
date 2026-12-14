use super::audit_notification_tests::{
    HeldAuditStorage, audit_log_settled, confirmed_request, count, notification, oid, request_bytes,
};
use super::*;
use crate::server::test_transport::{SendMode, SentFrame, TestTransport};
use bacnet_encoding::{apdu::decode_apdu, npdu::decode_npdu};
use bacnet_objects::log_persistence::LockPolicy;
use bacnet_objects::{
    audit::AuditLogObject,
    device::{DeviceConfig, DeviceObject},
};
use bacnet_transport::port::TransportProvenance;
use bacnet_types::{
    constructed::BACnetDeviceObjectReference,
    enums::{AuditOperation, Reliability},
};
use std::sync::Mutex as StdMutex;

#[path = "audit_forwarder_edge_tests.rs"]
mod edges;

#[path = "audit_forwarder_boundary_tests.rs"]
mod boundaries;
#[path = "audit_held_forward_tests.rs"]
mod held_forward;
#[path = "audit_identity_device_tests.rs"]
mod identity_device;
#[path = "audit_forwarder_recovery_tests.rs"]
mod recovery;

/// What the forwarder's link observed, and switches that steer it. The link
/// itself is the shared [`TestTransport`] built by [`Capture::port`].
#[derive(Clone, Default)]
struct Capture {
    sent: Arc<StdMutex<Vec<Bytes>>>,
    block: Arc<AtomicBool>,
    fail: Arc<AtomicBool>,
}
impl Capture {
    async fn send(self, frame: SentFrame) -> Result<(), Error> {
        assert_eq!(frame.mac.as_slice(), &[2]);
        self.sent.lock().unwrap().push(frame.npdu);
        if self.block.load(Ordering::Acquire) {
            std::future::pending::<()>().await;
        }
        if self.fail.load(Ordering::Acquire) {
            return Err(Error::Transport(std::io::Error::other("injected failure")));
        }
        Ok(())
    }

    /// A closed link with local MAC `[1]` whose unicasts run [`Self::send`],
    /// and for which [`GROUP`] is a group address (#1493).
    fn port(&self) -> TestTransport {
        let sends = self.clone();
        TestTransport::builder()
            .group_mac(GROUP)
            .broadcast(SendMode::Panic("forwarding must be unicast"))
            .on_send(move |frame| sends.clone().send(frame))
            .build()
    }
}

/// A group address of the fixture link that isn't its broadcast.
const GROUP: &[u8] = &[0xE0];

struct Fixture {
    server: BACnetServer<TestTransport>,
    store: Arc<HeldAuditStorage>,
    wire: Capture,
}

fn parent() -> BACnetDeviceObjectReference {
    BACnetDeviceObjectReference {
        device_identifier: Some(oid(ObjectType::DEVICE, 20)),
        object_identifier: oid(ObjectType::AUDIT_LOG, 7),
    }
}

async fn fixture(
    parent: Option<BACnetDeviceObjectReference>,
    binding: Option<DeviceBinding>,
) -> Fixture {
    let store = Arc::new(HeldAuditStorage::default());
    fixture_with(10, parent, binding, store).await
}

async fn fixture_with(
    local: u32,
    parent: Option<BACnetDeviceObjectReference>,
    binding: Option<DeviceBinding>,
    store: Arc<HeldAuditStorage>,
) -> Fixture {
    fixture_with_capacity(local, parent, binding, store, 16).await
}

async fn fixture_with_capacity(
    local: u32,
    parent: Option<BACnetDeviceObjectReference>,
    binding: Option<DeviceBinding>,
    store: Arc<HeldAuditStorage>,
    capacity: u32,
) -> Fixture {
    let mut log =
        AuditLogObject::new(7, "forwarder", capacity, store.clone(), LockPolicy::Require).unwrap();
    log.set_member_of(parent);
    let (server, wire) = start(local, log, binding).await;
    Fixture {
        server,
        store,
        wire,
    }
}

async fn start(
    local: u32,
    log: AuditLogObject,
    binding: Option<DeviceBinding>,
) -> (BACnetServer<TestTransport>, Capture) {
    start_with_apdu(local, log, binding, 1476).await
}

async fn start_with_apdu(
    local: u32,
    log: AuditLogObject,
    binding: Option<DeviceBinding>,
    max_apdu_length: u32,
) -> (BACnetServer<TestTransport>, Capture) {
    start_on(&[local], log, binding, max_apdu_length).await
}

/// A server whose database holds a Device at each of `devices`, in order.
async fn start_on(
    devices: &[u32],
    log: AuditLogObject,
    binding: Option<DeviceBinding>,
    max_apdu_length: u32,
) -> (BACnetServer<TestTransport>, Capture) {
    let mut db = ObjectDatabase::new();
    for &instance in devices {
        db.add(Box::new(
            DeviceObject::new(DeviceConfig {
                identity: bacnet_objects::DeviceIdentity::new(instance, 0)
                    .expect("valid Device identity")
                    .with_name(format!("Device {instance}"))
                    .with_max_apdu(u16::try_from(max_apdu_length).expect("Device APDU fits u16"))
                    .expect("valid Device APDU"),
                ..Default::default()
            })
            .unwrap(),
        ))
        .unwrap();
    }
    db.add(Box::new(log)).unwrap();
    let wire = Capture::default();
    let server = BACnetServer::start_with_clock_mode_and_bindings(
        ServerConfig {
            device: bacnet_objects::DeviceIdentity::new(
                devices.iter().copied().min().unwrap_or(1),
                0,
            )
            .unwrap()
            .with_max_apdu(u16::try_from(max_apdu_length).expect("Device APDU fits u16"))
            .expect("valid Device APDU"),
            audit_notification_sink: Some(oid(ObjectType::AUDIT_LOG, 7)),
            policy: Some(Arc::new(
                crate::FnPolicy::new()
                    .audit_notification(|_| true)
                    .unconfirmed_audit_notification(|_| true),
            )),
            enable_event_enrollment: false,
            ..Default::default()
        },
        db,
        wire.port(),
        Some(ClockConfig::default()),
        binding.into_iter().collect(),
    )
    .await
    .unwrap();
    (server, wire)
}

async fn ready() -> Fixture {
    fixture(
        Some(parent()),
        Some(DeviceBinding::local(oid(ObjectType::DEVICE, 20), [2]).unwrap()),
    )
    .await
}

fn payload(complete: bool) -> Bytes {
    let mut item = notification(AuditOperation::WRITE);
    if complete {
        item.target_timestamp = item.source_timestamp.clone();
    }
    item.source_comment = Some("source remains source".into());
    item.target_comment = Some("target remains target".into());
    item.current_value = Some(vec![0x21, 42]);
    request_bytes(vec![item])
}

impl Fixture {
    async fn confirmed(&self, invoke: u8, peer: &[u8], data: Bytes) -> Option<Apdu> {
        let s = &self.server;
        let (tx, rx) = oneshot::channel();
        BACnetServer::handle_confirmed_request(
            &s.test_services(),
            &s.confirmed_request_tracker,
            &s.request_tasks.spawner(),
            peer,
            None,
            confirmed_request(invoke, data),
            Some(tx),
        )
        .await;
        rx.await
            .ok()
            .map(|bytes| decode_apdu(decode_npdu(bytes).unwrap().payload).unwrap())
    }

    async fn unconfirmed(&self, data: Bytes) {
        let s = &self.server;
        BACnetServer::handle_unconfirmed_request(
            &s.test_unconfirmed_services(),
            UnconfirmedRequestPdu {
                service_choice: UnconfirmedServiceChoice::UNCONFIRMED_AUDIT_NOTIFICATION,
                service_request: data,
            },
            &bacnet_network::layer::ReceivedApdu {
                router_response: None,
                direct_response: None,
                apdu: Bytes::new(),
                source_mac: MacAddr::from_slice(&[3]),
                ingress_network: None,
                source_network: None,
                link_layer_group: false,
                is_group: false,
                global_broadcast: false,
                data_attributes: vec![],
                provenance: TransportProvenance::unverified(),
                reply_tx: None,
            },
        )
        .await;
    }

    async fn reliability(&self) -> PropertyValue {
        self.server
            .db
            .read()
            .await
            .get(&oid(ObjectType::AUDIT_LOG, 7))
            .unwrap()
            .read_property(PropertyIdentifier::RELIABILITY, None)
            .unwrap()
    }

    fn requests(&self) -> Vec<ConfirmedRequestPdu> {
        self.wire
            .sent
            .lock()
            .unwrap()
            .iter()
            .map(|bytes| {
                let Apdu::ConfirmedRequest(req) =
                    decode_apdu(decode_npdu(bytes.clone()).unwrap().payload).unwrap()
                else {
                    panic!("expected confirmed notification")
                };
                assert_eq!(
                    req.service_choice,
                    ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION
                );
                assert!(!req.segmented);
                req
            })
            .collect()
    }

    fn ack(&self, invoke: u8, peer: &[u8], service: ConfirmedServiceChoice) -> bool {
        self.server.notification_transactions.admit_terminal(
            peer,
            None,
            None,
            &Apdu::SimpleAck(SimpleAck {
                invoke_id: invoke,
                service_choice: service,
            }),
        )
    }
}

async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn audit_forwarding_commits_before_one_send_and_preserves_notification_bytes() {
    let mut f = ready().await;
    let data = payload(true);
    assert!(matches!(
        f.confirmed(201, &[3], data.clone()).await,
        Some(Apdu::SimpleAck(_))
    ));
    let snapshot = f.store.snapshot().unwrap();
    assert_eq!(snapshot.records.len(), 1);
    assert_eq!(snapshot.completed_receipts.len(), 1);
    settle().await;
    let requests = f.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].service_request, data);
    assert_ne!(requests[0].invoke_id, 201);
    assert!(
        f.server.db.try_write().is_ok(),
        "network wait must not retain database lock"
    );
    assert!(!f.ack(requests[0].invoke_id, &[99], requests[0].service_choice));
    assert!(!f.ack(
        requests[0].invoke_id,
        &[2],
        ConfirmedServiceChoice::READ_PROPERTY
    ));
    assert!(f.ack(requests[0].invoke_id, &[2], requests[0].service_choice));
    settle().await;
    assert_eq!(
        f.reliability().await,
        PropertyValue::Enumerated(Reliability::NO_FAULT_DETECTED.to_raw())
    );
    assert_eq!(
        f.store.snapshot(),
        Some(snapshot),
        "forwarding never deletes records"
    );
    assert!(
        f.confirmed(201, &[3], data.clone()).await.is_none(),
        "duplicate receives no second ACK"
    );
    // A new requester is not a receipt duplicate; the complete match is a
    // receipt-only commit, so it is ACKed but not forwarded again.
    assert!(matches!(
        f.confirmed(201, &[4], data.clone()).await,
        Some(Apdu::SimpleAck(_))
    ));
    f.unconfirmed(data).await;
    settle().await;
    assert_eq!(f.requests().len(), 1);
    assert_eq!(f.store.committed().completed_receipts.len(), 2);
    f.server.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn audit_forwarding_unconfirmed_merge_failure_and_no_receipt() {
    let mut f = ready().await;
    let data = payload(false);
    f.unconfirmed(data.clone()).await;
    settle().await;
    assert_eq!(f.requests()[0].service_request, data);
    assert!(f.store.committed().completed_receipts.is_empty());
    let mut target = notification(AuditOperation::WRITE);
    target.target_timestamp = target.source_timestamp.take();
    f.unconfirmed(request_bytes(vec![target])).await;
    settle().await;
    assert_eq!(f.requests().len(), 2, "complementary merge changes content");
    assert_eq!(f.store.committed().records.len(), 1);
    let sink = oid(ObjectType::AUDIT_LOG, 7);
    let before = f.store.snapshot();
    let (records, total) = count(&f.server.db, sink).await;
    // Appends and images both fail, so no image from memory lands and
    // storage goes on failing the log until both are cleared.
    f.store.fail.store(true, Ordering::Release);
    f.store.fail_images.store(true, Ordering::Release);
    let bad = request_bytes(vec![notification(AuditOperation::GENERAL)]);
    let Some(Apdu::Error(error)) = f.confirmed(202, &[3], bad.clone()).await else {
        panic!("a confirmed batch is refused while storage fails")
    };
    assert_eq!(
        (error.error_class, error.error_code),
        (
            bacnet_types::enums::ErrorClass::DEVICE,
            bacnet_types::enums::ErrorCode::OPERATIONAL_PROBLEM
        )
    );
    // The unconfirmed batch is held (#2921): unnumbered, not stored, and
    // not yet forwarded. Only the confirmed batch's number is spent.
    f.unconfirmed(bad).await;
    settle().await;
    assert_eq!(f.requests().len(), 2);
    audit_log_settled(&f.server.db, sink).await;
    assert_eq!(count(&f.server.db, sink).await, (records, total + 1));
    assert_eq!(f.store.snapshot(), before, "no image has landed");
    // Once storage is back, the server's passes store what was held, as
    // one more record, and forward it to the parent (#3088).
    f.store.fail.store(false, Ordering::Release);
    f.store.fail_images.store(false, Ordering::Release);
    for pass in 1..=20 {
        if count(&f.server.db, sink).await.0 > records {
            break;
        }
        f.server
            .db
            .write()
            .await
            .get_mut(&sink)
            .and_then(|object| object.timed())
            .expect("an Audit Log takes the server's pass")
            .advance_monotonic_time(Duration::from_secs(100 * pass));
        audit_log_settled(&f.server.db, sink).await;
    }
    assert_eq!(count(&f.server.db, sink).await, (records + 1, total + 2));
    assert!(f.store.committed().records.iter().any(|stored| matches!(
        &stored.record.datum,
        bacnet_types::constructed::BACnetAuditLogDatum::AuditNotification(held)
            if held.operation == AuditOperation::GENERAL
    )));
    for _ in 0..10 {
        if f.requests().len() > 2 {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        settle().await;
    }
    let requests = f.requests();
    assert_eq!(
        requests.len(),
        3,
        "the held record is forwarded once stored"
    );
    let forwarded =
        bacnet_services::audit::AuditNotificationRequest::decode(&requests[2].service_request)
            .unwrap();
    assert_eq!(
        forwarded.notifications,
        [notification(AuditOperation::GENERAL)]
    );
    f.server.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn audit_forwarding_invalid_parent_is_visible_at_startup_without_send() {
    let mut invalid = vec![parent(); 4];
    invalid[0].device_identifier = None;
    invalid[1].device_identifier = Some(oid(ObjectType::DEVICE, 10));
    invalid[2].object_identifier = oid(ObjectType::ANALOG_INPUT, 7);
    invalid[3].device_identifier = Some(oid(ObjectType::ANALOG_INPUT, 20));
    for parent in invalid {
        let mut f = fixture(
            Some(parent),
            Some(DeviceBinding::local(oid(ObjectType::DEVICE, 20), [2]).unwrap()),
        )
        .await;
        assert_eq!(
            f.reliability().await,
            PropertyValue::Enumerated(Reliability::CONFIGURATION_ERROR.to_raw())
        );
        assert!(f.requests().is_empty());
        assert!(matches!(
            f.confirmed(201, &[3], payload(false)).await,
            Some(Apdu::SimpleAck(_))
        ));
        settle().await;
        assert!(f.requests().is_empty());
        f.server.stop().await.unwrap();
    }
    let mut f = fixture(Some(parent()), None).await;
    assert_eq!(
        f.reliability().await,
        PropertyValue::Enumerated(Reliability::CONFIGURATION_ERROR.to_raw())
    );
    f.server.stop().await.unwrap();
}

/// A delivery whose budget ran out before its send began ends with this
/// side's I/O timeout, not the timeout that says a peer gave no answer
/// (#1833); the worker counts it as not sent either way.
#[test]
fn a_spent_delivery_budget_is_the_links_timeout() {
    let error = super::audit_forwarder::forwarding_deadline_expired();
    assert!(
        matches!(&error, Error::Transport(io) if io.kind() == std::io::ErrorKind::TimedOut),
        "{error:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn audit_forwarding_saturation_deadline_shutdown_are_bounded_without_retry() {
    let mut f = ready().await;
    f.wire.block.store(true, Ordering::Release);
    for _ in 0..65 {
        f.unconfirmed(payload(false)).await;
    }
    settle().await;
    assert_eq!(f.requests().len(), 64);
    assert_eq!(f.server.notification_transactions.active_count(), 64);
    assert_eq!(
        f.server.notification_transactions.audit_resources(),
        (false, 0, 0)
    );
    assert_eq!(
        f.reliability().await,
        PropertyValue::Enumerated(Reliability::COMMUNICATION_FAILURE.to_raw())
    );
    assert!(f.server.db.try_write().is_ok());
    tokio::time::advance(Duration::from_secs(3)).await;
    settle().await;
    assert_eq!(f.server.notification_transactions.active_count(), 0);
    assert_eq!(
        f.server.notification_transactions.audit_resources(),
        (false, 0, 64)
    );
    assert_eq!(
        f.requests().len(),
        64,
        "never retries or queues the 65th batch"
    );
    f.wire.block.store(false, Ordering::Release);
    f.unconfirmed(payload(false)).await;
    settle().await;
    let last = f.requests().pop().unwrap();
    assert!(f.ack(last.invoke_id, &[2], last.service_choice));
    settle().await;
    assert_eq!(
        f.reliability().await,
        PropertyValue::Enumerated(Reliability::NO_FAULT_DETECTED.to_raw())
    );
    f.wire.block.store(true, Ordering::Release);
    f.unconfirmed(payload(false)).await;
    settle().await;
    f.server.stop().await.unwrap();
    assert_eq!(f.server.notification_transactions.active_count(), 0);
    assert!(f.server.notification_transactions.workers_empty());
    assert_eq!(
        f.reliability().await,
        PropertyValue::Enumerated(Reliability::COMMUNICATION_FAILURE.to_raw())
    );
}

#[tokio::test]
async fn immediate_audit_forwarder_raw_1474_emits_header_1024() {
    let store = Arc::new(HeldAuditStorage::default());
    let mut log =
        AuditLogObject::new(7, "forwarder", 16, store.clone(), LockPolicy::Require).unwrap();
    log.set_member_of(Some(parent()));
    let (server, wire) = start_with_apdu(
        10,
        log,
        Some(DeviceBinding::local(oid(ObjectType::DEVICE, 20), [2]).unwrap()),
        1474,
    )
    .await;
    let mut f = Fixture {
        server,
        store,
        wire,
    };
    assert!(matches!(
        f.confirmed(1, &[3], payload(true)).await,
        Some(Apdu::SimpleAck(_))
    ));
    tokio::time::timeout(Duration::from_secs(2), async {
        while f.wire.sent.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let requests = f.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].max_apdu_length, 1024);
    assert!(f.ack(
        requests[0].invoke_id,
        &[2],
        ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION
    ));
    f.server.stop().await.unwrap();
}
