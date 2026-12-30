//! Requests kept together (#3231) beside other devices, other units,
//! accounts and tasks: waits that must not close a circle, and what is part
//! of a unit. `unit_tests` has who goes when.

use std::sync::atomic::{AtomicBool, Ordering};

use super::renewal_tests::due_now;
use super::tests::at;
use super::unit_tests::{Log, SECOND, ask, ms, poll, three};
use super::*;

/// Two units that each ask the other's device both end, the requests
/// refused at once, whether they ask plainly or in a unit of their own.
#[tokio::test(start_paused = true)]
async fn two_units_never_wait_for_each_other() {
    for nested in [false, true] {
        let limits = RequestLimits::new(0);
        let log = Log::new();
        let (a, b) = (at(0, 1), at(0, 2));
        let unit = async |own: &DeviceAddress, other: &DeviceAddress| {
            let work = async {
                ask(&limits, &log, own, "own", ms(100)).await.unwrap();
                let ask = ask(&limits, &log, other, "other", ms(10));
                let refused = match nested {
                    true => limits.together(other, 60 * SECOND, ask).await,
                    false => ask.await,
                };
                assert_eq!(refused, Err(TogetherError::GateHeld));
                assert_eq!(log.elapsed(), ms(100), "at once");
                tokio::time::sleep(ms(100)).await;
            };
            limits.together(own, 60 * SECOND, work).await;
        };
        tokio::join!(unit(&a, &b), unit(&b, &a));
        assert_eq!(log.names(), ["own", "own"]);
    }
}

/// The circle that nesting alone could close: each family holds the gate
/// of its inner unit and then asks for its outer one's, which the other
/// family holds. Both end, long before the longest time.
#[tokio::test(start_paused = true)]
async fn families_of_units_never_wait_for_each_other() {
    let limits = RequestLimits::new(0);
    let log = Log::new();
    let (a, b) = (at(0, 1), at(0, 2));
    let family = async |outer: &DeviceAddress, inner: &DeviceAddress| {
        let nested = async {
            ask(&limits, &log, inner, "inner", ms(100)).await.unwrap();
            ask(&limits, &log, outer, "outer", ms(10)).await
        };
        let both = limits.together(inner, 60 * SECOND, nested);
        limits.together(outer, 60 * SECOND, both).await
    };
    let (first, second) = tokio::join!(family(&a, &b), family(&b, &a));
    let refused = [first, second].map(|asked| asked == Err(TogetherError::GateHeld));
    assert!(refused.contains(&true), "{refused:?}");
    assert!(log.elapsed() < SECOND);
}

/// A request to another device takes its ordinary turn there, behind the
/// polls' places, and is refused as soon as a unit takes that device, which
/// it does as its own place comes.
#[tokio::test(start_paused = true)]
async fn a_request_to_another_device_goes_in_its_ordinary_turn() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let (own, other) = (at(0, 1), at(0, 2));
    for device in 10..15 {
        poll(&limits, &log, at(0, device), "poll".into()).await;
    }
    limits
        .together(&own, 60 * SECOND, async {
            ask(&limits, &log, &own, "own", ms(10)).await.unwrap();
            ask(&limits, &log, &other, "other", ms(10)).await.unwrap();
        })
        .await;
    assert_eq!(log.when("own"), [100]);
    assert_eq!(log.when("other"), [600]);

    let log = Log::new();
    for device in 10..15 {
        poll(&limits, &log, at(0, device), "poll".into()).await;
    }
    let first = limits.together(&own, 60 * SECOND, async {
        let refused = ask(&limits, &log, &other, "other", ms(10)).await;
        assert_eq!(refused, Err(TogetherError::GateHeld));
        log.put("refused");
    });
    let second = async {
        tokio::time::sleep(ms(150)).await;
        let unit = ask(&limits, &log, &other, "unit", ms(10));
        limits.together(&other, 60 * SECOND, unit).await.unwrap();
    };
    tokio::join!(first, second);
    assert_eq!(log.when("refused"), [190], "as the unit went");
    assert_eq!(log.when("unit"), [190], "in the next place");
}

