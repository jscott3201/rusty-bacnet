//! The time is known before the first cue (#3343): where no poll has it and no
//! subscription has read it, it is read alone once, right after the first poll
//! that is answered.

use bacnet_types::enums::{AbortReason, ObjectType, PropertyIdentifier};

use super::super::super::test_cases::by_case;
use super::super::bench::Timed;
use super::calls::read_again;
use super::cues::{alone, are_about, three_of_each};
use super::*;
use crate::device::test_bus::failure::Failure;

const HOUR: u64 = 3600;

/// How long two polls are apart, but for the hub's tick.
const EVERY: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(250);

/// Why no poll has the device's time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lacks {
    /// It takes no ReadPropertyMultiple.
    Service,
    /// It doesn't say which device it is.
    Name,
    /// Its requests are full with one point.
    Room,
    /// It finds the poll too large with the time, and not without it.
    Fit,
    /// An object of the points is gone, and it fails the poll with the time
    /// and without it.
    Object,
}

impl Lacks {
    fn unit(self) -> Unit {
        booted(1).with(|unit| match self {
            Self::Service => unit.rpm = Rpm::Refuses,
            Self::Name => unit.unnamed = true,
            Self::Room => unit.most = 3,
            Self::Fit => unit.timed = Timed::Fails(Failure::Abort(AbortReason::BUFFER_OVERFLOW)),
            Self::Object => {
                unit.missing = BTreeSet::from([3]);
                unit.rpm = Rpm::AllOrNothing;
            }
        })
    }

    fn options(self) -> WatchOptions {
        match self {
            Self::Room => three_of_each(false),
            _ => polls(),
        }
    }
}

/// Acceptance: every point is polled, and no poll has the time. It is read
/// alone once, after the first poll and once every point has its value, and no
/// later poll waits for that. So the first restart that the device announces is
/// told: at once, or with the hourly read if the time is left out.
async fn is_learnt_before_the_first_cue((by, lacks): (By, Lacks)) {
    let bench = Bench::start(vec![lacks.unit()], Some(N), lacks.options()).await;
    let from = Instant::now();
    let mut told = Told::new(&bench, by, 3);
    told.after(600).await;
    assert_eq!(told.all_told(3, 0), None);
    let sent = bench.sent(from);
    let mut times = sent.iter().filter(|went| went.asks.is_time());
    let read = times.next().expect("it is read alone").at;
    assert_eq!(times.count(), 0, "once");
    let answers = bench.answers(from);
    let had = |input| {
        answers
            .iter()
            .any(|(inputs, at)| *at <= read && inputs.contains(&input))
    };
    assert!((1..=3).all(had), "{answers:?}");
    let polls = answers.iter().filter(|(inputs, _)| inputs.contains(&1));
    let mut polls: Vec<_> = polls.map(|(_, at)| *at).collect();
    polls.dedup();
    // Before the first poll come the first reads.
    assert!(polls[1] <= read && read - polls[1] <= TICK, "{sent:?}");
    let mut apart = polls.windows(2).map(|two| two[1] - two[0]);
    assert!(apart.all(|apart| apart <= EVERY + TICK), "{polls:?}");
    let from = Instant::now();
    bench.world(restart);
    bench.announce(N);
    if lacks == Lacks::Fit {
        told.after(HOUR).await;
        assert_eq!(told.all_told(3, 1).unwrap().told_by, ToldBy::Poll);
    } else {
        told.after(12).await;
        assert_eq!(told.all_told(3, 1).unwrap().told_by, ToldBy::IAm);
        are_about(&alone(&bench, from), &[0], "for the I-Am");
    }
    drop(told);
    bench.stop().await;
}

const CASES: [(By, Lacks); 9] = [
    (By::Address, Lacks::Service),
    (By::Instance, Lacks::Service),
    (By::Address, Lacks::Name),
    (By::Address, Lacks::Room),
    (By::Instance, Lacks::Room),
    (By::Address, Lacks::Fit),
    (By::Instance, Lacks::Fit),
    (By::Address, Lacks::Object),
    (By::Instance, Lacks::Object),
];

by_case!(is_learnt_before_the_first_cue in CASES:
    by_read_property,
    by_read_property_of_an_instance,
    unnamed,
    without_room,
    without_room_of_an_instance,
    too_large,
    too_large_of_an_instance,
    failing,
    failing_of_an_instance,
);

/// That read is lost: it goes again after a minute, and an hour later if that
/// is lost too. A restart after that is told.
#[tokio::test(start_paused = true)]
async fn a_lost_first_reading_goes_again() {
    for (by, lacks) in CASES[..3].iter().copied() {
        for losses in [1, 2] {
            let what = format!("{by:?}, {lacks:?}, {losses}");
            let bench = Bench::start(vec![lacks.unit()], Some(N), polls()).await;
            let mut left = losses;
            bench.meets(move |_, asks| {
                let loses = asks.is_time() && left > 0;
                left -= u32::from(loses);
                !loses
            });
            let from = Instant::now();
            let mut told = Told::new(&bench, by, 2);
            let reads = match losses {
                1 => vec![10, 70],
                _ => vec![10, 70, 70 + HOUR],
            };
            told.after(reads.last().unwrap() + 30).await;
            are_about(&alone(&bench, from), &reads, &what);
            assert_eq!(told.all_told(2, 0), None, "{what}");
            told.after(300).await;
            bench.world(restart);
            bench.announce(N);
            told.after(12).await;
            told.all_told(2, 1);
            drop(told);
            bench.stop().await;
        }
    }
}

