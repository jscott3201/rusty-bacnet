//! Transfers that are over, but stay while the frames behind a held turn are
//! taken, against the table's limits (#3277): they end before a limit refuses
//! a segment for them. A segment timeout of 5 s, so each ends with an Abort.

use super::*;

const TIMEOUT: Duration = Duration::from_secs(5);
/// So that it is known which is the longest due, and none is silent yet.
const APART: Duration = Duration::from_millis(10);

/// Open the transfers `invoke_ids` of `peer`, each [`APART`] from the next.
async fn given_up(lab: &mut Lab, peer: u8, invoke_ids: std::ops::RangeInclusive<u8>) {
    let chunks = write("given up", 2);
    for invoke_id in invoke_ids {
        lab.from(&[peer], &segment(invoke_id, 0, &chunks)).await;
        assert_positive_ack(lab.next(&[peer]).await, invoke_id, 0);
        tokio::time::sleep(APART).await;
    }
}

/// The first of `peer`'s transfers ends with an Abort, and no other: `frame`
/// from [`A`], which waited 17 s behind a held send, is acknowledged next.
async fn only_the_first_ends(lab: &mut Lab, peer: u8, frame: &Apdu) {
    lab.hold().await;
    lab.from(&A, frame).await;
    tokio::time::sleep(Duration::from_secs(17)).await;
    lab.link.release_sends(1);
    assert_server_abort(lab.next(&[peer]).await, 1, AbortReason::OTHER);
}

/// A new request of the peer whose 16 transfers are all over.
#[tokio::test(start_paused = true)]
async fn a_peers_due_transfer_ends_before_its_share_refuses_a_request() {
    let mut lab = lab_with(TIMEOUT).await;
    given_up(&mut lab, A[0], 1..=16).await;
    let new = write("in its place", 2);
    only_the_first_ends(&mut lab, A[0], &segment(17, 0, &new)).await;
    assert_positive_ack(lab.next(&A).await, 17, 0);
    // The others end once the frame that waited is through.
    for _ in 2..=16 {
        assert!(matches!(lab.next(&A).await, Apdu::Abort(_)));
    }
    lab.from(&A, &segment(17, 1, &new)).await;
    assert_positive_ack(lab.next(&A).await, 17, 1);
    lab.written(&A, 17, "in its place").await;
    lab.server.stop().await.unwrap();
}

/// A new peer, with every place taken by transfers that are over.
#[tokio::test(start_paused = true)]
async fn a_due_transfer_ends_before_a_full_table_refuses_a_request() {
    let mut lab = lab_with(TIMEOUT).await;
    for peer in 0x20..0x28 {
        given_up(&mut lab, peer, 1..=16).await;
    }
    let new = write("a ninth peer", 2);
    only_the_first_ends(&mut lab, 0x20, &segment(1, 0, &new)).await;
    lab.acknowledged(0).await;
    lab.server.stop().await.unwrap();
}

/// The next segment of [`A`]'s request, with the whole byte budget taken by
/// transfers that are over. It came in time, so its own transfer stays,
/// although that is over by now as well.
#[tokio::test(start_paused = true)]
async fn a_due_transfer_ends_before_the_byte_budget_refuses_a_segment() {
    const BUDGET: usize = 4 * 1024 * 1024;
    const WHOLE: usize = 1476;
    let mut lab = lab_with(TIMEOUT).await;
    let chunks = write("within the budget", 2);
    lab.from(&A, &segment(1, 0, &chunks)).await;
    lab.acknowledged(0).await;
    // Twelve transfers of at most 255 segments each, at a window of 127.
    let mut left = BUDGET - chunks[0].len();
    let mut invoke_id = 0;
    while left > 0 {
        invoke_id += 1;
        let mut parts = vec![vec![0; WHOLE]; (left / WHOLE).min(255)];
        left -= parts.len() * WHOLE;
        if parts.len() < 255 {
            parts.push(vec![0; left]);
            left = 0;
        }
        let count = parts.len();
        // One more, which never comes.
        parts.push(Vec::new());
        for seq in 0..count {
            let part = segment_at(127, invoke_id, seq, &parts);
            lab.from(&[0x20], &part).await;
            if seq % 127 == 0 {
                assert!(matches!(lab.next(&[0x20]).await, Apdu::SegmentAck(_)));
            }
        }
        tokio::time::sleep(APART).await;
    }
    assert_eq!(invoke_id, 12);
    only_the_first_ends(&mut lab, 0x20, &segment(1, 1, &chunks)).await;
    lab.acknowledged(1).await;
    // The others' Aborts, and the answer among them.
    let mut answers = 0;
    for _ in 0..12 {
        let (to, reply) = lab.next_of_any().await;
        if to.as_slice() == A {
            assert!(matches!(reply, Apdu::SimpleAck(ack) if ack.invoke_id == 1));
            answers += 1;
        }
    }
    assert_eq!(answers, 1);
    assert_eq!(present_value(&lab.server).await, "within the budget");
    lab.server.stop().await.unwrap();
}
