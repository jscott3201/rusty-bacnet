//! A request for several first reads that goes unanswered: which of its
//! points is why, how soon the others have their values, and what a start
//! added meanwhile pays.

use super::super::LONG;
use super::*;

/// How long the requests of a few points take at ten a second.
const FEW: Duration = Duration::from_secs(4);

impl Watched {
    /// The device never answers for `silent`.
    async fn with_silent(
        points: u32,
        options: WatchOptions,
        (requests, per_second): (Requests, u32),
        silent: &[u32],
    ) -> Self {
        let set = |case: &Case| {
            let objects = silent.iter().map(|input| ai(*input)).collect();
            case.lab.silent(|quirk| quirk.objects = objects);
        };
        Self::among((points, points), options, (requests, per_second), set).await
    }

    /// Wait until all of `inputs` have a value: how long after the watch
    /// began. No other point but those of `silent` is unreachable meanwhile.
    async fn values(&self, inputs: impl IntoIterator<Item = u32>, silent: &[u32]) -> Duration {
        let inputs: Vec<u32> = inputs.into_iter().filter(|n| !silent.contains(n)).collect();
        wait(HOUR, "the values", || {
            for (lease, input) in self.leases.iter().zip(1..) {
                let gone = is_unreachable(lease) && !silent.contains(&input);
                assert!(!gone, "{input}: {:?}", lease.snapshot());
            }
            self.live(inputs.iter().copied())
        })
        .await;
        self.from.elapsed()
    }

    /// Wait until each of `silent` is known to be: how long after the watch
    /// began. All other points are live.
    async fn reported(&self, silent: &[u32]) -> Duration {
        let known = || silent.iter().all(|input| unanswered(self.point(*input)));
        wait(HOUR, "the silent ones", known).await;
        for (lease, input) in self.leases.iter().zip(1..) {
            assert!(silent.contains(&input) || is_live(lease), "{input}");
        }
        self.from.elapsed()
    }

    /// The asks for `input` alone.
    fn alone(&self, input: u32) -> Vec<String> {
        let asks = self.asks(self.from).into_iter();
        shown(&asks.filter(|ask| ask.inputs == [input]).collect::<Vec<_>>())
    }
}

/// One of 50 points never answers, wherever it is. The others have their
/// values one request budget and one timeout later than without it, and the
/// silent one is known a timeout after that: asked twice alone, once each way.
/// No request goes but those of the groups, of its group's points, and the
/// probes: one after each lost request, and one before the second ask, for
/// the time since the first.
#[tokio::test(start_paused = true)]
async fn one_silent_point_costs_the_others_a_budget_and_a_timeout() {
    for requests in REQUESTS {
        for silent in [1, 16, 17, 50] {
            let what = format!("{requests:?}, {silent} is silent");
            let watched = Watched::with_silent(50, two(SELDOM), (requests, 0), &[silent]).await;
            let one = watched.case.one;
            // Nobody has heard the device before its first group.
            let budget = match silent {
                ..=16 => watched.case.first(),
                _ => watched.case.budget,
            };
            let took = watched.values(1..=50, &[silent]).await;
            assert!(took <= budget + one + TICK, "{what}: {took:?}");
            let took = watched.reported(&[silent]).await;
            assert!(took <= budget + 2 * one + TICK, "{what}: {took:?}");
            let twice = [format!("RPM {silent} lost"), format!("RP {silent} lost")];
            assert_eq!(watched.alone(silent), twice, "{what}");
            assert_eq!(watched.point(silent).snapshot().why, Some(Why::Unanswered));
            let asks = watched.asks(watched.from);
            let group = if silent > 48 { 2 } else { 16 };
            let attempts = (budget.as_nanos() / one.as_nanos()) as usize;
            let most = 3 + attempts + group + 1 + 4;
            assert!(asks.len() <= most, "{what}: {asks:?}");
            watched.stop().await;
        }
    }
}

/// Eight of 50 points never answer, all at the front of the first of the
/// four groups they start in, at ten requests a second: the points of the
/// others have their values after one budget and a few seconds, and the eight
/// healthy ones of the first group after eight timeouts more. At the client's
/// defaults that is 24 s and 72 s, and the requests' own time.
#[tokio::test(start_paused = true)]
async fn eight_silent_points_in_front_cost_a_timeout_each() {
    let silent: Vec<u32> = (1..=8).collect();
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let watched = Watched::with_silent(50, two(SELDOM), (requests, 10), &silent).await;
        let (first, one) = (watched.case.first(), watched.case.one);
        let others = watched.values(17..=50, &silent).await;
        assert!(others <= first + FEW, "{what}: {others:?}");
        let all = watched.values(1..=50, &silent).await;
        assert!(all <= first + 8 * one + FEW, "{what}: {all:?}");
        if requests == DEFAULTS {
            let seconds = Duration::from_secs;
            assert!(
                others <= seconds(28) && all <= seconds(76),
                "{others:?} {all:?}"
            );
        }
        let known = watched.reported(&silent).await;
        assert!(known <= first + 16 * one + 2 * FEW, "{what}: {known:?}");
        watched.stop().await;
    }
}

