//! A standalone client tells the host when its receive side ends (#3160).
//! The test transport's receive queue closes, as a link's does when its
//! receive task ends: the host learns at once without sending anything, a
//! request open at that moment and one made after it both fail at once
//! with [`Error::ReceiveEnded`] (paused time, well inside the APDU
//! timeout), unconfirmed sends still go, the device purge and a managed
//! COV renewal stop, and a stop the host makes reads as asked for, also by
//! a request its end woke from a pacing wait that looks after the stop.

use std::sync::Arc;

use bacnet_encoding::apdu::{Apdu, SimpleAck};
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SendLog, TestTransport};
use bacnet_types::enums::{ConfirmedServiceChoice, ObjectType, UnconfirmedServiceChoice};
use bacnet_types::error::{Error, Lifecycle};
use bacnet_types::primitives::ObjectIdentifier;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, sleep, timeout};

use super::super::routed_path_limit_tests::inject_apdu;
use super::super::{
    BACnetClient, ManagedCovSubscriptionEvent, ManagedCovSubscriptionOptions, ReceiveEnd, Station,
};

const PEER: &[u8] = &[5];
const APDU_TIMEOUT_MS: u64 = 3_000;
/// Far less than the APDU timeout: what "at once" means here.
const AT_ONCE: Duration = Duration::from_millis(100);

type Client = Arc<BACnetClient<TestTransport>>;

struct Rig {
    client: Client,
    /// The link's receive queue: dropping it ends the receive side.
    inbound: Option<mpsc::Sender<ReceivedNpdu>>,
    sent: SendLog,
}

impl Rig {
    async fn new() -> Self {
        Self::paced(0).await
    }

    /// A client that spaces its requests to one destination by
    /// `interval_ms`.
    async fn paced(interval_ms: u64) -> Self {
        let (inbound, inbound_rx) = mpsc::channel(16);
        let transport = TestTransport::builder()
            .local_mac(&[1])
            .inbound(inbound_rx)
            .build();
        let sent = transport.sent();
        let client = BACnetClient::generic_builder()
            .transport(transport)
            .apdu_timeout_ms(APDU_TIMEOUT_MS)
            .min_request_interval_ms(interval_ms)
            .build()
            .await
            .unwrap();
        Self {
            client: Arc::new(client),
            inbound: Some(inbound),
            sent,
        }
    }

    /// A Simple-ACK from the peer for `invoke_id`.
    async fn ack(&self, invoke_id: u8, service_choice: ConfirmedServiceChoice) {
        let ack = Apdu::SimpleAck(SimpleAck {
            invoke_id,
            service_choice,
        });
        inject_apdu(self.inbound.as_ref().unwrap(), PEER, None, ack).await;
    }

    /// Close the link's receive queue.
    fn close_link(&mut self) {
        drop(self.inbound.take());
    }

    /// The invoke ID and service of each confirmed request sent so far.
    fn requests_sent(&self) -> Vec<(u8, ConfirmedServiceChoice)> {
        self.sent
            .unicasts()
            .iter()
            .filter_map(|frame| match frame.apdu() {
                Apdu::ConfirmedRequest(request) => {
                    Some((request.invoke_id, request.service_choice))
                }
                _ => None,
            })
            .collect()
    }
}

/// A WriteProperty with the one octet `data` to the peer, in a task.
fn request(client: &Client, data: u8) -> JoinHandle<Result<bytes::Bytes, Error>> {
    let client = Arc::clone(client);
    tokio::spawn(async move {
        client
            .confirmed_request(PEER, ConfirmedServiceChoice::WRITE_PROPERTY, &[data])
            .await
    })
}

#[tokio::test(start_paused = true)]
async fn a_closed_receive_queue_tells_the_host_with_nothing_sent() {
    let mut rig = Rig::new().await;
    assert_eq!(rig.client.receive_end(), None);
    let ended = rig.client.receive_ended();

    // The link carries an answer up before its receive queue closes.
    let first = request(&rig.client, 0x01);
    rig.sent.wait_for_len(1).await;
    let (invoke_id, _) = rig.requests_sent()[0];
    rig.ack(invoke_id, ConfirmedServiceChoice::WRITE_PROPERTY)
        .await;
    first.await.unwrap().unwrap();

    let before = rig.sent.len();
    rig.close_link();
    let end = timeout(AT_ONCE, ended)
        .await
        .expect("the end is told at once");
    assert_eq!(end, ReceiveEnd::LinkClosed);
    assert!(!end.requested());
    assert_eq!(rig.client.receive_end(), Some(ReceiveEnd::LinkClosed));
    // One taken after the end resolves at once too.
    assert_eq!(
        timeout(AT_ONCE, rig.client.receive_ended()).await,
        Ok(ReceiveEnd::LinkClosed)
    );
    assert_eq!(rig.sent.len(), before, "the host learned it with no send");
}

