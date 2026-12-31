//! A write and the intrinsic transition it causes commit as one step
//! (#2530): a ReadProperty that waits for the database behind the write
//! reads the object before both or after both, never with the new
//! Reliability or value beside the old Event_State.
//!
//! Each read test holds the database, queues the write, queues a second
//! peer's ReadProperty of Status_Flags behind it (Tokio grants the lock in
//! turn), then lets both go. With the two steps under separate guards, the
//! read landed between them. The order tests check that committed
//! transitions reach the wire in the order they committed.

use super::*;
use crate::server::event_notifications_tests::notification_class_0_broadcasting;
use crate::server::test_transport::{BIP_LOCAL_MAC, SendLog, SentFrame, TestTransport};
use bacnet_encoding::apdu::encode_apdu;
use bacnet_encoding::constructed::decode_event_notification;
use bacnet_encoding::npdu::{Npdu, encode_npdu};
use bacnet_encoding::primitives::encode_property_value;
use bacnet_objects::analog::AnalogInputObject;
use bacnet_objects::binary::BinaryValueObject;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_objects::multistate::MultiStateInputObject;
use bacnet_objects::staging::{StagingConfig, StagingObject};
use bacnet_objects::traits::BACnetObject;
use bacnet_services::common::BACnetPropertyValue;
use bacnet_services::cov::CovNotificationRequest;
use bacnet_services::cov_multiple::CovNotificationMultipleRequest;
use bacnet_services::list_manipulation::ListElementRequest;
use bacnet_services::read_property::{ReadPropertyAckRef, ReadPropertyRequest};
use bacnet_services::wpm::{WriteAccessSpecification, WritePropertyMultipleRequest};
use bacnet_services::write_property::WritePropertyRequest;
use bacnet_test_support::wait_until_for;
use bacnet_transport::port::{ReceivedNpdu, TransportProvenance};
use bacnet_types::constructed::{BACnetDeviceObjectReference, BACnetStageLimitValue};
use bacnet_types::enums::{EngineeringUnits, EventState, Reliability};
use std::sync::atomic::{AtomicBool, AtomicU8};
use tokio::sync::{Semaphore, mpsc};

/// An Input's return to service, over the wire and through this harness.
#[path = "input_return_to_service_tests.rs"]
mod input_return_to_service_tests;

/// How long a wait for notifications takes: their bound before the shared
/// helpers (#2917), one period of the intrinsic sweep (1 s). The sweep
/// commits transitions and sends their notifications by itself, so a longer
/// wait on the paused clock lets it run again and again in the write's place.
const ONE_SWEEP: Duration = Duration::from_secs(1);

const IN_ALARM: u8 = 0x80;
const FAULT: u8 = 0x40;
const OUT_OF_SERVICE: u8 = 0x10;
const WRITER: [u8; 6] = [10, 0, 0, 7, 0xBA, 0xC0];
const READER: [u8; 6] = [10, 0, 0, 8, 0xBA, 0xC0];
const SUBSCRIBER: [u8; 6] = [10, 0, 0, 9, 0xBA, 0xC0];
const PV: PropertyIdentifier = PropertyIdentifier::PRESENT_VALUE;

fn ai(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance).unwrap()
}

fn bv1() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::BINARY_VALUE, 1).unwrap()
}

fn stg1() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::STAGING, 1).unwrap()
}

fn encoded(value: PropertyValue) -> Vec<u8> {
    let mut buf = BytesMut::new();
    encode_property_value(&mut buf, &value).unwrap();
    buf.to_vec()
}

/// Every transition, for Event_Enable.
fn all_transitions() -> PropertyValue {
    PropertyValue::BitString {
        unused_bits: 5,
        data: vec![0xE0],
    }
}

/// Holds the next send it is armed for in the transport, until released.
/// The frame is logged before the hold, as the transport logs every send.
struct Hold {
    armed: AtomicBool,
    held: Semaphore,
    release: Semaphore,
}

impl Default for Hold {
    fn default() -> Self {
        Self {
            armed: AtomicBool::new(false),
            held: Semaphore::new(0),
            release: Semaphore::new(0),
        }
    }
}

