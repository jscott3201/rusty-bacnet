//! What a refused request says of the device while the router's refusal may
//! have been for another frame of this client (#3244). A write whose one
//! frame went out, and which a router's refusal ends, never reached the
//! device; it may have when the client sent another frame to that network
//! through that router, or by a broadcast on this link, within the window.
//! The refusal ends the request at once either way.
//!
//! Paused time throughout, at the defaults (6 s and 3 retries, a window of
//! 24 s) unless a test says otherwise.

use std::sync::Arc;

use bacnet_encoding::apdu::{self, Apdu, ComplexAck, ConfirmedRequest, SegmentAck};
use bacnet_encoding::npdu::{NpduAddress, decode_npdu};
use bacnet_network::response_route::ResponseRoute;
use bacnet_network::router::{BACnetRouter, RouterOptions, RouterPort};
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SendMode, TestTransport};
use bacnet_types::MacAddr;
use bacnet_types::enums::{ConfirmedServiceChoice, UnconfirmedServiceChoice};
use bacnet_types::error::{Error, NetworkReject};
use bytes::{Bytes, BytesMut};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, sleep};

use crate::client::cov_notification_tests::cov_notification;
use crate::client::dispatch_context::ReplyLink;
use crate::client::inbound_replies::InboundReply;
use crate::client::routed_path_answered_tests::{DADR, LARGE, Path, ROUTER, SMALL, too_long};
use crate::client::routed_path_limit_tests::{DNET, SentFrame, inject_apdu};
use crate::client::routed_path_limits::MAX_ROUTED_PATH_ENTRIES;
use crate::client::routed_path_limits::frames::clock_reads;
use crate::client::routed_path_no_hold_tests::{DEFAULTS, NO_ROUTE, ONE_TRY, refused, taken};
use crate::client::{BACnetClient, Broadcast, RoutingTableWait, Station};

/// Another router on the client's link, and a group address on it.
const OTHER_ROUTER: [u8; 1] = [9];
const GROUP: [u8; 1] = [0xFF];
const UNCONFIRMED: UnconfirmedServiceChoice = UnconfirmedServiceChoice::UNCONFIRMED_TEXT_MESSAGE;
const COV: ConfirmedServiceChoice = ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION;

/// A frame the client sends beside the request on the path.
#[derive(Clone, Copy, Debug)]
enum Other {
    /// The answers to a confirmed notification from the network, through
    /// the reply sender or handed to the link as a prompt reply; and the
    /// Reject of a service the client doesn't execute.
    Ack,
    PromptAck,
    Reject,
    /// The SegmentACK of one segment of a confirmed request.
    RequestSegmentAck,
    /// The Abort of a transaction the client doesn't have.
    Abort,
    /// To one station there, by its router or by a broadcast on this link.
    Unconfirmed,
    UnconfirmedByBroadcast,
    /// To the network's broadcast.
    NetworkBroadcast,
    /// A confirmed request by a broadcast on this link.
    ConfirmedByBroadcast,
    /// The routing-table query to a router on the network.
    TableQuery,
}

const EVERY_OTHER: [Other; 10] = [
    Other::Ack,
    Other::PromptAck,
    Other::Reject,
    Other::RequestSegmentAck,
    Other::Abort,
    Other::Unconfirmed,
    Other::UnconfirmedByBroadcast,
    Other::NetworkBroadcast,
    Other::ConfirmedByBroadcast,
    Other::TableQuery,
];

/// A confirmed request to the client.
fn request_in(service_choice: ConfirmedServiceChoice, segmented: bool) -> Apdu {
    let mut body = BytesMut::new();
    cov_notification(1).encode(&mut body).unwrap();
    Apdu::ConfirmedRequest(ConfirmedRequest {
        segmented,
        more_follows: segmented,
        segmented_response_accepted: false,
        max_segments: None,
        max_apdu_length: 480,
        invoke_id: 77,
        sequence_number: segmented.then_some(0),
        proposed_window_size: segmented.then_some(1),
        service_choice,
        service_request: body.freeze(),
    })
}

