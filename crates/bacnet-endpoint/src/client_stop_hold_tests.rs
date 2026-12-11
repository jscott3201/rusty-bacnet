//! A seated client's stop keeps the invoke IDs of the requests it ended
//! (#3024). The node's roles lease from one pool, so an ID given back at
//! the stop could go to the node's next client, for the same device, while
//! the stopped client's frame was still on its way out; the answer to the
//! old request would then complete the new one. The link here holds the
//! first client's frame in its send, as an MS/TP link holds one it has
//! queued until it has the token.
use super::*;
use crate::{Node, read_only_server};
use bacnet_encoding::apdu::Apdu;
use bacnet_endpoint_core::coordinator::{LeaseOwner, NOTIFICATION_RESERVE};
use bacnet_transport::link::Prebuilt;
use bacnet_transport::test_transport::{SendLog, StartMode, TestTransport, TestTransportHandle};
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::Error;
use tokio::task::JoinHandle;
use tokio::time::Duration;

type Client = Arc<bacnet_client::client::BACnetClient<TestTransport>>;
type Request = JoinHandle<Result<bytes::Bytes, Error>>;

const PEER: &[u8] = &[0x0B];
/// The service data of the request made to see whether an ID is free.
const PROBE: u8 = 0xEE;

/// What a node leaves its client: the whole pool, less the server's
/// reserve on a node with a Device.
fn client_share(kind: Kind) -> usize {
    match kind {
        Kind::Device => 256 - NOTIFICATION_RESERVE,
        Kind::Silent => 256,
    }
}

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

/// The first client's request on the wire's edge (registered, its frame
/// held in the link's send), then that client stopped and the node's next
/// client seated with every other invoke ID of its `share` in use: the
/// stopped client, the next one, the first request and its invoke ID.
async fn stopped_with_a_frame_queued(
    session: &Node<TestTransport>,
    link: &TestTransportHandle,
    share: usize,
) -> (Client, Client, Request, u8) {
    let first = Arc::new(session.client().unwrap());
    link.block_next_send();
    let queued = request(&first, 0x01);
    link.wait_blocked().await;
    let held_id = requests_sent(&link.sent())[0].0;

    first.stop().await.unwrap();
    assert!(
        !queued.is_finished(),
        "its frame is still in the link's send"
    );

    let second = Arc::new(session.client().unwrap());
    for _ in 1..share {
        drop(request(&second, 0x02));
    }
    link.sent().wait_for_len(share).await;
    (first, second, queued, held_id)
}

/// The issue's acceptance test. While the stopped client's frame can still
/// go out, the node's next client is never leased its invoke ID: with the
/// rest of the client's share in use it is refused, as on any used-up
/// pool, and the server role's reserve is untouched.
#[tokio::test(start_paused = true)]
async fn the_next_client_never_shares_an_invoke_id_with_a_stopped_clients_queued_frame() {
    let share = client_share(Kind::Device);
    let (mut session, link) = node_of(Kind::Device).await;
    let (_first, second, queued, held_id) =
        stopped_with_a_frame_queued(&session, &link, share).await;

    assert_eq!(requests_sent(&link.sent()).len(), share);
    assert_eq!(
        frames_with(&link.sent(), held_id),
        1,
        "only the stopped client's frame carries its invoke ID"
    );
    let refused = request(&second, PROBE).await.unwrap();
    assert!(exhausted(&refused), "{refused:?}");
    let server = session
        .coordinator()
        .room(LeaseOwner::Notification)
        .unwrap();
    assert_eq!(
        (server.available, server.reserve_left),
        (NOTIFICATION_RESERVE, Some(NOTIFICATION_RESERVE)),
        "the held IDs are the client's, not the server's"
    );

    // The frame leaves; its request, cut off by the stop, ends.
    link.release_sends(1);
    let ended = queued.await.unwrap();
    assert!(
        matches!(ended, Err(Error::RequestCutOff { sent: true })),
        "{ended:?}"
    );
    settle().await;
    assert_eq!(frames_with(&link.sent(), held_id), 1);
    session.stop().await.unwrap();
}

