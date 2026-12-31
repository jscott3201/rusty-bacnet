//! A request for several first reads that goes unanswered for no point of
//! its: it is too large for the device, or the device is silent.

use super::*;

/// The device drops every request above a size, though it answers each point
/// alone. Every point has its first value and none is unreachable. Two groups
/// in a row are lost and searched, and count as misses of their size, so the
/// next ask for half as much; once that is within what the device takes, no
/// request of a later start is lost, nor any of the polls.
#[tokio::test(start_paused = true)]
async fn a_size_the_device_drops_is_learnt_by_the_first_reads() {
    for requests in REQUESTS {
        // Half of 16 points fit, or 2 of them, which takes the first reads
        // of 48 points to find.
        for (above, takes, points) in [(RIDERS + 8 * ROW, 8, 50), (RIDERS + 2 * ROW, 2, 60)] {
            let what = format!("{requests:?}, above {above}");
            let drops = |case: &Case| case.lab.silent(|quirk| quirk.above = Some(above));
            let options = two(SELDOM);
            let start = Watched::among((points, 90), options, (requests, 0), drops);
            let mut watched = start.await;
            wait(HOUR, &what, || {
                assert!(!watched.leases.iter().any(is_unreachable), "{what}");
                watched.live(1..=points)
            })
            .await;
            let limit = watched.case.lab.client.rpm_limit(&watched.case.lab.at);
            assert_eq!(limit, Some(2 * takes), "{what}");
            let asks = watched.asks(watched.from).into_iter();
            let groups = asks
                .filter(|ask| ask.inputs.len() > 1)
                .map(|ask| ask.inputs);
            let mut groups: Vec<Vec<u32>> = groups.collect();
            groups.dedup();
            let sizes: Vec<usize> = groups.iter().map(Vec::len).collect();
            // The search begins with the last point, which the probe read.
            let expected: &[usize] = match takes {
                8 => &[16, 16, 8, 8],
                _ => &[16, 16, 8, 8, 4, 4, 2],
            };
            assert_eq!(sizes, expected, "{what}");

            let learnt = Instant::now();
            watched.add(points + 1..=points + 30);
            settle().await;
            assert!(watched.live(1..=points + 30), "{what}");
            let sizes = watched.asks(learnt).into_iter().map(|ask| ask.inputs.len());
            assert!(sizes.max() == Some(takes), "{what}");
            tokio::time::sleep(SELDOM + SELDOM / 2).await;
            assert_eq!(watched.case.lab.lost(learnt), [], "{what}");
            watched.stop().await;
        }
    }
}

/// One group is lost for no fault of any point, and each point of it answers
/// alone: one miss, which teaches nothing. The next groups are as large.
#[tokio::test(start_paused = true)]
async fn one_lost_group_leaves_the_size() {
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let loses = |case: &Case| {
            let tries = (case.first().as_nanos() / case.one.as_nanos()) as usize;
            case.lab.silent(|quirk| quirk.next = tries);
        };
        let watched = Watched::among((20, 60), two(SELDOM), (requests, 0), loses);
        let mut watched = watched.await;
        let most = watched.case.first() + TICK;
        wait(most, &what, || watched.live(1..=20)).await;
        let from = Instant::now();
        watched.add(21..=60);
        settle().await;
        assert!(watched.live(1..=60), "{what}");
        let sizes = watched.asks(from).into_iter().map(|ask| ask.inputs.len());
        assert_eq!(sizes.collect::<Vec<_>>(), [16, 16, 8], "{what}");
        let limit = watched.case.lab.client.rpm_limit(&watched.case.lab.at);
        assert_eq!(limit, None, "{what}");
        watched.stop().await;
    }
}

/// The device drops each request that asks which instance it is. A group
/// lost with that question is no miss of its size, so the next one lost is the
/// first, and teaches nothing.
#[tokio::test(start_paused = true)]
async fn a_question_never_answered_is_no_miss_of_the_size() {
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let ignores = |case: &Case| case.lab.silent(|quirk| quirk.wildcard = true);
        let watched = Watched::among((16, 32), two(SELDOM), (requests, 0), ignores);
        let mut watched = watched.await;
        let most = watched.case.first() + TICK;
        wait(most, &what, || watched.live(1..=16)).await;
        let tries = (watched.case.budget.as_nanos() / watched.case.one.as_nanos()) as usize;
        watched.case.lab.silent(|quirk| quirk.next = tries);
        let from = Instant::now();
        watched.add(17..=32);
        let most = watched.case.budget + TICK;
        wait(most, &what, || watched.live(1..=32)).await;
        let asks = watched.asks(from);
        assert!(asks[0].lost && !asks[0].question, "{what}: {asks:?}");
        let limit = watched.case.lab.client.rpm_limit(&watched.case.lab.at);
        assert_eq!(limit, None, "{what}");
        watched.stop().await;
    }
}

