//! The endpoint client's pacing on the capture link, on paused time
//! (#1542): an audited read waits for its turn holding no slot and no
//! database, and takes the turn with its slot (#2652); a stopped or dropped
//! node ends the wait at once and lets go of the database, a link that
//! closes under the node ends it with the receive end (#3173), and a
//! destination routed to this network shares the lane of the station it
//! names while one on another network has its own.
use super::*;
use bacnet_client::client::ClientOptions;
use bacnet_client::client::outcome::{Outcome, channel};
use tokio::time::Instant;

/// Minutes: a waiting request stays waiting for the whole test.
const LONG_MS: u64 = 300_000;

fn direct_to_peer() -> Station {
    direct_read()
}

/// A started source node reporting to Device 999 at `SINK`,
/// pacing its requests `interval_ms` apart, that has made one audited read
/// of the peer.
async fn paced_source(interval_ms: u64) -> Endpoint {
    let recipient = BACnetRecipient::Device(oid(ObjectType::DEVICE, 999));
    let mut endpoint = unstarted_source(recipient, None).await;
    endpoint.node.client_config.requests = endpoint
        .node
        .client_config
        .requests
        .with_min_request_interval(std::time::Duration::from_millis(interval_ms));
    endpoint.start(false).await;
    audited_read(&mut endpoint, direct_to_peer(), SINK).await;
    endpoint
}

/// [`paced_source`], whose client records its requests (#3149), and the
/// records, the first read's taken.
async fn paced_recording_source(
    interval_ms: u64,
) -> (
    Endpoint,
    tokio::sync::mpsc::Receiver<bacnet_client::client::outcome::RequestRecord>,
) {
    let recipient = BACnetRecipient::Device(oid(ObjectType::DEVICE, 999));
    let mut endpoint = unstarted_source(recipient, None).await;
    endpoint.node.client_config.requests = endpoint
        .node
        .client_config
        .requests
        .with_min_request_interval(std::time::Duration::from_millis(interval_ms));
    endpoint.start(false).await;
    let (sink, mut records) = channel(8);
    let options = ClientOptions::default().with_request_records(Arc::new(sink));
    let client = endpoint.node.client_with(options).unwrap();
    assert!(endpoint.client.set(Arc::new(client)).is_ok());
    audited_read(&mut endpoint, direct_to_peer(), SINK).await;
    let first = records.try_recv().expect("the first read's record");
    assert!(matches!(first.outcome, Outcome::Answered { .. }));
    (endpoint, records)
}

/// Start a second audited read of the peer and run until the runtime is
/// idle: the read is waiting for its turn.
async fn waiting_read(
    endpoint: &Endpoint,
) -> tokio::task::JoinHandle<Result<ReadPropertyACK, Error>> {
    let read = endpoint.read(direct_to_peer());
    tokio::time::sleep(Duration::from_secs(1)).await;
    read
}

/// The read waiting for its turn holds no slot and not the database.
#[tokio::test(start_paused = true)]
async fn a_waiting_audited_read_holds_no_slot_or_database_lock() {
    let mut endpoint = paced_source(LONG_MS).await;
    let source = Arc::clone(endpoint.node.source_audit.as_ref().unwrap());
    let db = Arc::clone(endpoint.node.database.as_ref().unwrap());
    // The database is held here, so a read that took it would block.
    let writing = Arc::clone(&db).write_owned().await;
    let read = waiting_read(&endpoint).await;
    assert_eq!(source.available_operations(), 64, "no slot taken");
    assert!(endpoint.sent.try_recv().is_err(), "nothing sent");
    // The read goes at its turn, once the database is free.
    drop(writing);
    tokio::time::advance(Duration::from_millis(LONG_MS)).await;
    let (route, request) = endpoint.request().await;
    assert_eq!(route, local(PEER));
    endpoint
        .deliver_apdu(ack(&request, 5), mac(PEER), None)
        .await;
    bounded_for(STEP, read).await.unwrap().unwrap();
    drop(source);
    endpoint.stop().await;
}

/// Its caller giving up while it waits for its turn leaves nothing held,
/// with nothing sent then or after.
#[tokio::test(start_paused = true)]
async fn a_read_given_up_while_it_waits_for_its_turn_holds_nothing() {
    let mut endpoint = paced_source(LONG_MS).await;
    let source = Arc::clone(endpoint.node.source_audit.as_ref().unwrap());
    let read = waiting_read(&endpoint).await;
    read.abort();
    assert!(read.await.unwrap_err().is_cancelled());
    assert_eq!(source.available_operations(), 64);
    tokio::time::advance(Duration::from_millis(LONG_MS)).await;
    assert!(endpoint.sent.try_recv().is_err(), "nothing sent");
    drop(source);
    endpoint.stop().await;
}

