use std::vec;
use std::vec::Vec;

use bacnet_mstp_codec::{Frame, FrameType};

use super::*;
use crate::MAX_FRAME_ABORT;

const FRAME: [u8; 8] = [0x55, 0xFF, 0x00, 0x04, 0x03, 0x00, 0x00, 0x8F];
const GRACE: Duration = Duration::from_millis(40);
const FRAME_ABORT: Duration = Duration::from_millis(100);

fn hunting() -> (EchoFilter, Instant) {
    hunting_with(GRACE)
}

fn hunting_with(grace: Duration) -> (EchoFilter, Instant) {
    // Away from zero, so nothing relies on the epoch.
    let now = Instant::from_secs(7);
    let mut filter = EchoFilter::new(FRAME_ABORT);
    filter.start(&FRAME, now, grace).unwrap();
    (filter, now)
}

/// Push `octets` at `now`; return what reaches the core, and whether the
/// echo was dropped.
fn run<const N: usize>(filter: &mut EchoFilter<N>, octets: &[u8], now: Instant) -> (Vec<u8>, bool) {
    let mut fed = Vec::new();
    let mut echo = false;
    for &octet in octets {
        let pushed = filter.push(octet, now);
        fed.extend_from_slice(filter.held(pushed.release));
        if pushed.pass {
            fed.push(octet);
        }
        echo |= pushed.echo;
    }
    (fed, echo)
}

#[test]
fn a_whole_echo_is_dropped_and_what_follows_is_fed() {
    let (mut filter, now) = hunting();
    let mut octets = FRAME.to_vec();
    octets.extend_from_slice(&[0x55, 0xFF, 0x00]);
    assert_eq!(
        run(&mut filter, &octets, now),
        (vec![0x55, 0xFF, 0x00], true)
    );
}

#[test]
fn stray_octets_before_the_echo_pass_on_and_the_echo_is_dropped() {
    for stray in [&[0xFF][..], &[0x55], &[0x55, 0xFF], &[0x55, 0x55, 0xFF]] {
        let (mut filter, now) = hunting();
        let mut octets = stray.to_vec();
        octets.extend_from_slice(&FRAME);
        assert_eq!(
            run(&mut filter, &octets, now),
            (stray.to_vec(), true),
            "stray {stray:02x?}"
        );
    }
}

#[test]
fn a_frame_that_only_starts_like_the_echo_passes_on_whole() {
    let (mut filter, now) = hunting();
    let peer = [0x55, 0xFF, 0x00, 0x03, 0x04, 0x00, 0x00, 0x31];
    assert_eq!(run(&mut filter, &peer, now), (peer.to_vec(), false));
}

#[test]
fn a_short_or_corrupted_echo_passes_on() {
    let (mut filter, now) = hunting();
    assert_eq!(
        run(&mut filter, &FRAME[3..], now),
        (FRAME[3..].to_vec(), false)
    );
    let (mut filter, now) = hunting();
    let mut corrupted = FRAME;
    corrupted[4] ^= 0x40;
    assert_eq!(
        run(&mut filter, &corrupted, now),
        (corrupted.to_vec(), false)
    );
}

#[test]
fn the_first_octet_passed_on_is_a_mismatch_once() {
    let (mut filter, now) = hunting();
    assert!(filter.push(0x01, now).first_mismatch);
    assert!(!filter.push(0x02, now).first_mismatch);
}

#[test]
fn a_grace_with_nothing_held_probes_then_releases() {
    let (mut filter, start) = hunting();
    let end = start + GRACE;
    assert_eq!(filter.deadline(), Some(end));
    assert!(filter.timer(end).missing);
    assert_eq!(filter.deadline(), Some(end + GRACE));
    let pushed = filter.push(0x55, end);
    assert!(!pushed.passes() && !pushed.first_mismatch);
    assert_eq!(
        filter.timer(end + GRACE - Duration::from_millis(1)),
        EchoEnded::default()
    );
    assert_eq!(
        filter.timer(end + GRACE),
        EchoEnded {
            release: 1,
            ..EchoEnded::default()
        }
    );
    assert_eq!(filter.deadline(), None);
    assert!(filter.push(0xFF, end + GRACE).pass);
}