impl Hold {
    async fn take(&self, matches: bool) {
        if matches && self.armed.swap(false, Ordering::SeqCst) {
            self.held.add_permits(1);
            self.release.acquire().await.unwrap().forget();
        }
    }

    /// Wait, on the paused clock, until the armed send is held.
    async fn engaged(&self) {
        let held = tokio::time::timeout(Duration::from_secs(5), self.held.acquire());
        held.await.expect("the send is held").unwrap().forget();
    }
}

/// The transport's holds: the next SimpleACK to the writer, and the next
/// EventNotification broadcast.
#[derive(Default)]
struct Holds {
    ack: Hold,
    event: Hold,
}

impl Holds {
    async fn on_send(&self, frame: SentFrame) {
        let apdu = frame.apdu();
        let ack = !frame.broadcast
            && frame.mac.as_slice() == WRITER
            && matches!(apdu, Apdu::SimpleAck(_));
        self.ack.take(ack).await;
        let event = frame.broadcast
            && matches!(&apdu, Apdu::UnconfirmedRequest(request)
                if request.service_choice
                    == UnconfirmedServiceChoice::UNCONFIRMED_EVENT_NOTIFICATION);
        self.event.take(event).await;
    }
}

struct Gap {
    server: BACnetServer<TestTransport>,
    tx: mpsc::Sender<ReceivedNpdu>,
    sent: SendLog,
    holds: Arc<Holds>,
    invoke_id: AtomicU8,
}

impl Gap {
    /// AI-1 and AI-2, reporting every transition, out of service when
    /// `out_of_service` so a peer may write their Reliability.
    async fn start(out_of_service: bool) -> Self {
        Self::start_with(|db| {
            for instance in [1, 2] {
                let name = format!("AI-{instance}");
                let units = EngineeringUnits::DEGREES_CELSIUS;
                let mut object = AnalogInputObject::new(instance, &name, units).unwrap();
                let oos = PropertyValue::Boolean(out_of_service);
                for (property, value) in [
                    (PropertyIdentifier::OUT_OF_SERVICE, oos),
                    (PropertyIdentifier::EVENT_ENABLE, all_transitions()),
                ] {
                    object.write_property(property, None, value, None).unwrap();
                }
                db.add(Box::new(object)).unwrap();
            }
        })
        .await
    }

    /// A Device, Notification Class 0 broadcasting every transition, and
    /// what `extend` adds.
    async fn start_with(extend: impl FnOnce(&mut ObjectDatabase)) -> Self {
        let mut db = clocked_test_database();
        db.add(Box::new(
            DeviceObject::new(DeviceConfig {
                identity: bacnet_objects::DeviceIdentity::default().with_name("Dev"),
                ..DeviceConfig::default()
            })
            .unwrap(),
        ))
        .unwrap();
        db.add(Box::new(notification_class_0_broadcasting()))
            .unwrap();
        extend(&mut db);
        let holds = Arc::new(Holds::default());
        let on_send = Arc::clone(&holds);
        let (tx, rx) = mpsc::channel(16);
        let transport = TestTransport::builder()
            .local_mac(&BIP_LOCAL_MAC)
            .inbound(rx)
            .on_send(move |frame| {
                let holds = Arc::clone(&on_send);
                async move {
                    holds.on_send(frame).await;
                    Ok(())
                }
            })
            .build();
        let sent = transport.sent();
        let server = BACnetServer::start(ServerConfig::default(), db, transport)
            .await
            .expect("server should start");
        // Clear of the sweeps at whole seconds.
        tokio::time::sleep(Duration::from_millis(200)).await;
        Self {
            server,
            tx,
            sent,
            holds,
            invoke_id: AtomicU8::new(0),
        }
    }

