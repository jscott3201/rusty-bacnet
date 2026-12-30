//! The proof after an accepted renewal that no notification follows: left to
//! the next poll where that is due within the time of one request with every
//! attempt, and alone where none is, or none comes in time (#3234).

use bacnet_types::enums::{ErrorClass, ErrorCode};

use super::super::hub::Source;
use super::bench::Site;
use super::beside::{HOUR, TIMEOUT, site};
use super::subscribed::{RENEWS, is_subscribe, subscribed};
use super::*;
use crate::device::test_bus::failure::Failure;

/// One request with every attempt at [`site`].
const REQUEST: Duration = Duration::from_secs(4 * 6);

/// By how much later than it is due the proof may go alone: the scheduler
/// looks at the renewals four times a second, and then at what is due.
const LATE: Duration = Duration::from_millis(500);

/// A device that sends nothing after a subscription.
fn quiet() -> Unit {
    Unit::new(N).with(|unit| (unit.notifies, unit.steady) = (false, true))
}

/// [`quiet`] at [`site`], all first renewals [`RENEWS`] after the start.
async fn bench(options: WatchOptions) -> Bench {
    let bench = Bench::start_at(site(false), vec![quiet()], Some(N), options).await;
    bench.renews_together();
    bench
}

/// Whether `went` reads any point with the proof.
pub(super) fn is_poll(went: &&Went) -> bool {
    matches!(&went.asks, Asks::Batch(Some(N), rows) if !rows.is_empty())
}

/// One subscribed point, and one that is polled every 70 s if `polled`, over
/// two hours. After each renewal the proof goes alone at once if the next
/// poll, or check read, is not due within one request by then, and never if
/// it is. Returns how often it did either: alone, and with a poll.
async fn after_each_renewal(polled: bool, check_every: Option<Duration>) -> [usize; 2] {
    let mut options = WatchOptions {
        max_subscriptions: Some(1),
        check_every,
        ..options()
    };
    if polled {
        options.poll_every = Duration::from_secs(70);
    }
    let bench = bench(options).await;
    let start = Instant::now();
    let mut seen = Seen::of(&bench, 1 + u32::from(polled));
    seen.after(2 * HOUR).await;
    assert!(seen.all_live());
    let by_cov = |lease: &&Lease| lease.snapshot().source == Some(Source::Cov);
    assert_eq!(seen.leases.iter().filter(by_cov).count(), 1);
    // The last renewal may have no proof yet.
    let sent = bench.sent(start + Duration::from_secs(5));
    let renewed = sent.iter().filter(|went| is_subscribe(&went.asks));
    let renewed: Vec<Instant> = renewed.map(|went| went.at).collect();
    assert!(renewed.len() >= 29);
    let mut times = [0; 2];
    for two in renewed.windows(2) {
        let due = two[0] + TIMEOUT;
        let since = |went: &&Went| went.at > two[0] && went.at <= two[1];
        let alone = sent.iter().filter(since);
        let alone: Vec<_> = alone.filter(|went| went.asks.proves()).collect();
        let poll = sent.iter().filter(is_poll).find(since);
        let poll = poll.map(|went| went.at);
        let is_left = poll.is_some_and(|poll| poll <= due + REQUEST);
        match &alone[..] {
            [] => assert!(is_left, "none for {:?}", two[0] - start),
            [proof] => {
                assert!(!is_left, "{:?} after a renewal", proof.at - two[0]);
                assert!((due..=due + LATE).contains(&proof.at), "{proof:?}");
            }
            more => panic!("{more:?}"),
        }
        times[usize::from(is_left)] += 1;
    }
    drop(seen);
    bench.stop().await;
    times
}

#[tokio::test(start_paused = true)]
async fn the_proof_is_left_to_a_poll_due_within_one_request() {
    let times = after_each_renewal(true, None).await;
    assert!(times.iter().all(|times| *times > 5), "{times:?}");
}

