//! First reads of a device that leaves every ReadPropertyMultiple
//! unanswered and answers ReadProperty, and of those that only lose some.

use super::*;
use crate::device::test_bus::failure::Failure;

/// The client's defaults, and one attempt of three seconds: each with how
/// long such a device takes to give its first values, however many points it
/// has. That is two groups, the row the search begins with and one property
/// of it.
const UNSERVED: [(Requests, u64); 2] = [(DEFAULTS, 24 + 6 + 6 + 6), (REQUESTS[1], 3 * 4)];

/// `count` polled points of two properties each.
fn many(poll_every: Duration) -> WatchOptions {
    WatchOptions {
        max_points: 1_000,
        ..two(poll_every)
    }
}

/// How large a request the client takes the device to answer.
fn limit(watched: &Watched) -> Option<usize> {
    watched.case.lab.client.rpm_limit(&watched.case.lab.at)
}

/// All `points` become live, and none is called silent before.
async fn all_live(watched: &Watched, points: u32, what: &str) -> Duration {
    wait(HOUR, what, || {
        let silent = |lease: &Lease| lease.snapshot().why == Some(Why::Unanswered);
        assert!(!watched.leases.iter().any(silent), "{what}");
        watched.live(1..=points)
    })
    .await;
    watched.from.elapsed()
}

/// The device drops every ReadPropertyMultiple, however small. The point the
/// probe read tells that after two asks, and all are read by ReadProperty
/// then: a hundred points more cost no more timeouts.
#[tokio::test(start_paused = true)]
async fn a_device_that_drops_the_service_is_found_by_the_point_the_probe_read() {
    for (requests, seconds) in UNSERVED {
        for points in [20, 50, 200] {
            let what = format!("{requests:?}, {points} points");
            let drops = |case: &Case| case.lab.silent(|quirk| quirk.above = Some(0));
            let watched = Watched::new(points, many(SELDOM), requests, drops).await;
            let took = all_live(&watched, points, &what).await;
            let expected = Duration::from_secs(seconds);
            assert!(took.abs_diff(expected) <= TICK, "{what}: {took:?}");
            assert_eq!(limit(&watched), Some(1), "{what}");
            let asks = watched.asks(watched.from).into_iter();
            let lost: Vec<Ask> = asks.filter(|ask| ask.lost).collect();
            let mut last: Vec<_> = lost
                .iter()
                .map(|a| (a.inputs.clone(), a.properties))
                .collect();
            last.dedup();
            let [.., (row, two), (alone, one)] = &last[..] else {
                panic!("{what}: {last:?}");
            };
            assert!(row == alone && row.len() == 1, "{what}: {last:?}");
            assert_eq!((*two, *one), (2, 1), "{what}: {last:?}");
            watched.stop().await;
        }
    }
}

/// The device loses those of its ReadPropertyMultiple requests, counted from
/// 1 with repeats aside, and nothing else.
fn loses(which: &'static [usize]) -> impl FnOnce(&Case) {
    move |case: &Case| {
        let mut seen: Vec<Vec<(ObjectIdentifier, usize)>> = Vec::new();
        let by = move |ask: &Noted| {
            if ask.service != RPM {
                return false;
            }

            let of = ask.objects.clone();
            if seen.last() != Some(&of) {
                seen.push(of);
            }
            which.contains(&seen.len())
        };
        case.lab.silent(|quirk| quirk.by = Some(Box::new(by)));
    }
}

/// A healthy device that loses one group, and the first ask of the search
/// too: each has an answer after it that shows the service, so the size
/// learnt from silence doesn't change, whether other groups wait or not.
#[tokio::test(start_paused = true)]
async fn a_healthy_device_that_loses_a_few_is_asked_for_as_much() {
    for requests in REQUESTS {
        let one: [&[usize]; 2] = [&[1], &[1, 2]];
        // Of several groups the others go first.
        let several: [&[usize]; 2] = [&[1], &[1, 5]];
        let cases = one.map(|lost| (12, lost)).into_iter();
        for (points, lost) in cases.chain(several.map(|lost| (50, lost))) {
            let what = format!("{requests:?}, {points} points, {lost:?} lost");
            let watched = Watched::new(points, two(SELDOM), requests, loses(lost)).await;
            all_live(&watched, points, &what).await;
            assert_eq!(limit(&watched), None, "{what}");
            // The polls neither.
            tokio::time::sleep(2 * SELDOM).await;
            assert_eq!(limit(&watched), None, "{what}");
            let polls = watched.asks(watched.from).into_iter().rev();
            let most = polls.take(4).map(|ask| ask.inputs.len()).max();
            assert_eq!(most, Some(points.min(16) as usize), "{what}");
            watched.stop().await;
        }
    }
}