    /// Deliver a confirmed request from `peer`; its invoke ID.
    async fn request(
        &self,
        peer: &[u8],
        service_choice: ConfirmedServiceChoice,
        body: BytesMut,
    ) -> u8 {
        let invoke_id = self.invoke_id.fetch_add(1, Ordering::SeqCst) + 1;
        let mut payload = BytesMut::new();
        let pdu = Apdu::ConfirmedRequest(ConfirmedRequestPdu {
            segmented: false,
            more_follows: false,
            segmented_response_accepted: false,
            max_segments: None,
            max_apdu_length: 1476,
            invoke_id,
            sequence_number: None,
            proposed_window_size: None,
            service_choice,
            service_request: body.freeze(),
        });
        encode_apdu(&mut payload, &pdu).unwrap();
        let mut npdu = BytesMut::new();
        let fields = Npdu {
            expecting_reply: true,
            payload: payload.freeze(),
            ..Npdu::default()
        };
        encode_npdu(&mut npdu, &fields).unwrap();
        self.tx
            .send(ReceivedNpdu {
                direct_response: None,
                npdu: npdu.freeze(),
                source_mac: MacAddr::from_slice(peer),
                link_layer_group: false,
                data_attributes: Vec::new(),
                provenance: TransportProvenance::unverified(),
                reply_tx: None,
            })
            .await
            .unwrap();
        invoke_id
    }