impl Path {
    /// The client sends `other` to `dnet`, through `router` when the frame
    /// goes through one.
    async fn sends(&mut self, other: Other, router: &[u8], dnet: u16) {
        while self.outbound.try_recv().is_ok() {}
        let from = Some((dnet, &[33][..]));
        let client = Arc::clone(&self.client);
        match other {
            Other::Ack => inject_apdu(&self.inbound, router, from, request_in(COV, false)).await,
            Other::PromptAck => {
                let (reply_tx, reply) = oneshot::channel();
                let mut npdu = self.received(router, from, request_in(COV, false)).await;
                npdu.reply_tx = Some(reply_tx);
                self.inbound.send(npdu).await.unwrap();
                let reply = decode_npdu(reply.await.unwrap()).unwrap();
                assert_eq!(reply.destination.unwrap().network, dnet);
                return;
            }
            Other::Reject => {
                let request = request_in(ConfirmedServiceChoice::READ_PROPERTY, false);
                inject_apdu(&self.inbound, router, from, request).await;
            }
            Other::RequestSegmentAck => {
                inject_apdu(&self.inbound, router, from, request_in(COV, true)).await;
            }
            Other::Abort => {
                let stray = Apdu::SegmentAck(SegmentAck {
                    negative_ack: false,
                    sent_by_server: true,
                    invoke_id: 200,
                    sequence_number: 0,
                    actual_window_size: 1,
                });
                inject_apdu(&self.inbound, router, from, stray).await;
            }
            Other::Unconfirmed | Other::UnconfirmedByBroadcast => {
                let to = match other {
                    Other::Unconfirmed => Station::routed(router, dnet, &[33]),
                    _ => Station::routed_via_local_broadcast(dnet, &[33]),
                };
                client
                    .unconfirmed_request(&to, UNCONFIRMED, &[1])
                    .await
                    .unwrap();
            }
            Other::NetworkBroadcast => {
                client
                    .broadcast_network_unconfirmed(UNCONFIRMED, &[1], dnet)
                    .await
                    .unwrap();
            }
            Other::ConfirmedByBroadcast => {
                let task = tokio::spawn(async move {
                    let to = Station::routed_via_local_broadcast(dnet, &[33]);
                    client.confirmed_request(&to, COV, &[1]).await
                });
                self.other_frame(dnet).await;
                task.abort();
                return;
            }
            Other::TableQuery => {
                let hop = Station::routed(router, dnet, &[33]);
                let task = tokio::spawn(async move {
                    client
                        .routing_table(&hop, RoutingTableWait::default())
                        .await
                });
                self.other_frame(dnet).await;
                task.abort();
                return;
            }
        }
        self.other_frame(dnet).await;
    }

    /// The next frame the client sent, which names `dnet`.
    async fn other_frame(&mut self, dnet: u16) -> SentFrame {
        let frame = tokio::time::timeout(Duration::from_secs(1), self.outbound.recv())
            .await
            .expect("the client sent no other frame")
            .unwrap();
        let npdu = decode_npdu(frame.npdu.clone()).unwrap();
        assert_eq!(npdu.destination.unwrap().network, dnet);
        frame
    }

    async fn received(
        &self,
        router: &[u8],
        source: Option<(u16, &[u8])>,
        apdu: Apdu,
    ) -> ReceivedNpdu {
        let (tx, mut rx) = mpsc::channel(1);
        inject_apdu(&tx, router, source, apdu).await;
        rx.recv().await.unwrap()
    }

    /// A write goes out in one frame, the client then sends `other` to
    /// `dnet` by `router`, and the path's router refuses its network: the
    /// write ends there and then.
    async fn refused_after(&mut self, other: Other, router: &[u8], dnet: u16) -> NetworkReject {
        let task = self.request(1, 0x42);
        self.next_frame().await;
        self.sends(other, router, dnet).await;
        taken().await;
        self.ends_at_once(task).await
    }

    /// The path's router refuses its network, which ends `task`'s request at
    /// once.
    async fn ends_at_once(&self, task: JoinHandle<Result<Bytes, Error>>) -> NetworkReject {
        assert!(!task.is_finished());
        let at = Instant::now();
        self.refuse(NO_ROUTE).await;
        let reject = refused(task.await.unwrap());
        assert_eq!(at.elapsed(), Duration::ZERO, "ended at once");
        assert_eq!((reject.network, reject.reason), (DNET, NO_ROUTE));
        reject
    }

