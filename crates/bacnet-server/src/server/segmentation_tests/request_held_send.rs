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
    Apdu::ConfirmedRequest(ConfirmedRequestPdu {
        segmented: true,
        more_follows: seq + 1 < chunks.len(),
        segmented_response_accepted: true,
        max_segments: None,
        max_apdu_length: 1476,
        invoke_id,
        sequence_number: Some(seq as u8),
        proposed_window_size: Some(1),
        service_choice: WRITE,
        service_request: Bytes::copy_from_slice(&chunks[seq]),
    })
}

/// A write of `text` in `count` segments.
fn write(text: &str, count: usize) -> Vec<Vec<u8>> {
    split_into(&write_property_payload(text), count)
}

impl Lab {
    /// A frame from `peer`, in the dispatch loop's queue or taken from it
    /// when this returns. The clock doesn't move.
    async fn from(&self, peer: &[u8], apdu: &Apdu) {
        let mut encoded = BytesMut::new();
        encode_apdu(&mut encoded, apdu).unwrap();
        let mut npdu = BytesMut::new();
        encode_npdu(
            &mut npdu,
            &Npdu {
                payload: encoded.freeze(),
                ..Npdu::default()
            },
        )
        .unwrap();
        let received = ReceivedNpdu {
            direct_response: None,
            npdu: npdu.freeze(),
            source_mac: MacAddr::from_slice(peer),
            link_layer_group: false,
            data_attributes: Vec::new(),
            provenance: TransportProvenance::unverified(),
            reply_tx: None,
        };
        self.input.send(received).await.unwrap();
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
    }

    /// The next APDU the server sent, which went to `peer`. The clock
    /// doesn't move.
    async fn next(&mut self, peer: &[u8]) -> Apdu {
        let sent = self.link.sent();
        let index = self.seen;
        spin_until("the server's next frame", async || sent.len() > index).await;
        self.seen += 1;
        let frame = sent.frame(index);
        assert_eq!(frame.mac.as_slice(), peer);
        frame.apdu()
    }

    /// Nothing else was sent, now or in the next minute.
    async fn quiet(&self) {
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(self.link.sent().len(), self.seen, "nothing else was sent");
    }

    /// Hold the dispatch loop in a send to [`B`]: the Abort for a segment
    /// with no transfer.
    async fn hold(&mut self) {
        let stray = write("no first segment came", 2);
        self.link.block_next_send();
        self.from(&B, &segment(40, 1, &stray)).await;
        bounded(self.link.wait_blocked()).await;
        assert_server_abort(
            self.next(&B).await,
            40,
            AbortReason::INVALID_APDU_IN_THIS_STATE,
        );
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
