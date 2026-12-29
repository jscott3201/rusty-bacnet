//! Every public way to send one request to a device behind a router lets the
//! limits know what became of it (#3270): unanswered, answered, or dropped
//! while it was out. Each is over within a second, so none of it shows by
//! the time it took.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bacnet_client::log_reader::LogCursor;
use bacnet_services::enrollment_summary::GetEnrollmentSummaryRequest;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::constructed::{PropertyReference, ReadAccessSpecification};
use bacnet_types::enums::{AcknowledgmentFilter, ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::request_settings::RequestSettings;

use super::one_station_tests::{answer, site_with};
use super::*;
use crate::client::Wanted;
use crate::limits::RequestLimits;
use crate::raw::Reader;

type Handle = Device<TestTransport>;
type Sends<'a> = Pin<Box<dyn Future<Output = bool> + 'a>>;

fn object(object_type: ObjectType) -> ObjectIdentifier {
    ObjectIdentifier::new(object_type, 1).unwrap()
}

/// `way` sends its first request to a device that lets the first one go
/// unanswered, refuses the second one, and gets the third one only to have
/// it dropped. It gives whether that succeeded.
async fn is_heard(
    name: &str,
    way: impl for<'a> Fn(&'a Client<TestTransport>, &'a Handle) -> Sends<'a>,
) {
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_millis(300))
        .with_apdu_retries(0);
    let answers = Arc::new(AtomicBool::new(false));
    let answering = Arc::clone(&answers);
    let (client, sent) = site_with(
        &[(5, &[1])],
        requests,
        RequestLimits::new(0),
        move |frame| match answering.load(Ordering::Relaxed) {
            true => answer(frame),
            false => Vec::new(),
        },
    )
    .await;
    let at = DeviceAddress::new(5, &[1]).unwrap();
    let device = client.device(at.clone()).await.unwrap();
    let silent = || client.limits().left_silent(&at);
    sent.clear();
    assert!(!way(&client, &device).await, "{name}");
    assert_eq!(sent.unicasts().len(), 1, "{name}");
    assert!(silent(), "{name}: unanswered");
    answers.store(true, Ordering::Relaxed);
    let _ = way(&client, &device).await;
    assert!(!silent(), "{name}: answered");
    answers.store(false, Ordering::Relaxed);
    let dropped = tokio::time::timeout(Duration::from_millis(100), way(&client, &device));
    assert!(dropped.await.is_err(), "{name}");
    assert!(silent(), "{name}: dropped");
}

/// A [`Reader`] at `device`, as a front end has one.
fn reader<'a>(
    client: &'a Client<TestTransport>,
    device: &Handle,
    cancel: &'a AtomicBool,
) -> Reader<'a, TestTransport> {
    Reader {
        client: client.low_level(),
        device: device.address(),
        instance: None,
        rate: client.limits(),
        cancel,
        rpm: true,
    }
}

#[tokio::test(start_paused = true)]
async fn the_reads_of_a_handle_are_heard() {
    is_heard("read", |_, device| {
        Box::pin(async { device.read("ai:1 pv").await.is_ok() })
    })
    .await;
    is_heard("log page", |_, device| {
        let log = object(ObjectType::TREND_LOG);
        Box::pin(async move { device.read_trend(log, LogCursor::Oldest, 2).await.is_ok() })
    })
    .await;
    is_heard("alarms", |_, device| {
        Box::pin(async { device.alarms(None).await.is_ok() })
    })
    .await;
    is_heard("alarm summary", |_, device| {
        Box::pin(async { device.alarm_summary().await.is_ok() })
    })
    .await;
    is_heard("enrollment summary", |_, device| {
        Box::pin(async {
            let request = GetEnrollmentSummaryRequest {
                acknowledgment_filter: AcknowledgmentFilter::ALL,
                enrollment_filter: None,
                event_state_filter: None,
                event_type_filter: None,
                priority_filter: None,
                notification_class_filter: None,
            };
            device.enrollment_summary(&request).await.is_ok()
        })
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_changes_of_a_handle_are_heard() {
    is_heard("write", |_, device| {
        Box::pin(async { device.write("av:1 pv", "1.0", None).await.is_ok() })
    })
    .await;
    is_heard("validate", |_, device| {
        let port = object(ObjectType::NETWORK_PORT);
        Box::pin(async move { device.validate_sc_port(port).await.is_ok() })
    })
    .await;
    is_heard("activate", |_, device| {
        Box::pin(async { device.activate_changes(None).await.is_ok() })
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_requests_of_a_reader_are_heard() {
    static GOES_ON: AtomicBool = AtomicBool::new(false);
    const NAME: PropertyIdentifier = PropertyIdentifier::OBJECT_NAME;
    is_heard("one property", |client, device| {
        Box::pin(async move {
            let reader = reader(client, device, &GOES_ON);
            let read = reader.rp(object(ObjectType::ANALOG_INPUT), NAME, None);
            read.await.is_ok()
        })
    })
    .await;
    is_heard("several properties", |client, device| {
        Box::pin(async move {
            let mut reader = reader(client, device, &GOES_ON);
            let wanted = Wanted::List(&[NAME]);
            let read = reader.properties(object(ObjectType::ANALOG_INPUT), wanted);
            read.await.is_ok()
        })
    })
    .await;
    is_heard("in a turn of the caller's", |client, device| {
        Box::pin(async move {
            let reader = reader(client, device, &GOES_ON);
            let turn = reader.turn().await.unwrap();
            let name = PropertyReference {
                property_identifier: NAME,
                property_array_index: None,
            };
            let specs = vec![ReadAccessSpecification {
                object_identifier: object(ObjectType::ANALOG_INPUT),
                list_of_property_references: vec![name],
            }];
            reader.rpm_in(&turn, specs).await.is_ok()
        })
    })
    .await;
}
