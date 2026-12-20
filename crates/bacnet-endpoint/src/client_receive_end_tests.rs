//! A client seated on a node is told when its receive side ends, as a
//! standalone client is (#3160). The node's link closes its receive queue:
//! the node closes the client's seat, saying why, and the client records
//! the link's end, fails its open request and refuses later ones with
//! [`Error::ReceiveEnded`]. A node stopped by its owner reads as asked for.
use super::*;
use crate::Node;
use bacnet_client::client::ReceiveEnd;
use bacnet_encoding::apdu::Apdu;
use bacnet_transport::link::Prebuilt;
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SendLog, TestTransport};
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::{Error, Lifecycle};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

type Client = Arc<bacnet_client::client::BACnetClient<TestTransport>>;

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
        .filter(|frame| matches!(frame.apdu(), Apdu::ConfirmedRequest(_)))
        .count()
}

async fn until_requests_sent(log: &SendLog, count: usize) {
    timeout(AT_ONCE, async {
        while requests_sent(log) < count {
            tokio::task::yield_now().await;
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