    /// A ReadProperty to the device: its result and its one frame's invoke
    /// ID.
    async fn read(&mut self) -> (JoinHandle<Result<Bytes, Error>>, u8) {
        let client = Arc::clone(&self.client);
        let task = tokio::spawn(async move {
            let to = Station::routed(&ROUTER, DNET, &DADR);
            let service = ConfirmedServiceChoice::READ_PROPERTY;
            client.confirmed_request(&to, service, &[0x0C]).await
        });
        (task, self.next_frame().await.invoke_id)
    }

    /// The device sends one segment of its answer to that ReadProperty,
    /// asking for a window of `window`.
    async fn segment(&self, invoke_id: u8, sequence_number: u8, more_follows: bool, window: u8) {
        let service_choice = ConfirmedServiceChoice::READ_PROPERTY;
        inject_apdu(
            &self.inbound,
            &ROUTER,
            Some((DNET, &DADR)),
            Apdu::ComplexAck(ComplexAck {
                segmented: true,
                more_follows,
                invoke_id,
                sequence_number: Some(sequence_number),
                proposed_window_size: Some(window),
                service_choice,
                service_ack: Bytes::from_static(&[0x0C; 16]),
            }),
        )
        .await;
    }
}

/// The issue's first case. A write is delivered, the client acknowledges a
/// notification from the same network, and the router, whose route has
/// gone, refuses that acknowledgment: the write must not say that it never
/// reached the device. So does every other frame of the client's.
#[tokio::test(start_paused = true)]
async fn a_write_refused_after_another_frame_may_have_reached_the_device() {
    for other in EVERY_OTHER {
        let mut path = Path::at(DEFAULTS, None).await;
        let reject = path.refused_after(other, &ROUTER, DNET).await;
        assert!(!reject.single_frame, "{other:?}");
        assert!(
            reject.to_string().ends_with("may have reached the device"),
            "{reject}"
        );
        path.stop().await;
    }
}

/// The issue's last case: with no other frame, and with one that no refusal
/// for this network by this router can be for, a write refused after its
/// one frame still says that it never reached the device.
#[tokio::test(start_paused = true)]
async fn a_write_with_no_other_frame_to_doubt_never_reached_the_device() {
    let mut path = Path::at(DEFAULTS, None).await;
    assert!(path.refused_at_once().await.single_frame, "alone");
    for other in EVERY_OTHER {
        let elsewhere = path.refused_after(other, &ROUTER, DNET + 1).await;
        assert!(elsewhere.single_frame, "{other:?} to another network");
    }
    for other in [
        Other::Ack,
        Other::PromptAck,
        Other::Reject,
        Other::RequestSegmentAck,
        Other::Abort,
        Other::Unconfirmed,
        Other::TableQuery,
    ] {
        let elsewhere = path.refused_after(other, &OTHER_ROUTER, DNET).await;
        assert!(elsewhere.single_frame, "{other:?} through another router");
    }
    path.stop().await;
}

/// A frame no router refuses for a network puts nothing in doubt: a global
/// broadcast, a frame for this link, and the question which router serves
/// the network.
#[tokio::test(start_paused = true)]
async fn a_frame_with_no_network_to_refuse_changes_nothing() {
    let mut path = Path::at(DEFAULTS, None).await;
    let task = path.request(1, 0x42);
    path.next_frame().await;
    let client = Arc::clone(&path.client);
    client
        .broadcast_global_unconfirmed(UNCONFIRMED, &[1])
        .await
        .unwrap();
    client.who_is(Broadcast::Global, None).await.unwrap();
    client.who_is(Broadcast::Local, None).await.unwrap();
    client
        .unconfirmed_request(&Station::local(&ROUTER), UNCONFIRMED, &[1])
        .await
        .unwrap();
    client.who_is_router_to_network(Some(DNET)).await.unwrap();
    inject_apdu(&path.inbound, &ROUTER, None, request_in(COV, false)).await;
    taken().await;
    let mut sent = 0;
    while path.outbound.try_recv().is_ok() {
        sent += 1;
    }
    assert!(sent >= 6, "{sent} frames went");
    drop(client);
    assert!(path.ends_at_once(task).await.single_frame);
    path.stop().await;
}

