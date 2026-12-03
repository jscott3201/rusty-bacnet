//! Local Number controls through actual MS/TP frames and the full-server,
//! shared-endpoint and standalone-client owners.
//! LoopbackSerial evidence only; no RS-485 timing or hardware qualification.
#[path = "support/mstp_wire.rs"]
mod mstp_wire;
#[path = "mstp_network_numbers/support.rs"]
mod support;
use bacnet_client::client::BACnetClient;
use bacnet_encoding::{
    apdu::{Apdu, decode_apdu},
    npdu::decode_npdu,
};
use bacnet_network::network_number::{ANSWER_DELAY_MAX, ANSWER_DELAY_MIN};
use bacnet_transport::{
    mstp::MstpExecutionMode, mstp::MstpThreadConfig, mstp::codec::FrameType, port::TransportPort,
    test_transport::TestTransport,
};
use bacnet_types::{
    enums::{ObjectType, PropertyIdentifier},
    primitives::ObjectIdentifier,
};
use std::time::Duration;
use support::*;

/// How the walk asks its first question once the number is known.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Clock {
    /// The test's paused time: the walk asks by broadcast too, and sees
    /// the answer come after the node's wait (#2597).
    Paused,
    /// The host's clock: every question goes to the node alone, since a
    /// broadcast one would leave an answer due at a time the walk can't
    /// place.
    Wall,
}

impl Clock {
    /// Have the owner the fixture starts next, on this thread, listen as
    /// this clock's tests need (#2826, #2839), and give the span that ends
    /// past both waits. On paused time those are the real ones of the
    /// slowest owner: the window of 12 s (the longest a node may hold its
    /// answer, 10 s, which outlasts every default APDU timeout, and a 2 s
    /// margin) and a router check of 6 s. On the wall clock they are
    /// short. Either way the holds between the questions that
    /// announcements call for are next to nothing, so the walk can teach
    /// one number after another; the holds are tested on the owners
    /// themselves.
    fn listen(self) -> Duration {
        let (window, check) = match self {
            Self::Paused => (Duration::from_secs(12), Duration::from_secs(6)),
            Self::Wall => (Duration::from_millis(500), Duration::from_millis(200)),
        };
        bacnet_network::network_number::waits_for_tests(Some(
            bacnet_network::network_number::NumberWaits {
                window,
                check,
                hold_min: Duration::from_millis(1),
                hold_max: Duration::from_millis(1),
            },
        ));
        window + check + Duration::from_millis(500)
    }
}

/// Teach the owner the number in the Network-Number-Is `npdu`, which the
/// peer broadcasts. No owner takes one as it comes: only the answers to
/// its own question count (#2826, #2839). A standalone client is told to
/// ask; a server or an endpoint asks when it hears the announcement. The
/// peer takes the question off the link, the announcement answers it, and
/// the peer keeps the link going for `span`, past the window and the
/// router check (whose query it lets pass unanswered); one the owner
/// refuses decides nothing.
async fn announce(owner: &Owner, peer: &mut Peer, npdu: &[u8], span: Duration) {
    let link = peer.link.clone();
    let question = if let Owner::Client(client) = owner {
        let (asked, question) = link
            .bounded(async { tokio::join!(client.what_is_network_number(None), peer.data()) })
            .await;
        asked.unwrap();
        question
    } else {
        peer.control(BROADCAST, npdu).await;
        peer.data().await
    };
    assert_eq!(question.destination, BROADCAST);
    assert_eq!(question.data.as_ref(), [1, 0x80, 0x12], "the question");
    peer.control(BROADCAST, npdu).await;
    peer.quiet_for(span).await;
}

