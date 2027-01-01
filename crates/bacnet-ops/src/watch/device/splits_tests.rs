//! What a scheduler keeps of the points a device never answers together.

use std::sync::Arc;
use std::time::Duration;

use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::PropertyIdentifier;
use tokio::time::Instant;

use super::super::super::jobs::Skipped;
use super::super::bare::{add, bare, subscribed};
use super::{BatchRow, Cut, Device, Mode, Place, Splits, Together};
use crate::client::REMEMBERED_FOR;
use crate::watch::PointOptions;
use crate::watch::hub::WatchOptions;
use crate::watch::name_refusal_tests::following;
use crate::watch::shared::Shared;
use crate::watch::test_lab::{Lab, ai, lab_at};

/// The points `processes`, each polled for its value.
fn points(processes: impl IntoIterator<Item = u32>) -> Together {
    with_checks(processes, [])
}

/// `polled`, and the check reads of `checks`, each of its value.
fn with_checks(
    polled: impl IntoIterator<Item = u32>,
    checks: impl IntoIterator<Item = u32>,
) -> Together {
    let value = |process| (process, vec![(PropertyIdentifier::PRESENT_VALUE, None)]);
    let polled = polled.into_iter().map(value);
    Together::new(polled.collect(), checks.into_iter().map(value).collect())
}

impl Splits {
    /// Whether a miss of `points`, which makes no limit, splits them.
    fn miss(&mut self, points: Together) -> bool {
        self.missed(points, false, REMEMBERED_FOR)
    }

    /// The device answered requests for each of `requests`, polled points.
    fn answer(&mut self, requests: &[&[u32]]) {
        self.answer_with(requests, &[]);
    }

    /// The same, `checks` being among them.
    fn answer_with(&mut self, requests: &[&[u32]], checks: &[u32]) {
        let requests: Vec<Vec<u32>> = requests.iter().map(|of| of.to_vec()).collect();
        self.answered(&requests, |process| checks.contains(&process));
    }

    /// Whether the point of `process` is read property by property.
    fn single(&self, process: u32) -> bool {
        let place = self.places().get(&process).copied();
        matches!(place, Some(Place::Half { single: true, .. }))
    }
}

/// Whether a miss of each of `misses`, one after another, splits it.
fn misses(splits: &mut Splits, misses: &[&[u32]]) -> Vec<bool> {
    let missed = misses.iter().map(|missed| points(missed.iter().copied()));
    missed.map(|missed| splits.miss(missed)).collect()
}

/// The points of `processes` by the half each is asked with, in the order of
/// the halves; those of none first.
fn halves(splits: &Splits, processes: &[u32]) -> Vec<Vec<u32>> {
    let places = splits.places();
    let mut halves: Vec<(Option<Place>, Vec<u32>)> = Vec::new();
    for process in processes {
        let half = places.get(process).copied();
        let half = half.filter(|place| matches!(place, Place::Half { .. }));
        match halves.iter_mut().find(|(other, _)| *other == half) {
            Some((_, of)) => of.push(*process),
            None => halves.push((half, vec![*process])),
        }
    }
    halves.sort();
    halves.into_iter().map(|(_, of)| of).collect()
}

/// The same points missed twice are split, in whatever order they went, but
/// not with one answer to them all between; nor are others, or they read for
/// other properties.
#[tokio::test(start_paused = true)]
async fn the_same_points_missed_twice_are_split() {
    let mut splits = Splits::default();
    assert_eq!(misses(&mut splits, &[&[1, 2, 3, 4]]), [false]);
    splits.answer(&[&[1, 2, 3], &[4, 5]]);
    assert_eq!(misses(&mut splits, &[&[4, 2, 1, 3]]), [true], "in two");
    assert_eq!(
        halves(&splits, &[1, 2, 3, 4, 5]),
        [vec![5], vec![1, 2], vec![3, 4]]
    );

    let mut splits = Splits::default();
    assert_eq!(misses(&mut splits, &[&[1, 2, 3]]), [false]);
    splits.answer(&[&[7], &[9, 3, 2, 1]]);
    assert_eq!(misses(&mut splits, &[&[1, 2, 3]]), [false], "answered");
    assert_eq!(
        misses(&mut splits, &[&[1, 2]]),
        [false],
        "without the third"
    );
    assert_eq!(misses(&mut splits, &[&[1, 2, 3]]), [false], "with it");
    let mut other = points([1, 2, 3]);
    let flags = (PropertyIdentifier::STATUS_FLAGS, None);
    other.points[1].1.push(flags);
    assert!(!splits.miss(other), "read for more");
    assert_eq!(halves(&splits, &[1, 2, 3]), [[1, 2, 3]]);
}

