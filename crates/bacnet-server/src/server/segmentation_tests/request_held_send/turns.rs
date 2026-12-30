//! Which frames get the beginning of a held turn, and which turns there are
//! (#3277).

use super::*;

const C: [u8; 1] = [0x0C];

fn network_message() -> Npdu {
    Npdu {
        message_type: Some(bacnet_npdu::NetworkMessageType::WHO_IS_ROUTER_TO_NETWORK),
        ..Npdu::default()
    }
}

/// How many strays the server answers before [`A`]'s transfer ends, which
/// falls due while `messages` network messages and one stray wait behind a
/// held send. A new stray comes during each answer, so the queue is never
/// empty.
async fn strays_before_the_end(messages: usize) -> u8 {
    // The silence is 240 s, so only the 16 s without progress run out.
    let mut lab = lab_with(Duration::from_secs(60)).await;
    let chunks = write("never finished", 2);
    lab.from(&A, &segment(1, 0, &chunks)).await;
    lab.acknowledged(0).await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    lab.hold().await;
    for _ in 0..messages {
        lab.npdu_from(&B, &network_message()).await;
    }
    lab.stray(1).await;
    tokio::time::sleep(Duration::from_secs(7)).await;
    for answered in 0..=messages as u8 + 1 {
        lab.hold_the_next().await;
        let (to, reply) = lab.next_of_any().await;
        if to.as_slice() == A {
            assert_server_abort(reply, 1, AbortReason::OTHER);
            lab.link.release_sends(1);
            lab.server.stop().await.unwrap();
            return answered;
        }
        lab.stray(answered + 2).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    panic!("the transfer never ended");
}

/// Network messages take places in the queue, and the server passes over them.
/// They leave the count too, so a peer can't keep another's due transfer open
/// with them: only the one stray that waited goes before its end.
#[tokio::test(start_paused = true)]
async fn network_messages_do_not_lengthen_a_held_turns_count() {
    for messages in [0, 5, 30] {
        let strays = strays_before_the_end(messages).await;
        assert_eq!(strays, 1, "with {messages} network messages");
    }
}

/// The dispatch loop held in the Abort for [`C`]'s transfer, sent right before
/// `frame` from `peer` is taken, 18 s in. [`A`]'s transfer, of `chunks` under
/// invoke ID 1, opened at 3 s and falls due at 19 s.
///
/// [`C`]'s is due by the beginning that goes for `frame`, and not by the one
/// that goes for the network message ahead of it, so it doesn't end sooner.
async fn held_right_before(peer: &[u8], frame: &Apdu, chunks: &[Vec<u8>]) -> Lab {
    let mut lab = lab_with(Duration::from_secs(5)).await;
    lab.from(&C, &segment(1, 0, &write("given up", 2))).await;
    assert_positive_ack(lab.next(&C).await, 1, 0);
    tokio::time::sleep(Duration::from_secs(3)).await;
    lab.from(&A, &segment(1, 0, chunks)).await;
    lab.acknowledged(0).await;
    tokio::time::sleep(Duration::from_secs(7)).await;
    lab.hold().await;
    lab.stray(41).await;
    lab.npdu_from(&B, &network_message()).await;
    tokio::time::sleep(Duration::from_secs(7)).await;
    lab.hold_the_next().await;
    lab.stray_aborted(41).await;
    lab.from(peer, frame).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    lab.hold_the_next().await;
    assert_server_abort(lab.next(&C).await, 1, AbortReason::OTHER);
    lab
}

/// [`A`]'s old transfer falls due while the link holds another's Abort, after
/// its new first segment left the queue. The new request gets a transfer of
/// its own.
#[tokio::test(start_paused = true)]
async fn a_new_request_behind_another_transfers_held_abort_opens_its_own() {
    let new = write("the new request", 2);
    let first = segment(1, 0, &new);
    let mut lab = held_right_before(&A, &first, &write("given up", 2)).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    lab.link.release_sends(1);
    lab.acknowledged(0).await;
    lab.from(&A, &segment(1, 1, &new)).await;
    lab.acknowledged(1).await;
    lab.written(&A, 1, "the new request").await;
    lab.quiet().await;
    lab.server.stop().await.unwrap();
}
