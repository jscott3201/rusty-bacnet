//! Request records against the lab device (#3149): one record per request
//! the low-level client sends, with the account of the call that sent it
//! and the time that call waited for the limits.

use std::sync::Arc;
use std::time::Duration;

use bacnet_client::client::{ClientConfig, ClientOptions, NetworkNumberSource};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::{SendMode, StartMode, TestTransport};
use bacnet_types::enums::{
    ConfirmedServiceChoice, ErrorClass, ErrorCode, ObjectType, PropertyIdentifier, RejectReason,
    UnconfirmedServiceChoice,
};
use bacnet_types::request_settings::RequestSettings;
use tokio::sync::mpsc;

use super::tests::{LAB, lab_at, lab_device, lab_with, oid, refuses_rpm, stop};
use super::*;
use crate::limits::records::{
    AckKind, CallerRecord, ChannelSink, Destination, Origin, Outcome, Service, caller_records,
    channel,
};
use crate::limits::{Account, RequestLimits, charged};

type Records = mpsc::Receiver<CallerRecord>;

fn config(max_apdu_length: u16) -> ClientConfig {
    ClientConfig {
        requests: RequestSettings::new()
            .with_apdu_timeout(Duration::from_secs(1))
            .with_apdu_retries(0),
        max_apdu_length,
        ..ClientConfig::default()
    }
}

/// Low-level options that queue each record, with its caller.
fn recorded() -> (ClientOptions, ChannelSink<CallerRecord>, Records) {
    let (sink, records) = channel(64);
    let for_client = caller_records(Arc::new(sink.clone()));
    let options = ClientOptions::default().with_request_records(for_client);
    (options, sink, records)
}

fn confirmed(record: &CallerRecord) -> ConfirmedServiceChoice {
    match record.request.service {
        Service::Confirmed(service) => service,
        other => panic!("a confirmed request, not {other:?}"),
    }
}

fn all(records: &mut Records) -> Vec<CallerRecord> {
    std::iter::from_fn(|| records.try_recv().ok()).collect()
}

/// `address`, a station on this link, as a record names it.
fn station_of(address: &crate::DeviceAddress) -> Destination {
    Destination::Station {
        network: address.network(),
        mac: address.mac().into(),
        router: None,
    }
}

const ANSWERED: Outcome = Outcome::Answered {
    ack: AckKind::Complex,
    segmented: false,
};

/// A call under `charged` gives each of its requests' records its account
/// and the time it waited for the limits; a call outside gives neither.
#[tokio::test(start_paused = true)]
async fn a_charged_calls_records_carry_its_account_and_its_wait() {
    let (options, sink, mut records) = recorded();
    // Ten requests a second: the second waits 100 ms for its slot.
    let limits = RequestLimits::new(10);
    let (client, server) = lab_with(|port| port, config(1476), limits, options).await;
    let device = lab_device(&client).await;
    let ai = oid(ObjectType::ANALOG_INPUT, 1);
    let pv = [PropertyIdentifier::PRESENT_VALUE];
    let account = Arc::new(Account::new(None));
    charged(Arc::clone(&account), async {
        for _ in 0..2 {
            device.read_object(ai, Wanted::List(&pv)).await.unwrap();
        }
    })
    .await;
    let made = all(&mut records);
    assert_eq!(made.len(), 2, "{made:?}");
    for record in &made {
        let charged_to = record.account.as_ref().expect("the call's account");
        assert!(Arc::ptr_eq(charged_to, &account));
        let rpm = ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE;
        assert_eq!(confirmed(record), rpm);
        assert_eq!(record.request.outcome, ANSWERED);
        assert_eq!(record.request.device_instance, Some(LAB));
        assert_eq!(record.request.origin, Origin::Caller);
        assert!(record.request.invoke_id.is_some());
        let Destination::Station { network, mac, .. } = &record.request.destination else {
            panic!("one station");
        };
        assert_eq!((*network, &mac[..]), (0, &[2][..]));
    }
    let waits: Vec<_> = made.iter().map(|record| record.limits_waited).collect();
    let tenth = Duration::from_millis(100);
    assert_eq!(waits, [Some(Duration::ZERO), Some(tenth)]);
    assert_eq!(account.throttled(), tenth, "as the account counts it");

    // Outside a charged call: no account, and no wait kept.
    device.read_object(ai, Wanted::List(&pv)).await.unwrap();
    let made = all(&mut records);
    assert_eq!(made.len(), 1);
    assert!(made[0].account.is_none());
    assert_eq!(made[0].limits_waited, None);
    assert_eq!(sink.counters().delivered, 3);
    drop(device);
    stop(client, server).await;
}

