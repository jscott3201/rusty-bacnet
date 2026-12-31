//! A restart that a poll finds: the time rides in it, at no request more.

use bacnet_types::enums::{ObjectType, PropertyIdentifier};

use super::super::super::hub::Reads;
use super::super::bench::{Cov, Site};
use super::calls::read_again;
use super::cues::alone;
use super::*;
use crate::watch::{Point, Watched};

/// How long two polls are apart.
const EVERY: Duration = Duration::from_secs(10);

/// Acceptance: a device whose points are all polled restarts between two polls
/// and announces nothing. Each of its points has one update that tells of it,
/// the one of the value read beside it, and no request more is sent.
#[tokio::test(start_paused = true)]
async fn a_restart_between_two_polls_is_told_once_to_each_point() {
    for by in By::BOTH {
        let bench = Bench::start(vec![booted(1)], Some(N), polls()).await;
        let mut told = polled(&bench, by, 3).await;
        assert_eq!(told.all_told(3, 0), None, "the first time only teaches it");
        let (from, folded) = (Instant::now(), told.watch.folded());
        bench.world(restart);
        told.after(60).await;
        let restarted = told.all_told(3, 1).unwrap();
        assert_eq!(restarted.told_by, ToldBy::Poll, "{by:?}");
        assert_eq!(restarted.at, BACnetTimeStamp::SequenceNumber(2));
        // One a poll and point, as without a restart: the value and what
        // tells of that come together.
        assert_eq!(told.since(from), 3 * 6, "{by:?}");
        assert_eq!(told.watch.folded(), folded, "{by:?}: no update has two");
        let sent = bench.sent(from);
        assert_eq!(sent.len(), 6, "{by:?}: {sent:?}");
        assert!(sent.iter().all(|went| went.timed && by.is_poll(went)));
        // And another later has the next count.
        bench.world(restart);
        told.after(20).await;
        told.all_told(3, 2);
        drop(told);
        bench.stop().await;
    }
}

/// What the documentation says of a device that takes no ReadPropertyMultiple:
/// neither its polls nor its check reads ask for the time, so they find no
/// restart. An I-Am or a call finds it if the points are `subscribed`, as the
/// time was read with the first subscription. If they are polled, the first of
/// these only teaches it.
#[tokio::test(start_paused = true)]
async fn polls_and_checks_by_read_property_find_no_restart() {
    for (subscribed, calls) in [(true, true), (true, false), (false, true), (false, false)] {
        for by in By::BOTH {
            let what = format!("{by:?}, subscribed: {subscribed}, calls: {calls}");
            let checked = WatchOptions {
                check_every: Some(Duration::from_secs(30)),
                ..options()
            };
            let options = if subscribed { checked } else { polls() };
            let unit = booted(1).with(|unit| unit.rpm = Rpm::Refuses);
            let bench = Bench::start(vec![unit], Some(N), options).await;
            let mut told = match subscribed {
                true => live(&bench, by, 2).await,
                false => polled(&bench, by, 2).await,
            };
            let from = Instant::now();
            bench.world(restart);
            told.after(600).await;
            assert_eq!(told.all_told(2, 0), None, "{what}");
            assert!(bench.count(from, |asks| asks.reads()) >= 20, "{what}");
            assert_eq!(bench.count(from, |asks| asks.is_time()), 0, "{what}");
            match calls {
                true => read_again(&told),
                false => bench.announce(N),
            }
            told.after(12).await;
            assert_eq!(bench.count(from, |asks| asks.is_time()), 1, "{what}");
            told.all_told(2, u64::from(subscribed));
            drop(told);
            bench.stop().await;
        }
    }
}

