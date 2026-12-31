//! What says that a device may have restarted, where no poll asks it for the
//! time soon: the time is read alone, at a growing wait.

use bacnet_types::enums::PropertyIdentifier;

use super::super::super::hub::Reads;
use super::super::super::test_cases::by_case;
use super::calls::read_again;
use super::*;

const HOUR: u64 = 3600;

/// When the requests from `from` on that ask for the time and nothing else
/// went, in seconds since then.
pub(super) fn alone(bench: &Bench, from: Instant) -> Vec<u64> {
    let sent = bench.sent(from).into_iter();
    let alone = sent.filter(|went| went.asks.is_time());
    alone.map(|went| (went.at - from).as_secs()).collect()
}

/// Each of the `seconds` is at most the spread of an announcement and some
/// ticks after the one of `expected`, or one before.
#[track_caller]
pub(super) fn are_about(seconds: &[u64], expected: &[u64], what: &str) {
    let about =
        |(at, expected): (&u64, &u64)| (expected.saturating_sub(1)..=expected + 12).contains(at);
    let mut both = seconds.iter().zip(expected);
    assert!(
        seconds.len() == expected.len() && both.all(about),
        "{what}: {seconds:?}, not {expected:?}"
    );
}

/// Acceptance: two restarts 20 s apart, both announced, are two for each
/// point. The second is read a minute after the first, and the points are
/// subscribed again for each.
#[tokio::test(start_paused = true)]
async fn two_restarts_within_a_lifetime_have_two_counts() {
    for by in By::BOTH {
        for says in [Says::IAm, Says::Restarted] {
            let what = format!("{by:?}, {says:?}");
            let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
            let mut told = live(&bench, by, 3).await;
            told.after(60).await;
            let from = Instant::now();
            for _ in 0..2 {
                bench.world(restart);
                says.send(&bench);
                told.after(20).await;
            }
            told.after(55).await;
            let restarted = told.all_told(3, 2).unwrap();
            assert_eq!(restarted.told_by, says.told_by(), "{what}");
            assert_eq!(restarted.at, BACnetTimeStamp::SequenceNumber(3));
            assert_eq!(bench.count(from, is_subscribe), 6, "{what}");
            assert!(told.all_are(is_subscribed), "{what}: {:?}", told.last());
            drop(told);
            bench.stop().await;
        }
    }
}

/// Acceptance: for an hour someone sends I-Ams and restart notifications in
/// the device's name. Its points are told of no restart and are subscribed at
/// their renewals only, and the time is read at the growing wait: no more
/// often, and no less.
#[tokio::test(start_paused = true)]
async fn forged_announcements_tell_nothing_and_cost_reads_at_the_growing_wait() {
    for by in By::BOTH {
        for says in [Says::IAm, Says::Restarted] {
            let what = format!("{by:?}, {says:?}");
            let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
            let mut told = live(&bench, by, 3).await;
            let from = Instant::now();
            while from.elapsed() < Duration::from_secs(HOUR) {
                says.send(&bench);
                told.after(5).await;
            }
            assert_eq!(told.all_told(3, 0), None, "{what}");
            // The waits are 1, 2 and 4 minutes, and then a lifetime of 5.
            let steady = (0..).map(|n| 420 + n * 300);
            let expected = [0, 60, 180].into_iter().chain(steady);
            let expected: Vec<u64> = expected.take_while(|at| *at < HOUR - 12).collect();
            are_about(&alone(&bench, from), &expected, &what);
            let renewals = usize::try_from(HOUR / 240).unwrap() * 3;
            assert_eq!(bench.count(from, is_subscribe), renewals, "{what}");
            assert_eq!(bench.count(from, Asks::reads), expected.len(), "{what}");
            drop(told);
            bench.stop().await;
        }
    }
}

/// Where every point is polled each ten seconds, an I-Am has nothing read
/// alone: the next poll asks for the time.
#[tokio::test(start_paused = true)]
async fn a_poll_soon_serves_a_cue() {
    for by in By::BOTH {
        let bench = Bench::start(vec![booted(1)], Some(N), polls()).await;
        let mut told = polled(&bench, by, 3).await;
        let from = Instant::now();
        for _ in 0..12 {
            bench.world(restart);
            bench.announce(N);
            told.after(300).await;
        }
        let restarted = told.all_told(3, 12).unwrap();
        assert_eq!(restarted.told_by, ToldBy::Poll, "{by:?}");
        assert!(alone(&bench, from).is_empty(), "{by:?}");
        assert_eq!(bench.sent(from).len(), 12 * 30, "{by:?}: one a poll");
        drop(told);
        bench.stop().await;
    }
}