/// The same on a node with the client role alone, where the client's share
/// is the whole pool: the one invoke ID of the 256 not in use is the held
/// one, and the next client is refused rather than given it.
#[tokio::test(start_paused = true)]
async fn the_last_free_invoke_id_is_not_leased_while_it_is_held() {
    let share = client_share(Kind::Silent);
    let (mut session, link) = node_of(Kind::Silent).await;
    let (_first, second, queued, held_id) =
        stopped_with_a_frame_queued(&session, &link, share).await;

    assert_eq!(session.active_leases(), 256);
    let refused = request(&second, PROBE).await.unwrap();
    assert!(exhausted(&refused), "{refused:?}");
    assert_eq!(frames_with(&link.sent(), held_id), 1);
    assert!(!queued.is_finished());
    session.stop().await.unwrap();
}

/// The timed hold runs from the end of the request's send, not from the
/// stop. A send still in progress keeps its invoke ID past the APDU
/// timeout, however long it takes; once it has returned, the ID comes back
/// one APDU timeout later, to the tick. The next request then takes it,
/// the only ID of the 256 not in use, and no lease of that ID was made
/// while the old frame could still leave.
#[tokio::test(start_paused = true)]
async fn a_stopped_clients_invoke_ids_come_back_one_apdu_timeout_after_its_send() {
    let share = client_share(Kind::Silent);
    let (mut session, link) = node_of(Kind::Silent).await;
    let (first, second, queued, held_id) =
        stopped_with_a_frame_queued(&session, &link, share).await;
    let hold = first.apdu_timeout();

    // Past the timeout a hold from the stop would have had, the send is
    // still in progress: the ID stays.
    tokio::time::sleep(hold + hold / 2).await;
    settle().await;
    assert!(!queued.is_finished(), "the send is still in progress");
    let refused = request(&second, PROBE).await.unwrap();
    assert!(exhausted(&refused), "{refused:?}");

    // The send returns, its request ends cut off, and the hold starts.
    assert_eq!(frames_with(&link.sent(), held_id), 1, "no other lease yet");
    link.release_sends(1);
    let ended = queued.await.unwrap();
    assert!(
        matches!(ended, Err(Error::RequestCutOff { sent: true })),
        "{ended:?}"
    );
    tokio::time::sleep(hold - Duration::from_millis(1)).await;
    settle().await;
    let refused = request(&second, PROBE).await.unwrap();
    assert!(exhausted(&refused), "{refused:?}");

    tokio::time::sleep(Duration::from_millis(1)).await;
    settle().await;
    let probe = request(&second, PROBE);
    settle().await;
    let probes: Vec<u8> = requests_sent(&link.sent())
        .into_iter()
        .filter(|(_, data)| data.as_ref() == [PROBE])
        .map(|(id, _)| id)
        .collect();
    assert_eq!(probes, [held_id], "the hold has ended");

    probe.abort();
    session.stop().await.unwrap();
}

/// Nothing leaks: once the hold has passed, the stopped client's IDs are
/// free, with the client still alive. One request is routed, whose path
/// keeps a hold of its own on the transaction while it is the path's
/// active one: that goes with the request too.
#[tokio::test(start_paused = true)]
async fn every_held_invoke_id_is_free_once_the_hold_has_passed() {
    let (mut session, link) = node_of(Kind::Device).await;
    let client = Arc::new(session.client().unwrap());
    let hold = client.apdu_timeout();
    let mut open: Vec<Request> = (0..2).map(|data| request(&client, data)).collect();
    let routed = Arc::clone(&client);
    open.push(tokio::spawn(async move {
        let far = bacnet_client::client::Station::routed(&[0x0C], 7, &[0x21]);
        routed
            .confirmed_request(&far, ConfirmedServiceChoice::WRITE_PROPERTY, &[2])
            .await
    }));
    link.sent().wait_for_len(3).await;
    assert_eq!(session.active_leases(), 3);

    client.stop().await.unwrap();
    for request in open {
        let ended = request.await.unwrap();
        assert!(
            matches!(ended, Err(Error::RequestCutOff { sent: true })),
            "{ended:?}"
        );
    }
    assert_eq!(session.active_leases(), 3, "held from the stop");
    tokio::time::sleep(hold).await;
    settle().await;
    assert_eq!(session.active_leases(), 0);
    session.stop().await.unwrap();
}