/// What the documentation says of a device that takes ReadPropertyMultiple and
/// doesn't say which device it is. Its polls and check reads find a restart if
/// the points name its instance. By its address alone they never do, and one
/// that it announces is told within the hour, or at once where every point is
/// subscribed and nothing is polled. With every point polled the first I-Am
/// only teaches the time.
#[tokio::test(start_paused = true)]
async fn polls_and_checks_find_no_restart_of_a_device_that_does_not_say_which_it_is() {
    const HOUR: u64 = 3600;
    let checked = WatchOptions {
        check_every: Some(Duration::from_secs(30)),
        ..options()
    };
    let watches = [
        ("polled", polls()),
        ("checked", checked),
        ("subscribed", options()),
    ];
    for by in By::BOTH {
        for (watch, options) in watches.clone() {
            let what = format!("{by:?}, {watch}");
            let unit = booted(1).with(|unit| (unit.unnamed, unit.steady) = (true, true));
            let bench = Bench::start(vec![unit], Some(N), options).await;
            bench.renews_together();
            let mut told = Told::new(&bench, by, 2);
            told.after(60).await;
            let (asks, silent) = (watch != "subscribed", Instant::now());
            bench.world(restart);
            told.after(2 * HOUR).await;
            let mut count = u64::from(asks && by == By::Instance);
            told.all_told(2, count);
            let reads = bench.count(silent, |asks| asks.reads());
            assert_eq!(reads >= 200, asks, "{what}: {reads}");
            // Of two that are announced each is told, or the first teaches.
            for taught in [watch != "polled", true] {
                let from = Instant::now();
                bench.world(restart);
                bench.announce(N);
                // By a poll that asks, or else by a read alone.
                let late = match (watch, by) {
                    ("subscribed", _) | (_, By::Instance) => 40,
                    _ => HOUR + 40,
                };
                told.after(late).await;
                count += u64::from(taught || by == By::Instance);
                assert_eq!(told.restarts()[&1].len() as u64, count, "{what}");
                told.all_told(2, count);
                assert!(alone(&bench, from).len() <= 2, "{what}");
                told.after(600).await;
            }
            drop(told);
            bench.stop().await;
        }
    }
}

/// Every point is subscribed and checked each 40 s, by polls 10 s apart: an I-Am
/// has nothing read alone, as a check within the minute asks for the time. No
/// point is read by the next poll, nor due to be checked yet as the I-Am comes.
#[tokio::test(start_paused = true)]
async fn a_check_soon_serves_a_cue() {
    const CHECKS: Duration = Duration::from_secs(40);
    let checked = WatchOptions {
        check_every: Some(CHECKS),
        ..options()
    };
    for by in By::BOTH {
        let unit = booted(1).with(|unit| unit.steady = true);
        let bench = Bench::start(vec![unit], Some(N), checked.clone()).await;
        let mut told = live(&bench, by, 2).await;
        told.after(200).await;
        for (count, wait) in [(1, 0), (2, 7), (3, 13)] {
            let what = format!("{by:?}, the {count}. restart");
            told.after(wait).await;
            let from = Instant::now();
            bench.world(restart);
            bench.announce(N);
            told.after(200).await;
            let restarted = told.all_told(2, count).unwrap();
            let read = alone(&bench, from);
            assert!(read.is_empty(), "{what}: read alone at {read:?}");
            assert_eq!(restarted.told_by, ToldBy::Poll, "{what}");
            let sent = bench.sent(from);
            let check = sent.iter().find(|went| went.asks.reads()).unwrap();
            assert!(check.timed && by.is_poll(check), "{what}: {check:?}");
            let after = check.at - from;
            assert!(after > EVERY && after <= CHECKS, "{what}: {after:?}");
            let found = told.restarts()[&1].last().unwrap().0;
            assert!(found - check.at < Duration::from_secs(1), "{what}");
        }
        drop(told);
        bench.stop().await;
    }
}

/// The points that the poll doesn't read are told with those it does: one that
/// is subscribed, which is subscribed again, and one that answers nothing.
#[tokio::test(start_paused = true)]
async fn a_restart_that_a_poll_finds_is_told_to_every_point() {
    for by in By::BOTH {
        let capped = WatchOptions {
            max_subscriptions: Some(1),
            ..options()
        };
        let unit = booted(1).with(|unit| {
            unit.silent = BTreeSet::from([4]);
            unit.steady = true;
        });
        let bench = Bench::start(vec![unit], Some(N), capped).await;
        bench.renews_together();
        let mut told = Told::new(&bench, by, 4);
        told.after(300).await;
        let states: Vec<_> = told.last().iter().map(|update| &update.state).collect();
        assert!(is_subscribed(states[0]), "{states:?}");
        assert!(is_polled(states[1]) && is_polled(states[2]), "{states:?}");
        assert!(!is_polled(states[3]), "{states:?}");
        assert_eq!(told.all_told(4, 0), None);
        let from = Instant::now();
        bench.world(restart);
        told.after(15).await;
        let restarted = told.all_told(4, 1).unwrap();
        assert_eq!(restarted.told_by, ToldBy::Poll, "{by:?}");
        let restarts = told.restarts();
        let mut when = restarts.values().map(|told| told[0].0);
        let first = when.next().unwrap();
        assert!(when.all(|at| at == first), "{by:?}: {restarts:?}");
        assert_eq!(bench.count(from, is_subscribe), 1, "{by:?}");
        assert!(is_subscribed(&told.last()[0].state));
        drop(told);
        bench.stop().await;
    }
}