/// One more in a row, the probes between them answered, and the device is
/// taken for one that drops the service. It has the right values, one
/// property at a time, and takes whole groups again once the hour is over.
#[tokio::test(start_paused = true)]
async fn a_wrong_guess_is_over_after_the_hour() {
    for requests in REQUESTS {
        for (points, lost) in [(12, &[1, 2, 3][..]), (50, &[1, 2, 3, 4])] {
            let what = format!("{requests:?}, {points} points, {lost:?} lost");
            let watched = Watched::new(points, many(SELDOM), requests, loses(lost)).await;
            all_live(&watched, points, &what).await;
            assert_eq!(limit(&watched), Some(1), "{what}");
            let alone = Instant::now();
            tokio::time::sleep(HOUR - 2 * SELDOM).await;
            let asks = watched.asks(alone);
            assert!(asks.iter().all(|ask| ask.service == RP), "{what}");
            tokio::time::sleep(4 * SELDOM).await;
            assert_eq!(limit(&watched), None, "{what}");
            let again = Instant::now();
            tokio::time::sleep(SELDOM).await;
            let asks = watched.asks(again);
            assert_eq!(asks.len(), points.div_ceil(16) as usize, "{what}: {asks:?}");
            assert!(watched.live(1..=points), "{what}");
            watched.stop().await;
        }
    }
}

/// The device drops the service and was silent before, so the probe after its
/// first group is the question, as the last thing it answered. Points at the
/// front that never answer are no use: the first of the three asked by
/// ReadProperty before their turn that answers is the one for the last step.
/// With three silent ones the rounds go on as they do for any device.
#[tokio::test(start_paused = true)]
async fn a_point_is_looked_for_if_the_probe_was_the_question() {
    for requests in REQUESTS {
        for silent in 0..4 {
            let what = format!("{requests:?}, {silent} silent");
            let set = |case: &Case| {
                case.lab.silent(|quirk| {
                    quirk.above = Some(0);
                    quirk.reads = true;
                });
            };
            let watched = Watched::new(12, two(SELDOM), requests, set).await;
            let gone = || watched.leases.iter().all(is_unreachable);
            wait(HOUR, &what, gone).await;
            watched.case.lab.silent(|quirk| {
                quirk.reads = false;
                quirk.objects = (1..=silent).map(ai).collect();
            });
            let from = Instant::now();
            wait(HOUR, &what, || watched.live(silent + 1..=12)).await;
            let asks = watched.asks(from);
            let group = asks.iter().find(|ask| ask.inputs.len() > 1).unwrap();
            // Heard since, a routed device has a whole budget at most too.
            let (first, one) = (watched.case.budget, watched.case.one);
            // Two asks for each silent point and for the one that answers; or,
            // after three silent ones, one for each of the twelve, the second
            // of those three, and the last step.
            let lost = if silent < 3 {
                2 * silent + 2
            } else {
                12 + 3 + 1
            };
            let took = group.at.elapsed();
            let most = first + lost * one + TICK;
            assert!(took + 2 * TICK >= most && took <= most, "{what}: {took:?}");
            assert_eq!(limit(&watched), Some(1), "{what}");
            watched.stop().await;
        }
    }
}

/// The device takes one property in a ReadPropertyMultiple and drops any
/// larger one. The last step is answered, so the service isn't at fault: the
/// rounds go on, each point is read a property at a time in the second, and
/// the size is learnt as for any device, not at once.
#[tokio::test(start_paused = true)]
async fn a_device_that_takes_one_property_is_searched_by_the_rounds() {
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let drops = |case: &Case| case.lab.silent(|quirk| quirk.above = Some(ROW - 2));
        let watched = Watched::new(12, two(SELDOM), requests, drops).await;
        let served = |asks: &[Ask]| {
            let one = |ask: &&Ask| ask.service == RPM && ask.inputs.len() == 1 && !ask.lost;
            asks.iter().filter(one).count()
        };
        wait(HOUR, &what, || served(&watched.asks(watched.from)) > 0).await;
        assert_eq!(limit(&watched), None, "{what}");
        all_live(&watched, 12, &what).await;
        // The group, one ask for each of its points, and none after the last
        // step was answered but those.
        let (first, one) = (watched.case.first(), watched.case.one);
        let took = watched.from.elapsed();
        let most = first + 12 * one + TICK;
        assert!(took + 2 * TICK >= most && took <= most, "{what}: {took:?}");
        assert_eq!(served(&watched.asks(watched.from)), 1, "{what}");
        // Learnt by then, from the points that answered in the second.
        assert_eq!(limit(&watched), Some(1), "{what}");
        watched.stop().await;
    }
}