/// A node that stops under a seated client with a request open holds
/// nothing once its stop returns: its link has stopped, so no frame can
/// leave, and the seat's close has nothing left to wait for.
#[tokio::test(start_paused = true)]
async fn a_stopped_node_holds_nothing_of_its_clients_open_request() {
    let (mut session, link) = node_of(Kind::Device).await;
    let client = Arc::new(session.client().unwrap());
    let open = request(&client, 0x09);
    link.sent().wait_for_len(1).await;
    assert_eq!(session.active_leases(), 1);

    let before = tokio::time::Instant::now();
    session.stop().await.unwrap();
    assert_eq!(session.active_leases(), 0, "free as the stop returns");
    assert_eq!(
        tokio::time::Instant::now(),
        before,
        "no timer was waited for"
    );
    assert!(open.await.unwrap().is_err());
}

/// A node stopped while a stopped client's hold is running, its frame
/// still in the link's send, ends the hold at its stop, not at the timer;
/// and so does a node that is dropped, which aborts its link.
#[tokio::test(start_paused = true)]
async fn a_nodes_stop_or_drop_ends_a_stopped_clients_hold_there() {
    for dropped in [false, true] {
        let (mut session, link) = node_of(Kind::Device).await;
        let coordinator = session.coordinator();
        let client = Arc::new(session.client().unwrap());
        link.block_next_send();
        let queued = request(&client, 0x01);
        link.wait_blocked().await;
        client.stop().await.unwrap();
        assert_eq!(
            coordinator.active_count().unwrap(),
            1,
            "held, parked with the blocked request"
        );

        let before = tokio::time::Instant::now();
        if dropped {
            drop(session);
        } else {
            session.stop().await.unwrap();
        }
        assert_eq!(coordinator.active_count().unwrap(), 0, "dropped: {dropped}");
        assert_eq!(tokio::time::Instant::now(), before);
        queued.abort();
    }
}

/// A client dropped on a running node with a request open, its frame still
/// in the link's send, holds the invoke ID as a stop does.
#[tokio::test(start_paused = true)]
async fn a_dropped_clients_open_request_holds_its_invoke_id_too() {
    let (mut session, link) = node_of(Kind::Device).await;
    let client = session.client().unwrap();
    let hold = client.apdu_timeout();
    link.block_next_send();
    {
        let request =
            client.confirmed_request(PEER, ConfirmedServiceChoice::WRITE_PROPERTY, &[0x01]);
        tokio::pin!(request);
        tokio::select! {
            biased;
            _ = &mut request => panic!("the request's send is held"),
            () = link.wait_blocked() => {}
        }
    }
    drop(client);
    settle().await;
    assert_eq!(session.active_leases(), 1, "held from the drop");
    tokio::time::sleep(hold).await;
    settle().await;
    assert_eq!(session.active_leases(), 0);
    session.stop().await.unwrap();
}