async fn controls(role: Role, mode: MstpExecutionMode, clock: Clock) {
    let span = clock.listen();
    let (mut owner, mut peer) = fixture(role, mode, Gates::new(false, false, false)).await;
    let link = peer.link.clone();
    // An unknown owner and a unicast announcement cannot yield an earlier reply.
    // The first valid reply is a FIFO fence, not a timeout-based silence claim.
    peer.control(NODE, &[1, 0x80, 0x12]).await;
    peer.control(NODE, &[1, 0x80, 0x13, 0, 99, 1]).await;
    peer.control(BROADCAST, &[1, 0x80, 0x12]).await;
    announce(&owner, &mut peer, &[1, 0x80, 0x13, 0, 77, 0], span).await;
    if clock == Clock::Paused {
        // A node that is not a router holds its answer to a broadcast
        // question (Clause 6.4.19, #2597): never sooner than the shortest
        // wait, and within the longest plus the token's way round.
        let asked = tokio::time::Instant::now();
        peer.control(BROADCAST, &[1, 0x80, 0x12]).await;
        peer.number_within(77, ANSWER_DELAY_MAX + Duration::from_secs(2))
            .await;
        assert!(
            asked.elapsed() >= ANSWER_DELAY_MIN,
            "answered a broadcast question after {:?}",
            asked.elapsed()
        );
    }
    // A question to the node alone is answered at once.
    peer.control(NODE, &[1, 0x80, 0x12]).await;
    peer.number(77).await;
    for (number, flag, expected) in [(78, 0, 78), (79, 1, 79), (80, 0, 79), (81, 1, 81)] {
        announce(&owner, &mut peer, &[1, 0x80, 0x13, 0, number, flag], span).await;
        peer.control(NODE, &[1, 0x80, 0x12]).await;
        peer.number(expected).await;
    }
    // Numeric/flag rejection is existing fail-closed policy, not a new mandate.
    for (destination, bad) in [
        (NODE, vec![1, 0x80, 0x13, 0, 99, 1]),
        (BROADCAST, vec![1, 0x80, 0x13, 0, 0, 1]),
        (BROADCAST, vec![1, 0x80, 0x13, 255, 255, 1]),
        (BROADCAST, vec![1, 0x80, 0x13, 0, 99, 2]),
        (BROADCAST, vec![1, 0x80, 0x13, 0, 99]),
        (BROADCAST, vec![1, 0x88, 0, 4, 1, 9, 0x13, 0, 99, 1]),
        (BROADCAST, vec![1, 0xa0, 255, 255, 0, 255, 0x13, 0, 99, 1]),
    ] {
        peer.control(destination, &bad).await;
        peer.control(NODE, &[1, 0x80, 0x12]).await;
        peer.number(81).await;
    }
    for (i, bad) in [
        vec![1, 0x80, 0x12, 0],
        vec![1, 0x88, 0, 4, 1, 9, 0x12],
        vec![1, 0xa0, 255, 255, 0, 255, 0x12],
    ]
    .iter()
    .enumerate()
    {
        peer.control(NODE, bad).await;
        let next = 82 + i as u8;
        announce(&owner, &mut peer, &[1, 0x80, 0x13, 0, next, 1], span).await;
        peer.control(NODE, &[1, 0x80, 0x12]).await;
        // An erroneous response to the earlier query would carry the old value.
        peer.number(next.into()).await;
    }
    link.bounded(owner.stop()).await;
}

async fn blocked_producer_progress(role: Role, mode: MstpExecutionMode) {
    let gates = Gates::new(true, false, false);
    let span = Clock::Paused.listen();
    let (mut owner, mut peer) = fixture(role, mode, gates.clone()).await;
    let link = peer.link.clone();
    announce(&owner, &mut peer, &[1, 0x80, 0x13, 0, 77, 1], span).await;
    peer.control(NODE, &[1, 0x80, 0x12]).await;
    link.bounded(gates.queued.acquire()).await.unwrap().forget();
    // Drain the real queued frame; the producer stays held after enqueue, but
    // does not own the serial writer or MAC mutex, so application egress can run.
    peer.number(77).await;
    match &owner {
        Owner::Client(client) => requester_progress(client, &mut peer).await,
        Owner::Server(_) | Owner::Endpoint(_) => responder_progress(&mut peer).await,
    }
    assert_eq!(
        gates.send_dropped.available_permits(),
        0,
        "producer remains held during APDU progress"
    );
    link.bounded(owner.stop()).await;
    link.bounded(gates.send_dropped.acquire())
        .await
        .unwrap()
        .forget();
}