    /// The answer `peer` got to its request `invoke_id`, waited for on the
    /// paused clock.
    async fn response(&self, peer: &[u8], invoke_id: u8) -> Apdu {
        for _ in 0..1_000 {
            let answer = self.sent.unicasts().into_iter().find_map(|frame| {
                if frame.mac.as_slice() != peer {
                    return None;
                }
                let apdu = frame.apdu();
                let id = match &apdu {
                    Apdu::SimpleAck(ack) => ack.invoke_id,
                    Apdu::ComplexAck(ack) => ack.invoke_id,
                    Apdu::Error(error) => error.invoke_id,
                    _ => return None,
                };
                (id == invoke_id).then_some(apdu)
            });
            if let Some(answer) = answer {
                return answer;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        panic!("no answer to request {invoke_id}");
    }

    async fn acknowledged(&self, peer: &[u8], invoke_id: u8) {
        let answer = self.response(peer, invoke_id).await;
        assert!(matches!(answer, Apdu::SimpleAck(_)), "{answer:?}");
    }

    /// `peer`'s WriteProperty of `oid`'s `property`.
    async fn send_write(
        &self,
        peer: &[u8],
        oid: ObjectIdentifier,
        property: PropertyIdentifier,
        value: PropertyValue,
    ) -> u8 {
        let mut body = BytesMut::new();
        WritePropertyRequest {
            object_identifier: oid,
            property_identifier: property,
            property_array_index: None,
            property_value: encoded(value),
            priority: None,
        }
        .encode(&mut body)
        .unwrap();
        self.request(peer, ConfirmedServiceChoice::WRITE_PROPERTY, body)
            .await
    }

    /// The writer's WriteProperty of `oid`'s Reliability.
    async fn send_reliability(&self, oid: ObjectIdentifier, reliability: Reliability) -> u8 {
        let value = PropertyValue::Enumerated(reliability.to_raw());
        self.send_write(&WRITER, oid, PropertyIdentifier::RELIABILITY, value)
            .await
    }

    /// The writer's WritePropertyMultiple of `writes`, one specification
    /// each: object, property, value and priority.
    async fn send_multiple(
        &self,
        writes: &[(
            ObjectIdentifier,
            PropertyIdentifier,
            PropertyValue,
            Option<u8>,
        )],
    ) -> u8 {
        let specs = writes
            .iter()
            .map(
                |(oid, property, value, priority)| WriteAccessSpecification {
                    object_identifier: *oid,
                    list_of_properties: vec![BACnetPropertyValue {
                        property_identifier: *property,
                        property_array_index: None,
                        value: encoded(value.clone()),
                        priority: *priority,
                    }],
                },
            )
            .collect();
        let mut body = BytesMut::new();
        WritePropertyMultipleRequest {
            list_of_write_access_specs: specs,
        }
        .encode(&mut body)
        .unwrap();
        let service = ConfirmedServiceChoice::WRITE_PROPERTY_MULTIPLE;
        self.request(&WRITER, service, body).await
    }

    /// The writer's WritePropertyMultiple of each object's Reliability.
    async fn send_reliabilities(&self, oids: &[ObjectIdentifier], reliability: Reliability) -> u8 {
        let value = PropertyValue::Enumerated(reliability.to_raw());
        let writes: Vec<_> = oids
            .iter()
            .map(|oid| (*oid, PropertyIdentifier::RELIABILITY, value.clone(), None))
            .collect();
        self.send_multiple(&writes).await
    }

    /// The reader's ReadProperty of `oid`'s Status_Flags; its invoke ID.
    async fn send_read_flags(&self, oid: ObjectIdentifier) -> u8 {
        let mut body = BytesMut::new();
        ReadPropertyRequest {
            object_identifier: oid,
            property_identifier: PropertyIdentifier::STATUS_FLAGS,
            property_array_index: None,
        }
        .encode(&mut body);
        let service = ConfirmedServiceChoice::READ_PROPERTY;
        self.request(&READER, service, body).await
    }

    /// The Status_Flags the reader's request `invoke_id` was answered with.
    async fn read_flags(&self, invoke_id: u8) -> u8 {
        let Apdu::ComplexAck(ack) = self.response(&READER, invoke_id).await else {
            panic!("the read is answered with a ComplexACK");
        };
        let value = ReadPropertyAckRef::decode(&ack.service_ack).unwrap();
        let value = value.property_value;
        assert_eq!(&value[..2], &[0x82, 0x04], "four-bit Status_Flags");
        value[2]
    }

    /// Run `write` with the database held, queue the reader's ReadProperty
    /// of `read`'s Status_Flags behind it, then let both go. What `write`
    /// returned, and the flags the reader got.
    async fn read_behind<F: std::future::Future>(
        &self,
        read: ObjectIdentifier,
        write: F,
    ) -> (F::Output, u8) {
        let held = self.server.database().read().await;
        tokio::join!(write, async {
            // The write queues for the database, then the read behind it.
            tokio::time::sleep(Duration::from_millis(1)).await;
            let id = self.send_read_flags(read).await;
            tokio::time::sleep(Duration::from_millis(1)).await;
            drop(held);
            self.read_flags(id).await
        })
    }

    /// [`Self::read_behind`] for a request that takes the database twice,
    /// a first guard (a durable stage, or the write that starts a Staging
    /// plan) and then the one under test: the test takes the database back
    /// between the two, so the second queues behind it and the read behind
    /// that.
    async fn read_behind_second<F: std::future::Future>(
        &self,
        read: ObjectIdentifier,
        write: F,
    ) -> (F::Output, u8) {
        let database = self.server.database();
        let first = database.read().await;
        let (second, written) = tokio::join!(
            async {
                // Queued behind the request's first guard.
                tokio::time::sleep(Duration::from_millis(1)).await;
                database.read().await
            },
            async {
                let written = write.await;
                tokio::time::sleep(Duration::from_millis(2)).await;
                drop(first);
                written
            }
        );
        // The request's second guard queues behind the test, the read
        // behind it.
        tokio::time::sleep(Duration::from_millis(1)).await;
        let id = self.send_read_flags(read).await;
        tokio::time::sleep(Duration::from_millis(1)).await;
        drop(second);
        (written, self.read_flags(id).await)
    }

    async fn event_state(&self, oid: ObjectIdentifier) -> u32 {
        let db = self.server.database().read().await;
        let object = db.get(&oid).unwrap();
        match object.read_property(PropertyIdentifier::EVENT_STATE, None) {
            Ok(PropertyValue::Enumerated(state)) => state,
            other => panic!("Event_State read as {other:?}"),
        }
    }

    /// An unconfirmed whole-object SubscribeCOV from the subscriber.
    async fn subscribe(&self, oid: ObjectIdentifier) {
        let mut table = self.server.cov_table.write().await;
        table
            .subscribe(CovSubscription {
                subscriber_mac: MacAddr::from_slice(&SUBSCRIBER),
                subscriber_network: None,
                subscriber_process_identifier: 1,
                monitored_object_identifier: oid,
                issue_confirmed_notifications: false,
                expires_at: None,
                last_notified_observation: None,
                monitored_property: None,
                monitored_property_array_index: None,
                cov_increment: None,
                notification_kind: CovNotificationKind::Single,
                timestamped: false,
            })
            .unwrap();
    }

    /// The Status_Flags of each COV notification the subscriber got.
    fn cov_flags(&self) -> Vec<u8> {
        self.sent
            .unicasts()
            .into_iter()
            .filter(|frame| frame.mac.as_slice() == SUBSCRIBER)
            .filter_map(|frame| match frame.apdu() {
                Apdu::UnconfirmedRequest(request)
                    if request.service_choice
                        == UnconfirmedServiceChoice::UNCONFIRMED_COV_NOTIFICATION =>
                {
                    let report = CovNotificationRequest::decode(&request.service_request);
                    let report = report.unwrap();
                    let flags = report
                        .list_of_values
                        .iter()
                        .find(|value| value.property_identifier == PropertyIdentifier::STATUS_FLAGS)
                        .expect("Status_Flags reported")
                        .value
                        .clone();
                    Some(flags[2])
                }
                _ => None,
            })
            .collect()
    }

    /// A timestamped COV-multiple reference to `property` of `oid`,
    /// reported at once (Max_Notification_Delay 0).
    async fn subscribe_timed(&self, oid: ObjectIdentifier, property: PropertyIdentifier) {
        let mac = MacAddr::from_slice(&SUBSCRIBER);
        let context = bacnet_device_core::cov::MultipleContextKey {
            recipient: bacnet_device_core::cov::CovRecipient::from_endpoint(&mac, None),
            process_id: 2,
            confirmed: false,
        };
        let route = bacnet_device_core::cov::SubscriberEndpoint::new(&SUBSCRIBER, None);
        let expires_at = crate::runtime_clock::core_now() + bacnet_time::Duration::from_secs(300);
        let subscription = CovSubscription {
            subscriber_mac: mac,
            subscriber_network: None,
            subscriber_process_identifier: 2,
            monitored_object_identifier: oid,
            issue_confirmed_notifications: false,
            expires_at: Some(expires_at),
            last_notified_observation: None,
            monitored_property: Some(property),
            monitored_property_array_index: None,
            cov_increment: None,
            notification_kind: CovNotificationKind::Multiple,
            timestamped: true,
        };
        let mut table = self.server.cov_table.write().await;
        let subscriptions = vec![subscription];
        table
            .subscribe_multiple(&context, &route, expires_at, 0, None, subscriptions)
            .unwrap();
    }

    /// The Status_Flags the timestamped rows the subscriber got carry: one
    /// per row the write and its transition queued (#2535).
    fn timed_flags(&self) -> Vec<u8> {
        let multiple = UnconfirmedServiceChoice::UNCONFIRMED_COV_NOTIFICATION_MULTIPLE;
        self.sent
            .unicasts()
            .into_iter()
            .filter(|frame| frame.mac.as_slice() == SUBSCRIBER)
            .filter_map(|frame| match frame.apdu() {
                Apdu::UnconfirmedRequest(request) if request.service_choice == multiple => {
                    let body = &request.service_request;
                    Some(CovNotificationMultipleRequest::decode(body).unwrap())
                }
                _ => None,
            })
            .flat_map(|report| report.list_of_cov_notifications)
            .flat_map(|item| item.list_of_values)
            .filter(|value| value.property_identifier == PropertyIdentifier::STATUS_FLAGS)
            .map(|value| value.value[2])
            .collect()
    }

    /// [`Self::events`] once at least `count` are out, on the paused clock.
    async fn wait_for_events(&self, count: usize) -> Vec<(ObjectIdentifier, EventState)> {
        let seen = std::fmt::from_fn(|f| {
            write!(f, "{count} EventNotifications (out: {:?})", self.events())
        });
        wait_until_for(ONE_SWEEP, seen, async || self.events().len() >= count).await;
        self.events()
    }

    /// The object and to-state of each EventNotification broadcast, in
    /// order.
    fn events(&self) -> Vec<(ObjectIdentifier, EventState)> {
        self.sent
            .broadcasts()
            .iter()
            .filter_map(|frame| match frame.apdu() {
                Apdu::UnconfirmedRequest(request)
                    if request.service_choice
                        == UnconfirmedServiceChoice::UNCONFIRMED_EVENT_NOTIFICATION =>
                {
                    let notification = decode_event_notification(&request.service_request);
                    let notification = notification.unwrap();
                    Some((notification.event_object_identifier, notification.to_state))
                }
                _ => None,
            })
            .collect()
    }
}

/// BV-1, reporting every transition, and STG-1, whose three stages command
/// it at priority 8: off below 30, on from 50.
fn staging(db: &mut ObjectDatabase) {
    let mut bv = BinaryValueObject::new(1, "BV-1").unwrap();
    bv.write_property(
        PropertyIdentifier::EVENT_ENABLE,
        None,
        all_transitions(),
        None,
    )
    .unwrap();
    db.add(Box::new(bv)).unwrap();
    let stage = |limit, active| BACnetStageLimitValue {
        limit,
        values: vec![active],
        deadband: 1.0,
    };
    let config = StagingConfig {
        present_value: 5.0,
        min_present_value: 0.0,
        units: EngineeringUnits::DEGREES_CELSIUS,
        priority_for_writing: 8,
        stages: vec![stage(10.0, false), stage(30.0, false), stage(50.0, true)],
        target_references: vec![BACnetDeviceObjectReference {
            device_identifier: None,
            object_identifier: bv1(),
        }],
        stage_names: None,
    };
    db.add(Box::new(StagingObject::new(1, "STG-1", config).unwrap()))
        .unwrap();
}

/// The application clears a fault: the read sees no IN_ALARM without FAULT.
#[tokio::test(start_paused = true)]
async fn a_read_behind_a_local_clear_sees_no_half_cleared_flags() {
    let gap = Gap::start(false).await;
    let oid = ai(1);
    let server = &gap.server;
    server
        .set_reliability_local(&oid, Reliability::NO_SENSOR)
        .await
        .unwrap();
    assert_eq!(gap.event_state(oid).await, EventState::FAULT.to_raw());

    let clear = server.set_reliability_local(&oid, Reliability::NO_FAULT_DETECTED);
    let (cleared, flags) = gap.read_behind(oid, clear).await;
    cleared.unwrap();
    assert_eq!(flags, 0, "read after the clear and its transition both");
    assert_eq!(gap.event_state(oid).await, EventState::NORMAL.to_raw());
}

/// A peer simulates a fault on AI-1, its Out_Of_Service TRUE, and clears it
/// with WriteProperty: the read sees FAULT and IN_ALARM together, then
/// neither.
#[tokio::test(start_paused = true)]
async fn a_read_behind_a_peer_write_property_sees_no_half_updated_flags() {
    let gap = Gap::start(true).await;
    let oid = ai(1);
    let fault = gap.send_reliability(oid, Reliability::NO_SENSOR);
    let (id, flags) = gap.read_behind(oid, fault).await;
    gap.acknowledged(&WRITER, id).await;
    assert_eq!(
        flags,
        IN_ALARM | FAULT | OUT_OF_SERVICE,
        "the fault and its transition"
    );
    assert_eq!(gap.event_state(oid).await, EventState::FAULT.to_raw());

    let clear = gap.send_reliability(oid, Reliability::NO_FAULT_DETECTED);
    let (id, flags) = gap.read_behind(oid, clear).await;
    gap.acknowledged(&WRITER, id).await;
    assert_eq!(flags, OUT_OF_SERVICE, "the clear and its transition");
    assert_eq!(gap.event_state(oid).await, EventState::NORMAL.to_raw());
}

/// One WritePropertyMultiple clears AI-1 and AI-2: the read of AI-2, the
/// second written, sees both steps of its clear or neither.
#[tokio::test(start_paused = true)]
async fn a_read_behind_a_write_property_multiple_sees_no_half_cleared_flags() {
    let gap = Gap::start(true).await;
    let oids = [ai(1), ai(2)];
    let id = gap.send_reliabilities(&oids, Reliability::NO_SENSOR).await;
    gap.acknowledged(&WRITER, id).await;
    for oid in oids {
        assert_eq!(gap.event_state(oid).await, EventState::FAULT.to_raw());
    }

    let clear = gap.send_reliabilities(&oids, Reliability::NO_FAULT_DETECTED);
    let (id, flags) = gap.read_behind(oids[1], clear).await;
    gap.acknowledged(&WRITER, id).await;
    assert_eq!(flags, OUT_OF_SERVICE, "the clear and its transition");
    for oid in oids {
        assert_eq!(gap.event_state(oid).await, EventState::NORMAL.to_raw());
    }
}

/// An AddListElement puts MSI-1's state 2 in Alarm_Values: the read sees
/// IN_ALARM with the edit, or neither.
#[tokio::test(start_paused = true)]
async fn a_read_behind_a_list_edit_sees_no_half_moved_flags() {
    let gap = Gap::start_with(|db| {
        let mut msi = MultiStateInputObject::new(1, "MSI-1", 3).unwrap();
        msi.set_present_value(2);
        db.add(Box::new(msi)).unwrap();
    })
    .await;
    let msi1 = ObjectIdentifier::new(ObjectType::MULTI_STATE_INPUT, 1).unwrap();
    gap.subscribe_timed(msi1, PropertyIdentifier::ALARM_VALUES)
        .await;
    let mut body = BytesMut::new();
    ListElementRequest {
        object_identifier: msi1,
        property_identifier: PropertyIdentifier::ALARM_VALUES,
        property_array_index: None,
        list_of_elements: vec![0x21, 2],
    }
    .encode(&mut body)
    .unwrap();
    // Alarm_Values is kept durably, so the edit stages under a guard first.
    let edit = gap.request(&WRITER, ConfirmedServiceChoice::ADD_LIST_ELEMENT, body);
    let (id, flags) = gap.read_behind_second(msi1, edit).await;
    gap.acknowledged(&WRITER, id).await;
    assert_eq!(flags, IN_ALARM, "the edit and its transition");
    assert_eq!(gap.event_state(msi1).await, EventState::OFFNORMAL.to_raw());
    assert_eq!(gap.timed_flags(), [IN_ALARM], "one timestamped row");
}

/// A peer's write of STG-1 moves it to the stage that turns BV-1 on, and the
/// plan writes BV-1 under a guard of its own: the read queued behind that
/// guard sees BV-1 on and in alarm together.
#[tokio::test(start_paused = true)]
async fn a_read_behind_a_staging_target_write_sees_no_half_moved_flags() {
    let gap = Gap::start_with(staging).await;
    gap.subscribe_timed(bv1(), PV).await;
    let write = gap.send_write(&WRITER, stg1(), PV, PropertyValue::Real(60.0));
    let (id, flags) = gap.read_behind_second(bv1(), write).await;
    gap.acknowledged(&WRITER, id).await;
    assert_eq!(flags, IN_ALARM, "the target write and its transition");
    assert_eq!(gap.event_state(bv1()).await, EventState::OFFNORMAL.to_raw());
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(gap.timed_flags(), [IN_ALARM], "one timestamped row");
}

/// One WritePropertyMultiple turns BV-1 on at priority 8, then moves STG-1
/// to a stage whose plan turns it off at the same priority. BV-1 goes into
/// alarm and back, and the wire carries the two transitions in that order,
/// so the last to-state sent is the state BV-1 is in.
#[tokio::test(start_paused = true)]
async fn a_write_and_the_staging_plan_it_starts_send_their_transitions_in_order() {
    let gap = Gap::start_with(staging).await;
    let before = gap.events().len();
    let id = gap
        .send_multiple(&[
            (bv1(), PV, PropertyValue::Enumerated(1), Some(8)),
            (stg1(), PV, PropertyValue::Real(20.0), None),
        ])
        .await;
    gap.acknowledged(&WRITER, id).await;
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(
        gap.events()[before..],
        [(bv1(), EventState::OFFNORMAL), (bv1(), EventState::NORMAL)],
        "the write's transition, then the plan's"
    );
    assert_eq!(gap.event_state(bv1()).await, EventState::NORMAL.to_raw());
}

/// Two peers fault and clear AI-1 while the first one's SimpleACK is held on
/// its way out. Each request sends its notification from a task of its own,
/// apart from its response, so the first FAULT reaches the wire while that
/// SimpleACK is still held. The test writes the clear only once the FAULT is
/// out, so the wire then carries FAULT and NORMAL in that order and the last
/// to-state sent is AI-1's. It doesn't pin the order of two requests' sends
/// in general: nothing orders sends across requests.
#[tokio::test(start_paused = true)]
async fn a_held_response_does_not_hold_back_its_notification() {
    let gap = Gap::start(true).await;
    let oid = ai(1);
    gap.holds.ack.armed.store(true, Ordering::SeqCst);
    let first = gap.send_reliability(oid, Reliability::NO_SENSOR).await;
    gap.holds.ack.engaged().await;
    let out = gap.wait_for_events(1).await;
    assert_eq!(out, [(oid, EventState::FAULT)], "out while its ACK is held");

    let value = PropertyValue::Enumerated(Reliability::NO_FAULT_DETECTED.to_raw());
    let second = gap
        .send_write(&READER, oid, PropertyIdentifier::RELIABILITY, value)
        .await;
    gap.acknowledged(&READER, second).await;
    gap.wait_for_events(2).await;
    gap.holds.ack.release.add_permits(1);
    gap.acknowledged(&WRITER, first).await;
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(
        gap.events(),
        [(oid, EventState::FAULT), (oid, EventState::NORMAL)],
        "the FAULT, then the NORMAL written once it was out"
    );
    assert_eq!(gap.event_state(oid).await, EventState::NORMAL.to_raw());
}

/// A peer's write whose EventNotification stalls on its way out, as an
/// unconfirmed copy can while its route waits for BACnet/SC address
/// resolution: the writer's SimpleACK goes out anyway, and the COV fanout
/// waits for the notification, which goes first (#889).
#[tokio::test(start_paused = true)]
async fn a_stalled_event_notification_does_not_hold_back_the_response() {
    let gap = Gap::start(true).await;
    let oid = ai(1);
    gap.subscribe(oid).await;
    gap.holds.event.armed.store(true, Ordering::SeqCst);
    let id = gap.send_reliability(oid, Reliability::NO_SENSOR).await;
    gap.holds.event.engaged().await;
    // Answered within a second of the paused clock, the notification held.
    gap.acknowledged(&WRITER, id).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(gap.cov_flags(), [], "no COV report before the notification");

    gap.holds.event.release.add_permits(1);
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(gap.events(), [(oid, EventState::FAULT)]);
    let flags = IN_ALARM | FAULT | OUT_OF_SERVICE;
    assert_eq!(gap.cov_flags(), [flags], "the COV report once it is sent");
}

/// The server stops while a write's EventNotification is stalled, after the
/// response went out. `stop()` doesn't wait for the send: it aborts it with
/// the request, so the notification handed to the transport never finishes
/// and the COV fanout the request owed never runs. The transition stays
/// committed, as a request stopped during its post-write work leaves it.
#[tokio::test(start_paused = true)]
async fn stop_aborts_a_stalled_event_notification_and_the_fanout_behind_it() {
    let mut gap = Gap::start(true).await;
    let oid = ai(1);
    gap.subscribe(oid).await;
    gap.holds.event.armed.store(true, Ordering::SeqCst);
    let id = gap.send_reliability(oid, Reliability::NO_SENSOR).await;
    gap.holds.event.engaged().await;
    gap.acknowledged(&WRITER, id).await;

    let stopped = tokio::time::timeout(Duration::from_secs(30), gap.server.stop());
    stopped.await.expect("stop returns").expect("stop succeeds");
    assert_eq!(gap.event_state(oid).await, EventState::FAULT.to_raw());
    assert_eq!(
        gap.events(),
        [(oid, EventState::FAULT)],
        "handed over, held"
    );
    assert_eq!(gap.cov_flags(), [], "no COV report");
}
