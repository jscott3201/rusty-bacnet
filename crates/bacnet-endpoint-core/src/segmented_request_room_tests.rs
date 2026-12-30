//! What ends to make room for a segment at a limit (#3277): transfers that
//! are due, no more of them than the segment needs gone.

use super::*;

const SECOND: Duration = Duration::from_secs(1);
/// Silence takes 40 s, so only the 16 s without progress run out here.
const LONG_TSEG: Duration = Duration::from_secs(10);

fn table(limits: impl FnOnce(&mut Limits)) -> SegmentedRequests {
    let mut fixed = Limits::FIXED;
    limits(&mut fixed);
    SegmentedRequests::with_limits(LONG_TSEG, fixed)
}

/// Open `peer`'s transfer `invoke_id` with `data` at `at`.
fn open(table: &mut SegmentedRequests, peer: &Peer, invoke_id: u8, data: &[u8], at: Instant) {
    let first = segment(invoke_id, 0, 1, true, data);
    acked(peer.send(table, &first, at), false, 0, 1);
}

/// The transfers that end for `request` from `peer`, by address and invoke
/// ID, as Aborts to send.
fn ended(
    table: &mut SegmentedRequests,
    peer: &Peer,
    request: &ConfirmedRequest,
    now: Instant,
) -> Vec<(u8, u8)> {
    let segment = Segment {
        source_mac: &peer.mac,
        source_network: None,
        route: &peer.route,
        request,
    };
    let ended = table.make_room(&segment, now);
    let mut ended: Vec<_> = ended
        .iter()
        .map(|opening| (opening.source_mac[0], opening.invoke_id))
        .collect();
    ended.sort_unstable();
    ended
}

fn is_open(table: &SegmentedRequests, peer: &Peer, invoke_id: u8) -> bool {
    table.is_open(&peer.mac, None, invoke_id, peer.route.provenance())
}

#[test]
fn a_peers_own_longest_due_transfer_makes_room_under_its_limit() {
    let start = Instant::now();
    let mut table = table(|limits| limits.per_peer = 2);
    let (one, two) = (Peer::new(1), Peer::new(2));
    open(&mut table, &two, 9, b"oldest", start);
    open(&mut table, &one, 5, b"later", start + SECOND * 2);
    open(&mut table, &one, 4, b"sooner", start + SECOND);
    // All three are due.
    let now = start + SECOND * 20;
    let new = segment(6, 0, 1, true, b"new");
    assert_eq!(ended(&mut table, &one, &new, now), [(1, 4)]);
    acked(one.send(&mut table, &new, now), false, 0, 1);
    assert!(is_open(&table, &two, 9) && is_open(&table, &one, 5));
}

#[test]
fn the_longest_due_transfer_of_any_peer_makes_room_in_a_full_table() {
    let start = Instant::now();
    let mut table = table(|limits| limits.transfers = 3);
    let peers = [Peer::new(1), Peer::new(2), Peer::new(3)];
    for (peer, opened) in peers.iter().zip([2, 1, 10]) {
        open(&mut table, peer, 7, b"given up", start + SECOND * opened);
    }
    // The third isn't due yet.
    let now = start + SECOND * 20;
    let new = segment(1, 0, 1, true, b"new");
    let fourth = Peer::new(4);
    assert_eq!(ended(&mut table, &fourth, &new, now), [(2, 7)]);
    acked(fourth.send(&mut table, &new, now), false, 0, 1);
    assert!(is_open(&table, &peers[0], 7) && is_open(&table, &peers[2], 7));
}