/// Polls are ten minutes apart, and an I-Am comes half a minute before one: the
/// poll's answer serves it, and nothing is read alone before the next.
#[tokio::test(start_paused = true)]
async fn a_cue_that_a_poll_answered_is_served() {
    let seldom = WatchOptions {
        poll_every: Duration::from_secs(600),
        ..polls()
    };
    for by in By::BOTH {
        let bench = Bench::start(vec![booted(1)], Some(N), seldom.clone()).await;
        let mut told = polled(&bench, by, 2).await;
        let from = Instant::now();
        while bench.sent(from).is_empty() {
            told.after(1).await;
        }
        let from = Instant::now();
        told.after(570).await;
        assert!(bench.sent(from).is_empty(), "{by:?}");
        bench.announce(N);
        told.after(560).await;
        assert!(alone(&bench, from).is_empty(), "{by:?}");
        assert_eq!(bench.sent(from).len(), 1, "{by:?}: the poll");
        assert_eq!(told.all_told(2, 0), None, "{by:?}");
        drop(told);
        bench.stop().await;
    }
}

/// Where the next poll that asks for the time isn't due within a minute, as
/// polls or checks are ten minutes apart, an I-Am has it read alone. The
/// device restarted, so it is read once more a minute later. A restart that a
/// poll finds has it read alone once, a minute later too.
#[tokio::test(start_paused = true)]
async fn a_cue_goes_alone_where_no_poll_is_due_within_a_minute() {
    const EVERY: Duration = Duration::from_secs(600);
    let seldom = WatchOptions {
        poll_every: EVERY,
        ..polls()
    };
    let checked = WatchOptions {
        check_every: Some(EVERY),
        ..options()
    };
    for by in By::BOTH {
        for (options, polled) in [(seldom.clone(), true), (checked.clone(), false)] {
            let what = format!("{by:?}, polled: {polled}");
            let unit = booted(1).with(|unit| unit.steady = true);
            let bench = Bench::start(vec![unit], Some(N), options).await;
            bench.renews_together();
            let mut told = Told::new(&bench, by, 2);
            told.after(620).await;
            let live = if polled { is_polled } else { is_subscribed };
            assert!(told.all_are(live), "{what}: {:?}", told.last());
            assert_eq!(told.all_told(2, 0), None, "{what}");
            let from = Instant::now();
            bench.world(restart);
            bench.announce(N);
            told.after(300).await;
            let restarted = told.all_told(2, 1).unwrap();
            assert_eq!(restarted.told_by, ToldBy::IAm, "{what}");
            are_about(&alone(&bench, from), &[0, 60], &what);
            let from = Instant::now();
            bench.world(restart);
            told.after(500).await;
            let restarted = told.all_told(2, 2).unwrap();
            assert_eq!(restarted.told_by, ToldBy::Poll, "{what}");
            let found = told.restarts()[&1][1].0;
            let read = alone(&bench, from);
            are_about(&read, &[(found - from).as_secs() + 60], &what);
            drop(told);
            bench.stop().await;
        }
    }
}

/// A cue that a poll was to serve, but that went without the time: the device
/// refuses ReadPropertyMultiple from there on, and the rest goes by
/// ReadProperty. The cue is there still, and the time is read alone.
#[tokio::test(start_paused = true)]
async fn a_poll_without_the_time_serves_no_cue() {
    for by in By::BOTH {
        let bench = Bench::start(vec![booted(1)], Some(N), polls()).await;
        let mut told = polled(&bench, by, 3).await;
        let from = Instant::now();
        bench.world(|world| {
            restart(world);
            world.unit(N).rpm = Rpm::Refuses;
        });
        bench.announce(N);
        told.after(30).await;
        let restarted = told.all_told(3, 1).unwrap();
        assert_eq!(restarted.told_by, ToldBy::IAm, "{by:?}");
        assert!(bench.sent(from).iter().any(|went| went.timed), "{by:?}");
        assert_eq!(alone(&bench, from).len(), 1, "{by:?}");
        drop(told);
        bench.stop().await;
    }
}

