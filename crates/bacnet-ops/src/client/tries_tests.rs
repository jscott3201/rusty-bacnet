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

/// The fewer attempts are the smaller, so a cap is the lesser of two.
#[test]
fn the_whole_budget_is_the_most() {
    let most = |n| Attempts::Most(NonZeroU8::new(n).unwrap());
    assert_eq!(most(2).min(Attempts::Budget), most(2));
    assert_eq!(most(2).max(most(3)), most(3));
    assert_eq!(most(255).max(Attempts::Budget), Attempts::Budget);
}
