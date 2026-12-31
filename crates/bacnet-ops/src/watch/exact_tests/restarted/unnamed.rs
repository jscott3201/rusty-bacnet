//! A device that takes ReadPropertyMultiple and doesn't say which device it is
//! (#3343): the error that a poll has for its time, asked of the wildcard
//! instance as the question is, says nothing of the time.

use super::super::super::test_cases::by_case;
use super::calls::read_again;
use super::cues::{alone, are_about};
use super::*;

const HOUR: u64 = 3600;

/// How the points are watched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Polled,
    Subscribed,
    /// And read each 30 s.
    Checked,
    /// One of the two, and the other is polled.
    Both,
}

impl Way {
    const ALL: [Self; 4] = [Self::Polled, Self::Subscribed, Self::Checked, Self::Both];

    fn options(self) -> WatchOptions {
        match self {
            Self::Polled => polls(),
            Self::Subscribed => options(),
            Self::Checked => WatchOptions {
                check_every: Some(Duration::from_secs(30)),
                ..options()
            },
            Self::Both => WatchOptions {
                max_subscriptions: Some(1),
                ..options()
            },
        }
    }
}

/// What tells the hub to look.
#[derive(Debug, Clone, Copy)]
enum Cue {
    Says(Says),
    Call,
}

/// Acceptance: the device restarts after each of these waits, in seconds, with
/// its `cue`, and each restart is told: within the spread of an announcement, or
/// at once for a call. The polls ask again which device it is once an hour, and
/// it refuses them the time beside that.
async fn each_restart_is_told_at_once((cue, waits): (Cue, &[u64])) {
    for way in Way::ALL {
        let what = format!("{way:?}, {cue:?}");
        let unit = booted(1).with(|unit| (unit.unnamed, unit.steady) = (true, true));
        let bench = Bench::start(vec![unit], Some(N), way.options()).await;
        bench.renews_together();
        let begun = Instant::now();
        let mut told = Told::new(&bench, By::Address, 2);
        for (count, wait) in (1..).zip(waits) {
            told.after(*wait).await;
            bench.world(restart);
            let soon = match cue {
                Cue::Says(says) => {
                    says.send(&bench);
                    12
                }
                Cue::Call => {
                    read_again(&told);
                    1
                }
            };
            told.after(soon).await;
            assert_eq!(told.restarts()[&1].len() as u64, count, "{what}");
            told.all_told(2, count);
        }
        let polls = bench.sent(begun).into_iter().filter(|went| went.timed);
        let hours = usize::try_from(begun.elapsed().as_secs() / HOUR).unwrap();
        assert!(polls.count() <= hours + 1, "{what}");
        drop(told);
        bench.stop().await;
    }
}

/// Twelve, ten minutes apart.
const OFTEN: &[u64] = &[600; 12];
/// By whenever the question went last.
const SELDOM: &[u64] = &[3000, 3700, 5400];

const CASES: [(Cue, &[u64]); 6] = [
    (Cue::Says(Says::IAm), OFTEN),
    (Cue::Says(Says::Restarted), OFTEN),
    (Cue::Call, OFTEN),
    (Cue::Says(Says::IAm), SELDOM),
    (Cue::Says(Says::Restarted), SELDOM),
    (Cue::Call, SELDOM),
];

by_case!(each_restart_is_told_at_once in CASES:
    announced,
    notified,
    called,
    announced_seldom,
    notified_seldom,
    called_seldom,
);

/// Acceptance: one that has no such property either is asked for it alone once
/// an hour and no more, whatever says that it restarted.
async fn without_the_property_it_is_asked_once_an_hour(way: Way) {
    for cues in [false, true] {
        let unit = Unit::new(N).with(|unit| (unit.unnamed, unit.steady) = (true, true));
        let bench = Bench::start(vec![unit], Some(N), way.options()).await;
        bench.renews_together();
        let from = Instant::now();
        let mut told = Told::new(&bench, By::Address, 2);
        for _ in 0..30 {
            if cues {
                bench.announce(N);
            }
            told.after(360).await;
        }
        // Before the first cue: with the first subscription, or poll.
        let first = if way == Way::Polled { 10 } else { 0 };
        let hourly = [first, first + HOUR, first + 2 * HOUR];
        let expected = if cues { &hourly[..] } else { &hourly[..1] };
        let what = format!("{way:?}, cues: {cues}");
        are_about(&alone(&bench, from), expected, &what);
        drop(told);
        bench.stop().await;
    }
}

const WAYS: [Way; 4] = Way::ALL;

