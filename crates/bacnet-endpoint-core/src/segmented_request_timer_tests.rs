//! The two clocks' exact boundaries, which one wins, and the next deadline
//! (#2742). Moved from the full server's own receiver
//! (`request_progress_expiry.rs`), whose tests these were.

use super::*;

/// Open a transfer with segment zero of a window of three at `at`.
fn open(table: &mut SegmentedRequests, peer: &Peer, at: Instant) {
    acked(
        peer.send(table, &segment(0, 0, 3, true, b"first"), at),
        false,
        0,
        3,
    );
}

/// A gap at `at`: the requester is heard from, and nothing is saved.
fn gap(table: &mut SegmentedRequests, peer: &Peer, at: Instant) {
    acked(
        peer.send(table, &segment(0, 5, 3, true, b"gap"), at),
        true,
        0,
        3,
    );
}

#[test]
fn progress_ends_a_transfer_at_sixteen_seconds_and_not_before() {
    let start = Instant::now();
    let nanosecond = Duration::from_nanos(1);
    for (elapsed, survives) in [
        (PROGRESS_TIMEOUT - nanosecond, true),
        (PROGRESS_TIMEOUT, false),
        (PROGRESS_TIMEOUT + nanosecond, false),
    ] {
        let now = start + elapsed;
        let mut table = SegmentedRequests::new(TSEG);
        let peer = Peer::new(1);
        open(&mut table, &peer, start);
        // Heard from even at the boundary, so only progress can be due.
        gap(&mut table, &peer, now);
        let expired = table.expire(now);
        assert_eq!(table.len() == 1, survives, "elapsed {elapsed:?}");
        assert_eq!(expired.len(), usize::from(!survives), "elapsed {elapsed:?}");
    }
}

#[test]
fn silence_ends_a_transfer_only_once_past_four_segment_timeouts() {
    let start = Instant::now();
    let nanosecond = Duration::from_nanos(1);
    for (idle, survives) in [
        (TSEG * 4 - nanosecond, true),
        (TSEG * 4, true),
        (TSEG * 4 + nanosecond, false),
    ] {
        let mut table = SegmentedRequests::new(TSEG);
        open(&mut table, &Peer::new(1), start);
        assert!(
            table.expire(start + idle).is_empty(),
            "silence sends nothing"
        );
        assert_eq!(table.len() == 1, survives, "idle {idle:?}");
    }
}

#[test]
fn expiry_ends_only_what_is_due_and_gives_back_its_bytes() {
    let start = Instant::now();
    let now = start + PROGRESS_TIMEOUT;
    let mut table = SegmentedRequests::new(TSEG);
    let (stalled, fresh, idle) = (Peer::new(1), Peer::new(2), Peer::new(3));
    // Two segments saved at the start, heard from since, never progressing.
    open(&mut table, &stalled, start);
    assert!(matches!(
        stalled.send(&mut table, &segment(0, 1, 3, true, &[2; 8]), start),
        Receipt::Saved
    ));
    acked(
        stalled.send(&mut table, &segment(0, 5, 3, true, b"gap"), now),
        true,
        1,
        3,
    );
    // Saved a second short of the progress limit, and heard from since.
    open(&mut table, &fresh, now - Duration::from_secs(15));
    gap(&mut table, &fresh, now);
    // Progress is fresh, but silent a nanosecond past four segment timeouts.
    open(&mut table, &idle, now - TSEG * 4 - Duration::from_nanos(1));
    assert_eq!(table.saved_bytes(), 5 + 8 + 5 + 5);

    let expired = table.expire(now);
    assert_eq!(expired.len(), 1, "only the stalled one draws an Abort");
    assert_eq!(&expired[0].source_mac[..], &[1]);
    assert_eq!((table.len(), table.saved_bytes()), (1, 5));
    assert!(
        table.expire(now).is_empty(),
        "ending them again is harmless"
    );
    assert_eq!((table.len(), table.saved_bytes()), (1, 5));
    completed(
        fresh.send(&mut table, &segment(0, 1, 3, false, b""), now),
        1,
        b"first",
    );
}

#[test]
fn silence_wins_when_both_are_due_and_the_next_deadline_is_the_earliest() {
    let start = Instant::now();
    // Four segment timeouts of 4 s: both clocks run out at 16 s. At exactly
    // 16 s silence isn't past due yet, so progress ends it with an Abort;
    // a nanosecond later both are, and silence ends it without one.
    let four_seconds = Duration::from_secs(4);
    for (elapsed, aborts) in [
        (PROGRESS_TIMEOUT, 1),
        (PROGRESS_TIMEOUT + Duration::from_nanos(1), 0),
    ] {
        let mut table = SegmentedRequests::new(four_seconds);
        open(&mut table, &Peer::new(1), start);
        assert_eq!(table.next_deadline(), Some(start + PROGRESS_TIMEOUT));
        assert_eq!(table.expire(start + elapsed).len(), aborts);
        assert!(table.is_empty());
        assert_eq!(table.next_deadline(), None);
    }
    let mut table = SegmentedRequests::new(TSEG);
    open(&mut table, &Peer::new(1), start);
    assert_eq!(
        table.next_deadline(),
        Some(start + TSEG * 4 + Duration::from_nanos(1))
    );
}

