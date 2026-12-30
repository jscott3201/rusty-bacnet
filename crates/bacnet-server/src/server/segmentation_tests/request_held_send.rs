//! What a held send does to the segmented requests that are open meanwhile
//! (#3277). The dispatch loop waits for the Segment-ACKs and Aborts it
//! sends, and a link may hold one for longer than a transfer may stay
//! silent.

use super::*;
use bacnet_encoding::npdu::{Npdu, encode_npdu};
use bacnet_objects::value_types::CharacterStringValueObject;
use bacnet_test_support::{bounded, spin_until};
use bacnet_transport::port::ReceivedNpdu;
use bacnet_types::enums::Segmentation;
use request_peer_quota::{assert_positive_ack, assert_server_abort};
use request_reassembly::{present_value, split_into, write_property_payload};

const A: [u8; 1] = [0x0A];
const B: [u8; 1] = [0x0B];
/// The server's segment timeout here: four of them is 4 s of silence, well
/// before the 16 s without progress.
const TSEG: Duration = Duration::from_secs(1);
const WRITE: ConfirmedServiceChoice = ConfirmedServiceChoice::WRITE_PROPERTY;

mod limits;
mod turns;

/// A server on a link the test feeds and whose sends it reads and holds.
struct Lab {
    server: BACnetServer<TestTransport>,
    input: mpsc::Sender<ReceivedNpdu>,
    link: TestTransportHandle,
    /// Frames in the send log already looked at.
    seen: usize,
}

async fn lab() -> Lab {
    lab_with(TSEG).await
}

async fn lab_with(segment_timeout: Duration) -> Lab {
    let (input, inbound) = mpsc::channel(64);
    let transport = TestTransport::builder()
        .local_mac(&[0x02])
        .inbound(inbound)
        .broadcast(SendMode::Ignore)
        .build();
    let link = transport.handle();
    let mut db = ObjectDatabase::new();
    db.add(Box::new(
        CharacterStringValueObject::new(1, "CSV-1").unwrap(),
    ))
    .unwrap();
    let config = ServerConfig {
        device: bacnet_objects::DeviceIdentity::default()
            .with_segmentation(Segmentation::SEGMENTED_BOTH)
            .with_apdu_segment_timeout_ms(segment_timeout.as_millis() as u64),
        ..ServerConfig::default()
    };
    let server = BACnetServer::start(config, db, transport).await.unwrap();
    Lab {
        server,
        input,
        link,
        seen: 0,
    }
}

/// Segment `seq` of a write under `invoke_id`, at a window of one.
fn segment(invoke_id: u8, seq: usize, chunks: &[Vec<u8>]) -> Apdu {
    segment_at(1, invoke_id, seq, chunks)
}

/// The same at a window of `window`.
fn segment_at(window: u8, invoke_id: u8, seq: usize, chunks: &[Vec<u8>]) -> Apdu {
    Apdu::ConfirmedRequest(ConfirmedRequestPdu {
        segmented: true,
        more_follows: seq + 1 < chunks.len(),
        segmented_response_accepted: true,
        max_segments: None,
        max_apdu_length: 1476,
        invoke_id,
        sequence_number: Some(seq as u8),
        proposed_window_size: Some(window),
        service_choice: WRITE,
        service_request: Bytes::copy_from_slice(&chunks[seq]),
    })
}

/// A write of `text` in `count` segments.
fn write(text: &str, count: usize) -> Vec<Vec<u8>> {
    split_into(&write_property_payload(text), count)
}

/// Let the server's tasks run until each waits, with the clock still.
async fn settle() {
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
}

impl Lab {
    /// A frame from `peer`, in the dispatch loop's queue or taken from it
    /// when this returns. The clock doesn't move.
    async fn from(&self, peer: &[u8], apdu: &Apdu) {
        let mut encoded = BytesMut::new();
        encode_apdu(&mut encoded, apdu).unwrap();
        let npdu = Npdu {
            payload: encoded.freeze(),
            ..Npdu::default()
        };
        self.npdu_from(peer, &npdu).await;
    }

    async fn npdu_from(&self, peer: &[u8], frame: &Npdu) {
        self.addressed_from(peer, frame, false).await;
    }