/// An other frame counts for the window from its send, and then changes
/// nothing any more.
#[tokio::test(start_paused = true)]
async fn an_other_frame_counts_for_the_window() {
    for timing in [DEFAULTS, ONE_TRY] {
        for (after, single_frame) in [
            (timing.window() - Duration::from_millis(2), false),
            (timing.window(), true),
        ] {
            for other in [Other::Ack, Other::NetworkBroadcast] {
                let mut path = Path::at(timing, None).await;
                path.sends(other, &ROUTER, DNET).await;
                // The refusal comes 1 ms after the request.
                sleep(after - Duration::from_millis(1)).await;
                let reject = path.refused_at_once().await;
                assert_eq!(
                    reject.single_frame, single_frame,
                    "{other:?}, {after:?}, {timing:?}"
                );
                path.stop().await;
            }
        }
    }
}

/// A request refused while another frame was in doubt may still draw a
/// refusal of its own, which would end the next request: that one can't say
/// that it never reached the device either, though the other frame's window
/// is over. A window with no refusal in it ends that.
#[tokio::test(start_paused = true)]
async fn a_request_refused_in_doubt_leaves_its_own_frame_in_doubt() {
    let mut path = Path::at(DEFAULTS, Some(1497)).await;
    path.sends(Other::Ack, &ROUTER, DNET).await;
    sleep(DEFAULTS.window() - Duration::from_secs(1)).await;
    assert!(!path.refused_at_once().await.single_frame);
    sleep(Duration::from_secs(2)).await;
    assert!(!path.refused_at_once().await.single_frame);
    sleep(DEFAULTS.window()).await;
    assert!(path.refused_at_once().await.single_frame);

    // The same after a refusal for its size, whose error claims nothing.
    path.sends(Other::Ack, &ROUTER, DNET).await;
    sleep(DEFAULTS.window() - Duration::from_secs(1)).await;
    let task = path.request(LARGE, 0x41);
    path.next_frame().await;
    path.reject().await;
    assert!(too_long(task.await.unwrap()));
    sleep(Duration::from_secs(2)).await;
    assert!(!path.refused_at_once().await.single_frame);
    path.stop().await;
}

/// Only the claim changes. After a request refused while another frame was
/// in doubt, the path remembers nothing of it: a reason 4 for a smaller
/// request ends that one, teaches the path its size and is not counted as
/// dropped, as with no other frame.
#[tokio::test(start_paused = true)]
async fn a_request_refused_in_doubt_keeps_no_reason_4_from_a_smaller_one() {
    for doubted in [false, true] {
        let mut path = Path::at(DEFAULTS, Some(1497)).await;
        if doubted {
            path.sends(Other::Ack, &ROUTER, DNET).await;
        }
        let task = path.request(LARGE, 0x41);
        path.next_frame().await;
        assert_eq!(path.ends_at_once(task).await.single_frame, !doubted);

        let task = path.request(SMALL, 0x42);
        path.next_frame().await;
        let at = Instant::now();
        path.reject().await;
        assert!(too_long(task.await.unwrap()), "{doubted}");
        assert_eq!(at.elapsed(), Duration::ZERO);
        assert_eq!(
            (
                path.client.too_long_reject_drops(),
                path.client.below_minimum_reject_drops(),
                path.client.routed_path_limits()[0].learned_max_npdu,
            ),
            (0, 0, Some(234)),
            "{doubted}"
        );
        path.stop().await;
    }
}

