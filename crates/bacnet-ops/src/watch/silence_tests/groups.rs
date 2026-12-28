//! Check reads that ride with polled points in groups (#3188): those of
//! points subscribed at one time are due in the same polls, so a request may
//! be dropped in every third poll and answered in the two between.

use std::ops::RangeInclusive;

use super::super::PointOptions;
use super::super::hub::Source;
use super::super::test_lab::lab_at;
use super::split::{costs, cured, drops, finding};
use super::*;

/// Groups of subscribed points, each checked in another poll, and as many
/// polled as given, for which no subscription is left.
struct Groups {
    case: Case,
    checked: Vec<Lease>,
    polled: Vec<Lease>,
}

impl Groups {
    async fn start(
        requests: (u64, u8),
        every: Duration,
        groups: &[RangeInclusive<u32>],
        polled: RangeInclusive<u32>,
    ) -> Self {
        let turns = groups.len() as u32;
        let options = WatchOptions {
            subscribe: true,
            max_subscriptions: Some(*polled.start() as usize - 1),
            poll_every: every,
            check_every: Some(turns * every),
            ..values()
        };
        let mut case = Case::start(*polled.end(), options, requests).await;
        case.lab.rest();
        let points = |inputs: RangeInclusive<u32>| {
            let points = inputs.map(|n| (object(ai(n)), PointOptions::default()));
            case.lab.hub.watch_all(points.collect()).unwrap()
        };
        let mut checked = Vec::new();
        for group in groups {
            checked.extend(points(group.clone()));
            // Each is due by the poll after the last group's.
            tokio::time::sleep(every - TICK).await;
        }
        let polled = points(polled);
        tokio::time::sleep(turns * every).await;
        Self {
            case,
            checked,
            polled,
        }
    }

    /// Two dozen subscribed points, of which eight are checked in each poll,
    /// and as many polled: each poll takes two requests, the last eight
    /// polled points with the checks.
    async fn of_eight(requests: (u64, u8)) -> Self {
        let groups = Self::start(requests, EVERY, &[1..=8, 9..=16, 17..=24], 25..=48).await;
        costs(&groups.case, &groups.polled(), (2, 0), "checks ride").await;
        groups
    }

    fn polled(&self) -> Vec<&Lease> {
        self.polled.iter().collect()
    }

    /// No check failed, each subscription stands, and all ends.
    async fn stop(self, what: &str) {
        for lease in &self.checked {
            let snapshot = lease.snapshot();
            assert_eq!(snapshot.check_failures, 0, "{what}: {snapshot:?}");
            assert_eq!(snapshot.source, Some(Source::Cov), "{what}: {snapshot:?}");
        }
        drop((self.polled, self.checked));
        self.case.lab.stop().await;
    }
}

/// Where check reads ride with polled points, other ones in each poll, the
/// polled points are asked apart from them first: that alone is one request
/// more a poll, and no check fails.
#[tokio::test(start_paused = true)]
async fn polled_points_are_asked_apart_from_check_reads() {
    // With the client's defaults a poll that loses a request runs past the
    // next two, whose checks then ride with the one after them.
    for requests in [REQUESTS[0], REQUESTS[1]] {
        let groups = Groups::of_eight(requests).await;
        let (case, all) = (&groups.case, groups.polled());
        let what = format!("{requests:?}");
        let from = Instant::now();
        drops(case, ((1..=24).chain(41..=48), 8));
        live(&all, finding(case, 2)).await;
        let lost = case.lab.lost(from).len();
        assert_eq!(lost, 2 * (usize::from(requests.1) + 1), "{what}");
        costs(case, &all, (3, 0), &what).await;
        groups.stop(&what).await;
    }
}

/// A request that is dropped with some groups of the checks alone, and
/// answered with the others in the polls between, is found with the second
/// loss for one of them: none costs a poll anything after that, but a
/// request more, and the test an hour later is lost after a poll.
async fn groups_are_found(
    (requests, every): ((u64, u8), Duration),
    (groups, polled): (&[RangeInclusive<u32>], RangeInclusive<u32>),
    // For each group at fault, what the device drops, and how many of them
    // it answers for at once.
    dropped: &[(RangeInclusive<u32>, RangeInclusive<u32>, usize)],
    limit: Option<usize>,
) {
    let what = format!("{requests:?}, {groups:?}, {polled:?}");
    let turns = groups.len() as u32;
    let groups = Groups::start(requests, every, groups, polled).await;
    let (case, all) = (&groups.case, groups.polled());
    let from = Instant::now();
    let together = dropped.iter().map(|(checks, points, most)| {
        let inputs = checks.clone().chain(points.clone());
        (inputs.map(ai).collect(), *most)
    });
    let together = together.collect();
    case.lab.silent(|silent| silent.together = together);
    let misses = dropped.len() + 1;
    let found = (2 * turns + 1) * every + misses as u32 * case.budget;
    let oldest = live(&all, found).await;
    let late = every + case.budget + case.one + TICK;
    assert!(oldest <= late, "{what}: {oldest:?}");
    assert_eq!(case.budgets_lost(from), misses, "{what}");
    assert_eq!(case.lab.client.rpm_limit(&lab_at()), limit, "{what}");

    let known = Instant::now();
    let oldest = live(&all, Duration::from_secs(9000)).await;
    assert!(oldest <= every + case.one + TICK, "{what}: {oldest:?}");
    let lost = case.lab.lost(known);
    let tests = lost.chunk_by(|a, b| b.at - a.at == case.one && a.objects == b.objects);
    assert_eq!(tests.count(), 2, "{what}: {lost:?}");
    groups.stop(&what).await;
}