/// The polls fit only without the time. It is read alone right after the first,
/// and stays out of the polls for the hour all the same: one an hour fails for
/// it, and no more. If that first reading is lost, it goes again after the wait
/// and not with the hour.
#[tokio::test(start_paused = true)]
async fn the_first_reading_has_no_other_poll_too_large() {
    for by in By::BOTH {
        for loses in [false, true] {
            let what = format!("{by:?}, loses: {loses}");
            let bench = Bench::start(vec![Lacks::Fit.unit()], Some(N), polls()).await;
            let from = Instant::now();
            let mut lose = loses;
            bench.meets(move |_, asks| !(asks.is_time() && std::mem::take(&mut lose)));
            let mut told = Told::new(&bench, by, 2);
            told.after(2 * HOUR + 100).await;
            let sent = bench.sent(from).into_iter();
            let failed = sent.filter(|went| went.timed && !went.asks.is_time());
            let failed: Vec<_> = failed.map(|went| (went.at - from).as_secs()).collect();
            let reads = alone(&bench, from);
            match loses {
                false => {
                    are_about(&failed, &[10, 10 + HOUR, 20 + 2 * HOUR], &what);
                    are_about(&reads, &[10, 10 + HOUR, 10 + 2 * HOUR], &what);
                }
                true => are_about(&reads, &[10, 70, 80 + HOUR], &what),
            }
            drop(told);
            bench.stop().await;
        }
    }
}

/// The first poll goes for a call, and for half a minute the device answers
/// nothing that asks for the time. The read alone after that waits as for any
/// call, and doesn't go right after the poll to be lost too: so the time is
/// learnt, and the first restart that is announced is told.
#[tokio::test(start_paused = true)]
async fn after_a_lost_call_the_first_reading_waits() {
    for by in By::BOTH {
        let every = WatchOptions {
            poll_every: Duration::from_secs(300),
            ..polls()
        };
        let bench = Bench::start(vec![booted(1)], Some(N), every).await;
        let mut told = Told::new(&bench, by, 2);
        told.after(100).await;
        let from = Instant::now();
        bench.meets(move |world, asks| {
            let about = world.timed || asks.is_time();
            !about || from.elapsed() > Duration::from_secs(30)
        });
        read_again(&told);
        told.after(100).await;
        are_about(&alone(&bench, from), &[60], &format!("{by:?}"));
        bench.world(restart);
        bench.announce(N);
        // Two minutes after that read, the second wait.
        told.after(90).await;
        assert_eq!(told.all_told(2, 1).unwrap().told_by, ToldBy::IAm);
        drop(told);
        bench.stop().await;
    }
}

/// One of three points is subscribed, and the others are polled: the first
/// subscription and the first poll have it read once between them.
#[tokio::test(start_paused = true)]
async fn it_is_read_once_beside_a_subscription() {
    for by in By::BOTH {
        let capped = WatchOptions {
            max_subscriptions: Some(1),
            ..options()
        };
        let unit = booted(1).with(|unit| unit.rpm = Rpm::Refuses);
        let bench = Bench::start(vec![unit], Some(N), capped).await;
        let from = Instant::now();
        let mut told = Told::new(&bench, by, 3);
        told.after(300).await;
        assert_eq!(alone(&bench, from).len(), 1, "{by:?}");
        drop(told);
        bench.stop().await;
    }
}

/// The client's table names no device at the address, or one that isn't there
/// any more. The device names itself when it is asked, and its own time is read
/// before the first cue all the same: after the first poll, or the first
/// subscription.
#[tokio::test(start_paused = true)]
async fn it_is_learnt_of_the_device_that_is_there() {
    for said in [None, Some(OTHER)] {
        for options in [polls(), options()] {
            let what = format!("{said:?}, subscribes: {}", options.subscribe);
            let unit = Lacks::Service.unit();
            let bench = Bench::start(vec![unit], said, options).await;
            let from = Instant::now();
            let mut told = Told::new(&bench, By::Address, 2);
            told.after(100).await;
            let time = PropertyIdentifier::TIME_OF_DEVICE_RESTART;
            let own = Asks::Value(oid(ObjectType::DEVICE, N), time);
            let own = bench.count(from, |asks| *asks == own);
            assert_eq!(own, 1, "{what}");
            bench.world(restart);
            bench.announce(N);
            told.after(12).await;
            assert_eq!(told.all_told(2, 1).unwrap().told_by, ToldBy::IAm, "{what}");
            drop(told);
            bench.stop().await;
        }
    }
}