/// Only the one whose bytes the segment needs ends: a small one stays
/// although it fell due first.
#[test]
fn due_transfers_give_up_the_bytes_a_segment_needs() {
    let start = Instant::now();
    let mut table = table(|limits| limits.saved_bytes = 20);
    let peers = [Peer::new(1), Peer::new(2), Peer::new(3), Peer::new(4)];
    for (at, (peer, data)) in peers
        .iter()
        .zip([&b"abc"[..], b"0123456789", b"4567", b"xyz"])
        .enumerate()
    {
        open(&mut table, peer, 7, data, start + SECOND * at as u32);
    }
    let now = start + SECOND * 30;
    let next = segment(7, 1, 1, true, b"0123456789");
    assert_eq!(ended(&mut table, &peers[3], &next, now), [(2, 7)]);
    assert_eq!(table.saved_bytes(), 10);
    acked(peers[3].send(&mut table, &next, now), false, 1, 1);
    assert!(is_open(&table, &peers[0], 7) && is_open(&table, &peers[2], 7));
    assert_eq!((table.len(), table.saved_bytes()), (3, 20));
}

/// The segment's own transfer is the longest due of all, and doesn't end for
/// its own segment.
#[test]
fn a_segments_own_due_transfer_never_makes_room_for_it() {
    let start = Instant::now();
    let mut table = table(|limits| limits.saved_bytes = 20);
    let (own, other) = (Peer::new(1), Peer::new(2));
    open(&mut table, &own, 7, b"0123456789", start);
    open(&mut table, &other, 7, b"0123456789", start + SECOND);
    let now = start + SECOND * 30;
    let next = segment(7, 1, 1, true, b"0123456789");
    assert_eq!(ended(&mut table, &own, &next, now), [(2, 7)]);
    acked(own.send(&mut table, &next, now), false, 1, 1);
}

/// A silent transfer makes room too, and draws no Abort.
#[test]
fn a_silent_transfer_makes_room_without_an_abort() {
    let start = Instant::now();
    let mut table = table(|limits| limits.transfers = 1);
    open(&mut table, &Peer::new(1), 7, b"silent", start);
    let now = start + SECOND * 41;
    let new = segment(1, 0, 1, true, b"new");
    let two = Peer::new(2);
    assert!(ended(&mut table, &two, &new, now).is_empty());
    acked(two.send(&mut table, &new, now), false, 0, 1);
}

#[test]
fn nothing_ends_when_that_would_not_help() {
    let start = Instant::now();
    let now = start + SECOND * 20;
    let mut table = table(|limits| {
        limits.transfers = 3;
        limits.per_peer = 1;
        limits.saved_bytes = 10;
    });
    let peers = [Peer::new(1), Peer::new(2), Peer::new(3), Peer::new(4)];
    open(&mut table, &peers[0], 7, b"due", start);
    let new = |window, data| segment(1, 0, window, true, data);
    // There is room.
    assert!(ended(&mut table, &peers[1], &new(1, b"fits"), now).is_empty());
    open(&mut table, &peers[1], 7, b"live", now);
    open(&mut table, &peers[2], 7, b"-", now);
    // What is in the way isn't due: the peer's own transfer, or the bytes.
    assert!(ended(&mut table, &peers[1], &new(1, b"x"), now).is_empty());
    assert!(ended(&mut table, &peers[3], &new(1, b"seven b"), now).is_empty());
    // Refused for another reason: the window, no transfer, a gap, another
    // service.
    assert!(ended(&mut table, &peers[3], &new(0, b"x"), now).is_empty());
    let stray = segment(1, 1, 1, true, b"x");
    assert!(ended(&mut table, &peers[3], &stray, now).is_empty());
    let gap = segment(7, 2, 1, true, b"seven b");
    assert!(ended(&mut table, &peers[1], &gap, now).is_empty());
    let mut other = segment(7, 1, 1, true, b"seven b");
    other.service_choice = ConfirmedServiceChoice::WRITE_PROPERTY;
    assert!(ended(&mut table, &peers[1], &other, now).is_empty());
    assert_eq!((table.len(), table.saved_bytes()), (3, 8));
}