/// The caller sleeps until the next deadline and then expires what is due.
/// Each time that ends a transfer and leaves a later deadline or none, so no
/// deadline wakes the caller twice (#3257).
#[test]
fn expiring_at_the_next_deadline_always_moves_it_on() {
    let start = Instant::now();
    // Silence ends a transfer past 12 s, no progress at 16 s.
    let mut table = SegmentedRequests::new(Duration::from_secs(3));
    for mac in 0..24 {
        // Two peers open at each instant.
        let opened = start + Duration::from_millis(700) * u32::from(mac / 2);
        let peer = Peer::new(mac);
        open(&mut table, &peer, opened);
        // Every third is heard from later, so progress ends it.
        if mac % 3 == 0 {
            gap(&mut table, &peer, opened + Duration::from_secs(10));
        }
    }
    let (mut turns, mut aborts) = (0, 0);
    while let Some(at) = table.next_deadline() {
        let before = table.len();
        aborts += table.expire(at).len();
        assert!(table.len() < before, "nothing ended at its own deadline");
        assert!(table.next_deadline().is_none_or(|next| next > at));
        turns += 1;
    }
    // Sixteen silent ones at twelve instants, eight stalled ones at eight.
    assert_eq!((turns, aborts), (20, 8));
    assert_eq!((table.len(), table.saved_bytes()), (0, 0));
}

/// Tell the table that the Segment-ACK just drawn for `peer` took `held`.
fn resume(table: &mut SegmentedRequests, peer: &Peer, held: Duration) {
    table.resume(&peer.mac, None, 0, peer.route.provenance(), held);
}

/// The clocks stand still while the link holds the transfer's own
/// acknowledgement: the whole silence follows it (#3277).
#[test]
fn a_held_acknowledgement_leaves_the_whole_silence_after_it() {
    let start = Instant::now();
    let held = TSEG * 4 + Duration::from_millis(100);
    let mut table = SegmentedRequests::new(TSEG);
    let (peer, other) = (Peer::new(1), Peer::new(2));
    open(&mut table, &peer, start);
    open(&mut table, &other, start);
    resume(&mut table, &peer, held);
    let left = start + held;
    assert!(table.expire(left + TSEG * 4).is_empty());
    assert_eq!(table.len(), 1, "only the other one had its silence run out");
    assert_eq!(
        table.next_deadline(),
        Some(left + TSEG * 4 + Duration::from_nanos(1))
    );
    // A transfer that isn't open has no clocks.
    resume(&mut table, &other, held);
    assert_eq!(table.len(), 1);
}

/// A requester that only repeats itself has the progress limit and the time
/// its acknowledgements were held, and no more (#3277).
#[test]
fn a_repeat_with_a_held_acknowledgement_moves_the_progress_limit_by_the_hold() {
    let start = Instant::now();
    let mut table = SegmentedRequests::new(Duration::from_secs(5));
    let peer = Peer::new(1);
    open(&mut table, &peer, start);
    let holds = [
        Duration::from_secs(3),
        Duration::ZERO,
        Duration::from_secs(4),
    ];
    let mut now = start;
    for held in holds {
        now += Duration::from_secs(4);
        gap(&mut table, &peer, now);
        resume(&mut table, &peer, held);
        now += held;
    }
    let limit = start + PROGRESS_TIMEOUT + holds.iter().sum::<Duration>();
    assert_eq!(table.next_deadline(), Some(limit));
    assert!(table.expire(limit - Duration::from_nanos(1)).is_empty());
    assert_eq!(table.expire(limit).len(), 1);
    assert!(table.is_empty());
}

/// A first segment ends its own transfer without an Abort once that is due by
/// either clock, and not a moment before. Its saved bytes come back, and the
/// other transfers stay (#3277).
#[test]
fn a_first_segment_ends_only_its_own_due_transfer() {
    let start = Instant::now();
    let nanosecond = Duration::from_nanos(1);
    for (segment_timeout, elapsed, due) in [
        (TSEG, TSEG * 4, false),
        (TSEG, TSEG * 4 + nanosecond, true),
        (TSEG * 5, PROGRESS_TIMEOUT - nanosecond, false),
        (TSEG * 5, PROGRESS_TIMEOUT, true),
    ] {
        let at = start + elapsed;
        let mut table = SegmentedRequests::new(segment_timeout);
        let (peer, other) = (Peer::new(1), Peer::new(2));
        open(&mut table, &peer, start);
        open(&mut table, &other, start);
        acked(
            peer.send(&mut table, &segment(9, 0, 3, true, b"another"), start),
            false,
            0,
            3,
        );
        table.forget_due(&peer.mac, None, 0, peer.route.provenance(), at);
        assert_eq!(table.len(), if due { 2 } else { 3 }, "{elapsed:?}");
        assert_eq!(table.saved_bytes(), if due { 5 + 7 } else { 5 + 5 + 7 });
        if due {
            open(&mut table, &peer, at);
        } else {
            // A repeat: nothing came since, so it draws a negative one.
            acked(
                peer.send(&mut table, &segment(0, 0, 3, true, b"first"), at),
                true,
                0,
                3,
            );
        }
    }
}
