//! Devices that don't give the time, or not beside anything else: no poll of
//! them is lost for it, and they are asked once an hour.

use bacnet_types::enums::{AbortReason, ErrorClass, ErrorCode, PropertyIdentifier};

use super::super::bench::{Site, Timed, here};
use super::cues::{alone, are_about, three_of_each};
use super::*;
use crate::device::test_bus::failure::Failure;

const HOUR: u64 = 3600;

/// How long two polls are apart, but for the hub's tick.
const EVERY: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(250);

/// Requests that are sent once, and the client's own timers.
const SITES: [Site; 2] = [
    Site {
        timeout: Duration::from_secs(3),
        ..Site::QUICK
    },
    Site {
        timeout: Duration::from_secs(6),
        retries: 3,
        ..Site::QUICK
    },
];

const FAILS: Timed = Timed::Fails(Failure::Error(ErrorClass::DEVICE, ErrorCode::OTHER));
const TOO_LARGE: Timed = Timed::Fails(Failure::Abort(AbortReason::BUFFER_OVERFLOW));

/// Whether `went` asks for the time, in a poll or alone.
fn asks_time(went: &Went) -> bool {
    went.timed || went.asks.is_time()
}

/// When the asks for the time were, but for what the client sent again within
/// a minute.
fn asks(sent: &[Went]) -> Vec<Instant> {
    let mut asks: Vec<Instant> = Vec::new();
    for went in sent.iter().filter(|went| asks_time(went)) {
        let minute = Duration::from_secs(60);
        if asks.last().is_none_or(|last| went.at - *last > minute) {
            asks.push(went.at);
        }
    }
    asks
}

/// Those of `sent` that ask for the values of so many points at once: what
/// was lost is asked again point by point.
fn whole(sent: &[Went], points: usize) -> Vec<&Went> {
    let whole = sent.iter();
    let whole = whole.filter(|went| went.asks.inputs().len() == points);
    whole.collect()
}

/// Device [`N`] takes a request for its time as `unit` says. For three hours
/// it is polled in full, and asked for the time once an hour. No point is ever
/// unreachable, and `late` polls are late, by one budget of the client. After
/// the first poll each is one request, that says which device answers. One that
/// `may_give` it alone is asked so with the first poll as well.
async fn is_asked_once_an_hour(unit: Unit, late: usize, may_give: bool) {
    for by in By::BOTH {
        for site in SITES {
            let what = format!("{by:?}, {site:?}, {:?}", unit.timed);
            let bench = Bench::start_at(site, vec![unit.clone()], Some(N), polls()).await;
            let from = Instant::now();
            let mut told = Told::new(&bench, by, 3);
            told.after(3 * HOUR + 300).await;
            let polled = |(_, update): &(_, Update)| is_polled(&update.state);
            assert!(told.updates.iter().all(polled), "{what}");
            assert_eq!(told.all_told(3, 0), None, "{what}");
            let sent = bench.sent(from);
            // In the first poll, and alone each hour after that.
            let asks = asks(&sent);
            assert_eq!(asks.len(), 4, "{what}: {asks:?}");
            let start = bench
                .sent(from)
                .into_iter()
                .take_while(|went| went.at < asks[1]);
            let alone = start.filter(|went| went.asks.is_time()).count();
            assert_eq!(alone > 0, may_give, "{what}: {alone}");
            for two in asks.windows(2) {
                let hour = Duration::from_secs(HOUR);
                let apart = two[1] - two[0];
                assert!((hour..hour + 6 * EVERY).contains(&apart), "{what}");
            }
            let apart = bench.answers(from);
            let apart = apart.windows(2).map(|two| two[1].1 - two[0].1);
            let budget = site.timeout * (u32::from(site.retries) + 1);
            let slow: Vec<_> = apart.filter(|apart| *apart > EVERY + TICK).collect();
            assert_eq!(slow.len(), late, "{what}: {slow:?}");
            assert!(slow.iter().all(|apart| *apart <= EVERY + budget + TICK));
            let settled = asks[0] + budget + 3 * EVERY;
            let sent = bench.sent(settled);
            let polls = whole(&sent, 3);
            assert!(polls.iter().all(|went| by.is_poll(went)), "{what}");
            assert_eq!(polls.len(), bench.answers(settled).len(), "{what}");
            drop(told);
            bench.stop().await;
        }
    }
}