/// A routed request whose router said it was busy (reason 2), then the
/// client's stop. The path's note of that reject names the transaction; it
/// goes with the request, so the invoke ID comes back one APDU timeout
/// after the request ends, with the client's value still alive.
///
/// The note is the client's own, out of this crate's sight, so the same
/// request and reject are first left to run out: that request's error
/// names the busy router, which only the note can tell it. The reject
/// reaches the path here, then, and is noted.
#[tokio::test(start_paused = true)]
async fn a_busy_routers_note_does_not_keep_a_stopped_requests_invoke_id() {
    const ROUTER: &[u8] = &[0x0C];
    const DNET: u16 = 7;
    let (mut session, link) = node_of(Kind::Device).await;
    let client = Arc::new(session.client().unwrap());
    let hold = client.apdu_timeout();

    // A routed request, its `frame`th frame of the test on the link, and
    // the router's Reject-Message-To-Network, reason 2, for its network.
    let busy_request = async |frame: usize| -> [Request; 1] {
        let routed = Arc::clone(&client);
        let open: Request = tokio::spawn(async move {
            let far = bacnet_client::client::Station::routed(ROUTER, DNET, &[0x21]);
            routed
                .confirmed_request(&far, ConfirmedServiceChoice::WRITE_PROPERTY, &[1])
                .await
        });
        link.sent().wait_for_len(frame).await;
        let [high, low] = DNET.to_be_bytes();
        let mut reject = bytes::BytesMut::new();
        bacnet_encoding::npdu::encode_npdu(
            &mut reject,
            &bacnet_encoding::npdu::Npdu {
                message_type: Some(bacnet_npdu::NetworkMessageType::REJECT_MESSAGE_TO_NETWORK),
                payload: bytes::Bytes::copy_from_slice(&[2, high, low]),
                ..Default::default()
            },
        )
        .unwrap();
        link.inbound()
            .unwrap()
            .send(bacnet_transport::port::ReceivedNpdu {
                direct_response: None,
                npdu: reject.freeze(),
                source_mac: bacnet_types::MacAddr::from_slice(ROUTER),
                link_layer_group: false,
                data_attributes: Vec::new(),
                provenance: bacnet_transport::port::TransportProvenance::unverified(),
                reply_tx: None,
            })
            .await
            .unwrap();
        settle().await;
        assert!(!open.is_finished(), "a busy router ends nothing");
        [open]
    };

    let [ran_out] = busy_request(1).await;
    let ran_out = ran_out.await.unwrap();
    assert!(
        matches!(ran_out, Err(Error::RouterBusyTimeout(_))),
        "the reject was noted: {ran_out:?}"
    );
    let frames = link.sent().len();
    assert_eq!(session.active_leases(), 0);

    let [open] = busy_request(frames + 1).await;
    client.stop().await.unwrap();
    let ended = open.await.unwrap();
    assert!(
        matches!(ended, Err(Error::RequestCutOff { sent: true })),
        "{ended:?}"
    );
    assert_eq!(session.active_leases(), 1);
    tokio::time::sleep(hold).await;
    settle().await;
    assert_eq!(session.active_leases(), 0, "the client is still alive");
    drop(client);
    session.stop().await.unwrap();
}

/// A segmented request waiting for its first SegmentACK, the client's
/// stop, and then the request's future dropped: the client's tasks have
/// ended, so nobody is left to take the request's SegmentACK route out for
/// it. The route that stays keeps nothing of the transaction, and the
/// invoke ID comes back one APDU timeout later, with the client's value
/// still alive.
#[tokio::test(start_paused = true)]
async fn a_segmented_request_dropped_after_the_stop_gives_its_invoke_id_back() {
    let transport = TestTransport::builder().start(StartMode::Fresh(64)).build();
    let link = transport.handle();
    // An APDU small enough that 200 octets of service data go in segments.
    let identity = crate::DeviceIdentity::new(123, 42)
        .unwrap()
        .with_max_apdu(50)
        .unwrap();
    let mut session = Node::builder(Prebuilt::new(transport))
        .device(identity)
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    session.start().await.unwrap();
    let client = session.client().unwrap();
    let hold = client.apdu_timeout();
    {
        let (data, sent) = ([0x41; 200], link.sent());
        let request = client.confirmed_request(PEER, ConfirmedServiceChoice::WRITE_PROPERTY, &data);
        tokio::pin!(request);
        tokio::select! {
            biased;
            ended = &mut request => panic!("no SegmentACK came: {ended:?}"),
            () = sent.wait_for_len(1) => {}
        }
        let Apdu::ConfirmedRequest(first) = link.sent().unicasts()[0].apdu() else {
            panic!("expected segment zero")
        };
        assert!(first.segmented);
        client.stop().await.unwrap();
        assert_eq!(session.active_leases(), 1);
    }
    settle().await;
    assert_eq!(session.active_leases(), 1, "held from the request's end");
    tokio::time::sleep(hold).await;
    settle().await;
    assert_eq!(session.active_leases(), 0, "the client is still alive");
    drop(client);
    session.stop().await.unwrap();
}
