//! What requests lost by a healthy device teach of its size: nothing, up to
//! one lost group and one lost ask.

use std::sync::atomic::Ordering;

use super::super::super::test_cases::by_case;
use super::support::*;
use super::*;
use crate::device::test_bus::failure::Failure;
use bacnet_types::enums::AbortReason;

/// The device answers what it is asked for the first four points, and loses
/// the first group with AI 5 and later one ask for each point of `alone` in
/// its search, by whichever service. The points read one property, or two.
async fn after_a_lost_group(
    requests: Requests,
    property: bool,
    alone: &'static [u32],
) -> Option<usize> {
    let what = format!("{requests:?}, one property {property}, then {alone:?}");
    let options = WatchOptions {
        reads: match property {
            true => support::alone(false),
            false => two(SELDOM).reads,
        },
        ..two(SELDOM)
    };
    let mut watched = Watched::among((0, 80), options, (requests, 0), |_| {}).await;
    let add = |watched: &mut Watched, of| match property {
        true => watched.add_properties(of),
        false => watched.add(of),
    };
    add(&mut watched, 1..=4);
    settle().await;
    let (mut group, mut left) = (Vec::new(), alone.to_vec());
    watched.case.lab.silent(|quirk| {
        quirk.by = Some(Box::new(move |ask: &Noted| {
            let has = |n| ask.objects.iter().any(|(object, _)| *object == ai(n));
            if ask.objects.len() > 1 {
                // It, and its repeats.
                if group.is_empty() && has(5) {
                    group = ask.objects.clone();
                }
                return group == ask.objects;
            }
            let of = left.iter().position(|n| !group.is_empty() && has(*n));
            of.map(|at| left.remove(at)).is_some()
        }));
    });
    let from = Instant::now();
    add(&mut watched, 5..=20);
    all_live(&watched, 20, &what).await;
    let asks = watched.asks(from).into_iter();
    let lost = asks.filter(|ask| ask.lost && ask.inputs.len() == 1);
    assert_eq!(lost.count(), alone.len(), "{what}");
    tokio::time::sleep(2 * SELDOM).await;
    let limit = limit(&watched);
    watched.stop().await;
    limit
}

/// The size the client goes by doesn't change for a lost group and a lost ask
/// after it: neither if that was a ReadProperty, as it is for a point of one
/// property, nor if it was the last of its round, which is settled before
/// the group is. Two lost ReadProperty requests say no more than one.
async fn a_lost_group_and_a_lost_ask_leave_the_size(requests: Requests) {
    for property in [false, true] {
        let one: [&[u32]; 4] = [&[5], &[12], &[19], &[20]];
        let two: &[&[u32]] = if property {
            &[&[5, 12], &[19, 20]]
        } else {
            &[]
        };
        for alone in one.iter().chain(two) {
            let limit = after_a_lost_group(requests, property, alone).await;
            assert_eq!(limit, None, "{requests:?}, {property}, {alone:?}");
        }
    }
}

by_case!(
    a_lost_group_and_a_lost_ask_leave_the_size in REQUESTS:
    the_labs, three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// The device drops requests above 16 properties, and loses the first
/// ReadPropertyMultiple for AI `last` alone, which is the last ask of a search,
/// and each for several points from AI 17 on if `group`.
fn drops_large(case: &Case, last: u32, group: bool) {
    let mut left = true;
    let by = move |ask: &Noted| {
        let has = |n| ask.objects.iter().any(|(object, _)| *object == ai(n));
        match ask.objects[..] {
            _ if ask.service != RPM => false,
            [_] => has(last) && std::mem::take(&mut left),
            // The polls ask for the others with them.
            _ => group && left && has(17) && !has(1),
        }
    };
    case.lab.silent(|quirk| {
        quirk.above = Some(NAME + 8 * ROW);
        quirk.by = Some(Box::new(by));
    });
}

/// The last ask of a search is told as lost before the groups are, but the
/// limit is what the order of the losses says: half of 32 after two lost
/// groups of that many properties, though the ask for AI 31 was lost too.
#[tokio::test(start_paused = true)]
async fn a_lost_last_ask_hides_no_limit() {
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let set = |case: &Case| drops_large(case, 31, false);
        let watched = Watched::among((32, 32), two(SELDOM), (requests, 0), set).await;
        all_live(&watched, 32, &what).await;
        let asks = watched.asks(watched.from);
        let last = |ask: &&Ask| ask.lost && ask.service == RPM && ask.inputs == [31];
        assert_eq!(asks.iter().filter(last).count(), 1, "{what}");
        assert_eq!(limit(&watched), Some(16), "{what}");
        watched.stop().await;
    }
}