/// The same eight, two in each of the four groups: the three others are lost
/// too, a timeout each, and then each silent point costs one. At the client's
/// defaults that is 24 s, 3 × 6 s and 8 × 6 s, 90 s in all, for four groups
/// and no other number, where the last point answers the probe. If it is one of
/// the eight, that is lost with every attempt, 24 s, and only the question is
/// answered: the first two are asked by ReadProperty before their turn then,
/// 2 × 6 s, in vain.
#[tokio::test(start_paused = true)]
async fn eight_silent_points_in_four_groups_cost_three_timeouts_more() {
    let silent = [1, 2, 17, 18, 33, 34, 49, 50];
    for (requests, points) in REQUESTS.into_iter().flat_map(|r| [(r, 52), (r, 50)]) {
        let what = format!("{requests:?}, {points} points");
        let watched = Watched::with_silent(points, two(SELDOM), (requests, 10), &silent).await;
        let (first, one) = (watched.case.first(), watched.case.one);
        let all = watched.values(1..=points, &silent).await;
        let probed = match points {
            50 => watched.case.budget + 2 * one,
            _ => Duration::ZERO,
        };
        let most = first + probed + (3 + 8) * one + 2 * FEW;
        assert!(all <= most, "{what}: {all:?}");
        if requests == DEFAULTS {
            let seconds = Duration::from_secs;
            let of = |all| seconds(66)..=seconds(all);
            let most = if points == 50 { 126 } else { 96 };
            assert!(of(most).contains(&all), "{all:?}");
        }
        let groups = watched.asks(watched.from).into_iter();
        let mut groups: Vec<_> = groups
            .map(|ask| ask.inputs)
            .filter(|i| i.len() > 1)
            .collect();
        groups.dedup();
        assert_eq!(groups.len(), 4, "{what}: {groups:?}");
        // Each was lost for its silent points, and none for its size.
        watched.reported(&silent).await;
        let limit = watched.case.lab.client.rpm_limit(&watched.case.lab.at);
        assert_eq!(limit, None, "{what}");
        watched.stop().await;
    }
}

/// How late each poll of the points on `of` went, from the first at or after
/// `from`: how much more than an interval after the one before it.
fn lates(watched: &Watched, of: u32, from: Instant) -> Vec<Duration> {
    let asks = watched.asks(from).into_iter();
    let polls = asks.filter(|ask| ask.inputs.contains(&of) && !ask.lost);
    let polls: Vec<Instant> = polls.map(|ask| ask.at).collect();
    let gaps = polls.windows(2).map(|two| two[1] - two[0]);
    gaps.map(|gap| gap.saturating_sub(EVERY)).collect()
}

/// The eight in front with the points polled each ten seconds: the search
/// goes on between the polls, one ask at least for each interval, and makes
/// no poll of the points already read later than one ask takes.
#[tokio::test(start_paused = true)]
async fn the_search_goes_on_between_the_polls() {
    let silent: Vec<u32> = (1..=8).collect();
    for requests in LONG {
        let what = format!("{requests:?}");
        let watched = Watched::with_silent(50, two(EVERY), (requests, 10), &silent).await;
        let one = watched.case.one;
        watched.values(17..=50, &silent).await;
        let from = Instant::now();
        let all = watched.values(1..=50, &silent).await;
        let ask = one.max(EVERY);
        assert!(
            all <= watched.case.first() + 9 * ask + 2 * FEW,
            "{what}: {all:?}"
        );
        watched.reported(&silent).await;
        let until = Instant::now();
        for late in lates(&watched, 20, from) {
            assert!(late <= one + TICK + FEW / 4, "{what}: {late:?}");
        }
        let asks = watched.asks(from).into_iter();
        let polls = asks.filter(|ask| ask.inputs.contains(&20) && ask.at < until);
        let polls: Vec<Instant> = polls.map(|ask| ask.at).collect();
        assert!(polls.len() > 1, "{what}");
        for two in polls.windows(2) {
            let asks = watched
                .asks(two[0])
                .into_iter()
                .take_while(|ask| ask.at < two[1]);
            let alone = |ask: &Ask| ask.inputs.len() == 1 && ask.inputs[0] <= 16;
            assert!(
                asks.filter(alone).count() > 0,
                "{what}: at {:?}",
                two[0] - from
            );
        }
        watched.stop().await;
    }
}

