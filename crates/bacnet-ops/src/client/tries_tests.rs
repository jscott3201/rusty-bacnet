//! What a device's [`Tries`] learn from: its answers, and nothing else.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::AbortReason;
use bacnet_types::error::{Error, RemoteError, TogetherError};

use super::*;

/// The attempts needed after a request that was sent again `resent` times
/// ended as `ended`.
async fn after(tries: &Tries, resent: u8, ended: Result<(), Error>) -> u8 {
    let request = async {
        tries.resent.store(resent, Ordering::Relaxed);
        ended
    };
    let _ = tries.send(Attempts::Budget, request).await;
    tries.needed().get()
}

#[tokio::test]
async fn any_answer_raises_how_often_a_device_must_be_asked() {
    let tries = Tries::default();
    assert_eq!(tries.needed().get(), 1);
    assert_eq!(after(&tries, 1, Ok(())).await, 2);
    // No answer, and requests this side failed, however often they were sent
    // by then.
    assert_eq!(
        after(&tries, 3, Err(Error::Timeout(Duration::from_secs(3)))).await,
        2
    );
    for held in [TogetherError::TimeOver, TogetherError::GateHeld] {
        assert_eq!(after(&tries, 3, Err(held.into())).await, 2);
    }
    // Its refusal is an answer. One in time says nothing of what else may
    // be asked.
    let refused = Error::Remote(RemoteError::Abort {
        reason: AbortReason::OTHER,
    });
    assert_eq!(after(&tries, 2, Err(refused)).await, 3);
    assert_eq!(after(&tries, 0, Ok(())).await, 3);
}

/// To the most that a request of it needed, and no less while one of them
/// went unanswered.
#[tokio::test]
async fn only_an_answered_poll_lowers_it() {
    let tries = Tries::default();
    assert_eq!(after(&tries, 3, Ok(())).await, 4);
    let poll = tries.of_a_poll();
    assert_eq!(after(&poll, 1, Ok(())).await, 2);
    assert_eq!(after(&poll, 0, Ok(())).await, 2);
    tries.learn(&poll, false);
    assert_eq!(tries.needed().get(), 4);
    tries.learn(&poll, true);
    assert_eq!(tries.needed().get(), 2);
    // One that wasn't raises it all the same.
    assert_eq!(after(&poll, 2, Ok(())).await, 3);
    tries.learn(&poll, false);
    assert_eq!(tries.needed().get(), 3);
}

/// Attempts that are to fit before a time are counted as the request goes,
/// however long it waited: the last ends one timeout after that time at the
/// latest. The bounds hold in any case.
#[tokio::test(start_paused = true)]
async fn what_fits_before_a_time_is_counted_as_the_request_goes() {
    let n = |n| NonZeroU8::new(n).unwrap();
    let second = Duration::from_secs(1);
    let before = |least, most| {
        Attempts::Before(Before {
            next: Instant::now() + 60 * second,
            timeout: 6 * second,
            least: n(least),
            most: n(most),
        })
    };
    let (all, few, some) = (before(1, 255), before(1, 2), before(3, 255));
    // When it goes, and the attempts.
    for (at, expected) in [
        (0, 11),
        (1, 10),
        (30, 6),
        (54, 2),
        (55, 1),
        (60, 1),
        (90, 1),
    ] {
        let from = Instant::now();
        tokio::time::sleep(at * second).await;
        let moved = |attempts| match attempts {
            Attempts::Before(before) => Attempts::Before(Before {
                next: from + 60 * second,
                ..before
            }),
            other => other,
        };
        assert_eq!(moved(all).now(), Some(n(expected)), "{at}");
        assert_eq!(moved(few).now(), Some(n(expected.min(2))), "{at}");
        assert_eq!(moved(some).now(), Some(n(expected.max(3))), "{at}");
    }
    assert_eq!(Attempts::Budget.now(), None);
    assert_eq!(Attempts::Most(n(2)).now(), Some(n(2)));
}