/// A limit of 16 stands, and the device answered 16 under it. Then a group of
/// 16 is lost, once, and the last ask of its search: the limit stays, as the
/// group is the first of its size to be lost since.
#[tokio::test(start_paused = true)]
async fn a_lost_last_ask_halves_no_limit() {
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let set = |case: &Case| drops_large(case, 0, false);
        let mut watched = Watched::among((16, 24), two(SELDOM), (requests, 0), set).await;
        all_live(&watched, 16, &what).await;
        // The polls find the limit.
        tokio::time::sleep(6 * SELDOM).await;
        assert_eq!(limit(&watched), Some(16), "{what}");
        drops_large(&watched.case, 24, true);
        let from = Instant::now();
        watched.add(17..=24);
        all_live(&watched, 24, &what).await;
        let asks = watched.asks(from);
        let lost = |points| {
            let of = |ask: &&Ask| ask.lost && ask.service == RPM && ask.inputs.len() == points;
            asks.iter().filter(of).count()
        };
        // The group with each attempt.
        let tries = usize::from(requests.1) + 1;
        assert_eq!((lost(8), lost(1)), (tries, 1), "{what}: {asks:?}");
        assert_eq!(limit(&watched), Some(16), "{what}");
        watched.stop().await;
    }
}

/// The device refuses each ReadPropertyMultiple for the size of its answer,
/// and loses a ReadProperty in each of two groups, which are read so: that
/// says nothing of the size it takes.
#[tokio::test(start_paused = true)]
async fn a_lost_read_property_leaves_the_size() {
    for lose in [&[][..], &[2], &[2, 6]] {
        let set = |case: &Case| {
            let failure = Failure::Abort(AbortReason::SEGMENTATION_NOT_SUPPORTED);
            *case.lab.quirks.rpm_above.lock().unwrap() = Some((0, failure));
            let mut left = lose.to_vec();
            case.lab.silent(|quirk| {
                quirk.by = Some(Box::new(move |ask: &Noted| {
                    let has = |n: &u32| ask.objects.iter().any(|(object, _)| *object == ai(*n));
                    let of = left.iter().position(|n| ask.service == RP && has(n));
                    of.map(|at| left.remove(at)).is_some()
                }));
            });
        };
        let what = format!("{lose:?}");
        // No repeats, each of which would be answered.
        let mut watched = Watched::among((4, 8), two(SELDOM), (REQUESTS[1], 0), set).await;
        all_live(&watched, 4, &what).await;
        let refused = limit(&watched);
        watched.add(5..=8);
        all_live(&watched, 8, &what).await;
        let asks = watched.asks(watched.from).into_iter();
        assert_eq!(asks.filter(|ask| ask.lost).count(), lose.len(), "{what}");
        assert_eq!(limit(&watched), refused, "{what}");
        watched.stop().await;
    }
}

/// Two points added one by one lose their first read, and one between them has
/// it answered: a request as large, so neither was lost for its size.
#[tokio::test(start_paused = true)]
async fn an_answered_start_between_two_lost_ones_leaves_the_size() {
    for requests in REQUESTS {
        for (between, limited) in [(true, false), (false, true)] {
            let what = format!("{requests:?}, one answered between {between}");
            let which: &'static [usize] = if between { &[2, 4] } else { &[2, 3] };
            let set = loses(which);
            let mut watched = Watched::among((0, 20), two(SELDOM), (requests, 0), set).await;
            for n in 1..=4 {
                watched.add(n..=n);
                all_live(&watched, n, &what).await;
            }
            assert_eq!(limit(&watched).is_some(), limited, "{what}");
            watched.stop().await;
        }
    }
}