/// Acceptance: a device whose points are all subscribed restarts and announces
/// itself, and the answer to the read of the time is lost, though it answers
/// what follows. The signal comes with the read after the wait; with two lost
/// it comes with the hourly one.
#[tokio::test(start_paused = true)]
async fn a_restart_whose_answer_is_lost_is_told_after_the_wait() {
    for by in By::BOTH {
        for (lost, expected) in [(1_usize, [0, 60, 120]), (2, [0, 60, 60 + HOUR])] {
            let what = format!("{by:?}, {lost} lost");
            let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
            let mut told = live(&bench, by, 3).await;
            told.after(60).await;
            let from = Instant::now();
            bench.world(restart);
            let mut left = lost;
            bench.meets(move |_, asks| {
                let loses = asks.is_time() && left > 0;
                left -= usize::from(loses);
                !loses
            });
            bench.announce(N);
            let last = expected[2];
            told.after(expected[lost] - 5).await;
            assert_eq!(told.all_told(3, 0), None, "{what}");
            // The last of them, one lost, says that the time stands.
            told.after(last + 40 - from.elapsed().as_secs()).await;
            told.all_told(3, 1);
            are_about(&alone(&bench, from), &expected, &what);
            assert!(told.all_are(is_subscribed), "{what}: {:?}", told.last());
            assert_eq!(
                told.updates
                    .iter()
                    .filter(|(_, update)| !is_subscribed(&update.state))
                    .count(),
                0,
                "{what}"
            );
            drop(told);
            bench.stop().await;
        }
    }
}

/// The read at the first subscription is lost: it goes again after a minute,
/// so a restart after that is told.
#[tokio::test(start_paused = true)]
async fn a_lost_first_reading_is_read_again() {
    for by in By::BOTH {
        let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
        let mut lost = false;
        bench.meets(move |_, asks| !asks.is_time() || std::mem::replace(&mut lost, true));
        let from = Instant::now();
        let mut told = live(&bench, by, 2).await;
        told.after(95).await;
        are_about(&alone(&bench, from), &[0, 60], &format!("{by:?}"));
        assert_eq!(told.all_told(2, 0), None, "{by:?}");
        // Two waits are over since the first, and the next is two minutes.
        bench.world(restart);
        bench.announce(N);
        told.after(90).await;
        told.all_told(2, 1);
        drop(told);
        bench.stop().await;
    }
}

/// While the time is left out, as the device has no such property, neither an
/// I-Am nor a call for a read of the points has it read. The next hourly read
/// is for all of them, and after that none goes until another comes.
#[tokio::test(start_paused = true)]
async fn a_cue_waits_for_the_hourly_read_while_the_time_is_left_out() {
    for (by, calls) in By::BOTH.map(|by| [(by, false), (by, true)]).concat() {
        let bench = Bench::start(vec![Unit::new(N)], Some(N), options()).await;
        let from = Instant::now();
        let mut told = live(&bench, by, 2).await;
        for _ in 0..20 {
            match calls {
                true => read_again(&told),
                false => bench.announce(N),
            }
            told.after(60).await;
        }
        let what = format!("{by:?}, calls: {calls}");
        assert_eq!(alone(&bench, from), [0], "{what}");
        told.after(3 * HOUR).await;
        are_about(&alone(&bench, from), &[0, HOUR], &what);
        drop(told);
        bench.stop().await;
    }
}