/// A half goes as the whole did, down to one point, the last a request asks
/// for.
#[tokio::test(start_paused = true)]
async fn a_half_is_split_again_down_to_one_point() {
    let mut splits = Splits::default();
    let whole: &[u32] = &[1, 2, 3, 4, 5];
    assert_eq!(misses(&mut splits, &[whole, whole]), [false, true]);
    // One miss of a half is enough.
    assert_eq!(misses(&mut splits, &[&[3, 4, 5], &[4, 5]]), [true; 2]);
    assert_eq!(
        halves(&splits, &[1, 2, 3, 4, 5]),
        [vec![1, 2], vec![3], vec![4], vec![5]]
    );
    assert!(!splits.single(5));
    assert_eq!(misses(&mut splits, &[&[5]]), [true]);
    assert!(splits.single(5) && !splits.single(4));

    // All answered together end every split among them, but no other.
    assert_eq!(misses(&mut splits, &[&[8, 9], &[8, 9]]), [false, true]);
    splits.joined(&points([3, 4, 5]));
    assert_eq!(
        halves(&splits, &[1, 2, 3, 4, 5]),
        [vec![1, 2], vec![3, 4, 5]]
    );
    splits.joined(&points([1, 2, 3, 4, 5]));
    assert_eq!(halves(&splits, &[1, 2, 3, 4, 5]), [[1, 2, 3, 4, 5]]);
    assert_eq!(halves(&splits, &[8, 9]), [[8], [9]]);
}

/// One miss splits a part of a half too, as a size makes a half into
/// several. But one that made a limit is the size's, and one for points of
/// both halves is no part of either.
#[tokio::test(start_paused = true)]
async fn one_miss_splits_a_part_of_a_half() {
    let split = || {
        let mut splits = Splits::default();
        splits.miss(with_checks([1, 2, 3, 4], [11, 12, 13]));
        assert!(splits.miss(with_checks([1, 2, 3, 4], [11, 12, 13])));
        splits
    };
    for part in [&[1, 2, 3, 4][..], &[2, 3], &[4], &[11, 12, 13], &[12, 13]] {
        assert!(split().miss(points(part.iter().copied())), "{part:?}");
    }
    let mut splits = split();
    assert!(!splits.missed(points([1, 2, 3, 4]), true, REMEMBERED_FOR));
    assert!(splits.limits());
    assert!(!split().miss(points([4, 11])));
    assert!(!split().miss(points([4, 5])));
}

/// However the requests are made up that go unanswered, no point is kept
/// twice for a first miss, but polled ones with other checks each time.
#[tokio::test(start_paused = true)]
async fn a_miss_takes_the_place_of_those_it_shares_a_point_with() {
    let once = |kept: Vec<u32>| {
        let mut once = kept.clone();
        once.sort_unstable();
        once.dedup();
        assert_eq!(kept.len(), once.len(), "{kept:?}");
    };
    let mut splits = Splits::default();
    for first in 0..50 {
        splits.miss(points(first..first + 1 + first % 7));
        let missed = splits.missed.iter();
        once(
            missed
                .flat_map(|missed| missed.points.processes())
                .collect(),
        );
    }
    assert!(splits.halved.is_empty());

    let mut splits = Splits::default();
    let checks: Vec<u32> = (100..112).collect();
    for miss in 0..50u32 {
        let polled = if miss % 9 < 6 { [4, 5] } else { [5, 6] };
        let first = 100 + miss * 5 % 12;
        let own = first..(first + 1 + miss % 3).min(112);
        splits.miss(with_checks(polled, own.clone()));
        let missed = splits.missed.iter();
        let checks_of = |of: &Together| of.points[of.polled..].to_vec();
        let kept = missed.flat_map(|missed| checks_of(&missed.points));
        once(kept.map(|(process, _)| process).collect());
        // Answered with a check that none of them has.
        splits.answer_with(&[&[4, 5, 6, 200]], &[&checks[..], &[200]].concat());
    }
    assert!(!splits.halved.is_empty());
}