/// Acceptance: a device without the property answers it with an error.
#[tokio::test(start_paused = true)]
async fn a_device_that_refuses_the_time_is_polled_in_full_and_asked_once_an_hour() {
    is_asked_once_an_hour(Unit::new(N), 0, false).await;
}

/// A device whose time takes both requests so, in a poll and alone.
fn whose_time(timed: Timed) -> Unit {
    booted(1).with(|unit| (unit.timed, unit.time_alone) = (timed, timed))
}

/// Acceptance: one that leaves each request for it unanswered costs one poll
/// that is late.
#[tokio::test(start_paused = true)]
async fn a_device_that_ignores_the_time_is_late_once() {
    is_asked_once_an_hour(whose_time(Timed::Ignores), 1, false).await;
}

/// Acceptance: one that fails each request for it whole costs none.
#[tokio::test(start_paused = true)]
async fn a_device_that_fails_with_the_time_is_never_late() {
    is_asked_once_an_hour(whose_time(FAILS), 0, true).await;
}

/// Acceptance: nor does one that finds each too large.
#[tokio::test(start_paused = true)]
async fn a_device_that_finds_the_time_too_large_is_never_late() {
    is_asked_once_an_hour(whose_time(TOO_LARGE), 0, true).await;
}

/// Acceptance: a device that doesn't take the time in a request, as an error
/// says or that it is too large, or no answer: only the time leaves the polls.
/// All the points are in one request still, as nothing is learnt of its size,
/// and the next poll has the question which device answers, or the proof. By
/// the address that is the one after if the request went unanswered: the
/// question goes alone before.
#[tokio::test(start_paused = true)]
async fn a_request_that_had_the_time_teaches_no_split() {
    let reads = super::super::super::hub::Reads {
        object: vec![
            PropertyIdentifier::PRESENT_VALUE,
            PropertyIdentifier::STATUS_FLAGS,
        ],
        first: Vec::new(),
        name: false,
        ..polls().reads
    };
    for by in By::BOTH {
        for timed in [FAILS, TOO_LARGE, Timed::Ignores] {
            for answered in [false, true] {
                let what = format!("{by:?}, {timed:?}, answered before: {answered}");
                let reads = reads.clone();
                let options = WatchOptions { reads, ..polls() };
                let unit = match answered {
                    true => booted(1),
                    false => whose_time(timed),
                };
                let bench = Bench::start(vec![unit], Some(N), options).await;
                let mut told = Told::new(&bench, by, 16);
                told.after(if answered { 25 } else { 5 }).await;
                let from = Instant::now();
                bench.world(|world| world.unit(N).timed = timed);
                told.after(120).await;
                let sent = bench.sent(from);
                let polls = whole(&sent, 16);
                let ignored = timed == Timed::Ignores;
                let with = if ignored && answered { 2 } else { 1 };
                assert!(polls[..with].iter().all(|went| went.timed), "{what}");
                assert!(polls[with..].iter().all(|went| !went.timed), "{what}");
                // One a poll, and one more if the device fails that.
                let count = if ignored { 12 } else { 13 };
                assert_eq!(polls.len(), count, "{what}");
                let unasked = polls.iter().filter(|went| !by.is_poll(went)).count();
                let alone = ignored && by == By::Address;
                assert!(unasked <= usize::from(alone), "{what}: {unasked}");
                assert_eq!(bench.client.rpm_limit(&here()), None, "{what}");
                assert!(told.all_are(is_polled), "{what}: {:?}", told.last());
                drop(told);
                bench.stop().await;
            }
        }
    }
}

