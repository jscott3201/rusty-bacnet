//! What a silent device makes of its points, on a scheduler built bare
//! (#3188).

use std::collections::BTreeSet;
use std::time::Duration;

use bacnet_transport::test_transport::TestTransport;
use bacnet_types::MacAddr;
use tokio::time::Instant;

use super::super::bare::{add, bare, lab, subscribed};
use super::{IDENTITY_ROW, Line, Mode, Presence, Probed};
use crate::client::batch::isolate::ProbeEnd;
use crate::client::contact::Kind;
use crate::watch::Why;
use crate::watch::hub::{Backoff, Phase, Source};

/// A subscribed point cut off says what the device did last: also where the
/// device was heard in between and silent again before the point was read.
/// One whose object is silent by itself keeps saying that.
#[tokio::test(start_paused = true)]
async fn a_point_cut_off_twice_says_what_the_device_did_last() {
    let lab = lab(None).await;
    let mut device = bare(&lab);
    subscribed(&lab, &mut device, 1).await;
    let shown = |device: &super::Device<_>| {
        let snapshot = device.rows[&1].shared.snapshot();
        assert_eq!(snapshot.source, Some(Source::Cov));
        assert_eq!(snapshot.state, Phase::Unreachable);
        (snapshot.why.unwrap(), snapshot.note.unwrap())
    };
    let silent = |error: &str| Why::NoAnswer(error.to_string());

    device.went_silent("no answer");
    assert_eq!(shown(&device), (silent("no answer"), "no answer".into()));
    device.answered();
    device.went_silent("timed out");
    assert_eq!(shown(&device).1, "timed out");
    // While it stays silent, nothing changes.
    device.went_silent("timed out again");
    assert_eq!(shown(&device).1, "timed out");
    // Answered in between, it says it anew.
    device.answered();
    device.went_silent("timed out again");
    assert_eq!(shown(&device).1, "timed out again");

    device.answered();
    device.object_silent(1, "not for it");
    let own = shown(&device);
    assert_eq!(own.0, Why::Unanswered);
    device.went_silent("timed out");
    assert_eq!(shown(&device), own);
    drop(device);
    lab.stop().await;
}

/// A renewal goes by the client's own request, and not as one of the hub's:
/// unanswered, it leaves the device in doubt for the hub's next requests all
/// the same.
#[tokio::test(start_paused = true)]
async fn a_renewal_left_unanswered_puts_the_device_in_doubt() {
    let lab = lab(None).await;
    let mut device = bare(&lab);
    subscribed(&lab, &mut device, 1).await;
    device.answered();
    lab.silent(|silent| silent.next = 100);
    tokio::time::sleep(Duration::from_secs(320)).await;
    assert!(!device.slot.contact.in_doubt());
    device.tick();
    assert!(device.slot.contact.in_doubt());
    assert_eq!(device.line.presence(), Presence::InDoubt);
    drop(device);
    lab.stop().await;
}

/// Which way it goes, whether it is the question which instance the device
/// is, and whether it has all the client's attempts.
type Asked = (u8, bool, bool);

/// The next `count` probes of the silent `device`, none of them answered.
/// Where a unit waits each time (`units`) none goes with more attempts than
/// any other.
fn probed(device: &mut super::Device<TestTransport>, count: usize, units: bool) -> Vec<Asked> {
    let asked = (0..count).map(|_| {
        let probes = device.silent_probe();
        let way = device.slot.contact.kept(Kind::Quiet).unwrap();
        device.slot.contact.missed(Kind::Quiet);
        let (point, question) = (probes.targets.first(), probes.question.is_some());
        assert_eq!(point.is_none(), question);
        let missed = vec![point.map_or(IDENTITY_ROW, |point| point.key)];
        device.line.short = units && probes.in_full;
        let end = ProbeEnd::Silent(None);
        let lost = 0;
        device.probes_done(Probed { missed, lost, end }, Instant::now());
        (way[0], question, probes.in_full && !units)
    });
    asked.collect()
}

/// A silent device two ways may lead to: any 16 probes in a row, from
/// whichever on, are all eight that differ in the way, in what they ask for
/// and in how long. So they are while units keep the longer ones short: then
/// there are four. The first after the announcement goes the way that named,
/// and the next the other.
#[tokio::test(start_paused = true)]
async fn sixteen_probes_ask_for_everything_both_ways_at_both_lengths() {
    let lab = lab(None).await;
    let [old, new] = [1, 2].map(|n| MacAddr::from_slice(&[n]));
    for units in [false, true] {
        // How many went before that one, and what the last request before
        // the silence was.
        for before in 0..16 {
            for name_last in [false, true] {
                let mut device = bare(&lab);
                for process in [1, 2] {
                    add(&mut device, process, process.into(), Mode::Polled);
                }
                device.slot.contact.learn(&old);
                device.slot.contact.kept(Kind::Usual);
                device.slot.contact.answered();
                device.line.name_last = name_last;
                device.went_silent("no answer");
                probed(&mut device, before, false);
                device.slot.contact.learn(&new);
                let asked = probed(&mut device, 80, units);
                let what = format!("{before} before, {name_last}, {units}: {asked:?}");
                assert_eq!((asked[0].0, asked[1].0), (2, 1), "{what}");
                for some in asked.windows(16) {
                    let all: BTreeSet<_> = some.iter().collect();
                    assert_eq!(all.len(), if units { 4 } else { 8 }, "{what}");
                }
            }
        }
    }
    lab.stop().await;
}

