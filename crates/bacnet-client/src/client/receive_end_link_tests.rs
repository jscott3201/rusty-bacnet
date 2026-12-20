//! How the end of a standalone client's receive side reads when its link
//! says why it closed (#3160). A link stopped under the client, or a
//! router's application port whose router is stopped, was closed on
//! purpose, as is one whose router is dropped: the end reads as asked for,
//! an open request is cut off and a later one refused as closed, as after
//! the client's own stop. A dispatch
//! task that panics ends as a task's end, and a segmented request open at
//! an end nobody asked for reads as sent. A node's seat end maps to the
//! client's own as the node closed the seat.

use std::sync::Arc;

use bacnet_encoding::apdu::{Apdu, ConfirmedRequest};
use bacnet_endpoint_core::host::SeatEnd;
use bacnet_network::router::{BACnetRouter, RouterOptions, RouterPort};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::port::TransportPort;
use bacnet_transport::test_transport::{SendMode, StartMode, TestTransport};
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::{Error, Lifecycle};
use bytes::Bytes;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

use super::super::routed_path_limit_tests::inject_apdu;
use super::super::seat::seat_end;
use super::super::{BACnetClient, ReceiveEnd, Station};

const PEER: &[u8] = &[5];
const APDU_TIMEOUT_MS: u64 = 3_000;
/// Far less than the APDU timeout: what "at once" means here.
const AT_ONCE: Duration = Duration::from_millis(100);

async fn client_on(transport: TestTransport) -> Arc<BACnetClient<TestTransport>> {
    let client = BACnetClient::generic_builder()
        .transport(transport)
        .apdu_timeout_ms(APDU_TIMEOUT_MS)
        .max_apdu_length(50)
        .build()
        .await
        .unwrap();
    Arc::new(client)
}

/// A WriteProperty with `data` to the peer, in a task.
fn request<T: TransportPort + 'static>(
    client: &Arc<BACnetClient<T>>,
    data: Vec<u8>,
) -> JoinHandle<Result<Bytes, Error>> {
    let client = Arc::clone(client);
    tokio::spawn(async move {
        client
            .confirmed_request(PEER, ConfirmedServiceChoice::WRITE_PROPERTY, &data)
            .await
    })
}

/// Whether `error` is the refusal of a client closed for good.
fn closed(result: &Result<Bytes, Error>) -> bool {
    matches!(result, Err(Error::State(Lifecycle::Closed, _)))
}

#[tokio::test(start_paused = true)]
async fn a_link_stopped_under_the_client_reads_as_asked_for() {
    let transport = TestTransport::builder()
        .local_mac(&[1])
        .start(StartMode::Fresh(16))
        .build();
    let sent = transport.sent();
    let client = client_on(transport).await;
    let ended = client.receive_ended();
    let open = request(&client, vec![0x01]);
    sent.wait_for_len(1).await;

    client.transport().stop().await.unwrap();
    let end = timeout(AT_ONCE, ended).await.expect("told at once");
    assert_eq!(end, ReceiveEnd::LinkStopped);
    assert!(end.requested());
    let open = timeout(AT_ONCE, open)
        .await
        .expect("ended at once")
        .unwrap();
    assert!(
        matches!(open, Err(Error::RequestCutOff { sent: true })),
        "{open:?}"
    );
    let later = request(&client, vec![0x02]).await.unwrap();
    assert!(closed(&later), "{later:?}");
    assert_eq!(sent.len(), 1, "the later request was not sent");
    client.stop().await.unwrap();
    assert_eq!(client.receive_end(), Some(ReceiveEnd::LinkStopped));
}

/// A client on a router's application port, whose router is stopped by its
/// owner: the end is asked for, and a request after it is refused as
/// closed, as the router's own closed state, not as a failed link.
#[tokio::test(start_paused = true)]
async fn a_router_stopped_under_its_application_client_reads_as_asked_for() {
    let (link, mut peer) = LoopbackTransport::pair(vec![1], vec![2]);
    let _peer_rx = peer.start().await.unwrap();
    let started = BACnetRouter::start(vec![RouterPort::new(link, 1)], RouterOptions::new())
        .await
        .unwrap();
    let (mut router, port, _) = started.into_application_port();
    let client = Arc::new(
        BACnetClient::generic_builder()
            .transport(port)
            .apdu_timeout_ms(APDU_TIMEOUT_MS)
            .build()
            .await
            .unwrap(),
    );
    let ended = client.receive_ended();

    router.stop().await.unwrap();
    let end = timeout(AT_ONCE, ended).await.expect("told at once");
    assert_eq!(end, ReceiveEnd::LinkStopped);
    assert!(end.requested());
    let later = timeout(AT_ONCE, request(&client, vec![0x01]))
        .await
        .expect("refused at once")
        .unwrap();
    assert!(closed(&later), "{later:?}");
    client.stop().await.unwrap();
    peer.stop().await.unwrap();
}

