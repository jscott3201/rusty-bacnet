//! Where a recording client's request leaves the path every request
//! takes (#3149): the stop at its start, behind the test for a turn at
//! the destination, and the registration its TSM refuses.

use super::*;

/// A paced client that records: the request stops once at its start,
/// for the watch, and waits once for its turn, under that watch.
#[tokio::test(start_paused = true)]
async fn a_paced_request_is_watched_once_and_waits_once() {
    let interval = Duration::from_millis(250);
    let mut paced = config(0);
    paced.requests = paced.requests.with_min_request_interval(interval);
    let mut lab = lab_with(paced, 16).await;

    let started = tokio::time::Instant::now();
    let (result, first, _) = lab
        .exchange(READ, &[1], |invoke_id| complex_ack(invoke_id, READ, &[9]))
        .await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(first.waited, Duration::ZERO, "the first has its turn");
    assert_eq!(started.elapsed(), Duration::ZERO);

    // The second waits out the interval, once: in its record, and on the
    // clock.
    let (result, second, _) = lab
        .exchange(READ, &[1], |invoke_id| complex_ack(invoke_id, READ, &[9]))
        .await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(second.waited, interval);
    assert_eq!(started.elapsed(), interval);
    assert_eq!(lab.link.sent().len(), 2, "each request went once");
}

/// A client with no sink, on a link of its own.
async fn unrecorded() -> BACnetClient<TestTransport> {
    let transport = TestTransport::builder()
        .local_mac(CLIENT_MAC)
        .start(StartMode::Fresh(64))
        .build();
    BACnetClient::start_with_options(config(0), transport, ClientOptions::default())
        .await
        .unwrap()
}

/// A recording client's registrations all reach the refusal's branch.
/// One refused there for the client's stop ends as it does on a client
/// with no sink, and is recorded as not sent.
#[tokio::test(start_paused = true)]
async fn a_stopped_clients_request_is_refused_as_ever_and_not_sent() {
    let mut lab = lab().await;
    lab.client.stop().await.unwrap();
    let refused = lab.client.confirmed_request(DEVICE_MAC, READ, &[1]).await;
    let plain = unrecorded().await;
    plain.stop().await.unwrap();
    let as_ever = plain.confirmed_request(DEVICE_MAC, READ, &[1]).await;
    assert!(refused.is_err());
    assert_eq!(format!("{refused:?}"), format!("{as_ever:?}"));
    let record = lab.only_record();
    assert_eq!((record.outcome, record.invoke_id), (Outcome::NotSent, None));
    assert!(lab.link.sent().is_empty(), "nothing was sent");
}

/// The same for the node's DeviceCommunicationControl, set here as a
/// seat's gate sets it on the client's TSM.
#[tokio::test(start_paused = true)]
async fn a_restricted_clients_request_is_refused_as_ever_and_not_sent() {
    let mut lab = lab().await;
    lab.client.tsm.lock().restrict_initiation(true);
    let refused = lab.client.confirmed_request(DEVICE_MAC, READ, &[1]).await;
    assert!(
        matches!(refused, Err(Error::InitiationDisabled { sent: false })),
        "{refused:?}"
    );
    let record = lab.only_record();
    assert_eq!((record.outcome, record.invoke_id), (Outcome::NotSent, None));
    assert_eq!(record.round_trip, None);
    assert!(lab.link.sent().is_empty(), "nothing was sent");

    // Lifted, the next request registers there and is recorded with its
    // invoke ID.
    lab.client.tsm.lock().restrict_initiation(false);
    let (result, record, invoke_id) = lab
        .exchange(WRITE, &[1], |invoke_id| simple_ack(invoke_id, WRITE))
        .await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(record.invoke_id, Some(invoke_id));
}