/// The checks that ride with polled points may be others each time: then the
/// polled ones are what is the same, and those are asked apart from them.
#[tokio::test(start_paused = true)]
async fn polled_points_are_asked_apart_from_the_checks_first() {
    let mut splits = Splits::default();
    assert!(!splits.miss(with_checks([4, 5, 6], [1, 9])));
    // Answered without those checks, they may still not be with them.
    splits.answer(&[&[4, 5, 6]]);
    assert!(splits.miss(with_checks([4, 5, 6], [2, 3])));
    assert_eq!(
        halves(&splits, &[1, 2, 3, 4, 5, 6, 9]),
        [vec![1, 9], vec![4, 5, 6], vec![2, 3]]
    );
    // By themselves they go as any others.
    assert_eq!(misses(&mut splits, &[&[4, 5, 6]]), [true]);
    assert_eq!(
        halves(&splits, &[2, 4, 5, 6]),
        [vec![2], vec![4], vec![5, 6]]
    );

    // One of the two without checks says that these aren't why.
    for (first, second) in [(&[][..], &[2, 3][..]), (&[2, 3], &[])] {
        let mut splits = Splits::default();
        let missed = |checks: &[u32]| with_checks([4, 5, 6], checks.iter().copied());
        assert!(!splits.miss(missed(first)));
        assert!(splits.miss(missed(second)));
        assert_eq!(
            halves(&splits, &[2, 3, 4, 5, 6]),
            [vec![2, 3], vec![4], vec![5, 6]]
        );
        assert!(splits.missed.is_empty());
    }

    // Checks alone are the same only if all are, and one polled point
    // answers its own request.
    let mut splits = Splits::default();
    assert!(!splits.miss(with_checks([], [1, 2])));
    assert!(!splits.miss(with_checks([], [2, 3])));
    assert!(!splits.miss(with_checks([7], [2, 3])));
    assert!(splits.miss(with_checks([7], [2, 5])));
    assert!(!splits.single(7));
}

/// What ends a miss of polled points and checks: one answer to them all. One
/// to those points with other checks, or with some of these, doesn't, but
/// then a miss with none of these checks is a first one again, and one with
/// one of them the second.
#[tokio::test(start_paused = true)]
async fn polled_points_answered_with_other_checks_are_missed_for_their_own() {
    let checks = [1, 2, 3, 8, 9];
    // What is answered, and whether a miss with other checks, with one of the
    // same and with none is the second then.
    for (answered, others, shared, none) in [
        (&[&[7, 6, 5, 4, 1, 9][..]][..], false, false, false),
        (&[&[9, 6, 5, 4, 1, 2]], false, false, false),
        (&[&[4, 5, 6, 2], &[1, 9]], false, true, false),
        (&[&[4, 5, 6, 9]], false, true, false),
        (&[&[4, 5, 6], &[2, 3], &[1, 9]], true, true, true),
        (&[&[4, 5, 6, 7]], true, true, true),
        (&[&[4, 5, 2], &[6, 3]], true, true, true),
        (&[&[4, 5, 2]], true, true, true),
        (&[], true, true, true),
    ] {
        for (again, second) in [(&[2, 3][..], others), (&[3, 9], shared), (&[], none)] {
            let mut splits = Splits::default();
            splits.miss(with_checks([4, 5, 6], [1, 9]));
            splits.answer_with(answered, &checks);
            // Nor does an answer without checks after it end the miss.
            splits.answer(&[&[4, 5, 6]]);
            let again = splits.miss(with_checks([4, 5, 6], again.iter().copied()));
            assert_eq!(again, second, "{answered:?}");
        }
    }
    for (answered, over) in [(&[&[1, 2, 7][..]][..], true), (&[&[1, 7], &[2]], false)] {
        let mut splits = Splits::default();
        splits.miss(with_checks([], [1, 2]));
        splits.answer_with(answered, &checks);
        let again = splits.miss(with_checks([], [1, 2]));
        assert_eq!(again, !over, "{answered:?}");
    }
}

