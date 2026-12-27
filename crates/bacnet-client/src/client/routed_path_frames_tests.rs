//! What a path remembers of ended requests, as a value: how one end adds to
//! the ones before it, and when each is gone. The rules a client follows by
//! it are tested on the wire in `routed_path_no_hold_tests` and
//! `routed_path_allowance_tests`.

use super::GenerationEnd::{Answered, Open, Refused, RefusedInDoubt, TimedOut};
use super::Sizeless::{Ignored, OneIgnored, Taken};
use super::*;

const TIMEOUT: Duration = Duration::from_secs(6);
const WINDOW: Duration = Duration::from_secs(24);

/// `earlier` once a request of `npdu` octets ended as `end`, `at` seconds
/// after `start`.
fn ended(
    earlier: Option<EarlierFrames>,
    start: TokioInstant,
    at: u64,
    npdu: u16,
    end: GenerationEnd,
) -> Option<EarlierFrames> {
    let now = start + Duration::from_secs(at);
    let after = EarlierFrames::after(earlier, npdu, end, now, TIMEOUT, WINDOW);
    Some(after)
}

/// The largest frame in doubt and what becomes of a refusal with no size,
/// `at` milliseconds after `start`.
fn doubt(frames: Option<EarlierFrames>, start: TokioInstant, at: u64) -> Option<(u16, Sizeless)> {
    let now = start + Duration::from_millis(at);
    let doubt = frames.unwrap().in_doubt(now)?;
    Some((doubt.largest_npdu, doubt.sizeless))
}

/// `frames` after the one refusal its allowance is for.
fn used(frames: Option<EarlierFrames>) -> Option<EarlierFrames> {
    let mut frames = frames.unwrap();
    frames.use_allowance();
    Some(frames)
}

/// `frames` after a device's answer.
fn renewed(frames: Option<EarlierFrames>) -> Option<EarlierFrames> {
    let mut frames = frames.unwrap();
    frames.renew_allowance();
    Some(frames)
}

/// One request's frames count for its window to the millisecond, and the
/// refusals with no size are ignored for as long as its end asks: one for
/// an APDU timeout after a request that was cut off, all of them for the
/// window after one that was answered, none after any other end.
#[test]
fn one_requests_frames_count_for_its_window() {
    let start = TokioInstant::now();
    let dropped = ended(None, start, 0, 315, Open);
    assert_eq!(doubt(dropped, start, 0), Some((315, OneIgnored)));
    assert_eq!(doubt(dropped, start, 5_999), Some((315, OneIgnored)));
    assert_eq!(doubt(dropped, start, 6_000), Some((315, Taken)));
    assert_eq!(doubt(dropped, start, 23_999), Some((315, Taken)));
    assert_eq!(doubt(dropped, start, 24_000), None);

    let answered = ended(None, start, 0, 315, Answered);
    assert_eq!(doubt(answered, start, 23_999), Some((315, Ignored)));
    assert_eq!(doubt(answered, start, 24_000), None);

    for end in [TimedOut, Refused, RefusedInDoubt] {
        let ended = ended(None, start, 0, 315, end);
        assert_eq!(doubt(ended, start, 0), Some((315, Taken)));
        assert_eq!(doubt(ended, start, 23_999), Some((315, Taken)));
    }
}

/// A smaller frame leaves the larger one its own window: neither shorter,
/// so it still counts beside the later one, nor longer, so only the smaller
/// counts once it has passed.
#[test]
fn a_later_smaller_frame_neither_shortens_nor_lengthens_a_larger_ones_window() {
    let start = TokioInstant::now();
    let frames = ended(None, start, 0, 315, TimedOut);
    let frames = ended(frames, start, 10, 16, TimedOut);
    assert_eq!(doubt(frames, start, 23_999), Some((315, Taken)));
    assert_eq!(doubt(frames, start, 24_000), Some((16, Taken)));
    assert_eq!(doubt(frames, start, 33_999), Some((16, Taken)));
    assert_eq!(doubt(frames, start, 34_000), None);
}

/// A frame as large as the ones before it stands for them, for its own
/// window.
#[test]
fn a_later_frame_as_large_takes_over() {
    let start = TokioInstant::now();
    for larger in [315, 400] {
        let frames = ended(None, start, 0, 315, TimedOut);
        let frames = ended(frames, start, 5, 16, TimedOut);
        let frames = ended(frames, start, 10, larger, TimedOut);
        assert_eq!(doubt(frames, start, 33_999), Some((larger, Taken)));
        assert_eq!(doubt(frames, start, 34_000), None);
    }
}