/// Once a segment of the device's answer was taken, the request reached the
/// device, whatever the time: just after the client acknowledged the first
/// one, which it does at once whatever window the device proposes (#3256),
/// and with that SegmentACK's window over while the client waits for the
/// next segment.
#[tokio::test(start_paused = true)]
async fn a_request_whose_answer_has_begun_reached_the_device() {
    // A window of 3 s, and a wait of four segment timeouts, 12 s.
    for after in [Duration::ZERO, ONE_TRY.window() + Duration::from_secs(1)] {
        for proposed in [1, 4] {
            let mut path = Path::at(ONE_TRY, None).await;
            let (task, invoke_id) = path.read().await;
            path.segment(invoke_id, 0, true, proposed).await;
            path.other_frame(DNET).await;
            sleep(after).await;
            let in_doubt = (path.client.routed_path_limits).other_frame_in_doubt(&ROUTER, DNET);
            assert_eq!(in_doubt, after.is_zero(), "the SegmentACK's own note");
            assert!(!path.ends_at_once(task).await.single_frame);
            path.stop().await;
        }
    }
}

/// The SegmentACKs of an answered request may be refused once the next
/// request is on the path. That one can't say that it never reached the
/// device.
#[tokio::test(start_paused = true)]
async fn an_earlier_answers_segment_acks_put_the_next_request_in_doubt() {
    for window in [1, 4] {
        let mut path = Path::at(DEFAULTS, None).await;
        let (task, invoke_id) = path.read().await;
        for (sequence_number, more_follows) in [(0, true), (1, false)] {
            path.segment(invoke_id, sequence_number, more_follows, window)
                .await;
            let ack = decode_npdu(path.other_frame(DNET).await.npdu).unwrap();
            assert!(matches!(
                apdu::decode_apdu(ack.payload).unwrap(),
                Apdu::SegmentAck(_)
            ));
        }
        assert_eq!(task.await.unwrap().unwrap().len(), 32);
        assert!(!path.refused_at_once().await.single_frame);
        path.stop().await;
    }
}

/// A path on a link that holds each frame to station 33 for ever when
/// `holding`, and on which [`GROUP`] is the broadcast address.
async fn path_on_link(holding: bool) -> Path {
    let (inbound, inbound_rx) = mpsc::channel(64);
    let (frames, outbound) = mpsc::unbounded_channel();
    let transport = TestTransport::builder()
        .local_mac(&[1])
        .broadcast_mac(&GROUP)
        .inbound(inbound_rx)
        .on_send(move |frame| {
            let to = decode_npdu(frame.npdu.clone()).unwrap().destination;
            let held = holding && to.is_some_and(|to| to.mac_address.as_slice() == [33]);
            let _ = frames.send(SentFrame {
                npdu: frame.npdu,
                destination: frame.mac,
            });
            async move {
                if held {
                    std::future::pending::<()>().await;
                }
                Ok(())
            }
        })
        .build();
    let client = BACnetClient::start(DEFAULTS.config(), transport)
        .await
        .unwrap();
    Path {
        client: Arc::new(client),
        inbound,
        outbound,
    }
}

/// An unconfirmed request whose router is named by a group address reaches
/// every router there, so a refusal from any of them may be for it.
#[tokio::test(start_paused = true)]
async fn a_frame_to_a_group_address_counts_for_every_router() {
    let mut path = path_on_link(false).await;
    let reject = path.refused_after(Other::Unconfirmed, &GROUP, DNET).await;
    assert!(!reject.single_frame);
    path.stop().await;
}

/// A send its caller gives up may have sent its frame: it counts while it is
/// under way, however long, and for the window after it was dropped.
#[tokio::test(start_paused = true)]
async fn a_send_dropped_halfway_counts_from_its_drop() {
    let mut path = path_on_link(true).await;
    let client = Arc::clone(&path.client);
    let held = tokio::spawn(async move {
        let to = Station::routed(&ROUTER, DNET, &[33]);
        client.unconfirmed_request(&to, UNCONFIRMED, &[1]).await
    });
    path.other_frame(DNET).await;
    sleep(2 * DEFAULTS.window()).await;
    assert!(!path.refused_at_once().await.single_frame, "under way");
    sleep(2 * DEFAULTS.window()).await;
    held.abort();
    assert!(held.await.unwrap_err().is_cancelled());
    sleep(DEFAULTS.window() - Duration::from_millis(2)).await;
    assert!(!path.refused_at_once().await.single_frame, "just dropped");
    sleep(DEFAULTS.window()).await;
    assert!(path.refused_at_once().await.single_frame);
    path.stop().await;
}

