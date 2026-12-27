//! Calls that send several requests, inside
//! [`Device::together`](crate::Device::together) (#3231), whose longest
//! time ends between two of them: the refusal reaches the caller as itself,
//! never as something the device said, and what went out before it is told.

use std::time::Duration;

use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{AbortReason, RejectReason};

use super::read_many_tests::{Script, Service, forwards, rps, scripted};
use super::tests::{lab_device, lab_on, stop};
use super::*;
use crate::error::OpsError;
use crate::limits::{Overlay, TogetherError, TogetherOptions};
use crate::write::Priority;

/// `client` sends one request a second from now on, so the second request
/// of a call comes a second after its first.
fn one_a_second(client: &Client<TestTransport>) {
    client.limits().set_overlay(Some(&Overlay {
        global: 1,
        network: 0,
        rates: Vec::new(),
    }));
}

fn half_a_second() -> TogetherOptions {
    TogetherOptions::new().with_longest(Duration::from_millis(500))
}

fn time_over(error: &OpsError) -> bool {
    matches!(error, OpsError::Together(TogetherError::TimeOver))
}

/// A relinquish the device took, whose read after it is refused as the
/// longest time is over: the error is that of the read back, and it says
/// what was written. The slot is empty.
#[tokio::test(start_paused = true)]
async fn a_relinquish_whose_read_back_is_refused_says_what_was_written() {
    let (client, server) = lab_on(forwards).await;
    let device = lab_device(&client).await;
    let priority = Priority::new(9).unwrap();
    device.write("ao:1 pv", "50", Some(priority)).await.unwrap();
    one_a_second(&client);
    let sent = client.low_level().transport().sent();
    sent.clear();
    let relinquish = device.relinquish("ao:1", priority);
    let error = device.together(half_a_second(), relinquish).await;
    let error = error.unwrap_err();
    let OpsError::ReadBack { written, source } = &error else {
        panic!("{error:?}");
    };
    assert!(time_over(source), "{source:?}");
    assert_eq!(written.priority, Some(priority));
    assert_eq!(error.written().unwrap().priority, Some(priority));
    assert!(error.to_string().contains("not sent: "), "{error}");
    assert_eq!(sent.unicasts().len(), 1, "the write alone");
    client.limits().set_overlay(None);
    let view = device.priority_array("ao:1").await.unwrap();
    assert!(view.slots.iter().all(Option::is_none), "{view:?}");
    drop(device);
    stop(client, server).await;
}

/// Aborts the first ReadProperty, a whole Object_List, as too long to send.
fn aborts_the_first(inner: LoopbackTransport) -> TestTransport {
    scripted(inner, |service, n, _| match (service, n) {
        (Service::Rp, 0) => Script::Abort(AbortReason::SEGMENTATION_NOT_SUPPORTED),
        _ => Script::Forward,
    })
}

/// An Object_List the device can't send whole, whose size is asked for once
/// the longest time is over: the refusal, not the device's abort of the
/// whole one, which would read as the device having no list to give. A
/// place later the list ends early instead, and says why.
#[tokio::test(start_paused = true)]
async fn an_object_list_cut_off_by_the_longest_time_says_so() {
    let (client, server) = lab_on(aborts_the_first).await;
    let device = lab_device(&client).await;
    one_a_second(&client);
    let list = device.together(half_a_second(), device.list_objects());
    let error = list.await.unwrap_err();
    assert!(time_over(&error), "{error:?}");
    assert_eq!(rps(client.low_level().transport()), 1);
    drop(device);
    stop(client, server).await;

    let (client, server) = lab_on(aborts_the_first).await;
    let device = lab_device(&client).await;
    one_a_second(&client);
    let options = TogetherOptions::new().with_longest(Duration::from_millis(2_500));
    let list = device.together(options, device.list_objects());
    let list = list.await.unwrap();
    assert_eq!(list.objects.len(), 1, "{list:?}");
    let stopped = list.stopped.unwrap().to_string();
    assert!(stopped.contains("not sent: "), "{stopped}");
    assert_eq!(rps(client.low_level().transport()), 3);
    drop(device);
    stop(client, server).await;
}

/// Rejects every ReadPropertyMultiple as a service it doesn't have.
fn refuses_rpm(inner: LoopbackTransport) -> TestTransport {
    scripted(inner, |service, _, _| match service {
        Service::Rpm => Script::Reject(RejectReason::UNRECOGNIZED_SERVICE),
        Service::Rp => Script::Forward,
    })
}

/// A bulk read cut short by the longest time gives what it read before and
/// the refusal as why it stopped: none of the properties it didn't get to
/// reads as having no value, which is what the device's answer leaving one
/// out means (#3158). For one cut between two batches, one in the middle of
/// an object read property by property, and, as the read's own error, one
/// that got nothing.
#[tokio::test(start_paused = true)]
async fn a_bulk_read_cut_short_leaves_no_property_without_a_value() {
    let wanted = [
        "ai:1 pv",
        "ai:1 units",
        "ai:1 object-name",
        "ai:1 oos",
        "ao:1 pv",
    ];
    // Twenty rows, sixteen of them in the first request.
    let two_batches = ["ai:1 pv", "ao:1 pv"].repeat(10);
    type Link = fn(LoopbackTransport) -> TestTransport;
    // The requests go a second apart: the refused RPM first, if there is one.
    let cases: [(Link, &[&str], u64, Option<usize>); 4] = [
        (forwards, &two_batches, 500, Some(16)),
        (refuses_rpm, &wanted, 2_500, Some(2)),
        (refuses_rpm, &wanted, 4_500, Some(4)),
        (refuses_rpm, &wanted, 500, None),
    ];
    for (link, wanted, longest, read) in cases {
        let (client, server) = lab_on(link).await;
        let device = lab_device(&client).await;
        one_a_second(&client);
        let options = TogetherOptions::new().with_longest(Duration::from_millis(longest));
        let got = device.together(options, device.read_many(wanted.iter().copied()));
        match (got.await, read) {
            (Ok(got), Some(read)) => {
                assert!(got.stopped.as_ref().is_some_and(time_over), "{got:?}");
                assert_eq!(got.readings.len(), read, "{got:?}");
                let values = got.readings.iter().all(|reading| reading.value.is_ok());
                assert!(values, "{got:?}");
            }
            (Err(error), None) => assert!(time_over(&error), "{error:?}"),
            (got, _) => panic!("{longest} ms: {got:?}"),
        }
        drop(device);
        stop(client, server).await;
    }
}