/// A check read that is due counts as a poll does.
#[tokio::test(start_paused = true)]
async fn the_proof_is_left_to_a_check_read_due_within_one_request() {
    let times = after_each_renewal(false, Some(Duration::from_secs(70))).await;
    assert!(times.iter().all(|times| *times > 5), "{times:?}");
}

/// With subscribed points only, and no check read due, nothing is read at the
/// scheduler's next poll: the proof goes alone as before.
#[tokio::test(start_paused = true)]
async fn with_subscribed_points_alone_the_proof_goes_alone() {
    let [alone, left] = after_each_renewal(false, None).await;
    assert!(alone >= 28 && left == 0, "{alone}, {left}");
    // One an hour is due with two of the renewals at the most.
    let hourly = Some(Duration::from_secs(HOUR));
    let [alone, left] = after_each_renewal(false, hourly).await;
    assert!(alone >= 26 && left <= 2, "{alone}, {left}");
}

/// A proof that settles a doubt is left to no poll: a refused renewal counts
/// once it holds, and it goes at once, though a poll is due soon.
#[tokio::test(start_paused = true)]
async fn the_proof_for_a_refused_renewal_is_left_to_no_poll() {
    let bench = bench(WatchOptions {
        max_subscriptions: Some(1),
        ..options()
    })
    .await;
    // The polls are 5 s from the renewals.
    let mut leases = bench.watch(1);
    after(5).await;
    leases.push(bench.hub.watch(super::bench::point(2)).unwrap());
    let mut seen = Seen::new(leases);
    seen.after(RENEWS - 10).await;
    assert!(seen.all_live());
    let from = Instant::now();
    bench.meets(|world, asks| {
        let refused = Failure::Error(ErrorClass::SERVICES, ErrorCode::COV_SUBSCRIPTION_FAILED);
        world.turn.fails = is_subscribe(asks).then_some(refused);
        true
    });
    while bench.count(from, is_subscribe) == 0 {
        after(1).await;
    }
    let sent = bench.sent(from);
    let mut since = sent.iter().skip_while(|went| !is_subscribe(&went.asks));
    let refused = since.next().unwrap().at;
    let proof = since.next().expect("the proof, within a second");
    assert!(
        proof.asks.proves() && proof.at <= refused + LATE,
        "{proof:?}"
    );
    after(12).await;
    let polls = bench.sent(proof.at);
    let poll = polls.iter().find(is_poll).unwrap();
    assert!(poll.at > refused + 2 * LATE && poll.at < refused + REQUEST);
    drop(seen);
    bench.stop().await;
}

/// The polled point is let go of while the proof is left to its poll. It goes
/// alone at once then, and not when that poll was due.
#[tokio::test(start_paused = true)]
async fn the_poll_falls_away_and_the_proof_goes_alone_at_once() {
    let bench = bench(WatchOptions {
        max_subscriptions: Some(1),
        ..options()
    })
    .await;
    let start = Instant::now();
    let mut seen = Seen::of(&bench, 2);
    seen.after(RENEWS - 5).await;
    let from = Instant::now();
    while bench.count(from, is_subscribe) == 0 {
        after(1).await;
    }
    let sent = bench.sent(from);
    let renewed = sent.iter().find(|went| is_subscribe(&went.asks));
    let due = renewed.unwrap().at + TIMEOUT;
    let poll = sent.iter().filter(is_poll).map(|went| went.at).max();
    let poll = poll.expect("one every 10 s") + Duration::from_secs(10);
    assert!(poll > due + 4 * LATE, "{:?}", poll - start);
    tokio::time::sleep_until(due + 2 * LATE).await;
    assert_eq!(bench.count(due - TIMEOUT, Asks::proves), 0, "it is left");
    let polled = |lease: &Lease| lease.snapshot().source != Some(Source::Cov);
    let at = seen.leases.iter().position(polled).unwrap();
    let let_go = Instant::now();
    drop((seen.leases.remove(at), seen.samples.remove(at)));
    after(RENEWS - 10).await;
    let sent = bench.sent(let_go);
    let [proof] = &sent[..] else {
        panic!("{sent:?}");
    };
    assert!(
        proof.asks.proves() && proof.at <= let_go + LATE,
        "{proof:?}"
    );
    assert!(subscribed(&seen));
    drop(seen);
    bench.stop().await;
}