/// Groups of checks in turn, of which some are never answered with the
/// polled points, wherever they stand among the others: each is remembered
/// for itself, so the first that comes again parts the polled points from
/// all checks. Until then those of any group go with them, to be found.
#[tokio::test(start_paused = true)]
async fn groups_of_checks_at_fault_are_each_remembered() {
    let polled = [4, 5, 6];
    // How many groups, those at fault, and how many polls are lost.
    for (groups, faulty, lost) in [
        (3, &[0][..], 2),
        (4, &[0, 2], 3),
        (4, &[1, 3], 3),
        (6, &[0, 2, 4], 4),
        (7, &[0, 3], 3),
        // Nothing is answered between the two.
        (4, &[0, 1], 2),
    ] {
        let what = format!("{faulty:?} of {groups}");
        let of = |group: u32| [group * 10 + 11, group * 10 + 12];
        let checks: Vec<u32> = (0..groups).flat_map(of).collect();
        let mut splits = Splits::default();
        let mut misses = 0;
        for poll in 0..20 {
            let group = poll % groups;
            let mut due = checks.clone();
            due.retain(|check| of(group).contains(check));
            due.splice(0..0, polled);
            let cuts = order(&splits, &due, &[], &checks);
            assert_eq!(cuts.len(), due.len(), "{what}: {cuts:?}");
            let apart = cuts[1..].iter().any(|(_, cut)| *cut != Cut::No);
            assert!(!apart, "{what}, {poll}: in one request: {cuts:?}");
            if !faulty.contains(&group) {
                splits.answer_with(&[&due], &checks);
                continue;
            }
            misses += 1;
            if splits.miss(with_checks(polled, of(group))) {
                break;
            }
            assert_eq!(splits.missed.len(), misses, "{what}");
        }
        assert_eq!(misses, lost, "{what}");
        assert!(splits.missed.is_empty(), "{what}");
        for group in 0..groups {
            let due: Vec<u32> = polled.into_iter().chain(of(group)).collect();
            let requests = order(&splits, &due, &[], &checks);
            // Where a request ends, and the next begins.
            let mut requests = requests.chunk_by(|_, (_, cut)| *cut == Cut::No);
            let alone = |of: &[(u32, Cut)]| of.iter().map(|(key, _)| *key).eq(polled);
            assert!(requests.any(alone), "{what}: {group}");
        }
    }
}

/// One group's miss ends with an answer to it, and another's stands.
#[tokio::test(start_paused = true)]
async fn each_groups_miss_ends_for_itself() {
    let checks = [11, 12, 21, 22, 31, 32];
    let two = || {
        let mut splits = Splits::default();
        splits.miss(with_checks([4, 5, 6], [11, 12]));
        splits.answer_with(&[&[4, 5, 6, 31, 32]], &checks);
        splits.miss(with_checks([4, 5, 6], [21, 22]));
        splits.answer_with(&[&[4, 5, 6, 11, 12]], &checks);
        splits
    };
    assert!(!two().miss(with_checks([4, 5, 6], [11, 12])));
    assert!(two().miss(with_checks([4, 5, 6], [21, 22])));
    // One of both groups is the second of the one that stands.
    assert!(two().miss(with_checks([4, 5, 6], [11, 22])));
    // The polled points lost twice by themselves are the fault.
    let mut splits = two();
    assert!(!splits.miss(points([4, 5, 6])));
    assert!(splits.miss(with_checks([4, 5, 6], [21, 22])));
    assert_eq!(halves(&splits, &[4, 5, 6]), [vec![4], vec![5, 6]]);
}

/// A miss counts for an hour, whatever it was of, but for one that made a
/// limit: that ends with the limit.
#[tokio::test(start_paused = true)]
async fn a_miss_is_over_after_an_hour() {
    for checks in [&[][..], &[21, 22]] {
        for (minutes, second) in [(59, true), (60, false)] {
            let missed = || with_checks([1, 2], checks.iter().copied());
            let mut splits = Splits::default();
            splits.miss(missed());
            tokio::time::advance(Duration::from_secs(60 * minutes)).await;
            splits.lapse(Instant::now());
            assert_eq!(splits.miss(missed()), second, "{minutes} minutes");
        }
        let mut splits = Splits::default();
        let missed = with_checks([1, 2], checks.iter().copied());
        splits.missed(missed, true, REMEMBERED_FOR);
        tokio::time::advance(2 * REMEMBERED_FOR).await;
        splits.lapse(Instant::now());
        assert!(splits.limits());
        splits.limit_over();
        assert!(splits.missed.is_empty());
    }
}

