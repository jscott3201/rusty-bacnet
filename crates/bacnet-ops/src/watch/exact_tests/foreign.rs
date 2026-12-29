//! A notification that names another device: the points are polled for it,
//! whoever sent it, and subscribed again after a wait.

use bacnet_types::enums::AbortReason;

use super::super::hub::Source;
use super::super::options::Backoff;
use super::subscribed::{is_subscribe, live, subscribed};
use super::*;
use crate::device::test_bus::failure::Failure;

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

/// Every point `is` so for `seconds`, whenever one of them changes.
async fn stays(seen: &mut Seen, seconds: u64, is: fn(&Seen) -> bool) {
    let end = tokio::time::sleep(Duration::from_secs(seconds));
    tokio::pin!(end);
    let mut changes: Vec<_> = seen.leases.iter().map(Lease::changes).collect();
    let [one, two, three] = &mut changes[..] else {
        panic!("three points");
    };
    loop {
        assert!(is(seen), "{:?}", seen.told());
        seen.look();
        tokio::select! {
            () = one.changed() => {}
            () = two.changed() => {}
            () = three.changed() => {}
            () = &mut end => return,
        }
    }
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

/// Points of a device that names another sender are subscribed again after
/// each of `waits` in seconds, with one subscription and one cancel for each,
/// and are shown as polled for it all the time.
async fn asked_ever_less(retry_cov: Backoff, waits: &[u64]) {
    let misnamed = Unit::new(N).with(|unit| unit.sender = OTHER);
    let with = WatchOptions {
        retry_cov,
        ..options()
    };
    let from = Instant::now();
    let (bench, mut seen) = live(vec![misnamed], 3, with).await;
    assert!(polled_for_it(&seen), "{:?}", seen.told());
    seen.after(15).await;
    // Before each wait is over, and after.
    for (cycles, wait) in (2..).zip(waits) {
        for (more, cycles) in [(wait - 40, cycles - 1), (40, cycles)] {
            stays(&mut seen, more, polled_for_it).await;
            let cancels = bench.count(from, |asks| matches!(asks, Asks::Cancel(_)));
            assert_eq!(bench.count(from, is_subscribe), 3 * cycles, "{wait}");
            assert_eq!(cancels, 3 * cycles, "{wait}");
        }
    }
    assert!(seen.is_clean());
    // One that names itself has its points subscribed, and the first wait
    // again if it names the other after that.
    bench.world(|world| world.unit(N).sender = N);
    seen.after(*waits.last().unwrap()).await;
    assert!(subscribed(&seen), "{:?}", seen.told());
    assert!(seen.told().iter().all(|(_, why)| why.is_none()));
    bench.world(|world| world.unit(N).sender = OTHER);
    bench.notify();
    seen.after(waits[0] - 20).await;
    assert!(polled_for_it(&seen), "{:?}", seen.told());
    let from = Instant::now();
    seen.after(25).await;
    assert_eq!(bench.count(from, is_subscribe), 3);
    assert!(seen.is_clean());
    drop(seen);
    bench.stop().await;
}

/// At the defaults the wait is five minutes, and doubles up to an hour.
#[tokio::test(start_paused = true)]
async fn a_device_that_names_another_sender_is_asked_ever_less() {
    let retry_cov = WatchOptions::default().retry_cov;
    asked_ever_less(retry_cov, &[300, 600, 1200, 2400, 3600, 3600]).await;
}

/// A host that waits for longer after a failed subscription does so here.
#[tokio::test(start_paused = true)]
async fn a_host_may_wait_for_more_than_an_hour() {
    asked_ever_less(Backoff::fixed(Duration::from_secs(5000)), &[5000, 5000]).await;
}

/// A device that named another sender once, with its points about to be
/// subscribed again.
async fn about_to_try() -> (Bench, Seen) {
    let misnamed = Unit::new(N).with(|unit| unit.sender = OTHER);
    let (bench, mut seen) = live(vec![misnamed], 3, options()).await;
    stays(&mut seen, RETRY - 10, polled_for_it).await;
    bench.world(|world| world.unit(N).sender = N);
    (bench, seen)
}

/// The point is subscribed by the snapshot once a notification names the
/// instance. A device that sends none has it so one timeout later: nothing
/// polls the point.
#[tokio::test(start_paused = true)]
async fn a_try_is_over_with_a_notification_or_a_timeout() {
    for notifies in [true, false] {
        let (bench, mut seen) = about_to_try().await;
        bench.world(|world| world.unit(N).notifies = notifies);
        let from = Instant::now();
        while bench.count(from, is_subscribe) < 3 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(600)).await;
        match notifies {
            true => assert!(subscribed(&seen), "{:?}", seen.told()),
            false => assert!(polled_for_it(&seen), "{:?}", seen.told()),
        }
        seen.after(1).await;
        assert!(subscribed(&seen), "{:?}", seen.told());
        assert!(seen.told().iter().all(|(_, why)| why.is_none()));
        stays(&mut seen, RETRY, subscribed).await;
        assert!(seen.is_clean());
        drop(seen);
        bench.stop().await;
    }
}

/// The device turns silent during the try, after a timeout or at once, as with
/// a router that refuses a request: the point that subscribed is cut off like
/// any subscribed one, and live again with the first read after.
#[tokio::test(start_paused = true)]
async fn a_device_that_turns_silent_in_a_try_cuts_its_points_off() {
    for at_once in [false, true] {
        let (bench, mut seen) = about_to_try().await;
        bench.world(|world| world.unit(N).notifies = false);
        let mut gone = false;
        bench.meets(move |world, asks| {
            let goes = !gone;
            gone |= is_subscribe(asks);
            let refused = Failure::Abort(AbortReason::TSM_TIMEOUT);
            world.turn.fails = Some(refused).filter(|_| at_once && !goes);
            goes || at_once
        });
        seen.after(60).await;
        let snapshots = seen.snapshots();
        let mut states = snapshots.iter().map(|said| said.state);
        assert!(states.all(|state| state == Phase::Unreachable));
        let cut = |said: &&Snapshot| said.source == Some(Source::Cov);
        assert_eq!(snapshots.iter().filter(cut).count(), 1, "{snapshots:?}");
        bench.meets(|_, _| true);
        seen.after(90).await;
        assert!(seen.all_live(), "{:?}", seen.told());
        seen.after(RETRY).await;
        assert!(subscribed(&seen), "{:?}", seen.told());
        assert!(seen.is_clean());
        drop(seen);
        bench.stop().await;
    }
}