/// A client on a router's application port, whose router is dropped, not
/// stopped, while a request is open: the router is gone, which reads as
/// asked for too. The open request is cut off and a later one refused as
/// closed.
#[tokio::test(start_paused = true)]
async fn a_router_dropped_under_its_application_client_reads_as_asked_for() {
    let link = TestTransport::builder()
        .local_mac(&[1])
        .start(StartMode::Fresh(16))
        .build();
    let sent = link.sent();
    let started = BACnetRouter::start(vec![RouterPort::new(link, 1)], RouterOptions::new())
        .await
        .unwrap();
    let (router, port, _) = started.into_application_port();
    let client = Arc::new(
        BACnetClient::generic_builder()
            .transport(port)
            .apdu_timeout_ms(APDU_TIMEOUT_MS)
            .build()
            .await
            .unwrap(),
    );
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
        while confirmed_sent(&sent) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the request went out");

    drop(router);
    let end = timeout(AT_ONCE, ended).await.expect("told at once");
    assert_eq!(end, ReceiveEnd::LinkStopped);
    let open = timeout(AT_ONCE, open)
        .await
        .expect("ended at once")
        .unwrap();
    assert!(
        matches!(open, Err(Error::RequestCutOff { sent: true })),
        "{open:?}"
    );
    let later = routed(0x02).await.unwrap();
    assert!(closed(&later), "{later:?}");
    assert_eq!(confirmed_sent(&sent), 1, "the later request was not sent");
}

/// How many confirmed requests `log` holds, network messages left out.
fn confirmed_sent(log: &bacnet_transport::test_transport::SendLog) -> usize {
    log.unicasts()
        .iter()
        .filter(|frame| frame.decode_npdu().message_type.is_none())
        .filter(|frame| matches!(frame.apdu(), Apdu::ConfirmedRequest(_)))
        .count()
}

/// The dispatch task panics as it answers a request it doesn't serve (its
/// link panics on every unicast): a task's end, which nobody asked for.
#[tokio::test(start_paused = true)]
async fn a_dispatch_task_that_panics_ends_as_a_task_s_end() {
    let (inbound, inbound_rx) = mpsc::channel(4);
    let transport = TestTransport::builder()
        .local_mac(&[1])
        .inbound(inbound_rx)
        .unicast(SendMode::Panic("the dispatch task's answer"))
        .build();
    let client = client_on(transport).await;
    let ended = client.receive_ended();
    let read = Apdu::ConfirmedRequest(ConfirmedRequest {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: false,
        max_segments: None,
        max_apdu_length: 1476,
        invoke_id: 3,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: ConfirmedServiceChoice::READ_PROPERTY,
        service_request: Bytes::from_static(&[0x0C, 0x02, 0x00, 0x00, 0x01, 0x19, 0x55]),
    });
    inject_apdu(&inbound, PEER, None, read).await;

    let end = timeout(AT_ONCE, ended).await.expect("told at once");
    assert_eq!(end, ReceiveEnd::TaskEnded);
    assert!(!end.requested());
    // Refused before its send, which would panic here.
    let later = request(&client, vec![0x01]).await.unwrap();
    assert!(
        matches!(later, Err(Error::ReceiveEnded { sent: false })),
        "{later:?}"
    );
}

/// A segmented request whose first segment went out, and whose later ones
/// did not, was open: it ends as sent.
#[tokio::test(start_paused = true)]
async fn a_segmented_request_part_sent_ends_as_sent() {
    let (inbound, inbound_rx) = mpsc::channel(4);
    let transport = TestTransport::builder()
        .local_mac(&[1])
        .inbound(inbound_rx)
        .build();
    let sent = transport.sent();
    let client = client_on(transport).await;
    let open = request(&client, vec![0x0C; 100]);
    sent.wait_for_len(1).await;
    let first = sent.unicasts()[0].apdu();
    assert!(
        matches!(&first, Apdu::ConfirmedRequest(request) if request.segmented && request.more_follows),
        "{first:?}"
    );

    drop(inbound);
    let open = timeout(AT_ONCE, open)
        .await
        .expect("ended at once")
        .unwrap();
    assert!(
        matches!(open, Err(Error::ReceiveEnded { sent: true })),
        "{open:?}"
    );
    assert_eq!(sent.len(), 1, "no later segment went");
}

#[test]
fn a_seat_closed_for_another_reason_is_a_task_s_end() {
    assert_eq!(seat_end(Some(SeatEnd::Stopped)), ReceiveEnd::NodeStopped);
    assert_eq!(
        seat_end(Some(SeatEnd::LinkStopped)),
        ReceiveEnd::LinkStopped
    );
    assert_eq!(seat_end(Some(SeatEnd::LinkClosed)), ReceiveEnd::LinkClosed);
    assert_eq!(seat_end(Some(SeatEnd::NodeEnded)), ReceiveEnd::TaskEnded);
    assert_eq!(seat_end(None), ReceiveEnd::TaskEnded);
}