/// The misses that made a limit are kept for its test, those before the one
/// that did too if the limit is too small for them: the largest is asked
/// first, and with it answered those within it are. Others are split
/// meanwhile, in halves of the limit's requests too, and once the limit is
/// gone, however that was, a miss of these is a first one.
#[tokio::test(start_paused = true)]
async fn the_points_whose_misses_made_a_limit_are_what_its_test_asks() {
    let mut splits = Splits::default();
    let limiting = |splits: &Splits, unread: &[u32]| {
        let points = splits.limiting(|process| !unread.contains(&process));
        points.map(|points| points.processes().collect::<Vec<_>>())
    };
    assert_eq!(misses(&mut splits, &[&[1, 2, 3, 4], &[8, 9]]), [false; 2]);
    assert!(!splits.limits());
    assert!(!splits.missed(points([5, 6, 7, 10]), true, REMEMBERED_FOR));
    assert!(splits.limits());
    // Two of them fit in the limit.
    let limits: Vec<bool> = splits.missed.iter().map(|missed| missed.limits).collect();
    assert_eq!(limits, [true, false, true]);
    // And a half that made it smaller still, too small for those as well.
    assert!(!splits.missed(points([5, 6]), true, REMEMBERED_FOR));
    assert!(splits.missed.iter().all(|missed| missed.limits));
    assert_eq!(limiting(&splits, &[]), Some(vec![5, 6, 7, 10]));
    assert_eq!(limiting(&splits, &[7]), Some(vec![1, 2, 3, 4]));
    assert_eq!(limiting(&splits, &[7, 1]), Some(vec![5, 6]));
    assert_eq!(limiting(&splits, &[5, 1, 9]), None);

    // One of its requests is split as any.
    assert_eq!(misses(&mut splits, &[&[1, 2], &[1, 2]]), [false, true]);
    assert_eq!(
        halves(&splits, &[1, 2, 3, 4]),
        [vec![3, 4], vec![1], vec![2]]
    );
    assert!(limiting(&splits, &[5]).is_some(), "and the rest stays");

    // Answers to a limit's smaller requests say nothing of them.
    splits.answer(&[&[5, 6], &[7, 10], &[1, 2, 3], &[4, 8]]);
    assert_eq!(limiting(&splits, &[]), Some(vec![5, 6, 7, 10]));
    splits.joined(&points([5, 6, 7, 10]));
    splits.joined(&points([8, 9]));
    assert_eq!(limiting(&splits, &[]), Some(vec![1, 2, 3, 4]));
    splits.limit_over();
    assert_eq!(misses(&mut splits, &[&[1, 2, 3, 4]]), [false], "anew");
}

/// A scheduler looks at the hour as it makes up a poll.
#[tokio::test(start_paused = true)]
async fn a_poll_of_an_hour_later_knows_no_miss() {
    let lab = Lab::start(WatchOptions::default()).await;
    let mut device = bare(&lab);
    for process in 1..=4 {
        add(&mut device, process, u64::from(process), Mode::Polled);
    }
    let points = device.those(1..=4).unwrap();
    device.splits.miss(points);
    for known in [1, 0] {
        device.split(&mut []);
        assert_eq!(device.splits.missed.len(), known);
        tokio::time::advance(REMEMBERED_FOR).await;
    }
    drop(device);
    lab.stop().await;
}

/// Points whose checks go less often than once an hour are asked for
/// together later than that: a miss is known until then.
#[tokio::test(start_paused = true)]
async fn a_miss_is_known_until_its_checks_go_again() {
    let every = Duration::from_secs;
    for (poll, check, kept) in [
        (10, None, REMEMBERED_FOR),
        (60, Some(1800), REMEMBERED_FOR),
        (420, Some(3600), every(3600 + 840)),
        (3600, None, every(7200)),
    ] {
        let lab = Lab::start(WatchOptions {
            poll_every: every(poll),
            check_every: check.map(every),
            ..WatchOptions::default()
        });
        let lab = lab.await;
        let device = bare(&lab);
        let budget = match kept {
            REMEMBERED_FOR => Duration::ZERO,
            _ => lab.client.request_budget(),
        };
        assert_eq!(device.miss_kept(), kept + budget, "{poll}, {check:?}");
        drop(device);
        lab.stop().await;
    }
}

