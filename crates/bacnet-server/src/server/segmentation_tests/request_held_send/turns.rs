//! Which frames get the beginning of a held turn, and which turns there are
//! (#3277).

use super::*;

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
    let message = Npdu {
        message_type: Some(bacnet_npdu::NetworkMessageType::WHO_IS_ROUTER_TO_NETWORK),
        ..Npdu::default()
    };
    for _ in 0..messages {
        lab.npdu_from(&B, &message).await;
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