/// Inside a unit, waiting until its device is free doesn't wait for the
/// unit itself, before its first request and after, a request of it out
/// too; nor for another unit's device, whose turn then says so.
#[tokio::test(start_paused = true)]
async fn waiting_until_free_never_waits_for_a_unit() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let (own, other) = (at(0, 1), at(0, 2));
    let holding = limits.together(&other, 60 * SECOND, async {
        ask(&limits, &log, &other, "holds", 5 * SECOND)
            .await
            .unwrap();
    });
    let unit = limits.together(&own, 60 * SECOND, async {
        tokio::time::sleep(ms(10)).await;
        for device in 10..30 {
            poll(&limits, &log, at(0, device), "poll".into()).await;
        }
        limits.wait_device_free(&own).await;
        log.put("free at first");
        let turn = limits.turn(&own).await.unwrap();
        limits.wait_device_free(&own).await;
        log.put("free while out");
        drop(turn);
        limits.wait_device_free(&own).await;
        log.put("free after");
        limits.wait_device_free(&other).await;
        assert!(log.elapsed() < 3 * SECOND, "not for the holder");
        let refused = limits.turn(&other).await.err();
        assert_eq!(refused, Some(TogetherError::GateHeld));
    });
    tokio::join!(holding, unit);
    assert_eq!(log.when("free at first"), [10]);
    assert_eq!(log.when("free while out"), [100]);
    assert_eq!(log.when("free after"), [100]);
}

/// A `together` for the same device inside another adds nothing, and the
/// device stays held when the inner one ends; one for another device holds
/// that one as well, until its own end.
#[tokio::test(start_paused = true)]
async fn a_unit_inside_another() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let (own, other) = (at(0, 1), at(0, 2));
    let unit = limits.together(&own, 60 * SECOND, async {
        ask(&limits, &log, &own, "1", ms(100)).await.unwrap();
        let inner = ask(&limits, &log, &own, "2", ms(100));
        limits.together(&own, ms(1), inner).await.unwrap();
        ask(&limits, &log, &own, "3", ms(100)).await.unwrap();
        let inner = async {
            for name in ["4", "5"] {
                ask(&limits, &log, &other, name, ms(100)).await.unwrap();
            }
            ask(&limits, &log, &own, "6", ms(100)).await.unwrap();
        };
        limits.together(&other, 60 * SECOND, inner).await;
        ask(&limits, &log, &own, "7", ms(100)).await.unwrap();
    });
    let polls = async {
        tokio::time::sleep(ms(50)).await;
        poll(&limits, &log, own.clone(), "own poll".into()).await;
        tokio::time::sleep(ms(300)).await;
        poll(&limits, &log, other.clone(), "other poll".into()).await;
    };
    tokio::join!(unit, polls);
    tokio::time::sleep(SECOND).await;
    let expected = ["1", "2", "3", "4", "5", "6", "7"].map(String::from);
    let names = log.names();
    let of_units: Vec<_> = names.iter().filter(|n| n.len() == 1).cloned().collect();
    assert_eq!(of_units, expected);
    assert_eq!(log.when("own poll"), [700]);
    assert_eq!(log.when("other poll"), [600], "as the inner one ended");
}

/// The later requests in one turn of the unit's, as a log page's are, go as
/// the unit's; one that is no device's in the ordinary order.
#[tokio::test(start_paused = true)]
async fn a_later_request_under_the_units_turn_goes_as_the_units() {
    let limits = Arc::new(RequestLimits::new(10));
    let log = Log::new();
    let own = at(0, 1);
    for device in 10..15 {
        poll(&limits, &log, at(0, device), "poll".into()).await;
    }
    limits
        .together(&own, 60 * SECOND, async {
            let turn = limits.turn(&own).await.unwrap();
            log.put("page");
            let turn = limits.again(turn).await.unwrap();
            log.put("more");
            limits.without_turn(Some(0)).await.unwrap();
            log.put("broadcast");
            drop(turn);
        })
        .await;
    assert_eq!(log.when("page"), [100]);
    assert_eq!(log.when("more"), [200]);
    assert_eq!(log.when("broadcast"), [700]);
}

