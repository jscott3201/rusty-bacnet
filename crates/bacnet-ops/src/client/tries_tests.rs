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
async fn only_an_answer_says_how_often_a_device_must_be_asked() {
    let tries = Tries::default();
    assert_eq!(tries.needed().get(), 1);
    assert_eq!(after(&tries, 1, Ok(())).await, 2);
    // No answer, and requests this side never sent.
    assert_eq!(
        after(&tries, 3, Err(Error::Timeout(Duration::from_secs(3)))).await,
        2
    );
    for held in [TogetherError::TimeOver, TogetherError::GateHeld] {
        assert_eq!(after(&tries, 0, Err(held.into())).await, 2);
    }
    // Its refusal is an answer, and one in time says that one is enough.
    let refused = Error::Remote(RemoteError::Abort {
        reason: AbortReason::OTHER,
    });
    assert_eq!(after(&tries, 2, Err(refused)).await, 3);
    assert_eq!(after(&tries, 0, Ok(())).await, 1);
}

/// The fewer attempts are the smaller, so a cap is the lesser of two.
#[test]
fn the_whole_budget_is_the_most() {
    let most = |n| Attempts::Most(NonZeroU8::new(n).unwrap());
    assert_eq!(most(2).min(Attempts::Budget), most(2));
    assert_eq!(most(2).max(most(3)), most(3));
    assert_eq!(most(255).max(Attempts::Budget), Attempts::Budget);
}
