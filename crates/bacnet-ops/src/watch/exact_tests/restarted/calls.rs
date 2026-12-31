//! A call for a read of points finds a restart that nothing announced, also of
//! a hub that only subscribes (#3232).

use bacnet_types::enums::{ErrorClass, ErrorCode};

use super::super::super::hub::{Hub, Lifetime};
use super::super::super::test_cases::by_case;
use super::super::bench::Timed;
use super::cues::{alone, are_about};
use super::*;
use crate::device::test_bus::failure::Failure;

const HOUR: u64 = 3600;

/// A device that takes the reads as `rpm` says. By ReadProperty no poll says
/// which device answers, so the time is read alone after the call.
fn read_by(rpm: Rpm) -> Unit {
    booted(1).with(|unit| unit.rpm = rpm)
}

/// Read the points of `told` again, as a host asks for.
pub(super) fn read_again(told: &Told) {
    let points = told.watch.points();
    let control = told.watch.control();
    assert_eq!(control.read_again_of(&points).unwrap(), points.len());
}

/// Acceptance: every point is subscribed and no check goes. The device
/// restarts and nothing says so. The host has the points read again: each has
/// one update with a new count, and is subscribed again once.
async fn finds_a_restart(rpm: Rpm) {
    for by in By::BOTH {
        let what = format!("{by:?}, {rpm:?}");
        let bench = Bench::start(vec![read_by(rpm)], Some(N), options()).await;
        let mut told = live(&bench, by, 3).await;
        told.after(60).await;
        let from = Instant::now();
        bench.world(restart);
        told.after(60).await;
        assert_eq!(told.all_told(3, 0), None, "{what}");
        read_again(&told);
        let called = Instant::now();
        told.after(5).await;
        let restarted = told.all_told(3, 1).unwrap();
        assert_eq!(restarted.told_by, ToldBy::Poll, "{what}");
        let restarts = told.restarts();
        let mut soon = restarts.values().map(|told| told[0].0 - called);
        assert!(soon.all(|after| after <= Duration::from_secs(1)), "{what}");
        told.after(100).await;
        told.all_told(3, 1);
        assert_eq!(bench.count(from, is_subscribe), 3, "{what}");
        assert!(told.all_are(is_subscribed), "{what}: {:?}", told.last());
        drop(told);
        bench.stop().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_call_finds_a_restart_nothing_announced() {
    finds_a_restart(Rpm::Takes).await;
}

#[tokio::test(start_paused = true)]
async fn a_call_finds_a_restart_nothing_announced_by_read_property() {
    finds_a_restart(Rpm::Refuses).await;
}

/// Acceptance: without a restart the same calls subscribe nothing again, and
/// tell of none.
async fn subscribes_nothing(rpm: Rpm) {
    for by in By::BOTH {
        let what = format!("{by:?}, {rpm:?}");
        let bench = Bench::start(vec![read_by(rpm)], Some(N), options()).await;
        let mut told = live(&bench, by, 3).await;
        told.after(60).await;
        let from = Instant::now();
        for _ in 0..3 {
            read_again(&told);
            told.after(40).await;
        }
        assert_eq!(told.all_told(3, 0), None, "{what}");
        assert_eq!(bench.count(from, is_subscribe), 0, "{what}");
        assert!(told.since(from) >= 9, "{what}: they are read");
        drop(told);
        bench.stop().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_call_without_a_restart_subscribes_nothing() {
    subscribes_nothing(Rpm::Takes).await;
}

#[tokio::test(start_paused = true)]
async fn a_call_without_a_restart_subscribes_nothing_by_read_property() {
    subscribes_nothing(Rpm::Refuses).await;
}

/// The steps that [`month`] goes by.
const STEP: Duration = Duration::from_secs(600);

/// Thirty days go by, in steps that no renewal of [`by_the_hour`] misses.
async fn month() {
    for _ in 0..30 * 24 * HOUR / STEP.as_secs() {
        tokio::time::advance(STEP).await;
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// Subscriptions of an hour, each renewed more than a [`STEP`] before it ends.
fn by_the_hour() -> WatchOptions {
    WatchOptions {
        lifetime: Lifetime::new(3600).unwrap(),
        renewal_margin: STEP * 2,
        ..options()
    }
}

/// Acceptance: every point is subscribed and nothing is polled. Six restarts a
/// month apart, each with an I-Am or a call of the host's, are six for each
/// point, and the time is read twice for each: for that, and a minute later.
///
/// Six, as a time that changes the fifth time in a row is taken to move by
/// itself. The reading a minute later is all that ends such a row here, as
/// nothing asks for the time in the month between. That goes by in steps, whose
/// length is what the test takes: subscriptions of an hour let them be ten
/// minutes, and those of five minutes no more than 50 s (#3323).
async fn six_restarts_a_month_apart((by, rpm, calls): (By, Rpm, bool)) {
    let bench = Bench::start(vec![read_by(rpm)], Some(N), by_the_hour()).await;
    let mut told = live(&bench, by, 2).await;
    for count in 1..=6 {
        month().await;
        told.after(1).await;
        assert!(told.all_are(is_subscribed), "{:?}", told.last());
        let from = Instant::now();
        bench.world(restart);
        match calls {
            true => read_again(&told),
            false => bench.announce(N),
        }
        told.after(200).await;
        let restarted = told.all_told(2, count).unwrap();
        let told_by = if calls { ToldBy::Poll } else { ToldBy::IAm };
        assert_eq!(restarted.told_by, told_by);
        let sent = bench.sent(from);
        let asked = sent.iter().filter(|went| went.timed || went.asks.is_time());
        let asked: Vec<_> = asked.map(|went| went.at - from).collect();
        assert_eq!(asked.len(), 2, "{asked:?}");
        let minute = Duration::from_secs(60);
        let soon = minute..minute + Duration::from_secs(1);
        assert!(soon.contains(&(asked[1] - asked[0])), "{asked:?}");
    }
    drop(told);
    bench.stop().await;
}

const MONTHS: [(By, Rpm, bool); 6] = [
    (By::Address, Rpm::Takes, false),
    (By::Instance, Rpm::Takes, false),
    (By::Address, Rpm::Takes, true),
    (By::Instance, Rpm::Takes, true),
    (By::Address, Rpm::Refuses, true),
    (By::Instance, Rpm::Refuses, true),
];

by_case!(six_restarts_a_month_apart in MONTHS:
    announced,
    announced_of_an_instance,
    called,
    called_of_an_instance,
    called_by_read_property,
    called_of_an_instance_by_read_property,
);

/// Two hubs of one client share nothing of what they find: one polls, and
/// finds the restart, and the other only subscribes, and doesn't. A call to
/// that one with the same points finds it, and has them subscribed again.
#[tokio::test(start_paused = true)]
async fn a_call_on_another_hub_finds_the_restart_that_one_found() {
    for by in By::BOTH {
        let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
        let mut quiet = live(&bench, by, 2).await;
        let hub = Hub::new(bench.client.clone(), polls()).unwrap();
        let points = quiet.watch.points();
        let mut polling = Told {
            watch: hub.stream(points).unwrap(),
            updates: Vec::new(),
        };
        polling.after(25).await;
        quiet.after(30).await;
        let from = Instant::now();
        bench.world(restart);
        polling.after(15).await;
        polling.all_told(2, 1);
        quiet.after(60).await;
        assert_eq!(quiet.all_told(2, 0), None, "{by:?}");
        assert_eq!(bench.count(from, is_subscribe), 0, "{by:?}");
        read_again(&quiet);
        quiet.after(10).await;
        quiet.all_told(2, 1);
        assert_eq!(bench.count(from, is_subscribe), 2, "{by:?}");
        drop((polling, quiet));
        assert!(hub.shutdown(Duration::from_secs(60)).await);
        drop(hub);
        bench.stop().await;
    }
}

/// What became of the time in the poll for a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// The answer is lost, and the device never gave the time in a poll.
    Lost,
    /// The same, and it did.
    LostOnce,
    /// The device never did, and the read alone after that is lost too.
    LostTwice,
    /// The device takes no request with it but one for it alone.
    Refused,
    /// It takes no request for one of the points either.
    Failed,
}

/// The device restarts and nothing says so. The host has the points read again,
/// and that poll `ends` without the time. The call is a cue all the same: the
/// time is read alone after a wait, or by the hourly read if it is left out.
async fn is_kept_as_a_cue((by, ends): (By, Ends)) {
    let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
    let mut told = live(&bench, by, 3).await;
    if ends == Ends::LostOnce {
        read_again(&told);
    }
    told.after(60).await;
    let from = Instant::now();
    let mut left = match ends {
        Ends::Lost | Ends::LostOnce => 1,
        Ends::LostTwice => 2,
        Ends::Refused | Ends::Failed => 0,
    };
    bench.meets(move |world, asks| {
        let loses = left > 0 && (world.timed || asks.is_time());
        left -= u32::from(loses);
        !loses
    });
    bench.world(|world| {
        restart(world);
        let unit = world.unit(N);
        let error = Failure::Error(ErrorClass::DEVICE, ErrorCode::OTHER);
        match ends {
            Ends::Lost | Ends::LostOnce | Ends::LostTwice => {}
            Ends::Refused => unit.timed = Timed::Fails(error),
            Ends::Failed => {
                unit.missing.insert(3);
                unit.rpm = Rpm::AllOrNothing;
            }
        }
    });
    read_again(&told);
    told.after(50).await;
    let sent = bench.sent(from);
    assert_eq!(sent.iter().filter(|went| went.timed).count(), 1);
    assert_eq!(told.all_told(3, 0), None);
    let reads = match ends {
        Ends::Refused => vec![HOUR],
        Ends::Lost | Ends::LostOnce | Ends::Failed => vec![60],
        Ends::LostTwice => vec![60, 60 + HOUR],
    };
    let last = reads.last().unwrap();
    told.after(last - 55).await;
    assert_eq!(told.all_told(3, 0), None);
    told.after(80).await;
    let restarted = told.all_told(3, 1).unwrap();
    assert_eq!(restarted.told_by, ToldBy::Poll);
    let expected = [&reads[..], &[last + 60]].concat();
    are_about(&alone(&bench, from), &expected, "alone");
    told.after(300).await;
    let last = told.last();
    assert!(last[..2].iter().all(|update| is_subscribed(&update.state)));
    drop(told);
    bench.stop().await;
}

const ENDS: [(By, Ends); 10] = [
    (By::Address, Ends::Lost),
    (By::Instance, Ends::Lost),
    (By::Address, Ends::LostOnce),
    (By::Instance, Ends::LostOnce),
    (By::Address, Ends::LostTwice),
    (By::Instance, Ends::LostTwice),
    (By::Address, Ends::Refused),
    (By::Instance, Ends::Refused),
    (By::Address, Ends::Failed),
    (By::Instance, Ends::Failed),
];

by_case!(is_kept_as_a_cue in ENDS:
    lost,
    lost_of_an_instance,
    lost_once,
    lost_once_of_an_instance,
    lost_twice,
    lost_twice_of_an_instance,
    refused,
    refused_of_an_instance,
    failed,
    failed_of_an_instance,
);

/// A device that gives the time alone, and leaves each poll with it
/// unanswered. Nothing is polled but for a call, and one comes every ten
/// minutes: one an hour at most is lost, and each finds the restart before it,
/// by a read alone.
#[tokio::test(start_paused = true)]
async fn calls_lose_one_poll_an_hour_for_the_time() {
    for by in By::BOTH {
        let unit = booted(1).with(|unit| unit.timed = Timed::Ignores);
        let bench = Bench::start(vec![unit], Some(N), options()).await;
        let mut told = live(&bench, by, 2).await;
        told.after(60).await;
        let from = Instant::now();
        for count in 1..=12 {
            bench.world(restart);
            read_again(&told);
            // The longest wait between two reads alone.
            told.after(300).await;
            told.all_told(2, count);
            told.after(300).await;
        }
        let sent = bench.sent(from).into_iter().filter(|went| went.lost);
        let lost: Vec<_> = sent.map(|went| (went.at - from).as_secs()).collect();
        assert!(lost.len() == 2 && lost[1] > HOUR, "{by:?}: {lost:?}");
        drop(told);
        bench.stop().await;
    }
}

/// The polls are minutes apart and bring the time. The answer to one that goes
/// for a call is lost, and the device restarts with nothing to say so: the
/// next check or poll finds it, as one lost answer leaves the time where it is.
async fn is_found_by_the_next_poll_after_a_lost_call((by, checked, every): (By, bool, u64)) {
    let apart = Some(Duration::from_secs(every));
    let options = match checked {
        true => WatchOptions {
            check_every: apart,
            ..options()
        },
        false => WatchOptions {
            poll_every: apart.unwrap(),
            ..polls()
        },
    };
    let unit = booted(1).with(|unit| unit.steady = true);
    let bench = Bench::start(vec![unit], Some(N), options).await;
    bench.renews_together();
    let mut told = Told::new(&bench, by, 2);
    // One has brought it, and the next is due 100 s before the same again.
    told.after(every + 100).await;
    let mut lose = true;
    bench.meets(move |world, _| !(world.timed && std::mem::take(&mut lose)));
    let from = Instant::now();
    read_again(&told);
    told.after(130).await;
    let lost = bench.sent(from).iter().filter(|went| went.lost).count();
    assert_eq!(lost, 1, "the call's poll");
    bench.world(restart);
    // A poll counts from the last one, a check from the last of its point.
    let next = if checked { every - 100 } else { every };
    told.after(next - 130 - 5).await;
    assert_eq!(told.all_told(2, 0), None, "it was {next} s after the call");
    told.after(10).await;
    assert_eq!(told.all_told(2, 1).unwrap().told_by, ToldBy::Poll);
    drop(told);
    bench.stop().await;
}

const APART: [(By, bool, u64); 6] = [
    (By::Address, true, 300),
    (By::Instance, true, 300),
    (By::Address, true, 1800),
    (By::Instance, true, 1800),
    (By::Address, false, 300),
    (By::Instance, false, 300),
];

by_case!(is_found_by_the_next_poll_after_a_lost_call in APART:
    checked,
    checked_of_an_instance,
    checked_seldom,
    checked_seldom_of_an_instance,
    polled,
    polled_of_an_instance,
);

/// The points are subscribed and checked each 30 s, and the first poll goes
/// for a call and is lost with the time. The checks ask for it as well, so that
/// counts as any poll does: the device never gave the time in one, so it is left
/// out, and the call waits for the hourly read.
#[tokio::test(start_paused = true)]
async fn a_lost_poll_for_a_call_is_one_of_the_polls_where_others_go() {
    for by in By::BOTH {
        let checked = WatchOptions {
            check_every: Some(Duration::from_secs(30)),
            ..options()
        };
        let bench = Bench::start(vec![booted(1)], Some(N), checked).await;
        let mut told = live(&bench, by, 2).await;
        let mut lose = true;
        bench.meets(move |world, _| !(world.timed && std::mem::take(&mut lose)));
        let from = Instant::now();
        bench.world(restart);
        read_again(&told);
        told.after(HOUR - 60).await;
        assert_eq!(told.all_told(2, 0), None, "{by:?}");
        told.after(120).await;
        told.all_told(2, 1);
        assert_eq!(alone(&bench, from).len(), 1, "{by:?}");
        drop(told);
        bench.stop().await;
    }
}