/// The route of a confirmed request that a router delivered to its own
/// application, that router stopped since: a reply may take no other, so its
/// send fails.
async fn route_through_a_stopped_router() -> ResponseRoute {
    let (inbound, inbound_rx) = mpsc::channel(1);
    let link = TestTransport::builder()
        .local_mac(&[1])
        .inbound(inbound_rx)
        .broadcast(SendMode::Ignore)
        .build();
    let ports = vec![RouterPort::new(link, 1)];
    let mut started = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap();
    inject_apdu(&inbound, &[7], None, request_in(COV, false)).await;
    let request = started.apdus.recv().await.unwrap();
    started.router.stop().await.unwrap();
    request.response_route()
}

/// A reply that may take only the route its request came by is noted before
/// its send, as every other reply is, so it counts even when that send
/// fails.
#[tokio::test(start_paused = true)]
async fn a_reply_that_must_take_its_original_route_counts() {
    let route = route_through_a_stopped_router().await;
    assert!(route.requires_original_route());
    let mut path = Path::at(DEFAULTS, None).await;
    assert!(path.refused_at_once().await.single_frame);

    let paths = &path.client.routed_path_limits;
    let link = ReplyLink {
        network: &path.client.network,
        paths,
    };
    let to = Some(NpduAddress {
        network: DNET,
        mac_address: MacAddr::from_slice(&[33]),
    });
    let reply = InboundReply::new(route, None);
    let ack = [0x20, 77, COV.to_raw()];
    BACnetClient::send_received_reply_apdu(&link, &ack, &ROUTER, &to, reply)
        .await
        .unwrap_err();
    assert!(paths.other_frame_in_doubt(&ROUTER, DNET));
    assert!(!paths.other_frame_in_doubt(&OTHER_ROUTER, DNET));
    assert!(path.outbound.try_recv().is_err(), "it took another route");
    assert!(!path.refused_at_once().await.single_frame);
    path.stop().await;
}

/// Traffic to any number of networks makes no path entry, so it neither
/// fills the table nor keeps an entry in it, and its notes stay within the
/// table's bound. While it is more than they hold, a refused request may
/// have reached the device whatever its network.
#[tokio::test(start_paused = true)]
async fn other_traffic_takes_no_path_entry_and_bounded_notes() {
    let mut path = Path::at(DEFAULTS, None).await;
    let entries = |path: &Path| {
        let limits = &path.client.routed_path_limits;
        (limits.entry_count(), limits.other_frames_noted())
    };
    let most = u16::try_from(MAX_ROUTED_PATH_ENTRIES).unwrap();
    for network in 1000..1000 + most {
        path.sends(Other::NetworkBroadcast, &ROUTER, network).await;
    }
    assert_eq!(entries(&path), (0, MAX_ROUTED_PATH_ENTRIES));
    assert!(path.refused_at_once().await.single_frame);
    assert_eq!(entries(&path), (1, MAX_ROUTED_PATH_ENTRIES));

    for network in 2000..2000 + most {
        path.sends(Other::NetworkBroadcast, &ROUTER, network).await;
    }
    assert_eq!(entries(&path), (1, MAX_ROUTED_PATH_ENTRIES));
    assert!(!path.refused_at_once().await.single_frame);
    sleep(DEFAULTS.window()).await;
    assert!(path.refused_at_once().await.single_frame);
    path.stop().await;
}

/// A request answered on its first frame reads no clock while other frames
/// to its network are noted, and none for them when it is refused with none
/// noted. An other frame reads it once, as its send ends.
#[tokio::test(start_paused = true)]
async fn an_answered_request_reads_no_clock_for_other_frames() {
    let mut path = Path::at(DEFAULTS, None).await;
    let before = clock_reads();
    assert!(path.refused_at_once().await.single_frame);
    assert_eq!(clock_reads(), before, "refused, with nothing noted");
    path.sends(Other::Unconfirmed, &ROUTER, DNET).await;
    assert_eq!(clock_reads(), before + 1);
    for _ in 0..3 {
        path.next_goes_out_after(1, Duration::ZERO, 217).await;
    }
    assert_eq!(clock_reads(), before + 1, "answered");
    path.stop().await;
}
