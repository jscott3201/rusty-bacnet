//! What a path remembers of ended requests, as a value: how one end adds to
//! the ones before it, and when each is gone. The rules a client follows by
//! it are tested on the wire in `routed_path_no_hold_tests`.

use super::*;

const TIMEOUT: Duration = Duration::from_secs(6);
const WINDOW: Duration = Duration::from_secs(24);

/// `earlier` once a request of `npdu` octets ended `at` seconds after
/// `start`, with refusals of no size ignored for `sizeless_for`.
fn ended(
    earlier: Option<EarlierFrames>,
    start: TokioInstant,
    at: u64,
    npdu: u16,
    sizeless_for: Duration,
) -> Option<EarlierFrames> {
    let now = start + Duration::from_secs(at);
    let after = EarlierFrames::after(earlier, npdu, now, WINDOW, sizeless_for);
    Some(after)
}

/// The largest frame in doubt and whether the refusals with no size are
/// ignored, `at` milliseconds after `start`.
fn doubt(frames: Option<EarlierFrames>, start: TokioInstant, at: u64) -> Option<(u16, bool)> {
    let now = start + Duration::from_millis(at);
    let doubt = frames.unwrap().in_doubt(now)?;
    Some((doubt.largest_npdu, doubt.sizeless))
}

/// One request's frames count for its window to the millisecond, and the
/// refusals with no size are ignored for as long as its end asks.
#[test]
fn one_requests_frames_count_for_its_window() {
    let start = TokioInstant::now();
    let dropped = ended(None, start, 0, 315, TIMEOUT);
    assert_eq!(doubt(dropped, start, 0), Some((315, true)));
    assert_eq!(doubt(dropped, start, 5_999), Some((315, true)));
    assert_eq!(doubt(dropped, start, 6_000), Some((315, false)));
    assert_eq!(doubt(dropped, start, 23_999), Some((315, false)));
    assert_eq!(doubt(dropped, start, 24_000), None);

    let answered = ended(None, start, 0, 315, WINDOW);
    assert_eq!(doubt(answered, start, 23_999), Some((315, true)));
    assert_eq!(doubt(answered, start, 24_000), None);

    let timed_out = ended(None, start, 0, 315, Duration::ZERO);
    assert_eq!(doubt(timed_out, start, 0), Some((315, false)));
}

/// A smaller frame leaves the larger one its own window: neither shorter,
/// so it still counts beside the later one, nor longer, so only the smaller
/// counts once it has passed.
#[test]
fn a_later_smaller_frame_neither_shortens_nor_lengthens_a_larger_ones_window() {
    let start = TokioInstant::now();
    let frames = ended(None, start, 0, 315, Duration::ZERO);
    let frames = ended(frames, start, 10, 16, Duration::ZERO);
    assert_eq!(doubt(frames, start, 23_999), Some((315, false)));
    assert_eq!(doubt(frames, start, 24_000), Some((16, false)));
    assert_eq!(doubt(frames, start, 33_999), Some((16, false)));
    assert_eq!(doubt(frames, start, 34_000), None);
}

/// A frame as large as the ones before it stands for them, for its own
/// window.
#[test]
fn a_later_frame_as_large_takes_over() {
    let start = TokioInstant::now();
    for larger in [315, 400] {
        let frames = ended(None, start, 0, 315, Duration::ZERO);
        let frames = ended(frames, start, 5, 16, Duration::ZERO);
        let frames = ended(frames, start, 10, larger, Duration::ZERO);
        assert_eq!(doubt(frames, start, 33_999), Some((larger, false)));
        assert_eq!(doubt(frames, start, 34_000), None);
    }
}

/// However many smaller requests follow each other, a larger frame is gone
/// after its own window, and one between the two sizes before two windows
/// have passed: no steady traffic keeps either in doubt.
#[test]
fn steady_traffic_keeps_no_larger_frame_in_doubt() {
    let start = TokioInstant::now();
    let mut frames = ended(None, start, 0, 400, Duration::ZERO);
    frames = ended(frames, start, 1, 300, Duration::ZERO);
    for at in 2..100 {
        frames = ended(frames, start, at, 16, Duration::ZERO);
        let expected = match at {
            ..24 => 400,
            // The last end while 400 counted, at 23 s, was given 300's size.
            24..47 => 300,
            _ => 16,
        };
        assert_eq!(doubt(frames, start, at * 1_000), Some((expected, false)));
    }
}

/// The refusals with no size are ignored for the longest time any one
/// request asks: a later end that asks for less, or for none, neither
/// shortens nor lengthens it.
#[test]
fn a_later_end_neither_shortens_nor_lengthens_the_time_with_no_size() {
    let start = TokioInstant::now();
    for (at, sizeless_for) in [(1, TIMEOUT), (20, Duration::ZERO)] {
        for npdu in [16, 400] {
            let frames = ended(None, start, 0, 315, WINDOW);
            let frames = ended(frames, start, at, npdu, sizeless_for);
            assert!(doubt(frames, start, 23_999).unwrap().1);
            assert!(!doubt(frames, start, 24_000).unwrap().1);
        }
    }
    // One that asks for longer is followed.
    let frames = ended(None, start, 0, 315, TIMEOUT);
    let frames = ended(frames, start, 3, 16, TIMEOUT);
    assert_eq!(doubt(frames, start, 8_999), Some((315, true)));
    assert_eq!(doubt(frames, start, 9_000), Some((315, false)));
}