/// Each point watches one property and reads no other, which takes a
/// ReadProperty if it is asked for alone. So the last step follows the first
/// of those at once, and the device costs its lost groups and that one ask.
#[tokio::test(start_paused = true)]
async fn points_of_one_property_need_one_ask_to_tell() {
    for requests in REQUESTS {
        for (count, groups) in [(12, 1), (200, 2)] {
            let what = format!("{requests:?}, {count} points");
            let options = WatchOptions {
                reads: Reads {
                    first: Vec::new(),
                    name: false,
                    ..Reads::value()
                },
                ..many(SELDOM)
            };
            let case = Case::start(count, options, requests).await;
            case.lab.note_reads();
            case.lab.silent(|quirk| quirk.above = Some(0));
            let from = Instant::now();
            let points = (1..=count).map(|input| Point {
                watched: crate::watch::Watched::Property {
                    property: PropertyIdentifier::PRESENT_VALUE,
                    index: None,
                },
                ..case.lab.object(ai(input))
            });
            let leases = case.lab.hub.watch_all(
                points
                    .map(|point| (point, PointOptions::default()))
                    .collect(),
            );
            let watched = Watched {
                case,
                from,
                leases: leases.unwrap(),
            };
            all_live(&watched, count, &what).await;
            let mut lost = watched.asks(from);
            lost.retain(|ask| ask.lost);
            lost.dedup_by_key(|ask| ask.inputs.clone());
            let lost: Vec<usize> = lost.iter().map(|ask| ask.inputs.len()).collect();
            assert_eq!(lost.len(), groups + 1, "{what}: {lost:?}");
            assert_eq!(lost.last(), Some(&1), "{what}: {lost:?}");
            assert_eq!(limit(&watched), Some(1), "{what}");
            watched.stop().await;
        }
    }
}

/// The device goes away once the first ask of the point it answered went
/// unanswered: the last step has a probe after it, which is lost too. So the
/// device is silent, and not taken for one that drops the service; back, and
/// healthy, it is asked for whole groups.
#[tokio::test(start_paused = true)]
async fn a_device_gone_before_the_last_step_is_silent() {
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let drops = |case: &Case| case.lab.silent(|quirk| quirk.above = Some(0));
        let watched = Watched::new(12, two(SELDOM), requests, drops).await;
        let asked = |watched: &Watched| {
            let last_step = |ask: &Ask| ask.service == RPM && ask.properties == 1;
            watched.asks(watched.from).iter().any(last_step)
        };
        wait(HOUR, &what, || asked(&watched)).await;
        watched.case.lab.silent(|quirk| quirk.reads = true);
        let gone = || watched.leases.iter().all(is_unreachable);
        wait(HOUR, &what, gone).await;
        assert_eq!(limit(&watched), None, "{what}");
        watched.case.lab.silent(|quirk| {
            (quirk.reads, quirk.above) = (false, None);
        });
        let back = Instant::now();
        wait(HOUR, &what, || watched.live(1..=12)).await;
        let largest = watched.asks(back).iter().map(|ask| ask.inputs.len()).max();
        assert_eq!(largest, Some(12), "{what}");
        assert_eq!(limit(&watched), None, "{what}");
        watched.stop().await;
    }
}

/// Three silent points, which fill a request, and one behind them that the
/// device answers with a failure of the whole: an answer all the same, so it
/// takes the service. None of the three has its second ask before its turn.
#[tokio::test(start_paused = true)]
async fn a_request_failed_as_a_whole_shows_the_service() {
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let set = |case: &Case| {
            let failure = Failure::UNKNOWN_OBJECT;
            *case.lab.quirks.rpm_above.lock().unwrap() = Some((0, failure));
            case.lab
                .silent(|quirk| quirk.objects = (1..=3).map(ai).collect());
        };
        let options = WatchOptions {
            reads: Reads::points(),
            ..two(SELDOM)
        };
        let watched = Watched::new(4, options, requests, set).await;
        wait(HOUR, &what, || {
            watched.leases[..3].iter().all(is_unreachable)
        })
        .await;
        let mut asks = watched.asks(watched.from);
        asks.retain(|ask| ask.lost && ask.inputs.len() == 1);
        asks.dedup_by_key(|ask| (ask.service, ask.inputs.clone()));
        let asks: Vec<_> = asks.iter().map(|a| (a.service, a.inputs[0])).collect();
        let rounds = [(RPM, 1), (RPM, 2), (RPM, 3), (RP, 1), (RP, 2), (RP, 3)];
        assert!(asks.starts_with(&rounds), "{what}: {asks:?}");
        watched.stop().await;
    }
}