/// The owner answers an independent ReadProperty from the peer.
async fn responder_progress(peer: &mut Peer) {
    let link = peer.link.clone();
    // Independent ReadProperty: analog-input 1 / present-value, Invoke ID 42.
    // NPDU version1/expecting-reply, confirmed unsegmented APDU, max-APDU480.
    let request = [1, 4, 0, 3, 42, 12, 0x0c, 0, 0, 0, 1, 0x19, 85];
    peer.await_token().await;
    link.bounded(peer.frame(FrameType::BACNET_DATA_EXPECTING_REPLY, NODE, &request))
        .await
        .unwrap();
    let frame = peer.answer().await;
    assert_eq!(frame.destination, PEER);
    let npdu = decode_npdu(frame.data).unwrap();
    assert!(!npdu.is_network_message());
    match decode_apdu(npdu.payload).unwrap() {
        Apdu::ComplexAck(ack) => {
            assert_eq!(ack.invoke_id, 42);
            assert_eq!(ack.service_choice.to_raw(), 12);
            // Encoded real value42.0 appears inside the returned property value.
            assert!(
                ack.service_ack
                    .windows(5)
                    .any(|bytes| bytes == [0x44, 0x42, 0x28, 0, 0])
            );
        }
        other => panic!("expected ReadProperty ACK, got {other:?}"),
    }
}

/// A standalone client has no responder role; its own confirmed request to the
/// peer must complete through the same serial owner instead.
async fn requester_progress(client: &BACnetClient<TestTransport>, peer: &mut Peer) {
    let link = peer.link.clone();
    let object = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap();
    let request = client.read_property(&[PEER], object, PropertyIdentifier::PRESENT_VALUE, None);
    let respond = async {
        let frame = peer.data().await;
        assert_eq!(frame.frame_type, FrameType::BACNET_DATA_EXPECTING_REPLY);
        assert_eq!(frame.destination, PEER);
        let npdu = decode_npdu(frame.data).unwrap();
        assert!(!npdu.is_network_message());
        let invoke_id = match decode_apdu(npdu.payload).unwrap() {
            Apdu::ConfirmedRequest(request) => {
                assert_eq!(request.service_choice.to_raw(), 12);
                // analog-input 1 / present-value, no array index.
                assert_eq!(
                    request.service_request.as_ref(),
                    [0x0c, 0, 0, 0, 1, 0x19, 85]
                );
                request.invoke_id
            }
            other => panic!("expected ReadProperty request, got {other:?}"),
        };
        // NPDU version1/no reply expected; ReadProperty ComplexACK for the same
        // object and property, carrying REAL 42.0 between opening/closing tag 3.
        let ack = [
            1, 0, 0x30, invoke_id, 12, 0x0c, 0, 0, 0, 1, 0x19, 85, 0x3e, 0x44, 0x42, 0x28, 0, 0,
            0x3f,
        ];
        link.bounded(peer.frame(FrameType::BACNET_DATA_NOT_EXPECTING_REPLY, NODE, &ack))
            .await
            .unwrap();
    };
    let (ack, ()) = link.bounded(async { tokio::join!(request, respond) }).await;
    let ack = ack.expect("client ReadProperty completes while the Number producer is held");
    assert_eq!(ack.object_identifier, object);
    assert_eq!(ack.property_value, [0x44, 0x42, 0x28, 0, 0]);
}

async fn stopped_producer(role: Role, mode: MstpExecutionMode, bare_drop: bool) {
    let gates = Gates::new(true, true, !bare_drop);
    let span = Clock::Paused.listen();
    let (mut owner, mut peer) = fixture(role, mode, gates.clone()).await;
    let link = peer.link.clone();
    announce(&owner, &mut peer, &[1, 0x80, 0x13, 0, 77, 0], span).await;
    peer.control(NODE, &[1, 0x80, 0x12]).await;
    link.bounded(gates.queued.acquire()).await.unwrap().forget();
    // Actual queue admission happened. The optional serial gate also prevents
    // autonomous lost-token recovery from completing a number frame.
    if bare_drop {
        drop(owner);
    } else {
        {
            let stop = owner.stop();
            tokio::pin!(stop);
            link.bounded(async {
                tokio::select! {
                    _ = &mut stop => panic!("stop must wait for the transport gate"),
                    permit = gates.stop_started.acquire() => { permit.unwrap().forget(); }
                }
            })
            .await;
            // Drop this stop waiter while cleanup is known to be pending.
        }
        link.bounded(gates.send_dropped.acquire())
            .await
            .unwrap()
            .forget();
        gates.stop_release.add_permits(1);
        link.bounded(owner.stop()).await;
        drop(owner);
    }
    if bare_drop {
        link.bounded(gates.send_dropped.acquire())
            .await
            .unwrap()
            .forget();
    }
    peer.assert_released(&gates).await;
}

