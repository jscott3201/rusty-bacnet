//! A segment that names another service than its transfer's first (#3257):
//! the transfer ends with one Abort (INVALID_APDU_IN_THIS_STATE), neither
//! request is executed, and the invoke ID is free again.
//!
//! A transfer that ended this way was never whole, so it leaves the tracker
//! no note (#2751): what else comes of it is aborted, not acknowledged again
//! as a repeat. `request_during_answer.rs` has the case with an earlier
//! request's note still there.

use super::*;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_types::enums::Segmentation;
use request_peer_quota::assert_server_abort;
use request_reassembly::{
    expect_positive_ack, present_value, recv_apdu, send_apdu, split_into, start_reassembly_server,
    write_property_payload,
};

const INVOKE: u8 = 9;
const WRITE: ConfirmedServiceChoice = ConfirmedServiceChoice::WRITE_PROPERTY;
const READ: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;

/// Segment `seq` of a request for `service`, at a window of `window`.
async fn send(
    client: &LoopbackTransport,
    service: ConfirmedServiceChoice,
    seq: usize,
    window: u8,
    chunks: &[Vec<u8>],
) {
    let request = ConfirmedRequestPdu {
        segmented: true,
        more_follows: seq + 1 < chunks.len(),
        segmented_response_accepted: true,
        max_segments: None,
        max_apdu_length: 1476,
        invoke_id: INVOKE,
        sequence_number: Some(seq as u8),
        proposed_window_size: Some(window),
        service_choice: service,
        service_request: Bytes::copy_from_slice(&chunks[seq]),
    };
    send_apdu(client, &Apdu::ConfirmedRequest(request)).await;
}

/// Every sequence number a segment of a three-segment write can have after
/// its first two: segment zero again, a repeat, and the last, which joined
/// to the others would make the write whole.
#[tokio::test(start_paused = true)]
async fn a_segment_of_another_service_ends_the_transfer_and_nothing_is_executed() {
    let (mut server, client, mut rx) = start_reassembly_server(Segmentation::SEGMENTED_BOTH).await;
    for changed in 0..3 {
        let before = present_value(&server).await;
        let text = format!("written after segment {changed} changed service");
        let chunks = split_into(&write_property_payload(&text), 3);
        send(&client, WRITE, 0, 4, &chunks).await;
        expect_positive_ack(&mut rx, INVOKE, 0).await;
        send(&client, WRITE, 1, 4, &chunks).await;
        send(&client, READ, changed, 4, &chunks).await;
        let reply = recv_apdu(&mut rx, "the segment of another service").await;
        assert_server_abort(reply, INVOKE, AbortReason::INVALID_APDU_IN_THIS_STATE);

        // The rest of the write finds neither a transfer nor a note.
        send(&client, WRITE, 2, 4, &chunks).await;
        let reply = recv_apdu(&mut rx, "the rest of the write").await;
        assert_server_abort(reply, INVOKE, AbortReason::INVALID_APDU_IN_THIS_STATE);
        assert_eq!(server.confirmed_request_tracker.segmented_notes(), 0);
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(rx.try_recv().is_err(), "nothing else was sent");
        assert_eq!(present_value(&server).await, before, "nothing was written");

        // A new request under the same invoke ID.
        for seq in 0..chunks.len() {
            send(&client, WRITE, seq, 1, &chunks).await;
            expect_positive_ack(&mut rx, INVOKE, seq as u8).await;
        }
        let reply = recv_apdu(&mut rx, "the new request's answer").await;
        assert!(matches!(reply, Apdu::SimpleAck(ack) if ack.invoke_id == INVOKE));
        assert_eq!(present_value(&server).await, text);
    }
    server.stop().await.unwrap();
}