/// One answer is lost as each point of a group is asked alone: that point is
/// asked the other way once the others have their values, and has its own. None
/// is unreachable meanwhile.
#[tokio::test(start_paused = true)]
async fn one_answer_lost_in_the_first_round_makes_no_point_unreachable() {
    for requests in REQUESTS {
        for third in [1, 3, 16] {
            let what = format!("{requests:?}, the ask for {third}");
            let loses = |case: &Case| {
                let tries = (case.first().as_nanos() / case.one.as_nanos()) as usize;
                // The group is lost, a probe is answered, and the group of the
                // points behind it. So are the asks alone up to that one.
                let mut then = vec![true; tries];
                then.extend(vec![false; 1 + 1 + third - 1]);
                then.push(true);
                case.lab.silent(|quirk| quirk.then = then.into());
            };
            let watched = Watched::new(20, two(SELDOM), requests, loses).await;
            let took = watched.values(1..=20, &[]).await;
            let most = watched.case.first() + watched.case.one + TICK;
            assert!(took <= most, "{what}: {took:?}");
            let input = u32::try_from(third).unwrap();
            let asks = watched.alone(input);
            let lost = format!("RPM {input} lost");
            let again = format!("RP {input}");
            assert_eq!(asks, [lost, again.clone(), again], "{what}");
            watched.stop().await;
        }
    }
}

/// Watches are added one after another without a pause as a group with two
/// silent points is searched. The starts that waited as the group was lost go
/// first, and then its healthy points have their values; those that waited as
/// that round was over go next, and then the silent ones are known. A start
/// added later pays a timeout at most for each silent point of the round
/// before it, no poll being due.
#[tokio::test(start_paused = true)]
async fn watches_added_all_the_while_hold_up_no_round() {
    /// The lost group, and one watch more each so often.
    const GROUP: u32 = 16;
    const PAUSE: Duration = Duration::from_millis(100);
    let silent = [1, 2];
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let set = |case: &Case| {
            let objects = silent.map(ai).to_vec();
            case.lab.silent(|quirk| quirk.objects = objects);
        };
        let options = WatchOptions {
            max_points: 1_000,
            ..two(SELDOM)
        };
        let mut watched = Watched::among((GROUP, 1_000), options, (requests, 0), set).await;
        let (first, one) = (watched.case.first(), watched.case.one);
        // When each was added, and when it had its value.
        let mut added = vec![(watched.from, None); GROUP as usize];
        let known = |watched: &Watched| silent.iter().all(|n| unanswered(watched.point(*n)));
        while !known(&watched) {
            assert!(watched.from.elapsed() <= first + 5 * one, "{what}");
            let next = u32::try_from(added.len()).unwrap() + 1;
            added.push((Instant::now(), None));
            watched.add(next..=next);
            tokio::time::sleep(PAUSE).await;
            for (lease, (_, live)) in watched.leases.iter().zip(&mut added) {
                if is_live(lease) {
                    live.get_or_insert_with(Instant::now);
                }
            }
        }
        // The first round, and the second, each for both.
        let lost = watched.from + first;
        let healthy = added[2..GROUP as usize]
            .iter()
            .map(|(_, live)| live.unwrap());
        let healthy = healthy.max().unwrap();
        assert!(healthy <= lost + 2 * one + 2 * PAUSE, "{what}");
        let took = watched.from.elapsed();
        assert!(took <= first + 4 * one + 2 * PAUSE, "{what}: {took:?}");
        // Those that waited as it was lost, and all others.
        for (n, (at, live)) in (1..).zip(&added).skip(GROUP as usize) {
            let Some(live) = live else {
                assert!(at.elapsed() <= 2 * one + 2 * PAUSE, "{what}: {n}");
                continue;
            };
            let most = match *at < lost {
                true => lost,
                false => *at + 2 * one,
            };
            assert!(*live <= most + 2 * PAUSE, "{what}: {n}");
        }
        watched.stop().await;
    }
}