    /// A frame from `peer`, to the server's own address or to a `group`.
    async fn addressed_from(&self, peer: &[u8], frame: &Npdu, group: bool) {
        let mut npdu = BytesMut::new();
        encode_npdu(&mut npdu, frame).unwrap();
        let received = ReceivedNpdu {
            direct_response: None,
            npdu: npdu.freeze(),
            source_mac: MacAddr::from_slice(peer),
            link_layer_group: group,
            data_attributes: Vec::new(),
            provenance: TransportProvenance::unverified(),
            reply_tx: None,
        };
        self.input.send(received).await.unwrap();
        settle().await;
    }

    /// The next APDU the server sent, which went to `peer`. The clock
    /// doesn't move.
    async fn next(&mut self, peer: &[u8]) -> Apdu {
        let (mac, apdu) = self.next_of_any().await;
        assert_eq!(mac.as_slice(), peer);
        apdu
    }

    /// The next APDU the server sent, and where it went.
    async fn next_of_any(&mut self) -> (MacAddr, Apdu) {
        let sent = self.link.sent();
        let index = self.seen;
        spin_until("the server's next frame", async || sent.len() > index).await;
        self.seen += 1;
        let frame = sent.frame(index);
        (frame.mac.clone(), frame.apdu())
    }

    /// The next Segment-ACK to [`A`] is positive, for segment `seq`.
    async fn acknowledged(&mut self, seq: u8) {
        self.segment_acknowledged(seq, false).await;
    }

    /// The next Segment-ACK to [`A`] is negative: segment `seq` was the last.
    async fn asked_again(&mut self, seq: u8) {
        self.segment_acknowledged(seq, true).await;
    }

    async fn segment_acknowledged(&mut self, seq: u8, negative: bool) {
        let reply = self.next(&A).await;
        let Apdu::SegmentAck(ack) = &reply else {
            panic!("expected a Segment-ACK, got {reply:?}");
        };
        assert_eq!((ack.sequence_number, ack.negative_ack), (seq, negative));
    }

    /// Nothing else was sent, now or in the next minute.
    async fn quiet(&self) {
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(self.link.sent().len(), self.seen, "nothing else was sent");
    }

    /// Hold the dispatch loop in a send to [`B`]: the Abort for a segment
    /// with no transfer.
    async fn hold(&mut self) {
        self.link.block_next_send();
        self.stray(40).await;
        bounded(self.link.wait_blocked()).await;
        self.stray_aborted(40).await;
    }

    /// Let the held send go, and hold the next one.
    async fn hold_the_next(&mut self) {
        self.link.block_next_send();
        self.link.release_sends(1);
        bounded(self.link.wait_blocked()).await;
    }

    /// A segment from [`B`] with no transfer, which draws an Abort.
    async fn stray(&self, invoke_id: u8) {
        let chunks = write("no first segment came", 2);
        self.from(&B, &segment(invoke_id, 1, &chunks)).await;
    }

    async fn stray_aborted(&mut self, invoke_id: u8) {
        let reason = AbortReason::INVALID_APDU_IN_THIS_STATE;
        assert_server_abort(self.next(&B).await, invoke_id, reason);
    }

    /// Nothing was sent that the test hasn't looked at.
    fn nothing_new(&self) {
        assert_eq!(self.link.sent().len(), self.seen);
    }

    async fn written(&mut self, peer: &[u8], invoke_id: u8, text: &str) {
        let reply = self.next(peer).await;
        assert!(
            matches!(&reply, Apdu::SimpleAck(ack) if ack.invoke_id == invoke_id),
            "expected the write's answer, got {reply:?}"
        );
        assert_eq!(present_value(&self.server).await, text);
    }
}

/// The order of #3277: A's last segment comes in time and waits behind a
/// reply to B that the link holds past A's four segment timeouts. A's
/// request is executed once and answered.
#[tokio::test(start_paused = true)]
async fn a_segment_that_came_in_time_counts_however_long_a_send_was_held() {
    let mut lab = lab().await;
    let chunks = write("came in time", 2);
    lab.from(&A, &segment(1, 0, &chunks)).await;
    assert_positive_ack(lab.next(&A).await, 1, 0);
    lab.hold().await;
    tokio::time::sleep(TSEG).await;
    lab.from(&A, &segment(1, 1, &chunks)).await;
    tokio::time::sleep(5 * TSEG).await;
    lab.link.release_sends(1);

    assert_positive_ack(lab.next(&A).await, 1, 1);
    lab.written(&A, 1, "came in time").await;
    lab.quiet().await;
    lab.server.stop().await.unwrap();
}

