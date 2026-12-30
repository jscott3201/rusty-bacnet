//! The renewals of a silent device's subscriptions (#3241): they wait until it
//! answers, for three quarters of the margin at most, so that a device back by
//! then keeps every subscription.

use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::time::{Instant, sleep, sleep_until};

use super::super::hub::{Backoff, Lease, Reads, Source, WatchOptions};
use super::super::test_lab::SUBSCRIBE_COV;
use super::{Case, REQUESTS, is_live, is_unreachable, wait};

const fn secs(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

/// The polls find the device silent before the first renewal of its third
/// subscription is due, at 205 s. That isn't sent until the device answers a
/// probe, 20 s later at the soonest, and then goes at once.
#[tokio::test(start_paused = true)]
async fn they_wait_until_it_answers() {
    for requests in REQUESTS {
        let options = WatchOptions {
            max_subscriptions: Some(3),
            reads: Reads::value(),
            poll_backoff: Backoff::fixed(secs(10)),
            ..WatchOptions::default()
        };
        let case = Case::start(5, options, requests).await;
        let from = Instant::now();
        let leases = case.watch(5);
        let of = |source| {
            let from = |lease: &&Lease| is_live(lease) && lease.snapshot().source == Some(source);
            leases.iter().filter(from).count()
        };
        let all = || (of(Source::Cov), of(Source::Poll)) == (3, 2);
        wait(secs(30), "subscribed", all).await;
        sleep_until(from + secs(152)).await;
        case.lab.quirks.muted.store(true, Ordering::Relaxed);
        let muted = Instant::now();
        let unreachable = || leases.iter().all(is_unreachable);
        wait(secs(50), "silent", unreachable).await;
        sleep_until(from + secs(225)).await;
        assert_eq!(case.lab.sent(SUBSCRIBE_COV, muted), 0, "{requests:?}");
        case.lab.quirks.muted.store(false, Ordering::Relaxed);
        wait(secs(20), "back", all).await;
        sleep(secs(1)).await;
        assert!(from.elapsed() < secs(205 + 45), "less than it waits for");
        assert_eq!(case.lab.sent(SUBSCRIBE_COV, muted), 1, "{requests:?}");
        sleep(secs(300)).await;
        assert!(all(), "none has ended: {requests:?}");
        drop(leases);
        case.lab.stop().await;
    }
}
