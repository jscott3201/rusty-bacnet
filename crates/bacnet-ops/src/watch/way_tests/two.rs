//! Two ways that may lead to a device: the one of its last answer, and the
//! one that another device's announcement named since (#3188).

use super::*;

/// One point is subscribed and the other polled.
fn both(lifetime: u32) -> WatchOptions {
    WatchOptions {
        max_subscriptions: Some(1),
        lifetime: Lifetime::new(lifetime).unwrap(),
        poll_every: EVERY,
        ..options(true)
    }
}

/// Device 1, two points of which are watched, goes silent behind the first
/// router. The client has forgotten both devices as the other one says that
/// it is behind the second.
async fn silent(options: WatchOptions, requests: (u64, u8), after: Duration) -> (Site, Vec<Lease>) {
    let site = site(2, options, requests).await;
    let leases = site.watch(1, 2);
    tokio::time::sleep(after).await;
    site.device(1, |device| device.silent = true);
    site.forget().await;
    site.device(2, |device| device.via = 1);
    site.announce(2).await;
    (site, leases)
}

fn all(leases: &[Lease], state: Phase) -> bool {
    leases.iter().all(|lease| lease.snapshot().state == state)
}

/// Wait until every point is live, `within` that at the latest, and see that
/// it stays so. The cancel that ends the subscription reaches the device.
async fn back(site: Site, leases: Vec<Lease>, within: Duration, what: &str) {
    let from = Instant::now();
    while !all(&leases, Phase::Live) {
        assert!(from.elapsed() <= within, "{what}");
        tokio::time::sleep(STEP).await;
    }
    live(&leases, 6 * MINUTE, what).await;
    assert_eq!(site.held(1), 1, "{what}");
    drop(leases);
    tokio::time::sleep(MINUTE).await;
    assert_eq!(site.held(1), 0, "{what}");
    site.stop().await;
}

/// The device needs longer than one attempt for its answers since it was
/// silent, and may leave the question which instance it is unanswered. One
/// of 16 probes, each a minute after the last, finds it, whichever router it
/// is behind. No renewal went that way before the cancel does.
#[tokio::test(start_paused = true)]
async fn one_that_got_slow_in_its_silence_is_found_behind_either_router() {
    for (timeout, late) in [(6, 9), (3, 4)] {
        for (moved, ignores) in [(false, false), (false, true), (true, false), (true, true)] {
            // Different numbers of probes before that.
            for minutes in 5..9 {
                let what = format!("{timeout} s, moved {moved}, {ignores}, {minutes} min");
                let after = MINUTE + EVERY / 2;
                let (site, leases) = silent(both(7_200), (timeout, 3), after).await;
                tokio::time::sleep(minutes * MINUTE).await;
                assert!(all(&leases, Phase::Unreachable), "{what}");
                site.device(1, |device| {
                    (device.silent, device.via) = (false, usize::from(moved));
                    device.late = Duration::from_secs(late);
                    device.loses.wildcard = ignores;
                });
                back(site, leases, 18 * MINUTE, &what).await;
            }
        }
    }
}

/// The renewal of the one point, which goes the old way, and the poll of the
/// other, which goes the announced one, are due as the device answers
/// neither, for one attempt or for longer than all of them. It is found once
/// it is back, and the subscription is held where it is.
#[tokio::test(start_paused = true)]
async fn a_renewal_and_a_poll_lost_at_once_leave_both_ways_to_be_tried() {
    for requests in REQUESTS {
        for moved in [false, true] {
            for attempts in [1, 5] {
                let what = format!("{requests:?}, moved {moved}, {attempts} attempts");
                let (site, leases) = silent(both(120), requests, MINUTE - STEP).await;
                let from = Instant::now();
                let one = Duration::from_secs(requests.0);
                tokio::time::sleep(STEP / 2 + attempts * one).await;
                let sent = site.sent(from);
                assert_eq!(lost(&sent), sent.len(), "{what}: {sent:?}");
                let renewed = sent.iter().any(|sent| sent.service == SUBSCRIBE_COV);
                assert!(renewed, "{what}: {sent:?}");
                site.device(1, |device| {
                    (device.silent, device.via) = (false, usize::from(moved));
                });
                tokio::time::sleep(MINUTE).await;
                back(site, leases, Duration::ZERO, &what).await;
            }
        }
    }
}

/// The subscribed point of a silent device is let go: its cancel takes the
/// place of the probe after the next. The device answers again just before
/// that, where it was, and the probe had gone either way. The cancel goes
/// the way the subscription went, and its answer tells the hub that way: the
/// polls take it from then on.
#[tokio::test(start_paused = true)]
async fn an_answered_cancel_tells_the_way_too() {
    for requests in REQUESTS {
        let mut probed = [false; 2];
        for minutes in 5..9 {
            let what = format!("{requests:?}, {minutes} min");
            let (site, mut leases) = silent(both(3_600), requests, MINUTE - STEP).await;
            tokio::time::sleep(minutes * MINUTE).await;
            assert!(all(&leases, Phase::Unreachable), "{what}");
            let of = |lease: &Lease| lease.snapshot().source;
            let held = leases
                .iter()
                .position(|lease| of(lease) == Some(Source::Cov));
            let from = Instant::now();
            drop(leases.remove(held.unwrap()));
            // One probe more goes first.
            let one = Duration::from_secs(requests.0);
            let over = |probe: &Sent| probe.at.elapsed() > one;
            while !site.sent(from).last().is_some_and(over) {
                assert!(from.elapsed() < 3 * MINUTE, "{what}");
                tokio::time::sleep(STEP).await;
            }
            probed[site.sent(from).last().unwrap().via] = true;
            site.device(1, |device| device.silent = false);
            let from = Instant::now();
            tokio::time::sleep(2 * MINUTE).await;
            let sent = site.sent(from);
            assert_eq!(
                (sent[0].service, sent[0].via),
                (SUBSCRIBE_COV, 0),
                "{sent:?}"
            );
            // The slot is the other point's now.
            assert_eq!(site.held(1), 1, "{what}");
            live(&leases, 5 * MINUTE, &what).await;
            let sent = site.sent(from);
            assert_eq!(lost(&sent), 0, "{what}: {sent:?}");
            drop(leases);
            site.stop().await;
        }
        assert_eq!(probed, [true; 2], "{requests:?}");
    }
}