/// Four silent points in front of one that is polled each ten seconds, and
/// the second is dropped while its second ask is out. That was lost all the
/// same, so the next ask still waits for the poll it would hold up.
#[tokio::test(start_paused = true)]
async fn an_ask_lost_for_a_dropped_point_counts_for_the_next() {
    let requests = REQUESTS[1];
    let mut watched = Watched::with_silent(5, two(EVERY), (requests, 0), &[1, 2, 3, 4]).await;
    let one = watched.case.one;
    // The group, which the last point is read after; an ask for each of three;
    // a poll, due 10 s after that read; the fourth, and the second round.
    let read = one;
    let last = read + EVERY + one;
    tokio::time::sleep(last + one + one / 2).await;
    let asks = watched.asks(watched.from);
    let last = asks.last().unwrap();
    assert_eq!((last.service, &last.inputs[..]), (RP, &[2][..]), "{asks:?}");
    drop(watched.leases.remove(1));
    tokio::time::sleep(EVERY).await;
    let asks = watched.asks(watched.from).into_iter();
    let polls = asks.filter(|ask| ask.service == RPM && ask.inputs == [5]);
    let polls: Vec<Duration> = polls.map(|ask| ask.at - watched.from).collect();
    assert_eq!(polls, [0, 1, 2].map(|n| read + n * EVERY));
    watched.stop().await;
}

/// Two groups with a silent point each, and one between them that is
/// answered: they weren't lost in a row, so the group behind them is read
/// before any point is asked alone.
#[tokio::test(start_paused = true)]
async fn a_group_answered_between_two_lost_ends_the_row() {
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let watched = Watched::with_silent(64, two(SELDOM), (requests, 0), &[1, 33]).await;
        watched.values(1..=64, &[1, 33]).await;
        let asks = watched.asks(watched.from).into_iter();
        let asks = asks.filter(|ask| ask.service == RPM).map(|ask| ask.inputs);
        let mut groups: Vec<Vec<u32>> = asks.take_while(|inputs| inputs.len() > 1).collect();
        groups.dedup();
        let firsts: Vec<u32> = groups.iter().map(|inputs| inputs[0]).collect();
        assert_eq!(firsts, [1, 17, 33, 49], "{what}");
        watched.stop().await;
    }
}

/// Each round goes to the end of the queue as it is due, also behind the
/// second round of others. Three groups in a row with a silent point each,
/// the second of which isn't searched before the third goes, as the two
/// before it were: the healthy points of the third wait for the second round
/// of those two, a timeout for each silent point of them. So they have their
/// values 7 timeouts after the first budget, where 5 would do: 66 s and not
/// 54 at the client's defaults. That is the price of one plain rule.
#[tokio::test(start_paused = true)]
async fn a_third_lost_group_waits_for_the_second_round_of_two_before_it() {
    let silent = [1, 17, 33];
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let watched = Watched::with_silent(64, two(SELDOM), (requests, 0), &silent).await;
        let (first, one) = (watched.case.first(), watched.case.one);
        // Two in a row are lost, and searched before any other.
        let two = watched.values(1..=32, &silent).await;
        assert!(two <= first + 3 * one + TICK, "{what}: {two:?}");
        // The third is lost, and the fourth answered.
        let fourth = watched.values(49..=64, &silent).await;
        assert!(fourth <= first + 4 * one + TICK, "{what}: {fourth:?}");
        let third = watched.values(33..=48, &silent).await;
        let due = first + 7 * one;
        assert!((due..=due + TICK).contains(&third), "{what}: {third:?}");
        if requests == DEFAULTS {
            assert_eq!(due, Duration::from_secs(66));
        }
        let known = watched.reported(&silent).await;
        assert!(known <= first + 8 * one + TICK, "{what}: {known:?}");
        watched.stop().await;
    }
}

/// A device that takes half a timeout for each answer: the polls go between
/// the asks of the search too, none of them later than one ask takes, though
/// every one of those is answered but one.
#[tokio::test(start_paused = true)]
async fn a_slow_device_is_polled_as_a_group_is_searched() {
    for requests in LONG {
        let what = format!("{requests:?}");
        let slow = |case: &Case| {
            case.lab.quirks.late.lock().unwrap().all = case.one / 2;
            case.lab.silent(|quirk| quirk.objects = vec![ai(5)]);
        };
        let watched = Watched::new(20, two(EVERY), requests, slow).await;
        let one = watched.case.one;
        // The points of the second group are polled from here.
        watched.values(17..=20, &[5]).await;
        let from = Instant::now();
        watched.values(1..=20, &[5]).await;
        watched.reported(&[5]).await;
        let lates = lates(&watched, 20, from);
        assert!(!lates.is_empty(), "{what}");
        // An ask that is lost, and the probe after it.
        let most = one + one / 2 + TICK;
        assert!(lates.iter().all(|late| *late <= most), "{what}: {lates:?}");
        watched.stop().await;
    }
}
