//! A notification that names another device: the points are polled for it,
//! whoever sent it, and subscribed again after a wait.

use super::super::hub::Source;
use super::super::options::Backoff;
use super::subscribed::{is_subscribe, live, subscribed};
use super::*;

/// The wait before the points subscribe again, in seconds.
const RETRY: u64 = 300;

/// What the first device holds the second does as well, as from a backup.
fn copied(bench: &Bench) {
    bench.world(|world| {
        let held = world.held.iter();
        let held = held.map(|((_, process), holds)| ((1, *process), *holds));
        let held: Vec<_> = held.collect();
        world.held.extend(held);
    });
}

/// Every point is live and polled, as a notification named the other device.
fn polled_for_it(seen: &Seen) -> bool {
    let snapshots = seen.snapshots();
    let foreign = Some(Why::ForeignSender { sender: OTHER });
    let mut said = snapshots.iter();
    seen.all_live() && said.all(|said| said.source == Some(Source::Poll) && said.why == foreign)
}

/// Another device sends one notification and is gone before the proof that
/// goes for it: that is lost, and the next holds, as the right device is back.
/// Its points are polled then for one wait, not for good.
#[tokio::test(start_paused = true)]
async fn a_foreign_sender_that_left_costs_one_wait() {
    let (bench, mut seen) = live(both(), 3, options()).await;
    copied(&bench);
    bench.world(|world| world.put(Some(OTHER)));
    bench.notify();
    bench.world(|world| world.put(None));
    seen.after(3).await;
    bench.world(|world| world.put(Some(N)));
    seen.after(60).await;
    assert!(polled_for_it(&seen), "{:?}", seen.told());
    seen.after(RETRY).await;
    assert!(subscribed(&seen), "{:?}", seen.told());
    assert!(seen.told().iter().all(|(_, why)| why.is_none()));
    let held = bench.world(|world| world.held.keys().filter(|(unit, _)| *unit == 0).count());
    assert_eq!(held, 3);
    assert!(seen.is_clean());
    drop(seen);
    bench.stop().await;
}

/// The same where the other device was there twice: the proof for its second
/// visit waits for its pace, and the right one is back before.
#[tokio::test(start_paused = true)]
async fn a_foreign_sender_between_two_proofs_costs_one_wait() {
    let (bench, mut seen) = live(both(), 3, options()).await;
    copied(&bench);
    bench.world(|world| world.put(Some(OTHER)));
    bench.notify();
    seen.after(2).await;
    assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
    bench.world(|world| world.put(Some(N)));
    seen.after(25).await;
    assert!(subscribed(&seen), "{:?}", seen.told());
    copied(&bench);
    bench.world(|world| world.put(Some(OTHER)));
    bench.notify();
    seen.after(5).await;
    bench.world(|world| world.put(Some(N)));
    seen.after(60).await;
    assert!(polled_for_it(&seen), "{:?}", seen.told());
    seen.after(RETRY).await;
    assert!(subscribed(&seen), "{:?}", seen.told());
    assert!(seen.told().iter().all(|(_, why)| why.is_none()));
    assert!(seen.is_clean());
    drop(seen);
    bench.stop().await;
}

/// A device that does name another sender: each point costs one subscription
/// and one cancel for each wait, and those get longer, up to the longest. One
/// that names itself since has the first wait again.
#[tokio::test(start_paused = true)]
async fn a_device_that_names_another_sender_is_asked_ever_less() {
    let misnamed = Unit::new(N).with(|unit| unit.sender = OTHER);
    let waits = WatchOptions {
        retry_cov: Backoff {
            first: Duration::from_secs(100),
            longest: Duration::from_secs(400),
        },
        ..options()
    };
    let from = Instant::now();
    let (bench, mut seen) = live(vec![misnamed], 3, waits).await;
    assert!(polled_for_it(&seen), "{:?}", seen.told());
    seen.after(15).await;
    // Before each wait is over, and after.
    for (cycles, wait) in (2..).zip([100, 200, 400, 400]) {
        for (more, cycles) in [(wait - 40, cycles - 1), (40, cycles)] {
            seen.after(more).await;
            let cancels = bench.count(from, |asks| matches!(asks, Asks::Cancel(_)));
            assert_eq!(bench.count(from, is_subscribe), 3 * cycles, "{wait}");
            assert_eq!(cancels, 3 * cycles, "{wait}");
            assert!(polled_for_it(&seen), "{:?}", seen.told());
        }
    }
    bench.world(|world| world.unit(N).sender = N);
    seen.after(400).await;
    assert!(subscribed(&seen), "{:?}", seen.told());
    bench.world(|world| world.unit(N).sender = OTHER);
    bench.notify();
    seen.after(80).await;
    assert!(polled_for_it(&seen), "{:?}", seen.told());
    let from = Instant::now();
    seen.after(25).await;
    assert_eq!(bench.count(from, is_subscribe), 3);
    assert!(seen.is_clean());
    drop(seen);
    bench.stop().await;
}