/// The peer that asks pays first, although another's transfer is due for
/// longer; only then does the longest due of the others end.
#[test]
fn a_peers_own_due_transfers_end_before_those_of_others() {
    let start = Instant::now();
    let now = start + SECOND * 20;
    // What the new segment brings, and who ends for it at three places and 12
    // bytes: the place alone, and more bytes than the peer's own saved.
    for (data, ends) in [
        (&b"new"[..], &[(1, 4)][..]),
        (b"new, 8 b", &[(1, 4), (2, 7)]),
    ] {
        let mut table = table(|limits| {
            limits.transfers = 3;
            limits.saved_bytes = 12;
        });
        let (one, two, three) = (Peer::new(1), Peer::new(2), Peer::new(3));
        open(&mut table, &two, 7, b"2222", start);
        open(&mut table, &three, 7, b"3333", start + SECOND);
        open(&mut table, &one, 4, b"1111", start + SECOND * 2);
        let new = segment(5, 0, 1, true, data);
        assert_eq!(ended(&mut table, &one, &new, now), ends);
        acked(one.send(&mut table, &new, now), false, 0, 1);
        assert!(is_open(&table, &three, 7));
    }
}

/// A segment of a transfer that is open takes no place, so a full table and a
/// peer's full share end nothing for it.
#[test]
fn a_segment_of_an_open_transfer_needs_no_place() {
    let start = Instant::now();
    let mut table = table(|limits| {
        limits.transfers = 3;
        limits.per_peer = 2;
    });
    let (one, two) = (Peer::new(1), Peer::new(2));
    open(&mut table, &two, 7, b"due", start);
    open(&mut table, &one, 7, b"due", start);
    open(&mut table, &one, 8, b"own", start);
    let now = start + SECOND * 20;
    let next = segment(8, 1, 1, true, b"next");
    assert!(ended(&mut table, &one, &next, now).is_empty());
    acked(one.send(&mut table, &next, now), false, 1, 1);
    assert_eq!(table.len(), 3);
}

/// 1476 octets of data are saved, and make room; one more is refused, and
/// ends nothing.
#[test]
fn a_segment_too_large_to_save_ends_nothing() {
    let start = Instant::now();
    let now = start + SECOND * 20;
    let two = Peer::new(2);
    let full = || {
        let mut table = table(|limits| limits.transfers = 1);
        open(&mut table, &Peer::new(1), 7, b"due", start);
        table
    };
    let mut table = full();
    let largest = segment(1, 0, 1, true, &[0; 1476]);
    assert_eq!(ended(&mut table, &two, &largest, now), [(1, 7)]);
    acked(two.send(&mut table, &largest, now), false, 0, 1);

    let mut table = full();
    let larger = segment(1, 0, 1, true, &[0; 1477]);
    assert!(ended(&mut table, &two, &larger, now).is_empty());
    assert_eq!(table.len(), 1);
    // For its size: it is refused in an empty table too.
    table.clear();
    aborted(
        two.send(&mut table, &larger, now),
        AbortReason::BUFFER_OVERFLOW,
    );
}

/// A segment past the count of one request is refused, whatever ends.
#[test]
fn a_segment_past_the_segment_count_ends_nothing() {
    let start = Instant::now();
    let mut table = table(|limits| {
        limits.segments = 2;
        limits.saved_bytes = 12;
    });
    let (own, other) = (Peer::new(1), Peer::new(2));
    open(&mut table, &other, 7, b"due", start);
    open(&mut table, &own, 7, b"0", start);
    acked(
        own.send(&mut table, &segment(7, 1, 1, true, b"1"), start),
        false,
        1,
        1,
    );
    let now = start + SECOND * 20;
    let third = segment(7, 2, 1, false, b"too many");
    assert!(ended(&mut table, &own, &third, now).is_empty());
    aborted(
        own.send(&mut table, &third, now),
        AbortReason::BUFFER_OVERFLOW,
    );
    assert!(is_open(&table, &other, 7));
}