/// `due` as [`Splits::order`] has it, each with its cut: `first` are those
/// the last poll didn't come to, and `checks` those subscribed.
fn order(splits: &Splits, due: &[u32], first: &[u32], checks: &[u32]) -> Vec<(u32, Cut)> {
    let row = |process: &u32| BatchRow {
        key: *process,
        object: ai(*process),
        wanted: vec![(PropertyIdentifier::PRESENT_VALUE, None)],
        one_by_one: 1,
        origin: None,
        cut: Cut::No,
    };
    let mut due: Vec<_> = due.iter().map(row).collect();
    let among = |of: &[u32], process| of.contains(&process);
    splits.order(&mut due, |one| among(first, one), |one| among(checks, one));
    due.into_iter().map(|row| (row.key, row.cut)).collect()
}

/// So it is where their polled points were lost with checks: answered with
/// others, in a smaller request, the limit still stands for them.
#[tokio::test(start_paused = true)]
async fn a_limit_stands_for_polled_points_answered_with_other_checks() {
    let mut splits = Splits::default();
    splits.missed(with_checks([1], [11, 12, 13]), true, REMEMBERED_FOR);
    splits.answer_with(&[&[1, 14], &[11, 12]], &[11, 12, 13, 14]);
    assert!(splits.limits());
    splits.answer_with(&[&[1, 11, 12, 13]], &[11, 12, 13, 14]);
    assert!(!splits.limits());
}

/// A read asks for the points of no split first, in their order, and then
/// for each half. But a half with a point the last poll didn't come to goes
/// before them all, or the requests before it that go unanswered could keep
/// it from being read in each poll.
#[tokio::test(start_paused = true)]
async fn a_half_the_last_poll_did_not_come_to_goes_first() {
    let mut splits = Splits::default();
    misses(&mut splits, &[&[1, 2, 3, 4], &[1, 2, 3, 4], &[4]]);
    let order = |first: &[u32]| order(&splits, &[3, 7, 1, 4, 6, 2], first, &[]);
    let (no, before, apart) = (Cut::No, Cut::Before, Cut::Apart);
    let (one, other) = ([(1, no), (2, no)], [(7, no), (6, no)]);
    let cut = [[(1, before), (2, no)], [(7, before), (6, no)]];
    let rest = [(3, before), (4, apart)];
    assert_eq!(order(&[]), [&other[..], &cut[0], &rest].concat());
    // One of no split keeps the place the caller gave it.
    assert_eq!(order(&[6]), order(&[]));
    assert_eq!(order(&[2]), [&one[..], &cut[1], &rest].concat());
    assert_eq!(
        order(&[4]),
        [&[(4, apart)][..], &cut[1], &cut[0], &rest[..1]].concat()
    );
}

/// Points missed once go last, after every half, each miss in a request of
/// its own, the oldest first, and the checks due with those that had checks.
/// But one with a point the last poll didn't come to goes first.
#[tokio::test(start_paused = true)]
async fn points_missed_once_go_last() {
    let mut splits = Splits::default();
    misses(&mut splits, &[&[1, 2], &[1, 2], &[3, 4]]);
    splits.miss(with_checks([5, 6], [21]));
    let due = [1, 2, 3, 4, 5, 6, 7, 8, 20];
    let order = |first: &[u32]| order(&splits, &due, first, &[20, 21]);
    let (no, before) = (Cut::No, Cut::Before);
    let halves = [(1, before), (2, before)];
    let one = [(3, before), (4, no)];
    let mixed = [(5, before), (6, no), (20, no)];
    let expected = [&[(7, no), (8, no)][..], &halves, &one, &mixed].concat();
    assert_eq!(order(&[]), expected);
    let one = [(3, no), (4, no), (7, before), (8, no)];
    assert_eq!(order(&[4]), [&one[..], &halves, &mixed].concat());

    // Once that made a limit they go last still, and no check with them.
    let mut splits = Splits::default();
    splits.missed(with_checks([1, 2], [21]), true, REMEMBERED_FOR);
    let order = super::tests::order(&splits, &[1, 2, 3, 20, 21], &[], &[20, 21]);
    let expected = [(3, no), (20, no), (1, before), (2, no), (21, no)];
    assert_eq!(order, expected);
}

