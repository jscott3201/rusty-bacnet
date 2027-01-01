//! Check reads that ride with polled points in groups (#3188): those of
//! points subscribed at one time are due in the same polls, so a request may
//! be dropped in every third poll and answered in the two between.

use std::ops::RangeInclusive;

use super::super::PointOptions;
use super::super::hub::Source;
use super::super::test_cases::by_case;
use super::super::test_lab::Lost;
use super::split::{HOUR, costs, cured, drops, finding};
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
        requests: Requests,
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
            let points = inputs.map(|n| (case.lab.object(ai(n)), PointOptions::default()));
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
    async fn of_eight(requests: Requests) -> Self {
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
    for requests in [REQUESTS[0], REQUESTS[1], REQUESTS[3]] {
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
    (requests, every): Polls,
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
    assert_eq!(case.lab.client.rpm_limit(&case.lab.at), limit, "{what}");

    let known = Instant::now();
    let oldest = live(&all, Duration::from_secs(9000)).await;
    assert!(oldest <= every + case.one + TICK, "{what}: {oldest:?}");
    let lost = case.lab.lost(known);
    let tests = lost.chunk_by(|a, b| b.at - a.at == case.one && a.objects == b.objects);
    assert_eq!(tests.count(), 2, "{what}: {lost:?}");
    groups.stop(&what).await;
}

/// The requests of a poll, and the interval.
type Polls = (Requests, Duration);

/// The polls every ten seconds without retries, and the client's defaults
/// where a poll that loses a request is over before the next; and those two
/// for a device behind a router.
const POLLS: [Polls; 4] = [
    (REQUESTS[1], EVERY),
    (REQUESTS[2], Duration::from_secs(60)),
    (REQUESTS[3], EVERY),
    (REQUESTS[4], Duration::from_secs(60)),
];

async fn a_request_dropped_with_one_group_of_checks_is_split(polls: Polls) {
    let points = (&[1..=8, 9..=16, 17..=24][..], 25..=48);
    groups_are_found(polls, points, &[(1..=8, 41..=48, 8)], None).await;
}

by_case!(
    a_request_dropped_with_one_group_of_checks_is_split in POLLS:
    three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// Only the first group makes the request too large.
async fn a_request_dropped_with_the_largest_group_of_checks_is_split(polls: Polls) {
    let points = (&[1..=8, 9..=10, 11..=12][..], 13..=36);
    groups_are_found(polls, points, &[(1..=12, 29..=36, 12)], None).await;
}

by_case!(
    a_request_dropped_with_the_largest_group_of_checks_is_split in POLLS:
    three_seconds, defaults, three_seconds_routed, defaults_routed,
);

async fn a_request_dropped_with_one_check_is_split(polls: Polls) {
    let points = (&[1..=8, 9..=16, 17..=24][..], 25..=32);
    groups_are_found(polls, points, &[(1..=1, 25..=32, 8)], None).await;
}

by_case!(
    a_request_dropped_with_one_check_is_split in POLLS:
    three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// With nothing as large answered in between, the two losses make a limit.
async fn the_largest_request_dropped_with_one_group_makes_a_limit(polls: Polls) {
    let points = (&[1..=8, 9..=10, 11..=12][..], 13..=20);
    groups_are_found(polls, points, &[(1..=8, 13..=20, 8)], Some(16)).await;
}

by_case!(
    the_largest_request_dropped_with_one_group_makes_a_limit in POLLS:
    three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// One check of a group is never answered by ReadPropertyMultiple: the
/// search for it takes six polls that lose a request, each with that group,
/// and no other loses one. With more than eight checks in the request it
/// takes one more, as the first split is that of the polled points from
/// them. Then it is read property by property.
async fn a_check_never_answered_with_others_is_found_in_a_few_polls_of_its_group(
    (requests, every): Polls,
) {
    let eight = (&[1..=8, 9..=16, 17..=24][..], 25..=32, 6);
    let twelve = (&[1..=12, 13..=24, 25..=36][..], 37..=40, 7);
    for (turns, polled, misses) in [eight, twelve] {
        let what = format!("{requests:?}, {misses}");
        let groups = Groups::start(requests, every, turns, polled).await;
        let (case, all) = (&groups.case, groups.polled());
        case.lab
            .silent(|silent| silent.together = vec![(vec![ai(3)], 0)]);
        let from = Instant::now();
        let search = (misses * 3 + 1) * every + misses * case.budget;
        let oldest = live(&all, search).await;
        let late = every + case.budget + 2 * case.one + TICK;
        assert!(oldest <= late, "{what}: {oldest:?}");
        let lost = case.lab.lost(from);
        let own = |lost: &&Lost| lost.objects.contains(&ai(3));
        assert_eq!(lost.iter().filter(own).count(), lost.len(), "{what}");
        // The points of a poll's request are asked alone right after it.
        let polls = lost.chunk_by(|a, b| b.at - a.at < every / 2);
        assert_eq!(polls.count(), misses as usize, "{what}: {lost:?}");
        assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None, "{what}");

        let known = Instant::now();
        // Its test comes an hour later.
        let oldest = live(&all, 40 * every).await;
        assert!(oldest <= every + TICK, "{what}: {oldest:?}");
        assert_eq!(case.lab.lost(known), [], "{what}");
        groups.stop(&what).await;
    }
}

by_case!(
    a_check_never_answered_with_others_is_found_in_a_few_polls_of_its_group in POLLS:
    three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// Checks that are due once an hour ride in the first poll after that, more
/// than an hour after the one before, and a request dropped with them is
/// found all the same: the second loss is the last.
async fn a_request_dropped_with_checks_once_an_hour_is_split(requests: Requests) {
    let every = Duration::from_secs(420);
    let (what, tries) = (format!("{requests:?}"), usize::from(requests.1) + 1);
    let options = WatchOptions {
        subscribe: true,
        max_subscriptions: Some(8),
        poll_every: every,
        check_every: Some(HOUR),
        ..values()
    };
    let mut case = Case::start(32, options, requests).await;
    case.lab.rest();
    let leases = case.watch(32);
    let (checked, polled) = leases.split_at(8);
    let polled: Vec<&Lease> = polled.iter().collect();
    tokio::time::sleep(every).await;
    // With the checks alone.
    drops(&case, ((1..=8).chain(25..=32), 8));
    let from = Instant::now();
    let mut lost = Vec::new();
    for misses in 1..=2 {
        let one = || case.budgets_lost(from) == misses;
        wait(2 * HOUR, &what, one).await;
        lost.push(case.lab.lost(from).last().unwrap().at);
    }
    let apart = lost[1] - lost[0];
    assert!(apart > HOUR, "{what}: {apart:?}");

    // The checks go once more, and nothing is lost but the test of the
    // split. That delays no poll.
    tokio::time::sleep(every - TICK).await;
    let known = Instant::now();
    let oldest = live(&polled, 6 * HOUR / 5).await;
    let tests = case.lab.lost(known);
    assert_eq!(tests.len(), tries, "{what}: {tests:?}");
    assert!(oldest <= every + TICK, "{what}: {oldest:?}");
    for lease in checked {
        let snapshot = lease.snapshot();
        assert_eq!(snapshot.check_failures, 0, "{what}: {snapshot:?}");
        assert_eq!(snapshot.source, Some(Source::Cov), "{what}: {snapshot:?}");
    }
    assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None, "{what}");
    drop(leases);
    case.lab.stop().await;
}

by_case!(
    a_request_dropped_with_checks_once_an_hour_is_split in LONG:
    three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// For each group of checks at fault, which of them the device doesn't answer
/// for with which polled points, and how many of both it does.
type Faults = [(RangeInclusive<u32>, RangeInclusive<u32>, usize); 2];

/// Two whole groups, with the same polled points.
const WHOLE: Faults = [(1..=8, 49..=56, 8), (17..=24, 49..=56, 8)];

/// Each with other points of the request, and few of the checks.
const FEW: Faults = [(1..=2, 49..=50, 3), (17..=17, 53..=56, 4)];

const TWO_GROUPS: [(Polls, Faults); 8] = [
    (POLLS[0], WHOLE),
    (POLLS[0], FEW),
    (POLLS[1], WHOLE),
    (POLLS[1], FEW),
    (POLLS[2], WHOLE),
    (POLLS[2], FEW),
    (POLLS[3], WHOLE),
    (POLLS[3], FEW),
];

/// Two groups at fault with one between them that isn't: the first of them
/// that is lost again parts the polled points from the checks of both.
async fn a_request_dropped_with_two_groups_of_checks_is_split_once(
    (polls, dropped): (Polls, Faults),
) {
    let points = (&[1..=8, 9..=16, 17..=24, 25..=32][..], 33..=56);
    groups_are_found(polls, points, &dropped, None).await;
}

by_case!(
    a_request_dropped_with_two_groups_of_checks_is_split_once in TWO_GROUPS:
    three_seconds_whole,
    three_seconds_few,
    defaults_whole,
    defaults_few,
    three_seconds_routed_whole,
    three_seconds_routed_few,
    defaults_routed_whole,
    defaults_routed_few,
);

/// Such a request lost now and then is no reason to split it: each time it
/// went with other checks than the last that was lost, and the same polled
/// points were answered with others between them. The same group lost twice
/// in a row looks like the fault, though the polls with the other groups are
/// answered between, and is split for an hour.
#[tokio::test(start_paused = true)]
async fn single_losses_with_check_reads_split_no_points() {
    for requests in [REQUESTS[0], REQUESTS[1], REQUESTS[3]] {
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