/// Acceptance: a device was silent for ten minutes and more and announces
/// itself, just after a probe. Its points are live within the spread of the
/// announcement, and not after the next probe a minute later, and are told of
/// its restart by then: from its first poll, or alone if it is read by
/// ReadProperty.
#[tokio::test(start_paused = true)]
async fn a_silent_device_that_announces_itself_is_live_at_once() {
    let cases = [
        (polls(), Rpm::Takes),
        (options(), Rpm::Takes),
        (options(), Rpm::Refuses),
    ];
    for by in By::BOTH {
        for (options, rpm) in cases.clone() {
            let what = format!("{by:?}, {rpm:?}, subscribes: {}", options.subscribe);
            let live = if options.subscribe {
                is_subscribed
            } else {
                is_polled
            };
            let unit = booted(1).with(|unit| unit.rpm = rpm);
            let bench = Bench::start(vec![unit], Some(N), options).await;
            bench.renews_together();
            let mut told = Told::new(&bench, by, 2);
            told.after(30).await;
            bench.world(|world| world.put(None));
            // What the polls don't ask, a renewal finds.
            told.after(900).await;
            assert!(!told.all_are(live), "{what}: {:?}", told.last());
            let second = Duration::from_secs(1);
            while bench.sent(Instant::now() - second).is_empty() {
                told.after(1).await;
            }
            bench.world(|world| {
                restart(world);
                world.put(Some(N));
            });
            bench.announce(N);
            told.after(11).await;
            assert!(told.all_are(live), "{what}: {:?}", told.last());
            told.all_told(2, 1);
            drop(told);
            bench.stop().await;
        }
    }
}

/// Acceptance: a device that answers nothing, but in whose name I-Ams come, is
/// asked for the time at the growing wait and not in between. After a single
/// one it is asked once, and again as soon as it has answered something else.
#[tokio::test(start_paused = true)]
async fn a_silent_device_is_read_at_the_growing_wait() {
    for (rpm, polled) in [
        (Rpm::Takes, true),
        (Rpm::Takes, false),
        (Rpm::Refuses, true),
        (Rpm::Refuses, false),
    ] {
        let what = format!("{rpm:?}, polled: {polled}");
        // No poll by ReadProperty asks for the time: a cue teaches it, and
        // the next wait is the second.
        let taught = polled && rpm == Rpm::Refuses;
        let unit = booted(1).with(|unit| unit.rpm = rpm);
        let chosen = if polled { polls() } else { options() };
        let bench = Bench::start(vec![unit], Some(N), chosen).await;
        bench.renews_together();
        let mut told = Told::new(&bench, By::Address, 2);
        told.after(5).await;
        if taught {
            bench.announce(N);
        }
        told.after(25).await;
        bench.world(|world| world.put(None));
        told.after(900).await;
        let from = Instant::now();
        for _ in 0..240 {
            bench.announce(N);
            told.after(5).await;
        }
        let expected = match taught {
            true => &[0, 120, 360, 660, 960][..],
            false => &[0, 60, 180, 420, 720, 1020],
        };
        are_about(&alone(&bench, from), expected, &what);
        // One more, and none for an hour.
        let from = Instant::now();
        told.after(300).await;
        bench.announce(N);
        told.after(HOUR).await;
        let read = alone(&bench, from);
        assert!((1..=2).contains(&read.len()), "{what}: {read:?}");
        assert!(read.iter().all(|at| *at <= 612), "{what}: {read:?}");
        // It is back, and says nothing of it: a probe finds that.
        bench.world(|world| {
            restart(world);
            world.put(Some(N));
        });
        let from = Instant::now();
        told.after(90).await;
        told.all_told(2, 1);
        let sent = bench.sent(from);
        let found = sent.iter().find(|went| !went.lost).unwrap().at;
        let after = told.restarts()[&1][0].0 - found;
        assert!(after <= Duration::from_secs(1), "{what}: {after:?}");
        drop(told);
        bench.stop().await;
    }
}

/// A silent device in whose name I-Ams come, and that answers again in the
/// middle of a long wait: the time is read as soon as it does. Points that name
/// their instance have only its proof asked meanwhile.
#[tokio::test(start_paused = true)]
async fn a_device_that_answers_again_is_read_at_once() {
    for by in By::BOTH {
        let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
        bench.renews_together();
        let mut told = Told::new(&bench, by, 2);
        told.after(30).await;
        bench.world(|world| world.put(None));
        told.after(900).await;
        let from = Instant::now();
        // The reads go at 0, 60, 180 and 420 s, so the next wait is 5 minutes.
        for _ in 0..90 {
            bench.announce(N);
            told.after(5).await;
        }
        let expected: &[u64] = match by {
            By::Address => &[0, 60, 180, 420],
            By::Instance => &[],
        };
        are_about(&alone(&bench, from), expected, &format!("{by:?}"));
        bench.world(|world| {
            restart(world);
            world.put(Some(N));
        });
        let from = Instant::now();
        told.after(90).await;
        let sent = bench.sent(from);
        let found = sent.iter().find(|went| !went.lost).unwrap().at;
        told.all_told(2, 1);
        let after = told.restarts()[&1][0].0 - found;
        assert!(after <= Duration::from_secs(1), "{by:?}: {after:?}");
        drop(told);
        bench.stop().await;
    }
}