/// The read fails with the error a request the stop cut off in flight gets
/// (#2720), which the Python binding reads as the client having stopped.
#[tokio::test(start_paused = true)]
async fn a_waiting_audited_read_fails_at_once_when_the_node_stops_or_drops() {
    for stop in [true, false] {
        let mut endpoint = paced_source(LONG_MS).await;
        let weak = Arc::downgrade(endpoint.node.database.as_ref().unwrap());
        let read = waiting_read(&endpoint).await;
        let endpoint = if stop {
            bounded_for(STEP, endpoint.node.stop()).await.unwrap();
            Some(endpoint)
        } else {
            drop(endpoint);
            None
        };
        let error = bounded_for(STEP, read).await.unwrap().unwrap_err();
        assert!(
            matches!(error, Error::RequestCutOff { sent: false }),
            "stopped {stop}: {error:?}"
        );
        // The waiter no longer holds the source, so nothing of the node
        // keeps the database once the node itself is gone.
        drop(endpoint);
        bacnet_test_support::wait_until_for(
            Duration::from_secs(2),
            "the dropped node lets go of the database",
            async || weak.strong_count() == 0,
        )
        .await;
    }
}

/// A read waiting for its turn, and a subscription the node runs
/// unaudited in its caller's task, when the node's link closes its receive
/// queue, an end nobody asked for: each ends with that end (#3173), as a
/// request waiting for its turn on a client the node doesn't audit does,
/// with nothing of it sent, and its record says so (#3149).
#[tokio::test(start_paused = true)]
async fn a_waiting_audited_read_names_the_receive_end_when_the_link_closes() {
    let (mut endpoint, mut records) = paced_recording_source(LONG_MS).await;
    let read = waiting_read(&endpoint).await;
    let client = Arc::clone(endpoint.client.get().expect("a read has run"));
    let subscribe = tokio::spawn(async move {
        client
            .subscribe_cov(&direct_read(), 1, analog(), false, Some(60))
            .await
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!subscribe.is_finished(), "the subscription waits its turn");
    // The capture link's receive queue closes, as a link's does when its
    // receive task ends: the old sender goes.
    endpoint.inbound = tokio::sync::mpsc::channel(1).0;
    let read = bounded_for(STEP, read).await.unwrap().unwrap_err();
    assert!(
        matches!(read, Error::ReceiveEnded { sent: false }),
        "{read:?}"
    );
    let subscribed = bounded_for(STEP, subscribe).await.unwrap().unwrap_err();
    assert!(
        matches!(subscribed, Error::ReceiveEnded { sent: false }),
        "{subscribed:?}"
    );
    for _ in 0..2 {
        let made = records.try_recv().expect("a waiting request's record");
        assert_eq!((made.outcome, made.invoke_id), (Outcome::NotSent, None));
    }
    assert!(records.try_recv().is_err(), "one record each");
    assert!(endpoint.sent.try_recv().is_err(), "nothing sent");
}

#[tokio::test(start_paused = true)]
async fn a_destination_routed_to_this_network_shares_the_stations_lane() {
    let mut endpoint = Endpoint::new(Kind::Silent).await;
    endpoint.node.client_config.requests = endpoint
        .node
        .client_config
        .requests
        .with_min_request_interval(std::time::Duration::from_secs(1));
    endpoint.start(true).await;
    let read = endpoint.read(direct_to_peer());
    let (_, request) = endpoint.request().await;
    endpoint
        .deliver_apdu(ack(&request, 5), mac(PEER), None)
        .await;
    bounded_for(STEP, read).await.unwrap().unwrap();
    let answered = Instant::now();
    // The same MAC on another network is another device: it goes at once.
    let read = endpoint.read(routed_read(REMOTE_NETWORK));
    let (route, request) = endpoint.request().await;
    assert_eq!(route, routed(mac(ROUTER), REMOTE_NETWORK));
    assert_eq!(Instant::now(), answered, "another network's lane");
    endpoint
        .deliver_apdu(ack(&request, 5), mac(ROUTER), peer_on(REMOTE_NETWORK))
        .await;
    bounded_for(STEP, read).await.unwrap().unwrap();
    // Routed to this network, it is the station read first: it waits for
    // the interval from that read's answer.
    let read = endpoint.read(routed_read(THIS_NETWORK));
    let (route, request) = endpoint.request().await;
    assert_eq!(route, local(PEER));
    assert_eq!(Instant::now() - answered, Duration::from_secs(1));
    endpoint
        .deliver_apdu(ack(&request, 5), mac(PEER), None)
        .await;
    bounded_for(STEP, read).await.unwrap().unwrap();
    endpoint.stop().await;
}