#[test]
fn a_grace_with_part_of_the_echo_held_keeps_hunting() {
    let (mut filter, start) = hunting();
    let end = start + GRACE;
    run(&mut filter, &FRAME[..3], start);
    assert!(!filter.timer(end).missing);
    assert_eq!(filter.deadline(), None);
    assert_eq!(
        run(&mut filter, &FRAME[3..], end + Duration::from_millis(5)),
        (vec![], true)
    );
}

#[test]
fn held_octets_go_stale_after_frame_abort() {
    let (mut filter, start) = hunting();
    run(&mut filter, &FRAME[..2], start);
    let later = start + FRAME_ABORT + Duration::from_millis(1);
    let pushed = filter.push(0x55, later);
    assert_eq!((pushed.stale, pushed.release, pushed.pass), (2, 0, false));
}

#[test]
fn held_octets_are_not_stale_at_exactly_frame_abort() {
    let (mut filter, start) = hunting();
    run(&mut filter, &FRAME[..2], start);
    assert_eq!(
        filter.push(FRAME[2], start + FRAME_ABORT),
        EchoPushed::default()
    );
    assert_eq!(
        run(&mut filter, &FRAME[3..], start + FRAME_ABORT),
        (vec![], true)
    );
}

#[test]
fn silence_after_the_grace_ends_the_hunt() {
    let (mut filter, start) = hunting();
    run(&mut filter, &FRAME[..1], start);
    let _ = filter.timer(start + GRACE);
    let later = start + FRAME_ABORT + Duration::from_millis(1);
    let pushed = filter.push(0xFF, later);
    assert_eq!((pushed.stale, pushed.pass), (1, true));
    assert!(filter.push(0x55, later).pass, "the hunt ended");
}

#[test]
fn silence_of_exactly_frame_abort_does_not_end_the_hunt() {
    let (mut filter, start) = hunting();
    run(&mut filter, &FRAME[..1], start);
    let _ = filter.timer(start + GRACE);
    assert_eq!(
        run(&mut filter, &FRAME[1..], start + FRAME_ABORT),
        (vec![], true)
    );
}

/// A grace of 50 ms or more makes the probe outlast T_frame_abort of
/// silence; the probe ends at its own deadline, not at the silence.
#[test]
fn a_late_echo_inside_a_long_probe_is_dropped() {
    let grace = Duration::from_millis(60);
    let (mut filter, start) = hunting_with(grace);
    assert!(filter.timer(start + grace).missing);
    let late = start + Duration::from_millis(105);
    assert_eq!(run(&mut filter, &FRAME, late), (vec![], true));
}

/// What the probe holds at its end passes on, unless it waited longer than
/// T_frame_abort there.
#[test]
fn the_probe_drops_what_waited_longer_than_frame_abort() {
    let grace = Duration::from_millis(150);
    for (read, expected) in [(200, (1, 0)), (199, (0, 1))] {
        let (mut filter, start) = hunting_with(grace);
        let _ = filter.timer(start + grace);
        let pushed = filter.push(0x55, start + Duration::from_millis(read));
        assert!(!pushed.passes(), "read at {read} ms");
        let ended = filter.timer(start + grace.saturating_mul(2));
        assert_eq!((ended.release, ended.stale), expected, "read at {read} ms");
    }
}

#[test]
fn a_mismatch_in_the_probe_is_not_counted() {
    let (mut filter, start) = hunting();
    assert!(filter.timer(start + GRACE).missing);
    let pushed = filter.push(0x01, start + GRACE);
    assert!(pushed.pass && !pushed.first_mismatch);
}

/// A grace in which octets passed on counts as a mismatch only, not also
/// as a missing echo; the probe runs either way.
#[test]
fn a_mismatch_is_not_also_missing() {
    let (mut filter, start) = hunting();
    assert!(filter.push(0x01, start).first_mismatch);
    assert_eq!(filter.timer(start + GRACE), EchoEnded::default());
    assert_eq!(filter.deadline(), Some(start + GRACE.saturating_mul(2)));
}

#[test]
fn before_a_start_probe_octets_pass_on() {
    let (mut filter, start) = hunting();
    let _ = filter.timer(start + GRACE);
    let _ = filter.push(0x55, start + GRACE);
    assert_eq!(filter.before_start(start + GRACE).release, 1);
    assert_eq!(filter.deadline(), None);
    assert_eq!(filter.confirmed_start(), 0);
}