/// What ends a split, and a miss: a point that stays watched but isn't read
/// in the polls any more, or for other properties.
#[tokio::test(start_paused = true)]
async fn a_point_that_leaves_the_polls_ends_what_is_known_of_it() {
    type Change = fn(&mut Device<TestTransport>);
    const EVERY: Duration = Duration::from_secs(30);
    let silent: Change = |device| device.object_silent(1, "no answer");
    let mute: Change = |device| {
        let alone = &mut device.rows.get_mut(&1).unwrap().alone;
        alone.silence([(PropertyIdentifier::UNITS, None)], Instant::now());
    };
    let cut: Change = |device| device.went_silent("no answer");
    // Whether AI 1 is subscribed, whether checks go, what happens, and
    // whether they are still asked in two.
    let nothing: Change = |_| {};
    let queued: Change = |device| device.rows.get_mut(&1).unwrap().mode = Mode::Queued;
    let starting: Change = |device| device.rows.get_mut(&1).unwrap().mode = Mode::Starting;
    let held: Change = |device| device.rows.get_mut(&1).unwrap().mode = Mode::Held;
    let waiting: Change = |device| device.rows.get_mut(&1).unwrap().mode = Mode::Waiting;
    let gone: Change = |device| device.rows.get_mut(&1).unwrap().mode = Mode::Gone;
    let removing: Change = |device| device.rows.get_mut(&1).unwrap().removing = true;
    let removed: Change = |device| drop(device.rows.remove(&1));
    for (what, cov, checks, change, stays) in [
        ("polled", false, false, nothing, true),
        ("starts again", false, false, queued, true),
        ("starting", false, false, starting, true),
        ("a silent object", false, false, silent, false),
        ("a silent object, checked", true, true, silent, false),
        ("without a property", false, false, mute, false),
        ("held", false, false, held, false),
        ("waiting for a way", false, false, waiting, false),
        ("given up", false, false, gone, false),
        ("going", false, false, removing, false),
        ("removed", false, false, removed, false),
        ("checked", true, true, nothing, true),
        ("subscribed, not checked", true, false, nothing, false),
        ("subscribed, and cut off", true, false, cut, true),
    ] {
        let options = WatchOptions {
            check_every: checks.then_some(EVERY),
            ..WatchOptions::default()
        };
        let lab = Lab::start(options).await;
        for misses in [1, 2] {
            let mut device = bare(&lab);
            match cov {
                true => subscribed(&lab, &mut device, 1).await,
                false => drop(add(&mut device, 1, 1, Mode::Polled)),
            }
            for process in 2..=4 {
                add(&mut device, process, u64::from(process), Mode::Polled);
            }
            for _ in 0..misses {
                let points = device.those(1..=4).unwrap();
                device.splits.miss(points);
            }
            change(&mut device);
            device.points_changed();
            let known = device.splits.missed.len() + device.splits.halved.len();
            assert_eq!(known, usize::from(stays), "{what}, {misses} misses");
        }
        lab.stop().await;
    }
}

/// Points that wait for their device's name leave the polls: a miss, the
/// halves and the test an hour later end with that, whether others are polled
/// there still or all of them wait. Started again, they go together.
#[tokio::test(start_paused = true)]
async fn points_that_wait_for_a_name_end_what_is_known_of_them() {
    let lab = Lab::start(WatchOptions::default()).await;
    for (waiting, misses) in [(2, 1), (2, 2), (4, 1), (4, 2)] {
        let what = format!("{waiting} of 4 wait, {misses} misses");
        let mut device = bare(&lab);
        for process in 1..=4 {
            let row = add(&mut device, process, u64::from(process), Mode::Polled);
            if process <= waiting {
                let point = (following(process), PointOptions::default());
                row.shared = Arc::new(Shared::new(point, (process, 0), 4, lab_at()));
            }
        }
        for _ in 0..misses {
            let points = device.those(1..=4).unwrap();
            device.splits.miss(points);
        }
        assert_eq!(device.split_due().is_some(), misses == 2, "{what}");
        for process in 1..=waiting {
            device.unconfirmed(process, Skipped::Unconfirmed);
        }
        assert_eq!(device.split_due(), None, "{what}");
        assert_eq!(device.poll_job().is_some(), waiting < 4, "{what}");
        for row in device.rows.values_mut() {
            row.mode = Mode::Polled;
        }
        let mut rows = device.together(false);
        device.split(&mut rows);
        assert!(rows.iter().all(|row| row.cut == Cut::No), "{what}");
        assert_eq!(rows.len(), 4, "{what}");
        assert_eq!(device.split_due(), None, "{what}");
    }
    lab.stop().await;
}
