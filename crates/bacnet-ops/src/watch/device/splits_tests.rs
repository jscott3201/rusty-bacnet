//! What a scheduler keeps of the points a device never answers together.

use std::time::Duration;

use bacnet_types::enums::PropertyIdentifier;
use tokio::time::Instant;

use super::{BatchRow, Cut, Half, Splits, Together};
use crate::watch::test_lab::ai;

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

/// Whether a miss of each of `misses`, one after another, splits it.
fn misses(splits: &mut Splits, misses: &[&[u32]]) -> Vec<bool> {
    let now = Instant::now();
    let missed = misses.iter().map(|missed| points(missed.iter().copied()));
    missed.map(|missed| splits.missed(missed, now)).collect()
}

/// The points of `processes` by the half each is asked with, in the order of
/// the halves; those of none first.
fn halves(splits: &Splits, processes: &[u32]) -> Vec<Vec<u32>> {
    let mut halves: Vec<(Option<Half>, Vec<u32>)> = Vec::new();
    for process in processes {
        let half = splits.half(*process);
        match halves.iter_mut().find(|(other, _)| *other == half) {
            Some((_, of)) => of.push(*process),
            None => halves.push((half, vec![*process])),
        }
    }
    halves.sort();
    halves.into_iter().map(|(_, of)| of).collect()
}

/// The same points missed twice are split, in whatever order they went, but
/// not with an answer to them all between; nor are others, or they read for
/// other properties.
#[tokio::test(start_paused = true)]
async fn the_same_points_missed_twice_are_split() {
    let mut splits = Splits::default();
    assert_eq!(misses(&mut splits, &[&[1, 2, 3, 4]]), [false]);
    splits.answered(&[1, 2, 3]);
    assert_eq!(misses(&mut splits, &[&[4, 2, 1, 3]]), [true], "but for one");
    assert_eq!(
        halves(&splits, &[1, 2, 3, 4, 5]),
        [vec![5], vec![1, 2], vec![3, 4]]
    );

    let mut splits = Splits::default();
    assert_eq!(misses(&mut splits, &[&[1, 2, 3]]), [false]);
    splits.answered(&[9, 3, 2, 1]);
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
    assert!(!splits.missed(other, Instant::now()), "read for more");
    assert_eq!(halves(&splits, &[1, 2, 3]), [[1, 2, 3]]);
}

/// A half goes as the whole did, down to one point, the last a request asks
/// for.
#[tokio::test(start_paused = true)]
async fn a_half_is_split_again_down_to_one_point() {
    let mut splits = Splits::default();
    let twice = |splits: &mut Splits, points: &[u32]| {
        assert_eq!(misses(splits, &[points, points]), [false, true]);
    };
    twice(&mut splits, &[1, 2, 3, 4, 5]);
    twice(&mut splits, &[3, 4, 5]);
    twice(&mut splits, &[4, 5]);
    assert_eq!(
        halves(&splits, &[1, 2, 3, 4, 5]),
        [vec![1, 2], vec![3], vec![4], vec![5]]
    );
    assert!(!splits.half(5).unwrap().single);
    twice(&mut splits, &[5]);
    assert!(splits.half(5).unwrap().single);
    assert!(!splits.half(4).unwrap().single);

    // All answered together end every split among them, but no other.
    twice(&mut splits, &[8, 9]);
    splits.joined(&points([3, 4, 5]));
    assert_eq!(
        halves(&splits, &[1, 2, 3, 4, 5]),
        [vec![1, 2], vec![3, 4, 5]]
    );
    splits.joined(&points([1, 2, 3, 4, 5]));
    assert_eq!(halves(&splits, &[1, 2, 3, 4, 5]), [[1, 2, 3, 4, 5]]);
    assert_eq!(halves(&splits, &[8, 9]), [[8], [9]]);
}

/// However the requests are made up that go unanswered, no point is kept
/// twice for a first miss.
#[tokio::test(start_paused = true)]
async fn a_miss_takes_the_place_of_those_it_shares_a_point_with() {
    let mut splits = Splits::default();
    for first in 0..50 {
        splits.missed(points(first..first + 1 + first % 7), Instant::now());
        tokio::time::advance(Duration::from_secs(10)).await;
    }
    let mut kept: Vec<u32> = splits.missed.iter().flat_map(Together::processes).collect();
    let count = kept.len();
    kept.sort_unstable();
    kept.dedup();
    assert_eq!(kept.len(), count, "{kept:?}");
    assert!(splits.halved.is_empty());
}

/// The checks that ride with polled points may be others each time: then the
/// polled ones are what is the same, and those are asked apart from them.
#[tokio::test(start_paused = true)]
async fn polled_points_are_asked_apart_from_the_checks_first() {
    let mut splits = Splits::default();
    let now = Instant::now();
    assert!(!splits.missed(with_checks([4, 5, 6], [1, 9]), now));
    // Answered without those checks, they may still not be with them.
    splits.answered(&[4, 5, 6]);
    assert!(splits.missed(with_checks([4, 5, 6], [2, 3]), now));
    assert_eq!(
        halves(&splits, &[1, 2, 3, 4, 5, 6, 9]),
        [vec![1, 9], vec![4, 5, 6], vec![2, 3]]
    );
    // By themselves they go as any others.
    assert_eq!(
        misses(&mut splits, &[&[4, 5, 6], &[4, 5, 6]]),
        [false, true]
    );
    assert_eq!(
        halves(&splits, &[2, 4, 5, 6]),
        [vec![2], vec![4], vec![5, 6]]
    );

    // One of the two without checks says that these aren't why.
    for (first, second) in [(&[][..], &[2, 3][..]), (&[2, 3], &[])] {
        let mut splits = Splits::default();
        let missed = |checks: &[u32]| with_checks([4, 5, 6], checks.iter().copied());
        assert!(!splits.missed(missed(first), now));
        assert!(splits.missed(missed(second), now));
        assert_eq!(
            halves(&splits, &[2, 3, 4, 5, 6]),
            [vec![2, 3], vec![4], vec![5, 6]]
        );
        assert!(splits.missed.is_empty());
    }

    // Checks alone are the same only if all are, and one polled point
    // answers its own request.
    let mut splits = Splits::default();
    assert!(!splits.missed(with_checks([], [1, 2]), now));
    assert!(!splits.missed(with_checks([], [2, 3]), now));
    assert!(!splits.missed(with_checks([7], [2, 3]), now));
    assert!(splits.missed(with_checks([7], [2, 5]), now));
    assert!(!splits.half(7).unwrap().single);
}

/// A read asks for the points of no split first, in their order, and then
/// for each half. But a half with a point the last poll didn't come to goes
/// before them all, or the requests before it that go unanswered could keep
/// it from being read in each poll.
#[tokio::test(start_paused = true)]
async fn a_half_the_last_poll_did_not_come_to_goes_first() {
    let mut splits = Splits::default();
    misses(&mut splits, &[&[1, 2, 3, 4], &[1, 2, 3, 4], &[4], &[4]]);
    let order = |first: &[u32]| {
        let row = |process| BatchRow {
            key: process,
            object: ai(process),
            wanted: vec![(PropertyIdentifier::PRESENT_VALUE, None)],
            one_by_one: 1,
            origin: None,
            cut: Cut::No,
        };
        let mut due: Vec<_> = [3, 7, 1, 4, 6, 2].map(row).into();
        splits.order(&mut due, |process| first.contains(&process));
        due.into_iter()
            .map(|row| (row.key, row.cut))
            .collect::<Vec<_>>()
    };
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