/// Octets held in the grace or the residual hunt stay held before a start:
/// a refused start leaves the hunt going, and only a confirmed one drops
/// them, as the echo's continuation.
#[test]
fn held_echo_octets_drop_only_at_a_confirmed_start() {
    let (mut filter, start) = hunting();
    run(&mut filter, &FRAME[..3], start);
    let _ = filter.timer(start + GRACE);
    assert_eq!(filter.before_start(start + GRACE), EchoEnded::default());
    assert_eq!(
        run(&mut filter, &[0x01], start + GRACE),
        (vec![0x55, 0xFF, 0x00, 0x01], false)
    );

    let (mut filter, start) = hunting();
    run(&mut filter, &FRAME[..3], start);
    assert_eq!(filter.before_start(start), EchoEnded::default());
    assert_eq!(filter.confirmed_start(), 3);
    assert_eq!(filter.deadline(), None);
    assert!(filter.push(0x55, start).pass, "the hunt ended");
}

/// A frame longer than the filter holds starts no hunt: every octet passes
/// on, and what an earlier hunt held is gone.
#[test]
fn a_frame_longer_than_the_filter_is_refused_and_nothing_is_held() {
    let mut filter = EchoFilter::<8>::new(FRAME_ABORT);
    let now = Instant::from_secs(7);
    filter.start(&FRAME, now, GRACE).unwrap();
    run(&mut filter, &FRAME[..3], now);
    let mut longer = FRAME.to_vec();
    longer.push(0xFF);
    assert_eq!(
        filter.start(&longer, now, GRACE),
        Err(EchoFrameTooLong {
            length: 9,
            capacity: 8
        })
    );
    assert_eq!(filter.deadline(), None);
    assert_eq!(filter.confirmed_start(), 0);
    assert_eq!(run(&mut filter, &FRAME, now), (FRAME.to_vec(), false));
    // The longest frame it holds still starts one.
    filter.start(&FRAME, now, GRACE).unwrap();
    assert_eq!(run(&mut filter, &FRAME, now), (vec![], true));
}

// The cases below come from the paired fixtures that ran the Tokio
// transport and the simulator side by side while each had its own copy of
// the filter (#2933). Both run this one now, so the cases pin the filter
// itself, driven the way both adapters drive it.

/// What an adapter made of a hunt: the octets it fed the core, in order,
/// and the counts it keeps (`echo_missing`, `echo_mismatches`,
/// `echo_fragments_dropped`).
#[derive(Debug, Default, PartialEq, Eq)]
struct Outcome {
    fed: Vec<u8>,
    missing: u32,
    mismatches: u32,
    fragments: u32,
}

impl Outcome {
    /// Service each of the filter's deadlines up to `now`, at its time.
    fn deadlines(&mut self, filter: &mut EchoFilter, now: Instant) {
        while let Some(deadline) = filter.deadline().filter(|&deadline| deadline <= now) {
            let ended = filter.timer(deadline);
            self.missing += u32::from(ended.missing);
            self.fragments += u32::from(ended.stale > 0);
            self.fed.extend_from_slice(filter.held(ended.release));
        }
    }

    fn pushed(&mut self, filter: &EchoFilter, pushed: EchoPushed, octet: u8) {
        self.mismatches += u32::from(pushed.first_mismatch);
        self.fragments += u32::from(pushed.stale > 0);
        self.fed.extend_from_slice(filter.held(pushed.release));
        if pushed.pass {
            self.fed.push(octet);
        }
    }
}

/// Hunt for the echo of `sent` with a 5 ms grace and the host's 100 ms
/// T_frame_abort, given `reads`: chunks read the given milliseconds after
/// the frame ended. As the adapters do, each deadline is serviced when it
/// falls due, and each read stamps all its octets with its time; the run
/// ends at 20 ms, after any probe.
fn adapter(sent: &[u8], reads: &[(u64, Vec<u8>)]) -> Outcome {
    let ended = Instant::from_secs(7);
    let at = |ms: u64| ended + Duration::from_millis(ms);
    let mut filter = EchoFilter::new(MAX_FRAME_ABORT);
    filter.start(sent, ended, Duration::from_millis(5)).unwrap();
    let mut outcome = Outcome::default();
    for (delay, read) in reads {
        let now = at(*delay);
        outcome.deadlines(&mut filter, now);
        for &octet in read {
            let pushed = filter.push(octet, now);
            outcome.pushed(&filter, pushed, octet);
        }
    }
    outcome.deadlines(&mut filter, at(20));
    outcome
}