#[tokio::test(start_paused = true)]
async fn open_and_later_requests_fail_at_once_with_the_receive_end() {
    let mut rig = Rig::new().await;
    let open = request(&rig.client, 0x01);
    rig.sent.wait_for_len(1).await;

    let started = Instant::now();
    rig.close_link();
    let result = timeout(AT_ONCE, open)
        .await
        .expect("the open request ends at once, not at its timeout")
        .unwrap();
    assert!(
        matches!(result, Err(Error::ReceiveEnded { sent: true })),
        "{result:?}"
    );
    assert!(started.elapsed() < AT_ONCE);

    let before = rig.sent.len();
    let later = timeout(
        AT_ONCE,
        rig.client
            .confirmed_request(PEER, ConfirmedServiceChoice::WRITE_PROPERTY, &[0x02]),
    )
    .await
    .expect("a later request is refused at once");
    assert!(
        matches!(later, Err(Error::ReceiveEnded { sent: false })),
        "{later:?}"
    );
    assert_eq!(rig.sent.len(), before, "the later request was not sent");

    // No retry of the open one goes, even after every retry timer would
    // have run.
    sleep(Duration::from_millis(APDU_TIMEOUT_MS * 8)).await;
    assert_eq!(rig.sent.len(), before);

    // Unconfirmed sends keep no transaction and still go out: the link's
    // send side may well work.
    rig.client
        .unconfirmed_request(
            PEER,
            UnconfirmedServiceChoice::UNCONFIRMED_PRIVATE_TRANSFER,
            &[0x09],
        )
        .await
        .unwrap();
    assert_eq!(rig.sent.len(), before + 1);
}

/// A request still waiting for its pacing turn when the receive side ends
/// names the end too, with nothing of it sent.
#[tokio::test(start_paused = true)]
async fn a_request_waiting_for_its_turn_names_the_receive_end() {
    let mut rig = Rig::paced(60_000).await;
    let open = request(&rig.client, 0x01);
    rig.sent.wait_for_len(1).await;
    let waiting = request(&rig.client, 0x02);
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    assert!(!waiting.is_finished(), "the second request waits its turn");

    rig.close_link();
    let open = timeout(AT_ONCE, open)
        .await
        .expect("ended at once")
        .unwrap();
    assert!(
        matches!(open, Err(Error::ReceiveEnded { sent: true })),
        "{open:?}"
    );
    let waiting = timeout(AT_ONCE, waiting)
        .await
        .expect("ended at once")
        .unwrap();
    assert!(
        matches!(waiting, Err(Error::ReceiveEnded { sent: false })),
        "{waiting:?}"
    );
    assert_eq!(rig.requests_sent().len(), 1, "the waiting one was not sent");
}

/// A stop that lands after the link's end, before a request the end woke
/// from its pacing wait looks, reads as the stop, as a request refused at
/// that moment does (#3173), though the end stays the link's.
#[tokio::test(start_paused = true)]
async fn a_stop_before_a_woken_waiting_request_looks_cuts_it_off() {
    let mut rig = Rig::paced(60_000).await;
    let open = request(&rig.client, 0x01);
    rig.sent.wait_for_len(1).await;
    let client = Arc::clone(&rig.client);
    let waiting = client.confirmed_request(PEER, ConfirmedServiceChoice::WRITE_PROPERTY, &[0x02]);
    tokio::pin!(waiting);
    assert!(
        timeout(Duration::from_millis(10), &mut waiting)
            .await
            .is_err(),
        "the second request waits its turn"
    );

    let ended = rig.client.receive_ended();
    rig.close_link();
    assert_eq!(timeout(AT_ONCE, ended).await, Ok(ReceiveEnd::LinkClosed));
    rig.client.stop().await.unwrap();
    let waiting = timeout(AT_ONCE, waiting).await.expect("ended at once");
    assert!(
        matches!(waiting, Err(Error::RequestCutOff { sent: false })),
        "{waiting:?}"
    );
    assert_eq!(rig.client.receive_end(), Some(ReceiveEnd::LinkClosed));
    let open = open.await.unwrap();
    assert!(
        matches!(open, Err(Error::ReceiveEnded { sent: true })),
        "{open:?}"
    );
    assert_eq!(rig.requests_sent().len(), 1, "the waiting one was not sent");
}