/// However many smaller requests follow each other, a larger frame is gone
/// after its own window, and one between the two sizes before two windows
/// have passed: no steady traffic keeps either in doubt.
#[test]
fn steady_traffic_keeps_no_larger_frame_in_doubt() {
    let start = TokioInstant::now();
    let mut frames = ended(None, start, 0, 400, TimedOut);
    frames = ended(frames, start, 1, 300, TimedOut);
    for at in 2..100 {
        frames = ended(frames, start, at, 16, TimedOut);
        let expected = match at {
            ..24 => 400,
            // The last end while 400 counted, at 23 s, was given 300's size.
            24..47 => 300,
            _ => 16,
        };
        assert_eq!(doubt(frames, start, at * 1_000), Some((expected, Taken)));
    }
}

/// After an answered request every refusal with no size is ignored to the
/// end of its window, whatever ends after it and whether or not the one a
/// cut-off request has ignored has come. Another answered one's window
/// follows it.
#[test]
fn a_later_end_neither_shortens_nor_lengthens_an_answered_requests_window() {
    let start = TokioInstant::now();
    for (at, end) in [(1, Open), (20, TimedOut), (20, RefusedInDoubt)] {
        for npdu in [16, 400] {
            let frames = ended(None, start, 0, 315, Answered);
            let frames = ended(frames, start, at, npdu, end);
            for frames in [frames, used(frames)] {
                assert_eq!(doubt(frames, start, 23_999).unwrap().1, Ignored);
                assert_eq!(doubt(frames, start, 24_000).unwrap().1, Taken);
            }
        }
    }
    let frames = ended(None, start, 0, 315, Answered);
    let frames = ended(frames, start, 3, 16, Answered);
    assert_eq!(doubt(frames, start, 26_999), Some((16, Ignored)));
    assert_eq!(doubt(frames, start, 27_000), None);
}

/// Where a cut-off request's time goes on after an answered one's window,
/// the first refusal after the window is the one that is ignored.
#[test]
fn a_cut_off_requests_time_outlasts_an_answered_ones_window() {
    let start = TokioInstant::now();
    let frames = ended(None, start, 0, 315, Answered);
    let frames = ended(frames, start, 20, 16, Open);
    assert_eq!(doubt(frames, start, 23_999).unwrap().1, Ignored);
    assert_eq!(doubt(frames, start, 24_000).unwrap().1, OneIgnored);
    assert_eq!(doubt(frames, start, 25_999).unwrap().1, OneIgnored);
    assert_eq!(doubt(frames, start, 26_000).unwrap().1, Taken);
    assert_eq!(doubt(used(frames), start, 24_000).unwrap().1, Taken);
}

/// Once the one refusal has come the next is taken. A further request cut
/// off within the time makes the time longer and leaves the allowance as
/// it is, used or not.
#[test]
fn a_further_cut_off_request_lengthens_the_time_and_renews_nothing() {
    let start = TokioInstant::now();
    let first = ended(None, start, 0, 315, Open);
    assert_eq!(doubt(used(first), start, 0), Some((315, Taken)));

    let unused = ended(first, start, 5, 16, Open);
    assert_eq!(doubt(unused, start, 10_999).unwrap().1, OneIgnored);
    assert_eq!(doubt(unused, start, 11_000).unwrap().1, Taken);

    let mut frames = used(first);
    for at in 1..100 {
        frames = ended(frames, start, at * 5, 16, Open);
        assert_eq!(doubt(frames, start, at * 5_000).unwrap().1, Taken);
    }
}

/// A used allowance is there again for a request cut off two timeouts after
/// the last one, to the millisecond, and at once after an answer. Neither
/// gives one to a path that has none, nor lengthens its time.
#[test]
fn the_allowance_comes_back_after_two_timeouts_or_an_answer() {
    let start = TokioInstant::now();
    let first = used(ended(None, start, 0, 315, Open));
    for (at, sizeless) in [(5, Taken), (6, Taken), (11, Taken), (12, OneIgnored)] {
        let next = ended(first, start, at, 16, Open);
        assert_eq!(doubt(next, start, at * 1_000).unwrap().1, sizeless, "{at}");
        // Counted from the last one: this end moved the time on.
        let third = ended(used(next), start, at + 11, 16, Open);
        assert_eq!(doubt(third, start, (at + 11) * 1_000).unwrap().1, Taken);
    }
    // Any other end changes nothing.
    let refused = ended(first, start, 11, 16, RefusedInDoubt);
    let next = ended(refused, start, 12, 16, Open);
    assert_eq!(doubt(next, start, 12_000).unwrap().1, OneIgnored);

    let answered = renewed(first);
    assert_eq!(doubt(answered, start, 5_999).unwrap().1, OneIgnored);
    assert_eq!(doubt(answered, start, 6_000).unwrap().1, Taken);
    let dropped = ended(answered, start, 5, 16, Open);
    assert_eq!(doubt(dropped, start, 5_000).unwrap().1, OneIgnored);

    let timed_out = ended(None, start, 0, 315, TimedOut);
    assert_eq!(doubt(renewed(timed_out), start, 0).unwrap().1, Taken);
}