fn data_frame(destination: u8, source: u8, data: &[u8]) -> Vec<u8> {
    let mut octets = [0; MAX_STANDARD_FRAME_LENGTH];
    let length = Frame::new(
        FrameType::BACNET_DATA_NOT_EXPECTING_REPLY,
        destination,
        source,
        data,
    )
    .encode_into(&mut octets)
    .unwrap();
    octets[..length].to_vec()
}

fn joined(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// What an adapter expects of a hunt.
fn outcome(fed: Vec<u8>, missing: u32, mismatches: u32, fragments: u32) -> Outcome {
    Outcome {
        fed,
        missing,
        mismatches,
        fragments,
    }
}

/// Peer NPDUs reach the core whole, and the counts come out right, across
/// complete, split, absent, corrupt, short, residual, late, expired and
/// stale copies of the station's own frame, and peer frames around it.
#[test]
fn echo_cases_feed_the_peer_frames_and_count() {
    // Station 1's frame to station 0, and station 0's to station 1.
    let sent = data_frame(0, 1, &[1, 4, 0xC1]);
    let peer = data_frame(1, 0, &[1, 0, 0xA7]);
    let other = data_frame(1, 0, &[1, 0, 0xA2]);
    let mut corrupt = sent.clone();
    corrupt[2] ^= 0x80;
    let (head, tail) = sent.split_at(3);
    let cases = [
        // The echo and a peer's frame behind it in one read.
        (
            "full",
            vec![(1, joined(&[&sent, &peer]))],
            outcome(peer.clone(), 0, 0, 0),
        ),
        // The echo split over two reads inside the grace.
        (
            "split",
            vec![(1, head.to_vec()), (3, joined(&[tail, &peer]))],
            outcome(peer.clone(), 0, 0, 0),
        ),
        // No echo: missing at the grace's end; the peer's frame, in the
        // probe, starts like the echo and passes on whole.
        (
            "missing",
            vec![(7, peer.clone())],
            outcome(peer.clone(), 1, 0, 0),
        ),
        // A corrupt echo passes on, counted once.
        (
            "mismatch",
            vec![(1, joined(&[&corrupt, &peer]))],
            outcome(joined(&[&corrupt, &peer]), 0, 1, 0),
        ),
        // An echo missing its first octets passes on.
        (
            "short",
            vec![(1, joined(&[tail, &peer]))],
            outcome(joined(&[tail, &peer]), 0, 1, 0),
        ),
        // The grace ends part way through the echo; the rest is dropped.
        (
            "residual",
            vec![(1, head.to_vec()), (7, joined(&[tail, &peer]))],
            outcome(peer.clone(), 0, 0, 0),
        ),
        // The whole echo after the grace, inside the probe.
        (
            "late",
            vec![(7, joined(&[&sent, &peer]))],
            outcome(peer.clone(), 1, 0, 0),
        ),
        // After the probe the hunt is over: the copy passes on, and the
        // core sees a frame from its own address.
        (
            "expired",
            vec![(12, joined(&[&sent, &peer]))],
            outcome(joined(&[&sent, &peer]), 1, 0, 0),
        ),
        // The start of the echo, then silence past T_frame_abort: the held
        // fragment is dropped and the peer's frame after it passes on.
        (
            "stale",
            vec![(1, head.to_vec()), (120, peer.clone())],
            outcome(peer.clone(), 0, 0, 1),
        ),
        // A peer's frame ahead of the echo passes on (a mismatch, since the
        // echo was expected), the echo behind it is dropped, and a later
        // frame passes on.
        (
            "peers",
            vec![(1, joined(&[&peer, &sent])), (3, other.clone())],
            outcome(joined(&[&peer, &other]), 0, 1, 0),
        ),
    ];
    for (name, reads, expected) in cases {
        assert_eq!(adapter(&sent, &reads), expected, "{name}");
    }
}
