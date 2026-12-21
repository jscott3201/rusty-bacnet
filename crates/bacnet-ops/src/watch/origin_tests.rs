//! The watch hub's own requests name themselves in the low-level client's
//! request records (#3164): its polls, and its check reads (#3137).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_client::client::ClientOptions;
use bacnet_client::client::outcome::{Origin, RequestRecord, Service, channel};
use bacnet_types::enums::ConfirmedServiceChoice;
use tokio::sync::mpsc;

use super::hub::WatchOptions;
use super::test_lab::{Lab, ai, object, settle};

pub(super) type Records = mpsc::Receiver<RequestRecord>;

/// Low-level options that queue the record of each request.
pub(super) fn recorded() -> (ClientOptions, Records) {
    let (sink, records) = channel(256);
    let options = ClientOptions::default().with_request_records(Arc::new(sink));
    (options, records)
}

/// The origins of the ReadPropertyMultiple requests recorded since the
/// last look.
pub(super) fn rpm_origins(records: &mut Records) -> Vec<Origin> {
    let rpm = Service::Confirmed(ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE);
    std::iter::from_fn(|| records.try_recv().ok())
        .filter(|record| record.service == rpm)
        .map(|record| record.origin)
        .collect()
}

/// A point the device won't subscribe is polled, and each poll's request
/// says it is the hub's poll; the start's first read before it is no poll.
#[tokio::test(start_paused = true)]
async fn a_hub_poll_is_recorded_as_one() {
    let (client, mut records) = recorded();
    let lab = Lab::start_with(WatchOptions::default(), client).await;
    lab.quirks.refuse_cov.store(true, Ordering::Relaxed);
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    settle().await;
    let started = rpm_origins(&mut records);
    assert_eq!(started, [Origin::Caller], "the first read");
    // Polled 10 s after the first read, which stands in for a poll.
    tokio::time::sleep(Duration::from_secs(11)).await;
    let polled = rpm_origins(&mut records);
    assert_eq!(polled, [Origin::WatchPoll], "one poll");
    assert!(Origin::WatchPoll.is_clients_own());
    drop(lease);
    lab.stop().await;
}

/// A request of check reads alone says it is the hub's check (#3137).
#[tokio::test(start_paused = true)]
async fn a_check_read_is_recorded_as_one() {
    let (client, mut records) = recorded();
    let options = WatchOptions {
        check_every: Some(Duration::from_secs(30)),
        ..WatchOptions::default()
    };
    let lab = Lab::start_with(options, client).await;
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    settle().await;
    assert_eq!(
        rpm_origins(&mut records),
        [Origin::Caller],
        "the first read"
    );
    tokio::time::sleep(Duration::from_secs(31)).await;
    assert_eq!(rpm_origins(&mut records), [Origin::WatchCheck], "one check");
    assert_eq!(lease.snapshot().checks, 1);
    drop(lease);
    lab.stop().await;
}

/// A request that carries a check read beside a polled point is a poll.
#[tokio::test(start_paused = true)]
async fn a_poll_carrying_a_check_is_recorded_as_a_poll() {
    let (client, mut records) = recorded();
    let options = WatchOptions {
        check_every: Some(Duration::from_secs(30)),
        max_subscriptions: Some(1),
        ..WatchOptions::default()
    };
    let lab = Lab::start_with(options, client).await;
    let subscribed = lab.hub.watch(object(ai(1))).unwrap();
    let capped = lab.hub.watch(object(ai(2))).unwrap();
    settle().await;
    let started = rpm_origins(&mut records);
    assert_eq!(started, [Origin::Caller, Origin::Caller], "the first reads");
    tokio::time::sleep(Duration::from_secs(31)).await;
    assert_eq!(
        rpm_origins(&mut records),
        [Origin::WatchPoll; 3],
        "three polls"
    );
    assert_eq!(
        (subscribed.snapshot().checks, capped.snapshot().polls),
        (1, 3)
    );
    drop((subscribed, capped));
    lab.stop().await;
}