async fn group_delegation(mode: MstpExecutionMode) {
    let (mut transport, peer) = transport(mode, Gates::new(false, false, false)).await;
    let link = peer.link.clone();
    assert!(transport.supports_local_nonrouter_number_controls());
    let mut received = transport.start().await.unwrap();
    for (destination, group) in [(NODE, false), (BROADCAST, true)] {
        let bytes = [1, 0x80, 0x13, 0, 77, 0];
        peer.control(destination, &bytes).await;
        let packet = link.bounded(received.recv()).await.unwrap();
        assert_eq!(packet.link_layer_group, group);
        assert_eq!(packet.source_mac.as_slice(), [PEER]);
        assert_eq!(packet.npdu.as_ref(), bytes);
    }
    link.bounded(transport.stop()).await.unwrap();
}

/// One test per execution mode (#2277). The Tokio variant runs the node on
/// the test's runtime, so it runs on paused time: a starved host thread
/// cannot make an MS/TP deadline (a poll timeout, T_no_token) expire
/// between two steps of the walk, and `bounded` is only a hang backstop.
/// The dedicated variant's node runs on a thread and runtime of its own,
/// on the test's paused time (`MstpThreadConfig::with_test_time`, #2284),
/// so the same holds there. One dedicated smoke test,
/// `mstp_number_server_wire_dedicated_wall_clock`, keeps the wall clock.
///
/// Names end in `_tokio` or `_dedicated`, so a suffix filter selects a mode.
macro_rules! mode_tests {
    ($tokio:ident, $dedicated:ident, |$mode:ident| $body:expr) => {
        #[tokio::test(start_paused = true)]
        async fn $tokio() {
            let $mode = MstpExecutionMode::Tokio;
            $body
        }
        #[tokio::test(start_paused = true)]
        async fn $dedicated() {
            let $mode = MstpExecutionMode::DedicatedThread(
                MstpThreadConfig::new().with_test_time(tokio::runtime::Handle::current()),
            );
            $body
        }
    };
}
mode_tests!(
    mstp_number_transport_group_and_any_delegation_tokio,
    mstp_number_transport_group_and_any_delegation_dedicated,
    |mode| group_delegation(mode).await
);
mode_tests!(
    mstp_number_server_wire_tokio,
    mstp_number_server_wire_dedicated,
    |mode| controls(Role::Server, mode, Clock::Paused).await
);
/// The one dedicated variant on the wall clock, the node's own runtime's:
/// a smoke test of production timing, which host starvation can still fail
/// (#2277).
#[tokio::test]
async fn mstp_number_server_wire_dedicated_wall_clock() {
    controls(
        Role::Server,
        MstpExecutionMode::dedicated_thread(),
        Clock::Wall,
    )
    .await;
}
mode_tests!(
    mstp_number_endpoint_wire_tokio,
    mstp_number_endpoint_wire_dedicated,
    |mode| controls(Role::Endpoint, mode, Clock::Paused).await
);
mode_tests!(
    mstp_number_client_wire_tokio,
    mstp_number_client_wire_dedicated,
    |mode| controls(Role::Client, mode, Clock::Paused).await
);
mode_tests!(
    mstp_number_held_producer_preserves_application_progress_tokio,
    mstp_number_held_producer_preserves_application_progress_dedicated,
    |mode| {
        for role in [Role::Server, Role::Endpoint] {
            blocked_producer_progress(role, mode.clone()).await;
        }
    }
);
mode_tests!(
    mstp_number_client_held_producer_preserves_request_progress_tokio,
    mstp_number_client_held_producer_preserves_request_progress_dedicated,
    |mode| blocked_producer_progress(Role::Client, mode).await
);
mode_tests!(
    mstp_number_queued_producer_canceled_stop_and_drop_tokio,
    mstp_number_queued_producer_canceled_stop_and_drop_dedicated,
    |mode| {
        for role in [Role::Server, Role::Endpoint] {
            for bare_drop in [false, true] {
                stopped_producer(role, mode.clone(), bare_drop).await;
            }
        }
    }
);
mode_tests!(
    mstp_number_client_queued_producer_canceled_stop_and_drop_tokio,
    mstp_number_client_queued_producer_canceled_stop_and_drop_dedicated,
    |mode| {
        for bare_drop in [false, true] {
            stopped_producer(Role::Client, mode.clone(), bare_drop).await;
        }
    }
);