/// Acceptance: a device that gave the time loses one poll, as one that
/// restarts does: the next asks for it, and for the question or the proof, all
/// the same.
#[tokio::test(start_paused = true)]
async fn one_lost_poll_leaves_the_time_in_the_next() {
    for by in By::BOTH {
        // At 2, no test loses the first probe too: #3272 changes what goes then.
        for silent_after in [1, 2] {
            let what = format!("{by:?}, {silent_after}");
            let options = WatchOptions {
                silent_after,
                ..polls()
            };
            let bench = Bench::start(vec![booted(1)], Some(N), options).await;
            let mut told = polled(&bench, by, 3).await;
            let from = Instant::now();
            let mut lost = false;
            bench.meets(move |world, _| {
                if world.timed && !lost {
                    lost = true;
                    restart(world);
                    return false;
                }
                true
            });
            told.after(60).await;
            let sent = bench.sent(from);
            let polls = whole(&sent, 3);
            assert!(polls.iter().all(|went| by.is_poll(went)), "{what}");
            assert!(polls[0].lost && !polls[1].lost, "{what}: {sent:?}");
            assert!(polls.iter().all(|went| went.timed), "{what}: {sent:?}");
            assert!(polls.len() >= 5, "{what}: {sent:?}");
            let when = polls[1].answered.unwrap();
            told.all_told(3, 1);
            for told in told.restarts().values() {
                assert!(told[0].0 - when < TICK, "{what}: {told:?}");
            }
            let polled = |(_, update): &(_, Update)| is_polled(&update.state);
            assert!(told.updates.iter().all(polled), "{what}");
            drop(told);
            bench.stop().await;
        }
    }
}

/// A device that gave the time before takes no request with it for a while,
/// and restarts in that time. It is asked alone after an hour: that is compared
/// with the time known before, and tells of the restart. Then the polls ask for
/// it again.
#[tokio::test(start_paused = true)]
async fn a_restart_while_the_time_is_left_out_is_told_by_the_hourly_read() {
    for by in By::BOTH {
        for timed in [FAILS, TOO_LARGE, Timed::Ignores] {
            let what = format!("{by:?}, {timed:?}");
            let bench = Bench::start(vec![booted(1)], Some(N), polls()).await;
            let mut told = polled(&bench, by, 3).await;
            let from = Instant::now();
            bench.world(|world| world.unit(N).timed = timed);
            told.after(60).await;
            bench.world(|world| {
                restart(world);
                world.unit(N).timed = Timed::Takes;
            });
            told.after(HOUR - 120).await;
            assert_eq!(told.all_told(3, 0), None, "{what}");
            told.after(120).await;
            let restarted = told.all_told(3, 1).unwrap();
            assert_eq!(restarted.told_by, ToldBy::Poll, "{what}");
            let sent = bench.sent(from);
            let alone = sent.iter().position(|went| went.asks.is_time()).unwrap();
            let mut after = sent[alone + 1..].iter();
            let first = after.find(|went| by.is_poll(went)).unwrap();
            assert!(first.timed, "{what}: {first:?}");
            drop(told);
            bench.stop().await;
        }
    }
}

/// The device takes four properties at once, and a poll's first request has
/// three and the time: that fits only without it. So the time is left out, by
/// the address and by the instance, whether the device leaves the larger one
/// unanswered or finds it too large (`drops`), with a point `subscribed` or
/// none. An I-Am has nothing read then, and two restarts that are announced
/// within the hour are told as one, by the hourly read.
#[tokio::test(start_paused = true)]
async fn a_request_that_fits_only_without_the_time_has_a_cue_wait_for_the_hourly_read() {
    for by in By::BOTH {
        for (drops, subscribed) in [(true, false), (true, true), (false, true)] {
            let what = format!("{by:?}, drops: {drops}, subscribed: {subscribed}");
            let unit =
                booted(1).with(|unit| (unit.most, unit.drops, unit.steady) = (4, drops, true));
            let bench = Bench::start(vec![unit], Some(N), three_of_each(subscribed)).await;
            bench.renews_together();
            let mut told = Told::new(&bench, by, 2);
            // The first hourly read teaches the time, if nothing did before.
            told.after(HOUR + 120).await;
            assert_eq!(told.all_told(2, 0), None, "{what}");
            let from = Instant::now();
            for _ in 0..2 {
                bench.world(restart);
                bench.announce(N);
                told.after(1200).await;
                assert_eq!(told.all_told(2, 0), None, "{what}");
            }
            assert!(alone(&bench, from).is_empty(), "{what}");
            assert!(bench.sent(from).iter().all(|went| !went.timed), "{what}");
            told.after(1200).await;
            let restarted = told.all_told(2, 1).unwrap();
            assert_eq!(restarted.told_by, ToldBy::Poll, "{what}");
            assert_eq!(alone(&bench, from).len(), 1, "{what}");
            let live = |state: &State| is_polled(state) || is_subscribed(state);
            assert!(told.all_are(live), "{what}: {:?}", told.last());
            drop(told);
            bench.stop().await;
        }
    }
}