/// An answer that says neither whether the points' device is there or not
/// gives nothing up: the cue is read again after the wait. The same for the
/// subscriptions that a restart has go again: they do as the pause ends.
#[tokio::test(start_paused = true)]
async fn an_unclear_proof_keeps_the_cue_and_the_debt() {
    let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
    let start = Instant::now();
    let mut told = live(&bench, By::Instance, 2).await;
    told.after(60).await;
    let from = Instant::now();
    bench.world(|world| {
        restart(world);
        world.unit(N).unclear = true;
    });
    bench.announce(N);
    told.after(20).await;
    assert_eq!(alone(&bench, from).len(), 1);
    assert_eq!(told.all_told(2, 0), None);
    bench.world(|world| world.unit(N).unclear = false);
    told.after(60).await;
    let restarted = told.all_told(2, 1).unwrap();
    assert_eq!(restarted.told_by, ToldBy::IAm);
    assert!(from - start > Duration::from_secs(60));
    drop(told);
    bench.stop().await;
}

/// A restart that a check finds in the pause after the first subscriptions, and
/// a check after that whose answer is lost, or whose proof is unclear: the
/// points are subscribed again as the pause ends.
#[tokio::test(start_paused = true)]
async fn a_lost_or_unclear_proof_in_the_pause_keeps_the_debt() {
    for unclear in [false, true] {
        let checked = WatchOptions {
            check_every: Some(Duration::from_secs(10)),
            ..options()
        };
        let unit = booted(1).with(|unit| unit.steady = true);
        let bench = Bench::start(vec![unit], Some(N), checked).await;
        let from = Instant::now();
        let mut told = live(&bench, By::Instance, 2).await;
        bench.world(restart);
        told.after(10).await;
        told.all_told(2, 1);
        let mut hidden = false;
        bench.meets(move |world, asks| {
            if matches!(asks, Asks::Batch(..)) && !std::mem::replace(&mut hidden, true) {
                world.unit(N).unclear = unclear;
                return unclear;
            }
            world.unit(N).unclear = false;
            true
        });
        let before = bench.count(from, is_subscribe);
        told.after(40).await;
        assert_eq!(bench.count(from, is_subscribe) - before, 2, "{unclear}");
        assert!(told.all_are(is_subscribed), "{unclear}: {:?}", told.last());
        drop(told);
        bench.stop().await;
    }
}

/// A point that is let go while the restart has it wait to be subscribed again
/// isn't.
#[tokio::test(start_paused = true)]
async fn a_point_let_go_in_the_pause_is_not_subscribed_again() {
    for by in By::BOTH {
        let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
        let mut told = live(&bench, by, 3).await;
        told.after(5).await;
        let from = Instant::now();
        bench.world(restart);
        bench.announce(N);
        told.after(12).await;
        told.all_told(3, 1);
        let gone = point_of(by.instance(), ai(3));
        assert_eq!(told.watch.control().remove([&gone]).unwrap(), 1);
        told.after(40).await;
        assert_eq!(bench.count(from, is_subscribe), 2, "{by:?}");
        drop(told);
        bench.stop().await;
    }
}

/// Points read for three properties each, all of them polled, but for the first
/// if one is `subscribed`.
pub(super) fn three_of_each(subscribed: bool) -> WatchOptions {
    let object = vec![
        PropertyIdentifier::PRESENT_VALUE,
        PropertyIdentifier::STATUS_FLAGS,
        PropertyIdentifier::UNITS,
    ];
    WatchOptions {
        reads: Reads {
            object,
            first: Vec::new(),
            name: false,
            ..polls().reads
        },
        subscribe: subscribed,
        max_subscriptions: subscribed.then_some(1),
        ..options()
    }
}