/// The question for the network's number that the client sends ahead of its
/// first Who-Is (#3157) is the call's that sent the Who-Is: its record comes
/// first, under the call's account. It took no turn at the limits, so it
/// shows no wait, and the Who-Is's record has the one its turn took, as
/// where the client leaves the asking to the application and the Who-Is's
/// record is the only one.
#[tokio::test(start_paused = true)]
async fn the_question_before_a_who_is_is_charged_to_the_call_and_leaves_it_its_wait() {
    let who_is = Service::Unconfirmed(UnconfirmedServiceChoice::WHO_IS);
    let tenth = Duration::from_millis(100);
    for (source, expected) in [
        (
            NetworkNumberSource::AskAsNeeded,
            &[
                (Service::WhatIsNetworkNumber, Duration::ZERO),
                (who_is, tenth),
            ][..],
        ),
        (NetworkNumberSource::AskOnCall, &[(who_is, tenth)][..]),
    ] {
        let (options, _sink, mut records) = recorded();
        let options = options.with_network_number(source);
        // A link that takes the network number controls.
        let numbered = |port: LoopbackTransport| {
            TestTransport::builder()
                .inner(port)
                .unicast(SendMode::Forward)
                .broadcast(SendMode::Forward)
                .start(StartMode::Relay(256))
                .number_controls()
                .build()
        };
        // Ten requests a second: the read goes at once, the Who-Is waits.
        let limits = RequestLimits::new(10);
        let (client, server) = lab_with(numbered, config(1476), limits, options).await;
        let device = lab_device(&client).await;
        let ai = oid(ObjectType::ANALOG_INPUT, 1);
        let pv = [PropertyIdentifier::PRESENT_VALUE];
        let account = Arc::new(Account::new(None));
        charged(Arc::clone(&account), async {
            device.read_object(ai, Wanted::List(&pv)).await.unwrap();
            let soon = Discover::local().wait(Duration::from_millis(10));
            client.discover(soon).await.unwrap();
        })
        .await;
        let made = all(&mut records);
        for record in &made {
            let charged_to = record.account.as_ref().expect("the call's account");
            assert!(Arc::ptr_eq(charged_to, &account), "{record:?}");
        }
        let discovery: Vec<_> = made[1..]
            .iter()
            .map(|record| {
                assert_eq!(record.request.destination, Destination::LocalBroadcast);
                assert_eq!(record.request.outcome, Outcome::Sent);
                (record.request.service, record.limits_waited.unwrap())
            })
            .collect();
        assert_eq!(discovery, expected, "{source:?}");
        // The question takes no turn of its own.
        assert_eq!(account.requests(), 2, "{source:?}");
        assert_eq!(account.throttled(), tenth, "{source:?}");
        drop(device);
        stop(client, server).await;
    }
}

/// A device that rejects ReadPropertyMultiple is read by ReadProperty: the
/// rejected request and each ReadProperty after it make a record, all
/// under the caller's account.
#[tokio::test(start_paused = true)]
async fn the_rpm_fallback_records_each_request_under_the_caller() {
    let (options, _sink, mut records) = recorded();
    let limits = RequestLimits::new(0);
    let (client, server) = lab_with(refuses_rpm, config(1476), limits, options).await;
    let device = lab_device(&client).await;
    let ai = oid(ObjectType::ANALOG_INPUT, 1);
    // State_Text: an analog input has none.
    let wanted = [
        PropertyIdentifier::PRESENT_VALUE,
        PropertyIdentifier::STATE_TEXT,
    ];
    let account = Arc::new(Account::new(None));
    let read = charged(
        Arc::clone(&account),
        device.read_object(ai, Wanted::List(&wanted)),
    )
    .await
    .unwrap();
    assert_eq!(read.via, ReadVia::Rp);
    let made = all(&mut records);
    let outcomes: Vec<_> = made
        .iter()
        .map(|record| (confirmed(record), record.request.outcome))
        .collect();
    let rpm = ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE;
    let rp = ConfirmedServiceChoice::READ_PROPERTY;
    let reason = RejectReason::UNRECOGNIZED_SERVICE;
    let error = Outcome::Error {
        class: ErrorClass::PROPERTY,
        code: ErrorCode::UNKNOWN_PROPERTY,
    };
    assert_eq!(
        outcomes,
        [
            (rpm, Outcome::Reject { reason }),
            (rp, ANSWERED),
            (rp, error)
        ]
    );
    for record in &made {
        let charged_to = record.account.as_ref().expect("the caller's account");
        assert!(Arc::ptr_eq(charged_to, &account));
    }
    assert_eq!(account.requests(), 3, "one record per request charged");
    drop(device);
    stop(client, server).await;
}

/// The lab server's own answers: a write's Simple-ACK, and an answer too
/// long for the client's APDU, which it sends in segments.
#[tokio::test(start_paused = true)]
async fn the_servers_simple_and_segmented_answers_are_recorded() {
    let (options, _sink, mut records) = recorded();
    let limits = RequestLimits::new(0);
    let wrap: fn(LoopbackTransport) -> LoopbackTransport = |port| port;
    let (client, server) = lab_with(wrap, config(50), limits, options).await;
    let low = client.low_level();
    let station = crate::Station::local(&[2]);
    let ao = oid(ObjectType::ANALOG_OUTPUT, 1);
    let pv = PropertyIdentifier::PRESENT_VALUE;
    // Real 50.0 at priority 8.
    let value = vec![0x44, 0x42, 0x48, 0x00, 0x00];
    low.write_property(&station, ao, pv, None, value, Some(8))
        .await
        .unwrap();
    let device = oid(ObjectType::DEVICE, LAB);
    let list = PropertyIdentifier::OBJECT_LIST;
    let answer = low.read_property(&station, device, list, None).await;
    let length = answer.unwrap().property_value.len();
    let made = all(&mut records);
    assert_eq!(made.len(), 2, "{made:?}");
    let write = &made[0].request;
    assert_eq!(confirmed(&made[0]), ConfirmedServiceChoice::WRITE_PROPERTY);
    let simple = Outcome::Answered {
        ack: AckKind::Simple,
        segmented: false,
    };
    assert_eq!((write.outcome, write.response_data_octets), (simple, 0));
    let read = &made[1].request;
    let segmented = Outcome::Answered {
        ack: AckKind::Complex,
        segmented: true,
    };
    assert_eq!(read.outcome, segmented);
    assert!(read.response_data_octets > length, "{read:?}");
    assert_eq!(read.destination, station_of(&lab_at()));
    stop(client, server).await;
}