/// A healthy device is taken for one that drops the service after three lost
/// requests in a row if it has one group, and after four if it has more:
/// also if the points are read by ReadProperty alone.
#[tokio::test(start_paused = true)]
async fn a_wrong_guess_takes_three_lost_requests_or_four() {
    for requests in REQUESTS {
        for property in [false, true] {
            let cases: [(u32, &'static [usize], bool); 4] = [
                (12, &[1, 2], false),
                (12, &[1, 2, 3], true),
                (50, &[1, 2, 3], false),
                (50, &[1, 2, 3, 4], true),
            ];
            for (count, which, wrong) in cases {
                let what = format!("{requests:?}, one property {property}, {count}, {which:?}");
                let options = |reads| WatchOptions {
                    reads,
                    ..two(SELDOM)
                };
                let watched = match property {
                    true => {
                        let options = options(alone(false));
                        Watched::properties(count, options, requests, loses(which)).await
                    }
                    false => Watched::new(count, two(SELDOM), requests, loses(which)).await,
                };
                all_live(&watched, count, &what).await;
                // Two lost groups may make the requests smaller all the same.
                assert_eq!(limit(&watched) == Some(1), wrong, "{what}");
                assert!(count > 16 || wrong || limit(&watched).is_none(), "{what}");
                watched.stop().await;
            }
        }
    }
}

/// A poll goes, and is answered by ReadPropertyMultiple, while the last step
/// waits for its turn: the device takes the service, and that isn't asked.
#[tokio::test(start_paused = true)]
async fn a_poll_answered_meanwhile_is_the_last_step() {
    let requests = REQUESTS[1];
    let options = WatchOptions {
        reads: alone(false),
        ..polling()
    };
    let set = loses(&[1, 2, 4]);
    let mut watched = Watched::among((0, 20), options, (requests, 0), set).await;
    watched.add_properties(1..=1);
    tokio::time::sleep(Duration::from_secs(2)).await;
    // Objects of ten properties each: three a group.
    watched.add(2..=4);
    all_live(&watched, 4, "polled").await;
    tokio::time::sleep(EVERY / 2).await;
    let asks = watched.asks(watched.from);
    // The only one for one property is that poll.
    let one = |ask: &&Ask| ask.service == RPM && ask.properties == 1;
    let one: Vec<_> = asks.iter().filter(one).collect();
    assert!(
        matches!(one[..], [poll] if poll.question && !poll.lost),
        "{asks:?}"
    );
    assert_eq!(limit(&watched), None);
    watched.stop().await;
}

/// The client's own link fails between two properties of a row that is read
/// one at a time, its answer being too large: half a row is none, and the
/// point's first values are whole.
#[tokio::test(start_paused = true)]
async fn a_link_that_fails_in_a_row_leaves_no_half_of_it() {
    let late = Duration::from_millis(100);
    for halves in 0..8 {
        let set = |case: &Case| {
            let failure = Failure::Abort(AbortReason::SEGMENTATION_NOT_SUPPORTED);
            *case.lab.quirks.rpm_above.lock().unwrap() = Some((0, failure));
            case.lab.quirks.late.lock().unwrap().all = late;
        };
        let watched = Watched::new(3, two(SELDOM), REQUESTS[1], set).await;
        let unsent = &watched.case.lab.quirks.unsent_reads;
        tokio::time::sleep(late / 2 + halves * late).await;
        unsent.store(true, Ordering::Relaxed);
        tokio::time::sleep(5 * late).await;
        for lease in &watched.leases {
            let snapshot = lease.snapshot();
            let half = snapshot.rows.iter().any(|(_, value)| value.is_ok())
                && snapshot.rows.iter().any(|(_, value)| value.is_err());
            assert!(!half, "after {halves}: {}", said(lease));
        }
        watched.stop().await;
    }
}