/// The device drops the question which it is, and the one point that answers
/// the probe is dropped meanwhile. All that are left were lost, so the
/// probe after the silent one's ask goes to the other: the silent one again
/// would make the device silent.
#[tokio::test(start_paused = true)]
async fn the_probe_goes_to_another_point_than_the_one_just_lost() {
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let set = |case: &Case| {
            case.lab.silent(|quirk| {
                quirk.wildcard = true;
                quirk.objects = vec![ai(1)];
            });
        };
        let mut watched = Watched::new(3, two(SELDOM), requests, set).await;
        let (first, one) = (watched.case.first(), watched.case.one);
        tokio::time::sleep(one / 2).await;
        drop(watched.leases.pop());
        wait(first + one + TICK, &what, || watched.live([2])).await;
        let asks = watched.asks(watched.from + first);
        let of: Vec<_> = asks.iter().map(|a| (a.service, &a.inputs[..])).collect();
        assert_eq!(of[..3], [(RP, &[3][..]), (RPM, &[1]), (RP, &[2])], "{what}");
        watched.stop().await;
    }
}

/// Two losses, with a request as large answered after the first: that one
/// wasn't lost for its size, so the two teach nothing. Neither do two groups
/// lost so, nor two asks of a point alone in one search, whose second round
/// comes after the answers of all the others.
#[tokio::test(start_paused = true)]
async fn an_answer_as_large_between_two_losses_leaves_the_size() {
    for requests in REQUESTS {
        // The groups with a point of the first are lost, and the asks alone of
        // the second, each until the point was read.
        for (groups, alone) in [(vec![5, 41], vec![]), (vec![5], vec![5, 7])] {
            let what = format!("{requests:?}, {groups:?}, {alone:?}");
            let loses = |case: &Case| {
                let mut read: Vec<ObjectIdentifier> = Vec::new();
                let (groups, alone) = (groups.clone(), alone.clone());
                let loses = move |ask: &Noted| {
                    let mut of = ask.objects.iter().map(|(object, _)| *object);
                    let which = if ask.objects.len() > 1 {
                        &groups
                    } else {
                        &alone
                    };
                    let new = |input: &u32| !read.contains(&ai(*input));
                    let new: Vec<_> = which.iter().filter(|i| new(i)).map(|i| ai(*i)).collect();
                    let lost = ask.service == RPM && of.any(|object| new.contains(&object));
                    if !lost {
                        read.extend(ask.objects.iter().map(|(object, _)| *object));
                    }
                    lost
                };
                case.lab.silent(|quirk| quirk.by = Some(Box::new(loses)));
            };
            // The device answers the question first, which else may be why.
            let watched = Watched::among((4, 80), two(SELDOM), (requests, 0), loses);
            let mut watched = watched.await;
            settle().await;
            assert!(watched.live(1..=4), "{what}");
            watched.add(5..=40);
            let most = watched.case.budget + 2 * watched.case.one + TICK;
            wait(most, &what, || watched.live(1..=40)).await;
            let limit = || watched.case.lab.client.rpm_limit(&watched.case.lab.at);
            assert_eq!(limit(), None, "{what}");
            let from = Instant::now();
            watched.add(41..=56);
            let most = watched.case.budget + watched.case.one + TICK;
            wait(most, &what, || watched.live(1..=56)).await;
            let limit = watched.case.lab.client.rpm_limit(&watched.case.lab.at);
            assert_eq!(limit, None, "{what}");
            let asks = watched.asks(from);
            assert_eq!(asks[0].lost, groups.len() > 1, "{what}: {asks:?}");
            assert_eq!(asks[0].inputs.len(), 16, "{what}: {asks:?}");
            watched.stop().await;
        }
    }
}

/// A point of the first group is silent, and so is the last one watched, which
/// the probe goes to: the question tells that the device is there. No healthy
/// point is unreachable, and the first has its value after the group, that
/// probe and the question: 48 s at the defaults, and 54 s behind a router. The
/// others of its group have theirs once it was asked for alone twice.
#[tokio::test(start_paused = true)]
async fn a_silent_last_point_makes_no_silent_device() {
    for requests in REQUESTS {
        for points in [12, 50] {
            let what = format!("{requests:?}, {points} points");
            let silent = [1, points];
            let set = |case: &Case| {
                case.lab
                    .silent(|quirk| quirk.objects = silent.map(ai).to_vec());
            };
            // Rows of ten properties, so that others wait behind the group.
            let options = WatchOptions {
                poll_every: SELDOM,
                ..polling()
            };
            let watched = Watched::new(points, options, requests, set).await;
            let healthy = || watched.leases[1..points as usize - 1].iter();
            let reached = || assert!(!healthy().any(is_unreachable), "{what}");
            let first = wait(HOUR, &what, || {
                reached();
                healthy().any(is_live)
            });
            let first = first.await;
            let probed = watched.case.first() + watched.case.budget;
            assert!(first <= probed + TICK, "{what}: {first:?}");
            let all = wait(HOUR, &what, || {
                reached();
                watched.live(2..=points - 1)
            });
            all.await;
            let all = watched.from.elapsed();
            let most = probed + 2 * watched.case.one + 2 * TICK;
            assert!(all <= most, "{what}: {all:?}");
            watched.stop().await;
        }
    }
}

