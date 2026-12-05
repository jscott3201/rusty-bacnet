//! A local write's finished post-commit task is joined at the next spawn,
//! so an idle server's request set doesn't grow with every write, from one
//! writer or several at once (#2867).

use super::super::cov_notifications_tests::recording_transport;
use super::super::*;
use crate::server::test_transport::{SendLog, TestTransport};
use bacnet_encoding::{apdu::decode_apdu, npdu::decode_npdu};
use bacnet_objects::analog::{AnalogInputObject, AnalogValueObject};
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_objects::traits::BACnetObject;
use bacnet_services::cov::CovNotificationRequest;
use bacnet_types::enums::{EngineeringUnits, Reliability};

/// How many times each kind of update runs.
const CALLS: usize = 200;

struct Fixture {
    server: BACnetServer<TestTransport>,
    sent: SendLog,
    ai: ObjectIdentifier,
    av: ObjectIdentifier,
}

/// A server no datagram ever reaches, so its dispatch loop never turns
/// after start.
async fn idle_server() -> Fixture {
    let (transport, sent) = recording_transport();
    let ai = AnalogInputObject::new(1, "AI-1", EngineeringUnits::DEGREES_CELSIUS).unwrap();
    let av = AnalogValueObject::new(1, "AV-1", EngineeringUnits::DEGREES_CELSIUS).unwrap();
    let ids = (ai.object_identifier(), av.object_identifier());
    let identity = bacnet_objects::DeviceIdentity::new(100, 0).unwrap();
    let device = DeviceObject::new(DeviceConfig {
        identity: identity.clone().with_name("Local-write-reap-test-device"),
        ..DeviceConfig::default()
    })
    .unwrap();
    let mut db = clocked_test_database();
    db.add(Box::new(device)).unwrap();
    db.add(Box::new(ai)).unwrap();
    db.add(Box::new(av)).unwrap();
    let server = BACnetServer::generic_builder()
        .device(identity)
        .transport(transport)
        .database(db)
        .enable_event_enrollment(false)
        .build()
        .await
        .unwrap();
    Fixture {
        server,
        sent,
        ai: ids.0,
        av: ids.1,
    }
}

/// The tasks the server's request set still holds, finished ones included:
/// at most the last local write's, which ends after its caller has its
/// answer and is joined by the next spawn.
fn assert_bounded(server: &BACnetServer<TestTransport>, after: &str) {
    let held = server.request_tasks.len();
    assert!(
        held <= 1,
        "after {after}, the request set holds {held} tasks; finished ones must be joined"
    );
}

#[tokio::test(start_paused = true)]
async fn local_writes_on_an_idle_server_leave_no_finished_task_behind() {
    let mut f = idle_server().await;
    for _ in 0..CALLS {
        f.server
            .set_present_value_local(&f.ai, PropertyValue::Real(21.5))
            .await
            .unwrap();
    }
    assert_bounded(&f.server, "unchanged set_present_value_local calls");
    for n in 0..CALLS {
        f.server
            .set_present_value_local(&f.ai, PropertyValue::Real(n as f32))
            .await
            .unwrap();
    }
    assert_bounded(&f.server, "changing set_present_value_local calls");
    for n in 0..CALLS {
        f.server
            .write_local(
                &f.av,
                PropertyIdentifier::PRESENT_VALUE,
                None,
                PropertyValue::Real(n as f32),
                Some(8),
                crate::LocalCommandSource::ServerDevice,
            )
            .await
            .unwrap();
    }
    assert_bounded(&f.server, "write_local calls");
    for n in 0..CALLS {
        let reliability = if n % 2 == 0 {
            Reliability::NO_FAULT_DETECTED
        } else {
            Reliability::OVER_RANGE
        };
        f.server
            .set_reliability_local(&f.ai, reliability)
            .await
            .unwrap();
    }
    assert_bounded(&f.server, "set_reliability_local calls");
    f.server.stop().await.unwrap();
}