/// The hourly read of a device that refused the time goes unanswered. That
/// may be one lost answer, so it goes once more after a minute; if that is lost
/// too, after another hour.
#[tokio::test(start_paused = true)]
async fn a_lost_hourly_read_goes_once_more() {
    for by in By::BOTH {
        for losses in [1, 2] {
            let what = format!("{by:?}, {losses}");
            let bench = Bench::start(vec![Unit::new(N)], Some(N), polls()).await;
            let start = Instant::now();
            let mut told = polled(&bench, by, 3).await;
            let mut left = losses;
            bench.meets(move |_, asks| {
                let loses = asks.is_time() && left > 0;
                left -= u32::from(loses);
                !loses
            });
            told.after(2 * HOUR + 600).await;
            let sent = bench.sent(start + 2 * EVERY);
            let alone = sent.iter().filter(|went| went.asks.is_time());
            let alone: Vec<_> = alone.map(|went| (went.at - start).as_secs()).collect();
            let at = |seconds: u64| seconds..seconds + 30;
            let last = at(2 * HOUR + if losses == 1 { 70 } else { 80 });
            let expected = [at(HOUR), at(HOUR + 60), last];
            assert_eq!(alone.len(), 3, "{what}: {alone:?}");
            let mut both = expected.iter().zip(&alone);
            assert!(
                both.all(|(range, at)| range.contains(at)),
                "{what}: {alone:?}"
            );
            drop(told);
            bench.stop().await;
        }
    }
}

/// An object of the points is gone, and the device fails each request for it
/// whole. The time isn't why: the next poll goes without it, and an announced
/// restart is told all the same. As the object is back, the time is in the
/// polls again once one was answered whole.
#[tokio::test(start_paused = true)]
async fn a_poll_that_fails_without_the_time_too_only_sets_it_aside() {
    for by in By::BOTH {
        let unit = booted(1).with(|unit| (unit.steady, unit.rpm) = (true, Rpm::AllOrNothing));
        let bench = Bench::start(vec![unit], Some(N), polls()).await;
        let mut told = polled(&bench, by, 3).await;
        let from = Instant::now();
        bench.world(|world| world.unit(N).missing = BTreeSet::from([3]));
        told.after(300).await;
        let timed = |from| {
            let sent = bench.sent(from).into_iter();
            sent.filter(|went| went.timed).count()
        };
        assert_eq!(timed(from), 1, "{by:?}: it costs one request");
        for count in 1..=2 {
            let from = Instant::now();
            bench.world(restart);
            bench.announce(N);
            told.after(300).await;
            let restarted = told.all_told(3, count).unwrap();
            assert_eq!(restarted.told_by, ToldBy::IAm, "{by:?}");
            are_about(&alone(&bench, from), &[0, 60], &format!("{by:?}"));
            assert_eq!(timed(from), 0, "{by:?}");
        }
        let from = Instant::now();
        bench.world(|world| world.unit(N).missing.clear());
        while timed(from) == 0 {
            told.after(1).await;
            assert!(from.elapsed() < Duration::from_secs(HOUR), "{by:?}");
        }
        let sent = bench.sent(from);
        let polls: Vec<_> = sent.iter().filter(|went| by.is_poll(went)).collect();
        let asked: Vec<_> = polls.iter().map(|went| went.timed).collect();
        assert_eq!(asked, [false, true], "{by:?}: {polls:?}");
        bench.world(restart);
        told.after(12).await;
        let restarted = told.all_told(3, 3).unwrap();
        assert_eq!(restarted.told_by, ToldBy::Poll, "{by:?}");
        assert!(alone(&bench, from).is_empty(), "{by:?}");
        drop(told);
        bench.stop().await;
    }
}

