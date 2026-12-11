//! A seated client's request dropped by its caller keeps its invoke ID
//! while its frame may still go out (#3037). The node's roles lease from
//! one pool, so an ID given back at the drop could go to the node's next
//! request to the same device while the old frame was still queued, and
//! the answer to the old request would then complete the new one. The ID
//! is held as a stopped client's are (#3024): for one APDU timeout from the
//! request's end, or until the node's link has stopped. A request that
//! ends with its answer gives the ID back at once, as before.
use super::*;
use crate::read_only_server;
use bacnet_encoding::apdu::{Apdu, SimpleAck, encode_apdu};
use bacnet_encoding::npdu::{Npdu, encode_npdu};
use bacnet_endpoint_core::coordinator::{LeaseOwner, NOTIFICATION_RESERVE};
use bacnet_transport::link::Prebuilt;
use bacnet_transport::port::{ReceivedNpdu, TransportProvenance};
use bacnet_transport::test_transport::{SendLog, StartMode, TestTransport, TestTransportHandle};
use bacnet_types::MacAddr;
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::Error;
use tokio::task::JoinHandle;
use tokio::time::Duration;

type Client = Arc<bacnet_client::client::BACnetClient<TestTransport>>;
type Request = JoinHandle<Result<bytes::Bytes, Error>>;

const PEER: &[u8] = &[0x0B];
/// The service data of the request made to see whether an ID is free.
const PROBE: u8 = 0xEE;

/// What a node is: Device 123, served with the read-only server, whose
/// server keeps its reserve of the invoke IDs, or a silent client, whose
/// client has the whole pool. (Before #2617 PR 5b, a session of both roles
/// and a client-only one with the same Device.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Device,
    Silent,
}

/// A started node of `kind` on a link that answers nothing, and the
/// link's handle.
async fn node_of(kind: Kind) -> (Node<TestTransport>, TestTransportHandle) {
    let transport = TestTransport::builder().start(StartMode::Fresh(64)).build();
    let handle = transport.handle();
    let node = Node::builder(Prebuilt::new(transport));
    let node = match kind {
        Kind::Device => node
            .device(crate::DeviceIdentity::new(123, 42).unwrap())
            .server(read_only_server()),
        Kind::Silent => node.silent_client(),
    };
    let mut session = node.build().await.unwrap();
    session.start().await.unwrap();
    (session, handle)
}

/// [`node_of`] a Device.
async fn node() -> (Node<TestTransport>, TestTransportHandle) {
    node_of(Kind::Device).await
}

/// A WriteProperty with the one octet `data` to the peer, in a task.
fn request(client: &Client, data: u8) -> Request {
    let client = Arc::clone(client);
    tokio::spawn(async move {
        client
            .confirmed_request(PEER, ConfirmedServiceChoice::WRITE_PROPERTY, &[data])
            .await
    })
}

/// The invoke ID and service data of each confirmed request frame sent.
fn requests_sent(log: &SendLog) -> Vec<(u8, bytes::Bytes)> {
    log.unicasts()
        .iter()
        .filter_map(|frame| match frame.apdu() {
            Apdu::ConfirmedRequest(request) => Some((request.invoke_id, request.service_request)),
            _ => None,
        })
        .collect()
}

/// How many confirmed request frames sent so far carry `invoke_id`.
fn frames_with(log: &SendLog, invoke_id: u8) -> usize {
    requests_sent(log)
        .iter()
        .filter(|(id, _)| *id == invoke_id)
        .count()
}

/// The invoke IDs of the probes sent so far.
fn probes(log: &SendLog) -> Vec<u8> {
    requests_sent(log)
        .into_iter()
        .filter(|(_, data)| data.as_ref() == [PROBE])
        .map(|(id, _)| id)
        .collect()
}

/// Let every task that can run do so, without moving the clock.
async fn settle() {
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
}

fn exhausted(result: &Result<bytes::Bytes, Error>) -> bool {
    matches!(result, Err(error @ Error::LimitReached(_))
        if error.to_string().contains("invoke IDs exhausted"))
}

/// The peer's Simple-ACK of the WriteProperty with `invoke_id`.
async fn simple_ack(link: &TestTransportHandle, invoke_id: u8) {
    let mut apdu = bytes::BytesMut::new();
    encode_apdu(
        &mut apdu,
        &Apdu::SimpleAck(SimpleAck {
            invoke_id,
            service_choice: ConfirmedServiceChoice::WRITE_PROPERTY,
        }),
    )
    .unwrap();
    let mut npdu = bytes::BytesMut::new();
    encode_npdu(
        &mut npdu,
        &Npdu {
            payload: apdu.freeze(),
            ..Npdu::default()
        },
    )
    .unwrap();
    link.inbound()
        .unwrap()
        .send(ReceivedNpdu {
            direct_response: None,
            npdu: npdu.freeze(),
            source_mac: MacAddr::from_slice(PEER),
            link_layer_group: false,
            data_attributes: Vec::new(),
            provenance: TransportProvenance::unverified(),
            reply_tx: None,
        })
        .await
        .unwrap();
}