/// Acceptance: a gateway that answers for two instances at its address, one of
/// which restarts: subscribed points, and both instances announce themselves,
/// or polled ones and none does. Only the points of the one are told, and only
/// they are subscribed again.
#[tokio::test(start_paused = true)]
async fn one_of_two_instances_at_an_address_restarts() {
    for (cov, told_by) in [(Cov::Takes, ToldBy::IAm), (Cov::Refuses, ToldBy::Poll)] {
        let gateway = booted(1).with(|unit| {
            unit.also = BTreeSet::from([OTHER]);
            unit.times = BTreeMap::from([(OTHER, Since::Number(1))]);
            // Without a notification, which would name the gateway.
            (unit.cov, unit.notifies) = (cov, false);
        });
        let bench = Bench::start(vec![gateway], Some(N), options()).await;
        bench.renews_together();
        let mut one = Told::new(&bench, By::Instance, 2);
        let others = (1..=2).map(|input| point_of(Some(OTHER), ai(input)));
        let mut other = Told {
            watch: bench.hub.stream(others).unwrap(),
            updates: Vec::new(),
        };
        one.after(30).await;
        other.after(1).await;
        let from = Instant::now();
        bench.world(|world| {
            let times = &mut world.unit(N).times;
            times.insert(OTHER, Since::Number(2));
        });
        if cov == Cov::Takes {
            bench.announce(N);
            // Two at the same moment of the paused clock count as one.
            one.after(1).await;
            bench.announce(OTHER);
        }
        one.after(30).await;
        other.after(1).await;
        assert_eq!(one.all_told(2, 0), None, "{cov:?}");
        let restarted = other.all_told(2, 1).unwrap();
        assert_eq!(restarted.at, BACnetTimeStamp::SequenceNumber(2));
        assert_eq!(restarted.told_by, told_by);
        let again = if cov == Cov::Takes { 2 } else { 0 };
        assert_eq!(bench.count(from, is_subscribe), again, "{cov:?}");
        drop((one, other));
        bench.stop().await;
    }
}

/// Acceptance: another time in an answer whose proof doesn't hold, as it names
/// another device or says nothing of the one asked, tells nothing.
/// [`a_time_without_a_name_tells_nothing`] is the same for an address alone.
#[tokio::test(start_paused = true)]
async fn a_time_without_its_proof_tells_nothing() {
    for unclear in [false, true] {
        let stranger = Unit::new(OTHER).with(|unit| {
            (unit.unclear, unit.tells) = (unclear, true);
            unit.restarted = Some(Since::Number(7));
        });
        let bench = Bench::start(vec![booted(1), stranger], Some(N), polls()).await;
        let mut told = polled(&bench, By::Instance, 2).await;
        let from = Instant::now();
        bench.world(|world| world.put(Some(OTHER)));
        told.after(120).await;
        let sent = bench.sent(from);
        let gave = |went: &&Went| went.timed && !went.lost;
        assert!(sent.iter().any(|went| gave(&went)), "{unclear}: {sent:?}");
        assert!(sent.iter().all(|went| went.proof != Some(true)));
        assert_eq!(told.all_told(2, 0), None, "{unclear}");
        // The time known is the right device's still.
        bench.world(|world| world.put(Some(N)));
        told.after(120).await;
        assert_eq!(told.all_told(2, 0), None, "{unclear}");
        bench.world(restart);
        told.after(15).await;
        told.all_told(2, 1);
        drop(told);
        bench.stop().await;
    }
}

/// The same for points that name an address alone, if the answer has a time
/// and an error in place of the device's name.
#[tokio::test(start_paused = true)]
async fn a_time_without_a_name_tells_nothing() {
    let stranger = Unit::new(OTHER).with(|unit| {
        (unit.unnamed, unit.tells) = (true, true);
        unit.restarted = Some(Since::Number(7));
    });
    let bench = Bench::start(vec![booted(1), stranger], Some(N), polls()).await;
    let mut told = polled(&bench, By::Address, 2).await;
    let from = Instant::now();
    bench.world(|world| world.put(Some(OTHER)));
    told.after(120).await;
    let sent = bench.sent(from);
    let gave = |went: &&Went| went.timed && !went.lost;
    assert_eq!(sent.iter().filter(gave).count(), 1, "{sent:?}");
    assert_eq!(told.all_told(2, 0), None);
    drop(told);
    bench.stop().await;
}

