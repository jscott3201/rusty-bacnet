//! A client seated on a node is told when its receive side ends, as a
//! standalone client is (#3160). The node's link closes its receive queue:
//! the node closes the client's seat, saying why, and the client records
//! the link's end, fails its open request and refuses later ones with
//! [`Error::ReceiveEnded`]. A node stopped by its owner reads as asked for,
//! and so does one whose link its owner stopped, directly or by stopping
//! the router whose application port the node is on: the open request is
//! cut off and later ones refused as closed.
use super::*;
use crate::Node;
use bacnet_client::client::{BACnetClient, ReceiveEnd, Station};
use bacnet_encoding::apdu::Apdu;
use bacnet_network::router::{BACnetRouter, RouterOptions, RouterPort};
use bacnet_transport::link::Prebuilt;
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SendLog, StartMode, TestTransport};
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::{Error, Lifecycle};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

type Client = Arc<BACnetClient<TestTransport>>;

const PEER: &[u8] = &[0x0B];
/// Far less than the client's APDU timeout: what "at once" means here.
const AT_ONCE: Duration = Duration::from_millis(100);

/// A started silent-client node on a link the test feeds, the link's
/// receive queue (dropping it closes the link's receive side) and its log.
async fn node_on_link() -> (Node<TestTransport>, mpsc::Sender<ReceivedNpdu>, SendLog) {
    let (inbound, inbound_rx) = mpsc::channel(16);
    let transport = TestTransport::builder().inbound(inbound_rx).build();
    let sent = transport.sent();
    let mut node = Node::builder(Prebuilt::new(transport))
        .silent_client()
        .build()
        .await
        .unwrap();
    node.start().await.unwrap();
    (node, inbound, sent)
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

/// How many confirmed request frames the link has sent.
fn requests_sent(log: &SendLog) -> usize {
    log.unicasts()
        .iter()
        .filter(|frame| frame.decode_npdu().message_type.is_none())
        .filter(|frame| matches!(frame.apdu(), Apdu::ConfirmedRequest(_)))
        .count()
}

/// Whether `result` is the refusal of a client closed for good.
fn closed(result: &Result<bytes::Bytes, Error>) -> bool {
    matches!(result, Err(Error::State(Lifecycle::Closed, _)))
}

/// Whether `result` is a request cut off by an end asked for, after its
/// frame went.
fn cut_off(result: &Result<bytes::Bytes, Error>) -> bool {
    matches!(result, Err(Error::RequestCutOff { sent: true }))
}

async fn until_requests_sent(log: &SendLog, count: usize) {
    timeout(AT_ONCE, async {
        while requests_sent(log) < count {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the request went out");
}

#[tokio::test(start_paused = true)]
async fn a_seated_client_learns_its_node_lost_the_link() {
    let (node, link, sent) = node_on_link().await;
    let client: Client = Arc::new(node.client().unwrap());
    assert_eq!(client.receive_end(), None);
    let ended = client.receive_ended();
    let open = request(&client, 0x01);
    until_requests_sent(&sent, 1).await;

    drop(link);
    let end = timeout(AT_ONCE, ended)
        .await
        .expect("the end is told at once");
    assert_eq!(end, ReceiveEnd::LinkClosed);
    assert!(!end.requested());
    assert_eq!(client.receive_end(), Some(ReceiveEnd::LinkClosed));

    let result = timeout(AT_ONCE, open)
        .await
        .expect("the open request ends at once, not at its timeout")
        .unwrap();
    assert!(
        matches!(result, Err(Error::ReceiveEnded { sent: true })),
        "{result:?}"
    );
    let later = client
        .confirmed_request(PEER, ConfirmedServiceChoice::WRITE_PROPERTY, &[0x02])
        .await;
    assert!(
        matches!(later, Err(Error::ReceiveEnded { sent: false })),
        "{later:?}"
    );
    assert_eq!(requests_sent(&sent), 1, "the later request was not sent");
}

#[tokio::test(start_paused = true)]
async fn a_node_stop_reads_as_asked_for() {
    let (mut node, _link, _sent) = node_on_link().await;
    let client = node.client().unwrap();
    let ended = client.receive_ended();
    node.stop().await.unwrap();

    let end = timeout(AT_ONCE, ended).await.expect("the end is told");
    assert_eq!(end, ReceiveEnd::NodeStopped);
    assert!(end.requested());
    // Refused as closed, as a stopped node's seat refuses.
    let later = client
        .confirmed_request(PEER, ConfirmedServiceChoice::WRITE_PROPERTY, &[0x01])
        .await;
    assert!(
        matches!(later, Err(Error::State(Lifecycle::Closed, _))),
        "{later:?}"
    );
}

/// The node's own link, stopped by its owner through the seated client's
/// `transport()`, the node's shared link: an end asked for.
#[tokio::test(start_paused = true)]
async fn a_seated_client_whose_node_s_link_is_stopped_reads_as_asked_for() {
    let transport = TestTransport::builder().start(StartMode::Fresh(16)).build();
    let sent = transport.sent();
    let mut node = Node::builder(Prebuilt::new(transport))
        .silent_client()
        .build()
        .await
        .unwrap();
    node.start().await.unwrap();
    let client: Client = Arc::new(node.client().unwrap());
    let ended = client.receive_ended();
    let open = request(&client, 0x01);
    until_requests_sent(&sent, 1).await;

    client.transport().stop().await.unwrap();
    let end = timeout(AT_ONCE, ended).await.expect("told at once");
    assert_eq!(end, ReceiveEnd::LinkStopped);
    assert!(end.requested());
    let open = timeout(AT_ONCE, open)
        .await
        .expect("ended at once")
        .unwrap();
    assert!(cut_off(&open), "{open:?}");
    let later = request(&client, 0x02).await.unwrap();
    assert!(closed(&later), "{later:?}");
    assert_eq!(requests_sent(&sent), 1, "the later request was not sent");
}

/// A node on a router's application port, whose router its owner stops:
/// the port says its end was asked for, so the seated client's is too.
#[tokio::test(start_paused = true)]
async fn a_node_on_a_router_its_owner_stops_reads_as_asked_for() {
    let link = TestTransport::builder()
        .local_mac(&[1])
        .start(StartMode::Fresh(16))
        .build();
    let sent = link.sent();
    let started = BACnetRouter::start(vec![RouterPort::new(link, 1)], RouterOptions::new())
        .await
        .unwrap();
    let (mut router, port, _) = started.into_application_port();
    let mut node = Node::builder(Prebuilt::new(port))
        .silent_client()
        .build()
        .await
        .unwrap();
    node.start().await.unwrap();
    let client = Arc::new(node.client().unwrap());
    let ended = client.receive_ended();
    let routed = |data: u8| {
        let client = Arc::clone(&client);
        tokio::spawn(async move {
            client
                .confirmed_request(
                    // The port ignores the router MAC.
                    &Station::routed(&[0xEE], 1, &[2]),
                    ConfirmedServiceChoice::WRITE_PROPERTY,
                    &[data],
                )
                .await
        })
    };
    let open = routed(0x01);
    timeout(AT_ONCE, async {
        while requests_sent(&sent) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the request went out");

    router.stop().await.unwrap();
    let end = timeout(AT_ONCE, ended).await.expect("told at once");
    assert_eq!(end, ReceiveEnd::LinkStopped);
    let open = timeout(AT_ONCE, open)
        .await
        .expect("ended at once")
        .unwrap();
    assert!(cut_off(&open), "{open:?}");
    let later = routed(0x02).await.unwrap();
    assert!(closed(&later), "{later:?}");
    assert_eq!(requests_sent(&sent), 1, "the later request was not sent");
}

/// A seated client that records its requests (#3149), on a node whose
/// link closes its receive queue: the open request's record says the
/// receive side ended under it, and the next request's that it was not
/// sent.
#[tokio::test(start_paused = true)]
async fn a_seated_recording_client_records_its_nodes_lost_link() {
    use bacnet_client::client::outcome::{FailureCause, Outcome, channel};
    let (node, link, sent) = node_on_link().await;
    let (sink, mut records) = channel(4);
    let client = BACnetClient::generic_builder()
        .seat(node.client_seat().unwrap())
        .request_records(Arc::new(sink))
        .build()
        .await
        .unwrap();
    let client: Client = Arc::new(client);
    let open = request(&client, 0x01);
    until_requests_sent(&sent, 1).await;

    drop(link);
    let result = timeout(AT_ONCE, open).await.unwrap().unwrap();
    assert!(
        matches!(result, Err(Error::ReceiveEnded { sent: true })),
        "{result:?}"
    );
    let made = records.try_recv().expect("the open request's record");
    assert!(records.try_recv().is_err(), "one record");
    let cause = FailureCause::ReceiveEnded;
    assert_eq!(made.outcome, Outcome::Failed { cause });
    assert!(made.invoke_id.is_some());

    let result = timeout(AT_ONCE, request(&client, 0x02))
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(result, Err(Error::ReceiveEnded { sent: false })),
        "{result:?}"
    );
    let made = records.try_recv().expect("the refused request's record");
    assert!(records.try_recv().is_err(), "one record");
    assert_eq!((made.outcome, made.invoke_id), (Outcome::NotSent, None));
    assert_eq!(requests_sent(&sent), 1, "the refused request sent nothing");
    drop(client);
    drop(node);
}