#[tokio::test(start_paused = true)]
async fn the_device_purge_ends_with_the_receive_side() {
    let mut rig = Rig::new().await;
    rig.close_link();
    let tasks = rig.client.tasks.as_ref().unwrap();
    timeout(AT_ONCE, tasks.purge.joined())
        .await
        .expect("the purge ended with the receive side");
    timeout(AT_ONCE, tasks.dispatch.joined())
        .await
        .expect("the dispatch task ended");
}

#[tokio::test(start_paused = true)]
async fn a_managed_cov_renewal_stops_at_the_receive_end() {
    let mut rig = Rig::new().await;
    let monitored = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap();
    let client = Arc::clone(&rig.client);
    let start = tokio::spawn(async move {
        client
            .manage_cov_subscription(
                &Station::local(PEER),
                7,
                monitored,
                false,
                300,
                ManagedCovSubscriptionOptions::default(),
            )
            .await
    });
    rig.sent.wait_for_len(1).await;
    let (invoke_id, service) = rig.requests_sent()[0];
    assert_eq!(service, ConfirmedServiceChoice::SUBSCRIBE_COV);
    rig.ack(invoke_id, service).await;
    let managed = start.await.unwrap().unwrap();
    let mut events = managed.events();

    rig.close_link();
    let event = timeout(AT_ONCE, events.recv())
        .await
        .expect("the helper stops at once")
        .unwrap();
    assert_eq!(
        event,
        ManagedCovSubscriptionEvent::ReceiveEnded {
            end: ReceiveEnd::LinkClosed
        }
    );
    // Past the renewal's time no renewal goes.
    sleep(Duration::from_secs(400)).await;
    assert!(managed.is_finished());
    assert_eq!(rig.requests_sent().len(), 1, "no renewal was sent");
}

#[tokio::test(start_paused = true)]
async fn a_stop_reads_as_asked_for() {
    let rig = Rig::new().await;
    let ended = rig.client.receive_ended();
    rig.client.stop().await.unwrap();
    assert_eq!(rig.client.receive_end(), Some(ReceiveEnd::Stopped));
    assert!(ReceiveEnd::Stopped.requested());
    assert_eq!(timeout(AT_ONCE, ended).await, Ok(ReceiveEnd::Stopped));

    // A request after the stop is refused as a stopped client refuses.
    let after = rig
        .client
        .confirmed_request(PEER, ConfirmedServiceChoice::WRITE_PROPERTY, &[0x01])
        .await;
    assert!(
        matches!(after, Err(Error::State(Lifecycle::Closed, _))),
        "{after:?}"
    );
}

/// The first end recorded stands: a stop after the link's end changes
/// nothing.
#[tokio::test(start_paused = true)]
async fn a_stop_after_the_link_s_end_leaves_the_end_as_it_was() {
    let mut rig = Rig::new().await;
    let ended = rig.client.receive_ended();
    rig.close_link();
    assert_eq!(timeout(AT_ONCE, ended).await, Ok(ReceiveEnd::LinkClosed));
    rig.client.stop().await.unwrap();
    assert_eq!(rig.client.receive_end(), Some(ReceiveEnd::LinkClosed));
    // The end stays the first, but the refusal is the stop's.
    let later = request(&rig.client, 0x01).await.unwrap();
    assert!(
        matches!(later, Err(Error::State(Lifecycle::Closed, _))),
        "{later:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn the_wait_resolves_once_the_client_is_dropped() {
    let rig = Rig::new().await;
    let ended = rig.client.receive_ended();
    drop(rig);
    assert_eq!(timeout(AT_ONCE, ended).await, Ok(ReceiveEnd::Stopped));
}
