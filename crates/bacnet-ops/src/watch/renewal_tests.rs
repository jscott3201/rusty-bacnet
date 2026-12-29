//! When the renewals of a watch's subscriptions go (#3241), beside all else
//! that waits for the client's limits. On paused time, with every frame that a
//! device is sent seen on the link.

use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::time::{Instant, sleep, sleep_until};

use super::hub::{Hub, Source, WatchOptions};
use super::test_lab::{Lab, SUBSCRIBE_COV, ai, object, settle};

const fn secs(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

/// The first renewal of each subscription has a time of its own, from one
/// count for all hubs on the client. One that starts again is counted anew.
/// Each later renewal goes 240 s after the last.
#[tokio::test(start_paused = true)]
async fn subscriptions_have_first_renewals_at_times_of_their_own() {
    let lab = Lab::start(WatchOptions::default()).await;
    let start = Instant::now();
    let first = lab.hub.watch(object(ai(1))).unwrap();
    settle().await;
    let another = Hub::new(lab.client.clone(), WatchOptions::default()).unwrap();
    let second = another.watch(object(ai(2))).unwrap();
    // The first one's second renewal is refused, and it starts again after
    // 300 s.
    sleep_until(start + secs(380)).await;
    lab.quirks.refuse_cov.store(true, Ordering::Relaxed);
    sleep(secs(20)).await;
    lab.quirks.refuse_cov.store(false, Ordering::Relaxed);
    assert_eq!(first.snapshot().source, Some(Source::Poll));
    sleep_until(start + secs(1_000)).await;
    let sent = lab.sent_at(SUBSCRIBE_COV).into_iter();
    let sent: Vec<_> = sent.map(|at| (at - start).as_secs()).collect();
    // Of 240 s 0.618, 0.236 and 0.854.
    let [one, two, again] = [148, 56, 388 + 300 + 205];
    let expected = [0, 0, two, one, two + 240, one + 240, two + 480];
    assert_eq!(sent[..7], expected);
    assert_eq!(sent[7..], [388 + 300, two + 720, again]);
    drop((first, second, another));
    lab.stop().await;
}