/// Acceptance: sixteen points of two properties fill a request. The time goes
/// with them all the same, and a poll takes one request, as it does of a
/// device without the time; one point more makes two, the first of which has
/// the time.
#[tokio::test(start_paused = true)]
async fn the_time_costs_no_request_at_the_size_limit() {
    let reads = Reads {
        object: vec![
            PropertyIdentifier::PRESENT_VALUE,
            PropertyIdentifier::STATUS_FLAGS,
        ],
        first: Vec::new(),
        name: false,
        ..polls().reads
    };
    for by in By::BOTH {
        for (points, requests) in [(16, 1), (17, 2)] {
            for has in [true, false] {
                let what = format!("{by:?}, {points} points, {has}");
                let unit = match has {
                    true => booted(1),
                    false => Unit::new(N),
                };
                let reads = reads.clone();
                let options = WatchOptions { reads, ..polls() };
                let bench = Bench::start(vec![unit], Some(N), options).await;
                let mut told = polled(&bench, by, points).await;
                let from = Instant::now();
                told.after(60).await;
                let sent = bench.sent(from);
                assert_eq!(sent.len(), 6 * requests, "{what}: {sent:?}");
                for poll in sent.chunks(requests) {
                    assert!(by.is_poll(&poll[0]), "{what}: {poll:?}");
                    assert_eq!(poll[0].timed, has, "{what}: {poll:?}");
                    assert_eq!(poll[0].asks.inputs().len(), 16, "{what}");
                    assert!(poll[1..].iter().all(|went| !went.timed), "{what}");
                }
                drop(told);
                bench.stop().await;
            }
        }
    }
}

/// Points that read the time themselves, of the device's own object, have
/// their value, and the hub its own.
#[tokio::test(start_paused = true)]
async fn a_point_of_the_time_itself_keeps_its_value() {
    for by in By::BOTH {
        let bench = Bench::start(vec![booted(1)], Some(N), polls()).await;
        let time = Watched::Property {
            property: PropertyIdentifier::TIME_OF_DEVICE_RESTART,
            index: None,
        };
        let device = oid(ObjectType::DEVICE, N);
        let point = Point {
            watched: time,
            ..point_of(by.instance(), device)
        };
        let mut points = vec![point.clone()];
        points.extend((1..=2).map(|input| point_of(by.instance(), ai(input))));
        let mut watch = bench.hub.stream(points).unwrap();
        let mut last = BTreeMap::new();
        for times in 1..=2 {
            tokio::time::sleep(Duration::from_secs(25)).await;
            while let Some(update) = ready(&mut watch) {
                last.insert(update.point.object, update);
            }
            assert_eq!(last.len(), 3, "{by:?}: {last:?}");
            for update in last.values() {
                assert!(is_polled(&update.state), "{by:?}: {update:?}");
                assert_eq!(update.error, None, "{by:?}");
                let told = update.restarted.as_ref().map(|restarted| restarted.count);
                assert_eq!(told, (times == 2).then_some(1), "{by:?}: {update:?}");
            }
            let value = format!("{:?}", last[&device].value.as_ref().unwrap());
            assert!(value.contains(&times.to_string()), "{by:?}: {value}");
            bench.world(restart);
        }
        drop(watch);
        bench.stop().await;
    }
}

/// Acceptance: a device that restarts and is off for a minute meanwhile: the
/// signal comes with the first poll that it answers.
#[tokio::test(start_paused = true)]
async fn a_device_off_for_a_minute_is_told_with_its_first_answered_poll() {
    let quick = Site {
        timeout: Duration::from_secs(3),
        ..Site::QUICK
    };
    let default = Site {
        timeout: Duration::from_secs(6),
        retries: 3,
        ..Site::QUICK
    };
    for by in By::BOTH {
        for site in [quick, default] {
            let what = format!("{by:?}, {site:?}");
            let bench = Bench::start_at(site, vec![booted(1)], Some(N), polls()).await;
            let mut told = polled(&bench, by, 3).await;
            bench.world(|world| {
                restart(world);
                world.put(None);
            });
            told.after(60).await;
            assert_eq!(told.all_told(3, 0), None, "{what}");
            let from = Instant::now();
            bench.world(|world| world.put(Some(N)));
            told.after(70).await;
            let sent = bench.sent(from);
            let mut polls = sent.iter().filter(|went| went.asks.reads());
            let first = polls.find_map(|went| went.answered).unwrap();
            told.all_told(3, 1);
            let restarts = told.restarts();
            let mut when = restarts.values().map(|told| told[0].0 - first);
            let step = Duration::from_millis(100);
            assert!(when.all(|after| after <= step), "{what}: {restarts:?}");
            assert!(told.all_are(is_polled), "{what}: {:?}", told.last());
            drop(told);
            bench.stop().await;
        }
    }
}