/// The points ask for more than the device gives at once, so it finds each
/// poll too large, with the time and without it, and they are read one by one.
/// Only the first poll asks for the time, so none costs a request more for it.
/// It is read alone for an I-Am, and an hour after its last answer.
#[tokio::test(start_paused = true)]
async fn a_device_whose_polls_are_too_large_gives_the_time_alone() {
    for by in By::BOTH {
        let unit = booted(1).with(|unit| (unit.steady, unit.most) = (true, 20));
        let bench = Bench::start(vec![unit], Some(N), polls()).await;
        let start = Instant::now();
        let mut told = polled(&bench, by, 3).await;
        bench.announce(N);
        told.after(300).await;
        assert_eq!(
            told.all_told(3, 0),
            None,
            "{by:?}: it only teaches the time"
        );
        let from = Instant::now();
        bench.world(restart);
        bench.announce(N);
        told.after(300).await;
        let restarted = told.all_told(3, 1).unwrap();
        assert_eq!(restarted.told_by, ToldBy::IAm, "{by:?}");
        bench.world(restart);
        told.after(HOUR - 360).await;
        told.all_told(3, 1);
        told.after(240).await;
        let restarted = told.all_told(3, 2).unwrap();
        assert_eq!(restarted.told_by, ToldBy::Poll, "{by:?}");
        let hourly = 60 + HOUR;
        are_about(&alone(&bench, from), &[0, 60, hourly, hourly + 60], "alone");
        let timed = bench.sent(start).into_iter().filter(|went| went.timed);
        assert_eq!(timed.count(), 1, "{by:?}");
        drop(told);
        bench.stop().await;
    }
}

/// What a size costs that a device starts to need, by the polls that are late
/// until the hub knows it: the two that teach it, and those before that had the
/// time, as nothing is learnt from them. That is one, or two if the device gave
/// the time in a poll before.
#[tokio::test(start_paused = true)]
async fn a_size_is_learnt_one_or_two_late_polls_later_for_the_time() {
    for by in By::BOTH {
        for gave in [false, true] {
            let what = format!("{by:?}, gave the time before: {gave}");
            let unit = booted(1).with(|unit| unit.steady = true);
            let bench = Bench::start(vec![unit], Some(N), polls()).await;
            let mut told = Told::new(&bench, by, 12);
            told.after(if gave { 25 } else { 5 }).await;
            let from = Instant::now();
            bench.world(|world| (world.unit(N).most, world.unit(N).drops) = (20, true));
            told.after(600).await;
            let sent = bench.sent(from).into_iter();
            let late: Vec<_> = sent
                .filter(|went| went.lost)
                .map(|went| went.timed)
                .collect();
            let timed = if gave { 2 } else { 1 };
            assert_eq!(late.len(), timed + 2, "{what}: {late:?}");
            assert!(late[..timed].iter().all(|timed| *timed), "{what}: {late:?}");
            assert!(!late[timed..].contains(&true), "{what}: {late:?}");
            assert!(bench.client.rpm_limit(&here()).is_some(), "{what}");
            drop(told);
            bench.stop().await;
        }
    }
}

/// A device that gives the time alone, and leaves each poll with it
/// unanswered. After each hourly read one poll asks for it, and is late: an
/// answer to a read alone isn't one in a poll, which would cost a second.
#[tokio::test(start_paused = true)]
async fn a_device_that_gives_the_time_only_alone_is_late_once_an_hour() {
    for by in By::BOTH {
        let unit = booted(1).with(|unit| unit.timed = Timed::Ignores);
        let bench = Bench::start(vec![unit], Some(N), polls()).await;
        let start = Instant::now();
        let mut told = Told::new(&bench, by, 3);
        told.after(3 * HOUR + 300).await;
        let sent = bench.sent(start).into_iter();
        let timed = sent.filter(|went| went.timed);
        let timed: Vec<_> = timed.map(|went| (went.at - start).as_secs()).collect();
        assert_eq!(timed.len(), 4, "{by:?}: {timed:?}");
        assert_eq!(alone(&bench, start).len(), 3, "{by:?}");
        drop(told);
        bench.stop().await;
    }
}