/// A device that answers elsewhere from now on is held there from the
/// next request on, and no longer where it was.
#[tokio::test(start_paused = true)]
async fn a_unit_follows_its_device() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let (old, new) = (at(0, 1), at(0, 2));
    let moved = Arc::new(AtomicBool::new(false));
    let place = {
        let (moved, old, new) = (Arc::clone(&moved), old.clone(), new.clone());
        move || match moved.load(Ordering::Relaxed) {
            true => new.clone(),
            false => old.clone(),
        }
    };
    let unit = limits.together_at(place, 60 * SECOND, async {
        ask(&limits, &log, &old, "1", ms(100)).await.unwrap();
        moved.store(true, Ordering::Relaxed);
        ask(&limits, &log, &new, "2", ms(100)).await.unwrap();
        ask(&limits, &log, &new, "3", ms(100)).await.unwrap();
    });
    let polls = async {
        tokio::time::sleep(ms(50)).await;
        poll(&limits, &log, old.clone(), "old".into()).await;
        tokio::time::sleep(ms(100)).await;
        poll(&limits, &log, new.clone(), "new".into()).await;
    };
    tokio::join!(unit, polls);
    tokio::time::sleep(SECOND).await;
    assert_eq!(log.when("old"), [100]);
    assert_eq!(log.when("3"), [200]);
    assert_eq!(log.when("new"), [300]);
}

/// An account goes around a unit or inside it, and either way each request
/// is charged as alone; a refused one is not, and gives its token back.
#[tokio::test(start_paused = true)]
async fn a_unit_and_an_account_nest_either_way() {
    let limits = RequestLimits::new(0);
    let log = Log::new();
    let device = at(0, 1);
    for inside in [false, true] {
        let account = Arc::new(Account::new(Some(Arc::new(TokenBucket::new(1, 4)))));
        let work = async {
            three(&limits, &log, &device).await;
            tokio::time::sleep(SECOND).await;
            ask(&limits, &log, &device, "late", ms(0)).await
        };
        let late = match inside {
            true => {
                let charged = charged(Arc::clone(&account), work);
                limits.together(&device, SECOND, charged).await
            }
            false => {
                let unit = limits.together(&device, SECOND, work);
                charged(Arc::clone(&account), unit).await
            }
        };
        assert_eq!(late, Err(TogetherError::TimeOver));
        assert_eq!(account.requests(), 3);
        // Two left of four, one of them back in the second that passed.
        let bucket = account.bucket().unwrap();
        let before = Instant::now();
        bucket.take().await;
        bucket.take().await;
        assert_eq!(Instant::now(), before);
    }
}

/// A task spawned inside a unit doesn't belong to it.
#[tokio::test(start_paused = true)]
async fn a_spawned_task_is_no_part_of_the_unit() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let device = at(0, 1);
    limits
        .together(&device, 60 * SECOND, async {
            ask(&limits, &log, &device, "1", ms(100)).await.unwrap();
            poll(&limits, &log, device.clone(), "spawned".into()).await;
            ask(&limits, &log, &device, "2", ms(100)).await.unwrap();
        })
        .await;
    tokio::time::sleep(SECOND).await;
    assert_eq!(log.names(), ["1", "2", "spawned"]);
}

/// The refusal passes through the low-level client's error as itself, and
/// nothing else becomes one, whatever its text.
#[test]
fn the_refusal_passes_through_the_low_level_clients_error() {
    use crate::error::OpsError;
    use bacnet_types::error::Error;
    for held in [TogetherError::TimeOver, TogetherError::GateHeld] {
        let low = Error::from(held);
        assert!(crate::raw::failed_locally(&low) && !crate::raw::unreachable(&low));
        assert!(matches!(OpsError::from(low), OpsError::Together(why) if why == held));
    }
    let other = Error::limit_reached("not sent: other requests kept together hold this device");
    assert!(matches!(OpsError::from(other), OpsError::Client(_)));
}