/// The polls every ten seconds without retries, and the client's defaults
/// where a poll that loses a request is over before the next.
const POLLS: [((u64, u8), Duration); 2] =
    [(REQUESTS[1], EVERY), (REQUESTS[2], Duration::from_secs(60))];

#[tokio::test(start_paused = true)]
async fn a_request_dropped_with_one_group_of_checks_is_split() {
    for polls in POLLS {
        let points = (&[1..=8, 9..=16, 17..=24][..], 25..=48);
        groups_are_found(polls, points, &[(1..=8, 41..=48, 8)], None).await;
    }
}

/// Only the first group makes the request too large.
#[tokio::test(start_paused = true)]
async fn a_request_dropped_with_the_largest_group_of_checks_is_split() {
    for polls in POLLS {
        let points = (&[1..=8, 9..=10, 11..=12][..], 13..=36);
        groups_are_found(polls, points, &[(1..=12, 29..=36, 12)], None).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_request_dropped_with_one_check_is_split() {
    for polls in POLLS {
        let points = (&[1..=8, 9..=16, 17..=24][..], 25..=32);
        groups_are_found(polls, points, &[(1..=1, 25..=32, 8)], None).await;
    }
}

/// With nothing as large answered in between, the two losses make a limit.
#[tokio::test(start_paused = true)]
async fn the_largest_request_dropped_with_one_group_makes_a_limit() {
    for polls in POLLS {
        let points = (&[1..=8, 9..=10, 11..=12][..], 13..=20);
        groups_are_found(polls, points, &[(1..=8, 13..=20, 8)], Some(16)).await;
    }
}

/// Two groups at fault with one between them that isn't: the first of them
/// that is lost again parts the polled points from the checks of both.
#[tokio::test(start_paused = true)]
async fn a_request_dropped_with_two_groups_of_checks_is_split_once() {
    for polls in POLLS {
        let points = (&[1..=8, 9..=16, 17..=24, 25..=32][..], 33..=56);
        for dropped in [
            [(1..=8, 49..=56, 8), (17..=24, 49..=56, 8)],
            // Each with other points of the request, and few of the checks.
            [(1..=2, 49..=50, 3), (17..=17, 53..=56, 4)],
        ] {
            groups_are_found(polls, points.clone(), &dropped, None).await;
        }
    }
}

/// Such a request lost now and then is no reason to split it: each time it
/// went with other checks than the last that was lost, and the same polled
/// points were answered with others between them. The same group lost twice
/// in a row looks like the fault, though the polls with the other groups are
/// answered between, and is split for an hour.
#[tokio::test(start_paused = true)]
async fn single_losses_with_check_reads_split_no_points() {
    for requests in [REQUESTS[0], REQUESTS[1]] {
        let groups = Groups::of_eight(requests).await;
        let (case, all) = (&groups.case, groups.polled());
        // How many polls are answered before each loss, and what a poll takes
        // after the last: with two between them it is the same group's.
        for (losses, normal) in [(&[0, 1, 3, 7][..], (2, 0)), (&[0, 2], (3, 0))] {
            let mut group = None;
            for polls in losses {
                let what = format!("{requests:?}, after {polls} polls");
                live(&all, *polls * EVERY).await;
                let from = Instant::now();
                drops(case, ((1..=24).chain(41..=48), 8));
                let once = || case.budgets_lost(from) == 1;
                wait(finding(case, 1), &what, once).await;
                cured(case);
                let lost = case.lab.lost(from);
                let inputs = lost[0].objects.iter().map(|o| o.instance_number());
                let now = inputs.min().map(|first| (first - 1) / 8);
                assert_eq!(group == now, *polls == 2, "{what}: {lost:?}");
                group = now;
                // This poll ends.
                live(&all, case.budget + 2 * case.one).await;
            }
            costs(case, &all, normal, &format!("{requests:?}, {losses:?}")).await;
        }
        groups.stop("split").await;
    }
}