/// Its points take the longer ones among those in turn, each both ways one
/// after another; and one after another where one way leads there.
#[tokio::test(start_paused = true)]
async fn each_point_has_a_longer_probe_each_way() {
    let lab = lab(None).await;
    for ways in [1, 2] {
        for points in 1..=4 {
            let mut device = bare(&lab);
            for process in 1..=points {
                add(&mut device, process, process.into(), Mode::Polled);
            }
            for n in 1..=ways {
                device.slot.contact.learn(&MacAddr::from_slice(&[n]));
                device.slot.contact.kept(Kind::Usual);
                if n == 1 {
                    device.slot.contact.answered();
                }
            }
            device.went_silent("no answer");
            let mut asked = Vec::new();
            while asked.len() < 2 * usize::try_from(points).unwrap() {
                let probes = device.silent_probe();
                let point = probes.targets.first().filter(|_| probes.in_full);
                let point = point.map(|point| point.key);
                let [(way, ..)] = probed(&mut device, 1, false)[..] else {
                    unreachable!("one was asked for");
                };
                asked.extend(point.map(|point| (point, way)));
            }
            let round = |times| (1..=points).flat_map(move |point| vec![point; times]);
            let order: Vec<_> = asked.iter().map(|(point, _)| *point).collect();
            let expected: Vec<_> = match ways {
                1 => round(1).chain(round(1)).collect(),
                _ => round(2).collect(),
            };
            assert_eq!(order, expected, "{asked:?}");
            let different: BTreeSet<_> = asked.iter().collect();
            let count = usize::from(ways) * usize::try_from(points).unwrap();
            assert_eq!(different.len(), count, "{asked:?}");
        }
    }
    lab.stop().await;
}

/// While another device answers, a probe that went for a call alone leaves the
/// wait it cut into. One that an announcement brought forward too starts the
/// next, longer wait, as does the hub's own.
#[tokio::test(start_paused = true)]
async fn only_a_probe_for_a_call_alone_leaves_the_wait() {
    let second = Duration::from_secs(1);
    let backoff = Backoff {
        first: 10 * second,
        longest: 1000 * second,
    };
    let mut line = Line::default();
    let start = Instant::now();
    line.replaced(backoff, start, true);
    assert_eq!(line.next(start), Some(start + 10 * second));
    // For what it goes, when, and the end of the wait after that.
    let probes = [
        ((true, false), 3, 10),
        ((true, false), 5, 10),
        ((true, true), 6, 26),
        ((false, true), 7, 47),
        ((true, false), 46, 47),
        ((false, false), 47, 127),
        ((true, false), 127, 287),
    ];
    for ((called, announced), at, until) in probes {
        if called {
            line.probe_for_call();
        }
        if announced {
            line.probe_now();
        }
        let now = start + at * second;
        assert!(!line.waits(now));
        line.probe_goes(now);
        line.replaced(backoff, now, false);
        assert_eq!(line.next(now), Some(start + until * second), "at {at}");
        assert!(line.waits(now), "at {at}");
    }
}

/// A question sent while the device is silent goes whatever a call wants, and
/// left unanswered it starts the next wait as it does without: also with the
/// call's probe put off for it. That goes after it, and leaves the new wait.
#[tokio::test(start_paused = true)]
async fn a_call_changes_nothing_of_the_wait_after_a_question() {
    let first = Duration::from_secs(10);
    let backoff = Backoff {
        first,
        longest: 1000 * first,
    };
    for (called, put_off) in [(false, false), (true, false), (true, true)] {
        let mut line = Line::default();
        let start = Instant::now();
        line.silence(backoff, start);
        let now = start + first / 2;
        if called {
            line.probe_for_call();
        }
        if put_off {
            line.probe_goes(now);
            line.probe_put_off();
        }
        line.silence(backoff, now);
        let until = Some(now + 2 * first);
        assert_eq!(line.next(now), until, "{called}, {put_off}");
        if called {
            line.probe_for_call();
            line.probe_goes(now);
            line.silence(backoff, now);
            assert_eq!(line.next(now), until);
        }
    }
}

/// A probe that is put off keeps its turn before a cancel if the hub's own wait
/// is over, whatever a call wants. One that only a call has go takes no turn.
#[tokio::test(start_paused = true)]
async fn only_the_hubs_own_probe_takes_the_turn_of_a_cancel() {
    let first = Duration::from_secs(10);
    let backoff = Backoff::fixed(first);
    for (after, keeps) in [(first / 2, true), (first, false)] {
        let mut line = Line::default();
        let start = Instant::now();
        line.silence(backoff, start);
        line.cancel_turn = true;
        line.probe_for_call();
        line.probe_goes(start + after);
        line.probe_put_off();
        assert_eq!(line.cancel_turn, keeps, "after {after:?}");
    }
}

/// A probe for a call that is out as the hub's own wait ends stands for the
/// hub's. It doesn't before that, nor once something else has the next go, as
/// that is the hub's own turn then.
#[tokio::test(start_paused = true)]
async fn a_probe_for_a_call_stands_for_the_hubs_own_as_its_wait_ends() {
    let first = Duration::from_secs(10);
    let start = Instant::now();
    let (before, end) = (start + first / 2, start + first);
    for (called, forward) in [(true, false), (true, true), (false, false)] {
        let mut line = Line::default();
        line.silence(Backoff::fixed(first), start);
        if called {
            line.probe_for_call();
        }
        line.probe_goes(before);
        if forward {
            line.probe_now();
        }
        assert!(!line.stands_for_own(before));
        assert_eq!(line.stands_for_own(end), called && !forward);
    }
}