/// The poll is due, and cancels go before it, each of which takes the device
/// 5 s. The proof waits for no longer than one request takes, whatever else
/// there is to do: it goes alone then, before the next of them.
#[tokio::test(start_paused = true)]
async fn the_proof_waits_no_longer_than_one_request_for_a_poll_put_off() {
    const SLOW: Duration = Duration::from_secs(5);
    let bench = bench(options()).await;
    let mut seen = Seen::of(&bench, 15);
    // The device takes no subscription for the last one, which is polled.
    let process = seen.leases[14].shared.process;
    bench.meets(move |world, asks| {
        let refused = Failure::Error(ErrorClass::SERVICES, ErrorCode::COV_SUBSCRIPTION_FAILED);
        world.turn.fails = (*asks == Asks::Subscribe(process)).then_some(refused);
        world.turn.late = match asks {
            Asks::Cancel(_) => SLOW,
            _ => Duration::ZERO,
        };
        true
    });
    seen.after(RENEWS - 5).await;
    assert!(seen.all_live());
    let from = Instant::now();
    while bench.count(from, is_subscribe) < 14 {
        after(1).await;
    }
    let mut sent = bench.sent(from).into_iter();
    let renewed = sent.rfind(|went| is_subscribe(&went.asks));
    let due = renewed.unwrap().at + TIMEOUT;
    tokio::time::sleep_until(due + LATE).await;
    // They go one after another, for more than a minute.
    drop((seen.leases.drain(..13), seen.samples.drain(..13)));
    let let_go = Instant::now();
    after(80).await;
    let sent = bench.sent(let_go);
    let first = sent.iter().find(|went| went.asks.proves() || is_poll(went));
    let proof = first.expect("the proof at least");
    assert!(proof.asks.proves(), "{sent:?}");
    let latest = due + LATE + REQUEST + SLOW;
    assert!((due + REQUEST..=latest).contains(&proof.at), "{proof:?}");
    drop(seen);
    bench.stop().await;
}

/// Another device accepts the renewals, and all its notifications are lost.
/// That shows a lifetime less the margin after, and two timeouts for the
/// proof, as without check reads; and later only by the time of one request
/// with every attempt, where the proof is left to one that is due by then.
#[tokio::test(start_paused = true)]
async fn an_exchange_shows_later_by_one_request_at_the_most() {
    let without_retries = Site {
        timeout: Duration::from_secs(3),
        ..Site::QUICK
    };
    for site in [without_retries, site(false)] {
        for check_every in [None, Some(Duration::from_secs(400))] {
            for exchanged in (0..RENEWS).step_by(80) {
                let options = WatchOptions {
                    check_every,
                    ..options()
                };
                let quiet = both().into_iter();
                let quiet = quiet
                    .map(|unit| unit.with(|unit| (unit.notifies, unit.steady) = (false, true)));
                let bench = Bench::start_at(site, quiet.collect(), Some(N), options).await;
                let mut seen = Seen::of(&bench, 5);
                seen.after(RENEWS + exchanged).await;
                assert!(subscribed(&seen), "{:?}", seen.told());
                bench.world(|world| world.put(Some(OTHER)));
                let request = site.timeout * (u32::from(site.retries) + 1);
                let left = check_every.map_or(Duration::ZERO, |_| request);
                let shows = Duration::from_secs(RENEWS + 1) + 2 * site.timeout + left;
                seen.after(shows.as_secs()).await;
                let told = seen.told();
                let what = format!("{site:?}, {check_every:?}, {exchanged}");
                assert!(seen.all_replaced(Some(OTHER)), "{what}: {told:?}");
                assert!(seen.is_clean(), "{what}");
                drop(seen);
                bench.stop().await;
            }
        }
    }
}