/// The device takes three properties at once, and its points are read for that
/// many: by requests that nothing else fits in, or by ReadProperty. No poll
/// asks for the time, however soon it is due, so an I-Am has it read alone.
/// Points are polled, but for the first if one is `subscribed`: that one has
/// taught the hub the time, and is subscribed again. Not here: a device that is
/// known by its address and leaves what is too large unanswered. As the question
/// which device it is goes alone after that, its request fits without the time,
/// and so that waits for the hourly read, as for any other whose request fits
/// only without it (in [`refused`](super::refused)).
async fn is_read_alone_where_no_poll_has_room((by, drops, subscribed): (By, bool, bool)) {
    let unit = booted(1).with(|unit| (unit.most, unit.drops, unit.steady) = (3, drops, true));
    let bench = Bench::start(vec![unit], Some(N), three_of_each(subscribed)).await;
    bench.renews_together();
    let mut told = Told::new(&bench, by, 2);
    told.after(600).await;
    if !subscribed {
        // The first reading only teaches the time.
        bench.announce(N);
        told.after(300).await;
    }
    assert_eq!(told.all_told(2, 0), None);
    for count in 1..=3 {
        let from = Instant::now();
        bench.world(restart);
        bench.announce(N);
        told.after(12).await;
        let restarted = told.all_told(2, count).unwrap();
        assert_eq!(restarted.told_by, ToldBy::IAm);
        let subscribes = bench.count(from, is_subscribe);
        assert_eq!(subscribes, usize::from(subscribed));
        told.after(300).await;
        let polls = bench.sent(from);
        assert!(polls.iter().all(|went| !went.timed), "no poll asks for it");
        are_about(
            &alone(&bench, from),
            &[0, 60],
            "for the I-Am and the change",
        );
    }
    drop(told);
    bench.stop().await;
}

const FULL: [(By, bool, bool); 6] = [
    (By::Address, false, false),
    (By::Instance, false, false),
    (By::Instance, true, false),
    (By::Address, false, true),
    (By::Instance, false, true),
    (By::Instance, true, true),
];

by_case!(is_read_alone_where_no_poll_has_room in FULL:
    too_large,
    too_large_of_an_instance,
    unanswered_of_an_instance,
    too_large_beside_a_subscription,
    too_large_of_an_instance_beside_a_subscription,
    unanswered_of_an_instance_beside_a_subscription,
);

/// A cue that comes while the time is out for the one before, read alone or in
/// the poll for a call, isn't served by that answer: the device restarted
/// after it gave that.
#[tokio::test(start_paused = true)]
async fn a_cue_while_the_time_is_out_is_not_served_by_it() {
    for by in By::BOTH {
        for called in [false, true] {
            let what = format!("{by:?}, called: {called}");
            let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
            let mut told = live(&bench, by, 2).await;
            told.after(60).await;
            bench.meets(|world, asks| {
                if world.timed || asks.is_time() {
                    world.turn.late = Duration::from_millis(800);
                }
                true
            });
            let from = Instant::now();
            match called {
                true => calls::read_again(&told),
                false => bench.announce(N),
            }
            let asks = |went: &Went| went.timed || went.asks.is_time();
            while !bench.sent(from).iter().any(asks) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let out = Instant::now();
            bench.world(restart);
            bench.announce(N);
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert!(bench.sent(out).is_empty(), "{what}: one answer is out");
            told.after(75).await;
            let restarted = told.all_told(2, 1).unwrap();
            assert_eq!(restarted.told_by, ToldBy::IAm, "{what}");
            drop(told);
            bench.stop().await;
        }
    }
}

/// An I-Am comes and the poll that was to serve it goes unanswered, as the
/// device is off. It is there still, but nothing goes for it: the probes look
/// for the device, and the time is told once that is back.
#[tokio::test(start_paused = true)]
async fn a_poll_that_a_silent_device_lost_has_nothing_read_alone() {
    for by in By::BOTH {
        let bench = Bench::start(vec![booted(1)], Some(N), polls()).await;
        let mut told = polled(&bench, by, 2).await;
        let from = Instant::now();
        while bench.sent(from).is_empty() {
            told.after(1).await;
        }
        let from = Instant::now();
        bench.announce(N);
        bench.world(|world| world.put(None));
        told.after(1200).await;
        assert!(bench.sent(from).iter().any(|went| went.timed), "{by:?}");
        assert!(alone(&bench, from).is_empty(), "{by:?}");
        bench.world(|world| {
            restart(world);
            world.put(Some(N));
        });
        told.after(120).await;
        told.all_told(2, 1);
        drop(told);
        bench.stop().await;
    }
}