by_case!(without_the_property_it_is_asked_once_an_hour in WAYS:
    polled,
    subscribed,
    checked,
    both,
);

/// Acceptance, where an answer is lost: the device leaves one poll that asks the
/// question unanswered, the next one after an announcement, or the `hourly` one.
/// Each restart that it announces is told all the same: the first after the
/// wait, if it was that poll's, and the others at once.
async fn a_lost_poll_with_the_question_silences_none((way, hourly): (Way, bool)) {
    let unit = booted(1).with(|unit| (unit.unnamed, unit.steady) = (true, true));
    let bench = Bench::start(vec![unit], Some(N), way.options()).await;
    bench.renews_together();
    let begun = Instant::now();
    let (from, first) = match hourly {
        true => (HOUR / 2, HOUR + 100),
        false => (0, 100),
    };
    let mut lose = true;
    bench.meets(move |world, _| {
        let due = world.timed && begun.elapsed() >= Duration::from_secs(from);
        !(due && std::mem::take(&mut lose))
    });
    let mut told = Told::new(&bench, By::Address, 2);
    told.after(first).await;
    for count in 1..=3 {
        bench.world(restart);
        bench.announce(N);
        let waits = !hourly && count == 1;
        told.after(if waits { 80 } else { 12 }).await;
        let restarted = told.all_told(2, count).unwrap();
        assert_eq!(restarted.told_by, ToldBy::IAm);
        told.after(200).await;
    }
    let lost = bench.sent(begun).iter().filter(|went| went.lost).count();
    assert_eq!(lost, 1, "the poll with the question");
    drop(told);
    bench.stop().await;
}

const LOST: [(Way, bool); 4] = [
    (Way::Polled, false),
    (Way::Polled, true),
    (Way::Checked, true),
    (Way::Both, true),
];

by_case!(a_lost_poll_with_the_question_silences_none in LOST:
    next_polled,
    hourly_polled,
    hourly_checked,
    hourly_both,
);

/// Each poll that asks the question is lost, and the device has no such property
/// either. Whatever says that it restarted, it is still asked alone once an hour
/// and no more.
async fn lost_polls_have_the_property_asked_no_more_often(way: Way) {
    let unit = Unit::new(N).with(|unit| (unit.unnamed, unit.steady) = (true, true));
    let bench = Bench::start(vec![unit], Some(N), way.options()).await;
    bench.renews_together();
    bench.meets(|world, asks| !world.timed || asks.is_time());
    let from = Instant::now();
    let mut told = Told::new(&bench, By::Address, 2);
    // Three hours and a quarter: the first poll is lost within one hour.
    for _ in 0..13 {
        bench.announce(N);
        told.after(900).await;
    }
    let reads = alone(&bench, from);
    let mut hours = reads.windows(2).map(|two| two[1] - two[0]);
    let hourly = hours.all(|apart| apart >= HOUR - 1);
    assert!(hourly && reads.len() >= 3, "{reads:?}");
    drop(told);
    bench.stop().await;
}

const POLLED: [Way; 2] = [Way::Polled, Way::Checked];

by_case!(lost_polls_have_the_property_asked_no_more_often in POLLED:
    lost_polled,
    lost_checked,
);

/// The device has no such property and doesn't say which it is, and then does
/// both, as one that was still starting. Once a poll had the time, a restart
/// that it announces is told at once, and not with the next poll, minutes later.
#[tokio::test(start_paused = true)]
async fn once_it_gave_the_time_a_cue_has_it_read_again() {
    let every = WatchOptions {
        poll_every: Duration::from_secs(300),
        ..polls()
    };
    let unit = Unit::new(N).with(|unit| (unit.unnamed, unit.steady) = (true, true));
    let bench = Bench::start(vec![unit], Some(N), every).await;
    let from = Instant::now();
    let mut told = Told::new(&bench, By::Address, 2);
    told.after(320).await;
    are_about(&alone(&bench, from), &[300], "it has none");
    bench.world(|world| {
        let unit = world.unit(N);
        (unit.unnamed, unit.restarted) = (false, Some(Since::Number(1)));
    });
    bench.announce(N);
    told.after(300).await;
    assert_eq!(told.all_told(2, 0), None);
    assert_eq!(alone(&bench, from).len(), 1, "the poll had it");
    bench.world(restart);
    bench.announce(N);
    told.after(12).await;
    assert_eq!(told.all_told(2, 1).unwrap().told_by, ToldBy::IAm);
    drop(told);
    bench.stop().await;
}