/// A request whose frame the link has taken, dropped by its caller: with
/// `in_send`, while the link still holds the frame in its send, as an
/// MS/TP link holds one until it has the token; otherwise once the send has
/// returned, as MS/TP's does at once, and the request waits for its answer.
/// The request's invoke ID.
async fn dropped_with_its_frame_queued(
    client: &Client,
    link: &TestTransportHandle,
    in_send: bool,
) -> u8 {
    if in_send {
        link.block_next_send();
    }
    let dropped = request(client, 0x01);
    if in_send {
        link.wait_blocked().await;
    } else {
        link.sent().wait_for_len(1).await;
        settle().await;
    }
    let held_id = requests_sent(&link.sent())[0].0;
    dropped.abort();
    assert!(dropped.await.unwrap_err().is_cancelled());
    settle().await;
    held_id
}

/// The issue's acceptance test. A seated request is dropped with its frame
/// queued, and the node's further requests to the same device take every
/// other invoke ID of the client's share: none is the dropped request's,
/// and one more is refused, as on any used-up pool, rather than given it.
/// Beside a server role, that role's reserve is untouched. Once the hold
/// has passed, to the tick, the next request is given an ID; on a node
/// with the client role alone, whose share is the whole pool, the dropped
/// request's, the only one not in use.
#[tokio::test(start_paused = true)]
async fn a_dropped_requests_invoke_id_is_not_leased_again_while_its_frame_is_queued() {
    for (kind, in_send) in [
        (Kind::Device, true),
        (Kind::Device, false),
        (Kind::Silent, true),
        (Kind::Silent, false),
    ] {
        let both = kind == Kind::Device;
        let share = if both {
            256 - NOTIFICATION_RESERVE
        } else {
            256
        };
        let (mut session, link) = node_of(kind).await;
        let client = Arc::new(session.client().unwrap());
        let hold = client.apdu_timeout();
        let held_id = dropped_with_its_frame_queued(&client, &link, in_send).await;
        assert_eq!(session.active_leases(), 1, "held from the drop");

        for _ in 1..share {
            drop(request(&client, 0x02));
        }
        link.sent().wait_for_len(share).await;
        assert_eq!(
            frames_with(&link.sent(), held_id),
            1,
            "only the dropped request's frame carries its invoke ID (in send: {in_send})"
        );
        let refused = request(&client, PROBE).await.unwrap();
        assert!(exhausted(&refused), "{refused:?}");
        if both {
            let server = session
                .coordinator()
                .room(LeaseOwner::Notification)
                .unwrap();
            assert_eq!(
                (server.available, server.reserve_left),
                (NOTIFICATION_RESERVE, Some(NOTIFICATION_RESERVE)),
                "the held ID is the client's, not the server's"
            );
        }

        // The others wait out the same APDU timeout, then retry, keeping
        // theirs: at the tick the held ID is the client's one free.
        tokio::time::sleep(hold - Duration::from_millis(1)).await;
        settle().await;
        let refused = request(&client, PROBE).await.unwrap();
        assert!(exhausted(&refused), "held to the end: {refused:?}");
        assert_eq!(frames_with(&link.sent(), held_id), 1, "no other lease yet");

        tokio::time::sleep(Duration::from_millis(1)).await;
        settle().await;
        let probe = request(&client, PROBE);
        settle().await;
        let given = probes(&link.sent());
        assert_eq!(given.len(), 1, "the hold has ended");
        if !both {
            assert_eq!(given, [held_id]);
        }
        assert_eq!(session.coordinator().held_count(), 0);

        probe.abort();
        session.stop().await.unwrap();
    }
}

/// A request that ends with its answer gives its invoke ID back there and
/// then: nothing is held on the success path.
#[tokio::test(start_paused = true)]
async fn an_answered_requests_invoke_id_is_free_at_once() {
    let (mut session, link) = node().await;
    let client = Arc::new(session.client().unwrap());
    let answered = request(&client, 0x01);
    link.sent().wait_for_len(1).await;
    let invoke_id = requests_sent(&link.sent())[0].0;
    assert_eq!(session.active_leases(), 1);

    let asked = tokio::time::Instant::now();
    simple_ack(&link, invoke_id).await;
    assert!(answered.await.unwrap().unwrap().is_empty());
    settle().await;
    assert_eq!(session.active_leases(), 0, "free as the answer came");
    assert_eq!(session.coordinator().held_count(), 0);
    assert_eq!(tokio::time::Instant::now(), asked);
    session.stop().await.unwrap();
}

/// A node that stops, or is dropped, while a dropped request's hold is
/// running ends the hold as its link stops, not at the timer.
#[tokio::test(start_paused = true)]
async fn a_nodes_stop_or_drop_ends_a_dropped_requests_hold_there() {
    for dropped in [false, true] {
        let (mut session, link) = node().await;
        let coordinator = session.coordinator();
        let client = Arc::new(session.client().unwrap());
        dropped_with_its_frame_queued(&client, &link, false).await;
        assert_eq!(coordinator.active_count().unwrap(), 1, "held");
        assert_eq!(coordinator.held_count(), 1);

        let before = tokio::time::Instant::now();
        if dropped {
            drop(session);
        } else {
            session.stop().await.unwrap();
        }
        assert_eq!(coordinator.active_count().unwrap(), 0, "dropped: {dropped}");
        assert_eq!(coordinator.held_count(), 0);
        assert_eq!(tokio::time::Instant::now(), before);
    }
}