/// The link holds the Segment-ACK of A's first segment for longer than four
/// segment timeouts, and A's next segment comes 10 ms after it left.
#[tokio::test(start_paused = true)]
async fn a_transfers_clocks_start_once_its_acknowledgement_is_sent() {
    let mut lab = lab().await;
    let chunks = write("after a held acknowledgement", 2);
    lab.link.block_next_send();
    lab.from(&A, &segment(1, 0, &chunks)).await;
    bounded(lab.link.wait_blocked()).await;
    assert_positive_ack(lab.next(&A).await, 1, 0);
    tokio::time::sleep(4 * TSEG + Duration::from_millis(100)).await;
    lab.link.release_sends(1);
    tokio::time::sleep(Duration::from_millis(10)).await;
    lab.from(&A, &segment(1, 1, &chunks)).await;

    assert_positive_ack(lab.next(&A).await, 1, 1);
    lab.written(&A, 1, "after a held acknowledgement").await;
    lab.quiet().await;
    lab.server.stop().await.unwrap();
}

/// A gives up without an Abort and starts another request under the same
/// invoke ID while the loop is held for longer than 16 s. The new request
/// hears nothing of the old one.
#[tokio::test(start_paused = true)]
async fn a_new_request_under_the_same_invoke_id_draws_no_abort_for_the_old_one() {
    let mut lab = lab_with(Duration::from_secs(5)).await;
    let old = write("the old request, given up", 3);
    let new = write("the new request", 2);
    lab.from(&A, &segment(1, 0, &old)).await;
    assert_positive_ack(lab.next(&A).await, 1, 0);
    lab.hold().await;
    tokio::time::sleep(Duration::from_secs(17)).await;
    lab.from(&A, &segment(1, 0, &new)).await;
    lab.link.release_sends(1);

    assert_positive_ack(lab.next(&A).await, 1, 0);
    lab.from(&A, &segment(1, 1, &new)).await;
    assert_positive_ack(lab.next(&A).await, 1, 1);
    lab.written(&A, 1, "the new request").await;
    lab.quiet().await;
    lab.server.stop().await.unwrap();
}

/// The same with a silent end (four segment timeouts of 1 s): the new first
/// segment opens a transfer of its own, and no octet of the old request gets
/// into the new one.
#[tokio::test(start_paused = true)]
async fn a_new_request_is_not_joined_to_the_silent_one_before_it() {
    let mut lab = lab().await;
    let old = write("the old request, given up", 3);
    let new = write("the new request", 2);
    lab.from(&A, &segment(1, 0, &old)).await;
    assert_positive_ack(lab.next(&A).await, 1, 0);
    lab.hold().await;
    tokio::time::sleep(5 * TSEG).await;
    lab.from(&A, &segment(1, 0, &new)).await;
    lab.link.release_sends(1);

    assert_positive_ack(lab.next(&A).await, 1, 0);
    lab.from(&A, &segment(1, 1, &new)).await;
    assert_positive_ack(lab.next(&A).await, 1, 1);
    lab.written(&A, 1, "the new request").await;
    lab.quiet().await;
    lab.server.stop().await.unwrap();
}

/// With no send held, a segment past four segment timeouts finds its
/// transfer ended, also when it is there as the deadline wakes the loop.
#[tokio::test(start_paused = true)]
async fn a_segment_that_came_too_late_with_no_send_held_finds_its_transfer_ended() {
    let mut lab = lab().await;
    let chunks = write("too late", 2);
    for late in [Duration::from_nanos(1), TSEG] {
        lab.from(&A, &segment(1, 0, &chunks)).await;
        assert_positive_ack(lab.next(&A).await, 1, 0);
        // In one step, so that both are ready when the loop next runs.
        tokio::time::advance(4 * TSEG + late).await;
        lab.from(&A, &segment(1, 1, &chunks)).await;
        assert_server_abort(
            lab.next(&A).await,
            1,
            AbortReason::INVALID_APDU_IN_THIS_STATE,
        );
    }
    lab.quiet().await;
    assert_ne!(present_value(&lab.server).await, "too late");
    lab.server.stop().await.unwrap();
}