/// A silent device: all its points are unreachable at once, those of the
/// group that found it and those that wait, after that, one probe, which has
/// every attempt too, as nothing shows how slow it is, and the question. At the
/// defaults that is 24 s, 24 s and 6 s. No other request goes until it is back,
/// and then they are read in groups again.
#[tokio::test(start_paused = true)]
async fn a_silent_device_has_no_group_searched() {
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let gone = |case: &Case| case.lab.silent(|quirk| quirk.reads = true);
        let watched = Watched::new(50, two(EVERY), requests, gone).await;
        let within = watched.case.first() + watched.case.budget + watched.case.one;
        let took = wait(HOUR, &what, || super::super::together(&watched.leases)).await;
        assert!(took.abs_diff(within) <= TICK, "{what}: {took:?}");
        for lease in &watched.leases {
            let why = lease.snapshot().why;
            assert!(matches!(why, Some(Why::NoAnswer(_))), "{what}: {why:?}");
        }
        let silent = Instant::now();
        tokio::time::sleep(10 * EVERY).await;
        // The probes ask for one thing each.
        let one_each = |ask: &Ask| ask.service == RP && ask.inputs.len() <= 1;
        assert!(watched.asks(silent).iter().all(one_each), "{what}");

        watched.case.lab.silent(|quirk| quirk.reads = false);
        let back = Instant::now();
        wait(2 * SELDOM, &what, || watched.live(1..=50)).await;
        let asks = watched.asks(back).into_iter();
        let groups = asks
            .filter(|ask| ask.service == RPM)
            .map(|ask| ask.inputs.len());
        let groups: Vec<usize> = groups.collect();
        assert_eq!(groups[..4], [16, 16, 16, 2], "{what}: {groups:?}");
        assert_eq!(watched.case.lab.lost(back), [], "{what}");
        watched.stop().await;
    }
}

/// The device goes silent as a group is searched, which ends the search: its
/// points are read in groups once the device is back, none of them called
/// silent for the asks lost with it.
#[tokio::test(start_paused = true)]
async fn a_device_gone_in_a_search_ends_it() {
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let set = |case: &Case| case.lab.silent(|quirk| quirk.objects = vec![ai(1), ai(3)]);
        let watched = Watched::new(20, two(SELDOM), requests, set).await;
        let (first, one) = (watched.case.first(), watched.case.one);
        // The first ask of the second round is out, for the first of them.
        tokio::time::sleep(first + 2 * one + one / 2).await;
        assert!(watched.live(4..=20), "{what}");
        watched.case.lab.silent(|quirk| quirk.reads = true);
        wait(2 * one + TICK, &what, || {
            super::super::together(&watched.leases)
        })
        .await;
        for lease in &watched.leases {
            assert_ne!(lease.snapshot().why, Some(Why::Unanswered), "{what}");
        }
        watched.case.lab.silent(|quirk| {
            quirk.reads = false;
            quirk.objects.clear();
        });
        let back = Instant::now();
        wait(2 * SELDOM, &what, || watched.live(1..=20)).await;
        let asks = watched.asks(back).into_iter();
        let groups = asks.filter(|ask| ask.service == RPM);
        let groups: Vec<Vec<u32>> = groups.map(|ask| ask.inputs).collect();
        assert!(groups.iter().any(|group| group.len() == 16), "{what}");
        assert!(groups.contains(&vec![1, 3]), "{what}: {groups:?}");
        watched.stop().await;
    }
}

/// What a device never answers.
#[derive(Debug, Clone, Copy)]
enum Never {
    /// What it is asked for AI 2,
    Point,
    /// or which instance it is.
    Question,
}

/// A device that answers each request after one and a half timeouts, and
/// leaves its first one, with every attempt, unanswered: the probe after it
/// is answered, so the first values are there after that and one request
/// more, and not after minutes of silence. For a quick one that takes no
/// longer than before.
#[tokio::test(start_paused = true)]
async fn a_slow_device_that_drops_its_first_group_is_found_there() {
    let requests = REQUESTS.into_iter().filter(|(_, retries, _)| *retries > 0);
    for requests in requests {
        for silent_after in [1, 3] {
            for never in [Never::Point, Never::Question] {
                for slow in [true, false] {
                    let what = format!("{requests:?}, {silent_after}, {never:?}, slow: {slow}");
                    let options = WatchOptions {
                        silent_after,
                        ..polling()
                    };
                    let case = Case::start(8, options, requests).await;
                    let late = if slow {
                        case.one * 3 / 2
                    } else {
                        Duration::ZERO
                    };
                    case.lab.quirks.late.lock().unwrap().all = late;
                    case.lab.silent(|quirk| match never {
                        Never::Point => quirk.objects = vec![ai(2)],
                        Never::Question => quirk.wildcard = true,
                    });
                    let leases = case.watch(8);
                    let took = wait(HOUR, &what, || leases.iter().any(is_live)).await;
                    // The probes before the last are lost, sent once each.
                    let lost = if slow { silent_after - 1 } else { 0 };
                    let most = case.first() + case.one * u32::from(lost) + 2 * late;
                    assert!(took <= most + TICK, "{what}: {took:?}");
                    drop(leases);
                    case.lab.stop().await;
                }
            }
        }
    }
}