/// Units, polls, renewals and dropped waits on real threads, with a
/// longest time that runs out in the middle of some units, and some units
/// not polled for a while: a device never
/// has two requests out, no other request goes between two of a unit's,
/// and nothing stays held or booked at the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn on_real_threads_nothing_goes_between_and_nothing_stays_held() {
    use std::sync::atomic::AtomicU32;

    /// What a device sees.
    #[derive(Default)]
    struct Seen {
        out: AtomicBool,
        others: AtomicU32,
    }
    impl Seen {
        async fn request(&self) {
            assert!(!self.out.swap(true, Ordering::SeqCst), "two at once");
            tokio::task::yield_now().await;
            assert!(self.out.swap(false, Ordering::SeqCst));
        }
    }

    let limits = Arc::new(RequestLimits::new(20_000).with_network_rates(0, [(1, 15_000)]));
    let seen: Arc<Vec<Seen>> = Arc::new((0..3).map(|_| Seen::default()).collect());
    let (units, over) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
    let mut tasks = Vec::new();
    for task in 0..24u32 {
        let (limits, seen) = (Arc::clone(&limits), Arc::clone(&seen));
        let (units, over) = (Arc::clone(&units), Arc::clone(&over));
        tasks.push(tokio::spawn(async move {
            for round in 0..30u32 {
                let which = (task + round) % 3;
                let device = at(u16::from(which == 1), which);
                let seen = &seen[which as usize];
                let work = async {
                    match task % 4 {
                        0 => {
                            let asks = async {
                                drop(limits.turn(&device).await?);
                                let others = seen.others.load(Ordering::SeqCst);
                                for _ in 0..4 {
                                    let turn = limits.turn(&device).await?;
                                    assert_eq!(seen.others.load(Ordering::SeqCst), others);
                                    seen.request().await;
                                    drop(turn);
                                }
                                units.fetch_add(1, Ordering::SeqCst);
                                Ok::<_, TogetherError>(())
                            };
                            // None at all to a few milliseconds, or plenty.
                            let longest = match round % 2 {
                                0 => Duration::from_micros(u64::from(round) * 200),
                                _ => 60 * SECOND,
                            };
                            let mut unit = Box::pin(limits.together(&device, longest, asks));
                            if round % 3 == 0 {
                                // Left unpolled for a while, wherever it is.
                                let time = Duration::from_micros(u64::from(round) * 40);
                                match tokio::time::timeout(time, &mut unit).await {
                                    Ok(done) => return done.unwrap_or_default(),
                                    Err(_) => tokio::time::sleep(ms(1)).await,
                                }
                            }
                            if unit.await.is_err() {
                                over.fetch_add(1, Ordering::SeqCst);
                            }
                        }
                        1 => {
                            let gate = limits.device_gate(&device);
                            let renewal = due_now(&limits, 60 * SECOND);
                            let turn = limits.renewal(renewal, &gate).await.unwrap();
                            seen.others.fetch_add(1, Ordering::SeqCst);
                            seen.request().await;
                            drop(turn);
                        }
                        _ => {
                            let turn = limits.turn(&device).await.unwrap();
                            seen.others.fetch_add(1, Ordering::SeqCst);
                            seen.request().await;
                            drop(turn);
                        }
                    }
                };
                if round % 5 == 4 && task % 4 == 2 {
                    // Dropped after a few polls, never in the middle of a
                    // request.
                    let device = &device;
                    let wait = async { limits.turn(device).await.map(drop) };
                    let _ = tokio::time::timeout(Duration::from_micros(200), wait).await;
                } else {
                    work.await;
                }
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    assert!(units.load(Ordering::SeqCst) > 0 && over.load(Ordering::SeqCst) > 0);
    for gate in limits.gates.locked().values() {
        assert!(!gate.claimed());
        assert_eq!(gate.permit().available_permits(), 1);
    }
    assert!(limits.queue.is_idle());
}
