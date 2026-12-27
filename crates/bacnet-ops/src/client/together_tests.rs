//! Calls that send several requests, inside
//! [`Device::together`](crate::Device::together) (#3231), whose longest
//! time ends between two of them: the refusal reaches the caller as itself,
//! never as something the device said, and what went out before it is told.

use std::time::Duration;

use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::AbortReason;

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