/// The COV notifications in the send log from `from` on, as the
/// Present_Values they report.
fn notified_values(sent: &SendLog, from: usize, oid: ObjectIdentifier) -> Vec<PropertyValue> {
    (from..sent.len())
        .map(|index| {
            let frame = sent.frame(index).npdu;
            let npdu = decode_npdu(frame).unwrap();
            let Apdu::UnconfirmedRequest(request) = decode_apdu(npdu.payload).unwrap() else {
                panic!("expected an unconfirmed COV notification");
            };
            assert_eq!(
                request.service_choice,
                UnconfirmedServiceChoice::UNCONFIRMED_COV_NOTIFICATION
            );
            let notification = CovNotificationRequest::decode(&request.service_request).unwrap();
            assert_eq!(notification.monitored_object_identifier, oid);
            let reported = notification
                .list_of_values
                .iter()
                .find(|value| value.property_identifier == PropertyIdentifier::PRESENT_VALUE)
                .expect("the notification reports Present_Value");
            let (value, _) =
                bacnet_encoding::primitives::decode_application_value(&reported.value, 0).unwrap();
            value
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_subscriber_is_still_notified_after_many_local_updates() {
    let mut f = idle_server().await;
    f.server
        .cov_table
        .write()
        .await
        .subscribe(CovSubscription {
            subscriber_mac: MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]),
            subscriber_network: None,
            subscriber_process_identifier: 7,
            monitored_object_identifier: f.ai,
            issue_confirmed_notifications: false,
            expires_at: None,
            last_notified_observation: None,
            monitored_property: Some(PropertyIdentifier::PRESENT_VALUE),
            monitored_property_array_index: None,
            cov_increment: Some(1.0),
            notification_kind: CovNotificationKind::Single,
            timestamped: false,
        })
        .unwrap();

    // A first change, then many updates with that same value: one
    // notification, for the change.
    let start = f.sent.len();
    for _ in 0..CALLS {
        f.server
            .set_present_value_local(&f.ai, PropertyValue::Real(50.0))
            .await
            .unwrap();
    }
    assert_eq!(
        notified_values(&f.sent, start, f.ai),
        [PropertyValue::Real(50.0)]
    );
    assert_bounded(&f.server, "unchanged updates with a subscriber");

    // Then each update a change past the increment: one notification each,
    // in order.
    let start = f.sent.len();
    let values: Vec<_> = (0..CALLS)
        .map(|n| PropertyValue::Real(100.0 + 10.0 * n as f32))
        .collect();
    for value in &values {
        f.server
            .set_present_value_local(&f.ai, value.clone())
            .await
            .unwrap();
    }
    assert_eq!(notified_values(&f.sent, start, f.ai), values);
    assert_bounded(&f.server, "changed updates with a subscriber");
    f.server.stop().await.unwrap();
}

/// Writers that update one idle server at once.
const WRITERS: usize = 8;

/// How many updates each concurrent writer makes.
const WRITES_EACH: usize = 500;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_local_writers_on_an_idle_server_leave_few_tasks_behind() {
    let f = idle_server().await;
    let server = std::sync::Arc::new(f.server);
    let writers: Vec<_> = (0..WRITERS)
        .map(|writer| {
            let server = std::sync::Arc::clone(&server);
            let ai = f.ai;
            tokio::spawn(async move {
                for n in 0..WRITES_EACH {
                    let value = (writer * WRITES_EACH + n) as f32;
                    server
                        .set_present_value_local(&ai, PropertyValue::Real(value))
                        .await
                        .unwrap();
                }
            })
        })
        .collect();
    for writer in writers {
        writer.await.unwrap();
    }
    server
        .set_present_value_local(&f.ai, PropertyValue::Real(-1.0))
        .await
        .unwrap();
    // Without the joins each update left a task behind, thousands here. A
    // task of a writer's last update may still be running when the final
    // one reaps, so the bound is one per writer, not one.
    let held = server.request_tasks.len();
    assert!(
        held <= WRITERS,
        "after {} concurrent updates the request set holds {held} tasks",
        WRITERS * WRITES_EACH
    );
    let mut server = std::sync::Arc::into_inner(server).expect("the writers are done");
    server.stop().await.unwrap();
}