/// What the rule allows: a segment that came too late, but while the loop was
/// held, is taken all the same. The loop doesn't know when it came.
#[tokio::test(start_paused = true)]
async fn a_segment_that_came_too_late_during_a_hold_is_taken() {
    let mut lab = lab().await;
    let chunks = write("late behind a hold", 2);
    lab.from(&A, &segment(1, 0, &chunks)).await;
    assert_positive_ack(lab.next(&A).await, 1, 0);
    lab.hold().await;
    tokio::time::sleep(6 * TSEG).await;
    lab.from(&A, &segment(1, 1, &chunks)).await;
    lab.link.release_sends(1);
    assert_positive_ack(lab.next(&A).await, 1, 1);
    lab.written(&A, 1, "late behind a hold").await;
    lab.server.stop().await.unwrap();
}

/// A's transfer falls due while the loop is held, and B keeps the queue from
/// running empty. The three frames that waited behind that turn are taken
/// first, whatever they are, and A's transfer ends right after the third:
/// before the frames that came later.
#[tokio::test(start_paused = true)]
async fn a_busy_peer_does_not_keep_another_peers_due_transfer_open() {
    let mut lab = lab_with(Duration::from_secs(5)).await;
    let chunks = write("never finished", 2);
    lab.from(&A, &segment(1, 0, &chunks)).await;
    assert_positive_ack(lab.next(&A).await, 1, 0);
    tokio::time::sleep(Duration::from_secs(10)).await;
    lab.hold().await;
    for invoke_id in 41..=43 {
        lab.stray(invoke_id).await;
    }
    // Due at 16 s without progress; the hold ends at 17 s.
    tokio::time::sleep(Duration::from_secs(7)).await;
    lab.hold_the_next().await;
    lab.stray_aborted(41).await;
    for invoke_id in 44..=46 {
        lab.stray(invoke_id).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    lab.link.release_sends(1);

    lab.stray_aborted(42).await;
    lab.stray_aborted(43).await;
    assert_server_abort(lab.next(&A).await, 1, AbortReason::OTHER);
    for invoke_id in 44..=46 {
        lab.stray_aborted(invoke_id).await;
    }
    lab.quiet().await;
    lab.server.stop().await.unwrap();
}

/// A second turn is held while frames of the first are still counted: A's
/// segment, which came in time in the first, keeps the first beginning. C's
/// came too late, in the second, and finds its transfer ended.
#[tokio::test(start_paused = true)]
async fn frames_of_a_held_turn_keep_its_beginning_through_a_second_one() {
    const C: [u8; 1] = [0x0C];
    let mut lab = lab().await;
    let chunks = write("in time in the first", 2);
    for peer in [&A, &C] {
        lab.from(peer, &segment(1, 0, &chunks)).await;
        assert_positive_ack(lab.next(peer).await, 1, 0);
    }
    lab.hold().await;
    lab.stray(41).await;
    tokio::time::sleep(TSEG).await;
    lab.from(&A, &segment(1, 1, &chunks)).await;
    // Past both deadlines, a second turn is held: the first counted frame's.
    tokio::time::sleep(5 * TSEG).await;
    lab.hold_the_next().await;
    lab.stray_aborted(41).await;
    lab.from(&C, &segment(1, 1, &chunks)).await;
    tokio::time::sleep(TSEG).await;
    lab.link.release_sends(1);

    assert_positive_ack(lab.next(&A).await, 1, 1);
    // A's answer comes from a task of its own, so it may be the later one.
    let answers = [lab.next_of_any().await, lab.next_of_any().await];
    let to = |peer: &[u8]| {
        let mut to = answers.iter().filter(|(mac, _)| mac.as_slice() == peer);
        to.next().expect("an answer to each").1.clone()
    };
    assert!(matches!(to(&A), Apdu::SimpleAck(ack) if ack.invoke_id == 1));
    assert_server_abort(to(&C), 1, AbortReason::INVALID_APDU_IN_THIS_STATE);
    lab.quiet().await;
    lab.server.stop().await.unwrap();
}

/// Only a network message waited behind the held turn. It is counted, and it
/// is no frame the loop gets, so the loop goes back to its timer at once: A's
/// transfer ends when it is due, with nothing else coming in.
#[tokio::test(start_paused = true)]
async fn a_counted_network_message_does_not_keep_the_timer_off() {
    let mut lab = lab_with(Duration::from_secs(5)).await;
    let chunks = write("never finished", 2);
    let start = tokio::time::Instant::now();
    lab.from(&A, &segment(1, 0, &chunks)).await;
    assert_positive_ack(lab.next(&A).await, 1, 0);
    lab.hold().await;
    let who_is_router = Npdu {
        message_type: Some(bacnet_npdu::NetworkMessageType::WHO_IS_ROUTER_TO_NETWORK),
        ..Npdu::default()
    };
    lab.npdu_from(&B, &who_is_router).await;
    tokio::time::sleep(TSEG).await;
    lab.link.release_sends(1);

    tokio::time::sleep_until(start + Duration::from_millis(15_999)).await;
    lab.nothing_new();
    tokio::time::sleep(Duration::from_millis(2)).await;
    assert_server_abort(lab.next(&A).await, 1, AbortReason::OTHER);
    lab.quiet().await;
    lab.server.stop().await.unwrap();
}

/// After a held Segment-ACK the transfer has its four segment timeouts of
/// silence in full, and no more.
#[tokio::test(start_paused = true)]
async fn a_held_acknowledgement_leaves_the_whole_silence_after_it() {
    for (silence, whole) in [
        (4 * TSEG, true),
        (4 * TSEG + Duration::from_millis(2), false),
    ] {
        let mut lab = lab().await;
        let chunks = write("the whole silence", 2);
        lab.link.block_next_send();
        lab.from(&A, &segment(1, 0, &chunks)).await;
        bounded(lab.link.wait_blocked()).await;
        assert_positive_ack(lab.next(&A).await, 1, 0);
        tokio::time::sleep(3 * TSEG).await;
        lab.link.release_sends(1);
        settle().await;
        tokio::time::advance(silence).await;
        lab.from(&A, &segment(1, 1, &chunks)).await;
        if whole {
            assert_positive_ack(lab.next(&A).await, 1, 1);
            lab.written(&A, 1, "the whole silence").await;
        } else {
            let reason = AbortReason::INVALID_APDU_IN_THIS_STATE;
            assert_server_abort(lab.next(&A).await, 1, reason);
        }
        lab.server.stop().await.unwrap();
    }
}

/// A peer that only repeats itself keeps its transfer for the 16 s without
/// progress plus the time its own Segment-ACKs were held, to the millisecond.
#[tokio::test(start_paused = true)]
async fn a_peer_that_repeats_itself_is_ended_after_sixteen_seconds_and_the_holds() {
    for holds in [[0, 0], [3, 4]] {
        let mut lab = lab_with(Duration::from_secs(5)).await;
        let chunks = write("only ever its first segment", 2);
        let start = tokio::time::Instant::now();
        lab.from(&A, &segment(1, 0, &chunks)).await;
        assert_positive_ack(lab.next(&A).await, 1, 0);
        for held in holds {
            tokio::time::sleep(Duration::from_secs(5)).await;
            lab.link.block_next_send();
            lab.from(&A, &segment(1, 0, &chunks)).await;
            bounded(lab.link.wait_blocked()).await;
            lab.asked_again(0).await;
            tokio::time::sleep(Duration::from_secs(held)).await;
            lab.link.release_sends(1);
        }
        let limit = start + Duration::from_secs(16 + holds[0] + holds[1]);
        tokio::time::sleep_until(limit - Duration::from_secs(1)).await;
        lab.from(&A, &segment(1, 0, &chunks)).await;
        lab.asked_again(0).await;
        tokio::time::sleep_until(limit - Duration::from_millis(1)).await;
        lab.nothing_new();
        tokio::time::sleep(Duration::from_millis(2)).await;
        assert_server_abort(lab.next(&A).await, 1, AbortReason::OTHER);
        lab.quiet().await;
        lab.server.stop().await.unwrap();
    }
}

/// A's first segment again, while its transfer is live: it draws what it
/// always drew, and the segments saved since stay.
#[tokio::test(start_paused = true)]
async fn a_first_segment_repeated_in_a_live_transfer_keeps_what_is_saved() {
    let mut lab = lab().await;
    let chunks = write("saved segments stay", 5);
    let send = |seq| segment_at(3, 1, seq, &chunks);
    // Held for longer than the silence, and the repeat waits behind it.
    lab.link.block_next_send();
    lab.from(&A, &send(0)).await;
    bounded(lab.link.wait_blocked()).await;
    lab.acknowledged(0).await;
    lab.from(&A, &send(0)).await;
    tokio::time::sleep(5 * TSEG).await;
    lab.link.release_sends(1);
    lab.asked_again(0).await;
    lab.from(&A, &send(1)).await;
    lab.from(&A, &send(2)).await;
    // A duplicate within the window: nothing.
    lab.from(&A, &send(0)).await;
    lab.nothing_new();
    lab.from(&A, &send(3)).await;
    lab.acknowledged(3).await;
    // Outside the next window: asked again from the last one saved.
    lab.from(&A, &send(0)).await;
    lab.asked_again(3).await;
    lab.from(&A, &send(4)).await;
    lab.acknowledged(4).await;
    lab.written(&A, 1, "saved segments stay").await;
    lab.quiet().await;
    lab.server.stop().await.unwrap();
}

/// With no segmented request open the loop reads no clock and notes nothing:
/// not for a request, not for a send that is held. With one open it does.
#[tokio::test(start_paused = true)]
async fn no_clock_is_read_with_no_segmented_request_open() {
    let reads = || crate::server::held_turns::CLOCK_READS.with(std::cell::Cell::get);
    let mut lab = lab().await;
    let read = Apdu::ConfirmedRequest(ConfirmedRequestPdu {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: false,
        max_segments: None,
        max_apdu_length: 480,
        invoke_id: 7,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: ConfirmedServiceChoice::READ_PROPERTY,
        // Device,4194303 Object_Name
        service_request: Bytes::from_static(&[0x0C, 0x02, 0x3F, 0xFF, 0xFF, 0x19, 0x4D]),
    });
    let before = reads();
    for _ in 0..3 {
        lab.from(&B, &read).await;
        lab.next(&B).await;
    }
    tokio::time::sleep(TSEG).await;
    assert_eq!(reads(), before, "requests alone read no clock");

    let chunks = write("opens a transfer", 2);
    lab.from(&A, &segment(1, 0, &chunks)).await;
    assert_positive_ack(lab.next(&A).await, 1, 0);
    let open = reads();
    assert!(open > before, "a transfer's clocks are read");
    lab.from(&B, &read).await;
    lab.next(&B).await;
    assert!(reads() > open, "a turn is noted while a transfer is open");

    lab.from(&A, &segment(1, 1, &chunks)).await;
    assert_positive_ack(lab.next(&A).await, 1, 1);
    lab.written(&A, 1, "opens a transfer").await;
    let after = reads();
    lab.from(&B, &read).await;
    lab.next(&B).await;
    tokio::time::sleep(TSEG).await;
    assert_eq!(reads(), after, "and none again once it is whole");
    lab.server.stop().await.unwrap();
}

/// A's request is whole while three frames of a held turn are still counted,
/// and no transfer is open for those. The count goes with it: C's transfer,
/// opened later, ends before the first frame that came after it was due.
#[tokio::test(start_paused = true)]
async fn a_count_left_over_from_an_earlier_transfer_is_dropped() {
    const C: [u8; 1] = [0x0C];
    let mut lab = lab_with(Duration::from_secs(5)).await;
    let chunks = write("whole before the count was", 2);
    lab.from(&A, &segment(1, 0, &chunks)).await;
    assert_positive_ack(lab.next(&A).await, 1, 0);
    lab.hold().await;
    lab.from(&A, &segment(1, 1, &chunks)).await;
    // Responses to nothing the server sent: they draw nothing.
    let unasked = Apdu::SimpleAck(bacnet_encoding::apdu::SimpleAck {
        invoke_id: 200,
        service_choice: WRITE,
    });
    for _ in 0..3 {
        lab.from(&B, &unasked).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    lab.link.release_sends(1);
    assert_positive_ack(lab.next(&A).await, 1, 1);
    lab.written(&A, 1, "whole before the count was").await;

    lab.link.block_next_send();
    lab.from(&C, &segment(1, 0, &chunks)).await;
    bounded(lab.link.wait_blocked()).await;
    assert_positive_ack(lab.next(&C).await, 1, 0);
    lab.stray(41).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    // Each turn is held for longer than C's 16 s.
    for held in [41, 42] {
        lab.hold_the_next().await;
        lab.stray_aborted(held).await;
        lab.stray(held + 1).await;
        tokio::time::sleep(Duration::from_secs(17)).await;
    }
    lab.link.release_sends(1);
    assert_server_abort(lab.next(&C).await, 1, AbortReason::OTHER);
    lab.stray_aborted(43).await;
    lab.quiet().await;
    lab.server.stop().await.unwrap();
}

/// A sends its first window without waiting, and sends it all again in time,
/// behind a reply to B that is held past A's silence. The loop can't tell that
/// from a new request, so it opens a new transfer: the repeated segments fill
/// it, and the request is whole.
#[tokio::test(start_paused = true)]
async fn a_first_window_repeated_during_a_hold_starts_its_transfer_again() {
    let mut lab = lab().await;
    let chunks = write("the window again", 4);
    let send = |seq| segment_at(3, 1, seq, &chunks);
    for seq in 0..3 {
        lab.from(&A, &send(seq)).await;
    }
    lab.acknowledged(0).await;
    lab.hold().await;
    tokio::time::sleep(TSEG).await;
    for seq in 0..3 {
        lab.from(&A, &send(seq)).await;
    }
    tokio::time::sleep(5 * TSEG).await;
    lab.link.release_sends(1);
    lab.acknowledged(0).await;
    lab.from(&A, &send(3)).await;
    lab.acknowledged(3).await;
    lab.written(&A, 1, "the window again").await;
    lab.quiet().await;
    lab.server.stop().await.unwrap();
}

/// A first segment waits behind a held turn, and its transfer isn't due by the
/// time it is taken: it is the repeat it always was, and what is saved stays.
#[tokio::test(start_paused = true)]
async fn a_counted_first_segment_of_a_live_transfer_is_a_repeat() {
    let mut lab = lab().await;
    let chunks = write("saved through the count", 4);
    let send = |seq| segment_at(3, 1, seq, &chunks);
    lab.from(&A, &send(0)).await;
    lab.acknowledged(0).await;
    lab.from(&A, &send(1)).await;
    lab.from(&A, &send(2)).await;
    lab.hold().await;
    tokio::time::sleep(TSEG).await;
    lab.from(&A, &send(0)).await;
    tokio::time::sleep(2 * TSEG).await;
    lab.link.release_sends(1);
    settle().await;
    lab.nothing_new();
    lab.from(&A, &send(3)).await;
    lab.acknowledged(3).await;
    lab.written(&A, 1, "saved through the count").await;
    lab.quiet().await;
    lab.server.stop().await.unwrap();
}

/// The link closes during a held turn: the counted frame is still taken, then
/// the open transfer goes without an Abort.
#[tokio::test(start_paused = true)]
async fn a_closed_link_ends_the_open_transfer_after_the_counted_frames() {
    // A transfer left open would draw an Abort after 16 s, before it is silent.
    let mut lab = lab_with(Duration::from_secs(5)).await;
    let chunks = write("never finished", 3);
    lab.from(&A, &segment(1, 0, &chunks)).await;
    lab.acknowledged(0).await;
    lab.hold().await;
    tokio::time::sleep(TSEG).await;
    lab.from(&A, &segment(1, 1, &chunks)).await;
    lab.input = mpsc::channel(1).0;
    lab.link.release_sends(1);
    lab.acknowledged(1).await;
    tokio::time::advance(Duration::from_secs(17)).await;
    settle().await;
    lab.nothing_new();
    lab.server.stop().await.unwrap();
}
