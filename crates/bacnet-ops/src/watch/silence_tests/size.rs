//! Requests above some size that a device drops, though it answers each
//! point alone: the hub finds a size it takes, and no point is unreachable
//! for it.

use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::time::Instant;

use super::super::hub::{Hub, Lease};
use super::super::test_lab::{Place, RP, RPM, ai};
use super::{Case, EVERY, LONG, REQUESTS, TICK, live, polled_once, values};
use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::ObjectIdentifier;

const HOUR: Duration = Duration::from_secs(3600);

/// The service data octets a point's row of two properties takes in a
/// poll: its object, the list's brackets, and a tag and an octet for each.
pub(super) const ROW: usize = 5 + 2 + 2 * 2;

/// The octets of the row that asks which device it is, which rides with a
/// poll's first request.
pub(super) const NAME: usize = 5 + 2 + 2;

/// Those and the ones that ask for its time of restart, which a watch's first
/// poll does before that.
pub(super) const RIDERS: usize = 2 * NAME;

/// The device drops every request above a size, one that takes one halving
/// and ones that take several: all points stay live and are read in each
/// poll, at most six of which are late, by one budget and what the asks of
/// one row at a time leave unanswered. Then each poll goes out in one pass
/// at the smaller size.
#[tokio::test(start_paused = true)]
async fn a_size_the_device_drops_is_found_with_every_point_live() {
    for requests in REQUESTS {
        // 16 points make a request of 32 properties, which then halve: to
        // 8 points, to 2, to one, and to one property.
        for (above, misses, normal) in [
            (NAME + 8 * ROW, 2, 2),
            (NAME + 2 * ROW, 4, 8),
            (NAME + ROW, 5, 16),
            (ROW - 3, 6, 32),
        ] {
            let case = Case::start(16, values(), requests).await;
            let leases = case.watch(16);
            let all: Vec<&Lease> = leases.iter().collect();
            polled_once().await;
            case.lab.silent(|silent| silent.above = Some(above));
            let from = Instant::now();
            // Six late polls at most.
            let finding = 7 * (EVERY + case.budget + 4 * case.one);
            let oldest = live(&all, finding).await;
            let late = EVERY + case.budget + 4 * case.one + TICK;
            assert!(oldest <= late, "{requests:?} {above} {oldest:?}");
            let lost = case.lab.lost(from);
            let tries = usize::from(requests.1) + 1;
            let late = lost.iter().filter(|lost| lost.objects.len() > 1).count();
            assert_eq!(late, misses * tries, "{requests:?} {above}: {lost:?}");
            assert!(case.lab.client.rpm_limit(&case.lab.at).is_some());

            let from = Instant::now();
            let oldest = live(&all, HOUR / 12).await;
            assert!(oldest <= EVERY + TICK, "{oldest:?}");
            assert_eq!(case.lab.lost(from), [], "{requests:?} {above}");
            let polls: Vec<_> = leases.iter().map(|l| l.snapshot().polls).collect();
            assert!(polls.iter().all(|n| *n + 1 >= polls[0]), "{polls:?}");
            let sent = case.sent(from);
            assert!(sent.abs_diff(30 * normal) <= normal, "{above} {sent}");
            drop(leases);
            case.lab.stop().await;
        }
    }
}

/// One lost answer costs one late poll and teaches nothing: the next polls
/// have as many requests as before, also after an hour of single losses with
/// answered polls between them.
#[tokio::test(start_paused = true)]
async fn single_losses_leave_the_request_size() {
    for requests in REQUESTS {
        let mut case = Case::start(40, values(), requests).await;
        case.lab.rest();
        let leases = case.watch(40);
        let all: Vec<&Lease> = leases.iter().collect();
        tokio::time::sleep(EVERY / 2).await;
        let minute = Duration::from_secs(60);
        let before = Instant::now();
        live(&all, minute).await;
        let normal = case.sent(before);
        for _ in 0..30 {
            let tries = usize::from(requests.1) + 1;
            case.lab.silent(|silent| silent.next = tries);
            let oldest = live(&all, minute).await;
            assert!(oldest <= EVERY + case.budget + case.one, "{oldest:?}");
            let after = Instant::now();
            live(&all, minute).await;
            // But for the time of restart, once an hour.
            let sent = case.sent(after) - case.lab.timed(after).len();
            assert_eq!(sent, normal, "{requests:?}");
        }
        assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None);
        drop(leases);
        case.lab.stop().await;
    }
}

/// A size one hub has learnt holds for another on the same client, whose
/// polls lose nothing.
#[tokio::test(start_paused = true)]
async fn a_size_learnt_holds_for_every_hub_of_the_client() {
    for requests in [REQUESTS[1], REQUESTS[3]] {
        let case = Case::start(16, values(), requests).await;
        let leases = case.watch(16);
        polled_once().await;
        case.lab
            .silent(|silent| silent.above = Some(RIDERS + 2 * ROW));
        tokio::time::sleep(EVERY * 8).await;
        assert!(case.lab.client.rpm_limit(&case.lab.at).is_some());
        let other = Hub::new(case.lab.client.clone(), values()).unwrap();
        let from = Instant::now();
        let points = (1..=16).map(|n| {
            (
                case.lab.object(ai(n)),
                super::super::PointOptions::default(),
            )
        });
        let more = other.watch_all(points.collect()).unwrap();
        tokio::time::sleep(EVERY * 3).await;
        live(&more.iter().collect::<Vec<_>>(), EVERY * 6).await;
        assert_eq!(case.lab.lost(from), [], "nothing lost");
        drop((leases, more));
        assert!(other.shutdown(Duration::from_secs(30)).await);
        drop(other);
        case.lab.stop().await;
    }
}

/// One hour after a size was learnt, one larger request tests it after a
/// poll. Answered, full batches come back; unanswered, with as many attempts
/// as end one timeout after the next poll is due, no point changes state, no
/// poll is later than that, and it is tested once an hour.
#[tokio::test(start_paused = true)]
async fn a_size_learnt_is_tested_an_hour_later() {
    for requests in LONG {
        for takes in [true, false] {
            let mut case = Case::start(16, values(), requests).await;
            case.lab.rest();
            let leases = case.watch(16);
            let all: Vec<&Lease> = leases.iter().collect();
            polled_once().await;
            case.lab
                .silent(|silent| silent.above = Some(NAME + 8 * ROW));
            live(&all, 3 * (EVERY + case.budget + case.one)).await;
            assert!(case.lab.client.rpm_limit(&case.lab.at).is_some());
            if takes {
                case.lab.silent(|silent| silent.above = None);
            }
            let from = Instant::now();
            let oldest = live(&all, HOUR + 2 * EVERY).await;
            // With the client's defaults that is two attempts.
            let attempts = if requests.1 > 0 { 2 } else { 1 };
            let late = if takes { 0 } else { attempts - 1 };
            assert!(oldest <= EVERY + case.one * late + TICK, "{oldest:?}");
            let lost = case.lab.lost(from);
            let expected = if takes { 0 } else { attempts as usize };
            assert_eq!(lost.len(), expected, "{lost:?}");
            assert_eq!(case.lab.sent(RP, from), case.lab.timed(from).len());
            let after = Instant::now();
            live(&all, 6 * EVERY).await;
            // One request a poll again, or the two that it took.
            let each = 2 - usize::from(takes);
            let sent = case.lab.sent(RPM, after);
            assert!(sent.abs_diff(6 * each) <= each, "{requests:?} {sent}");
            let known = case.lab.client.rpm_limit(&case.lab.at).is_some();
            assert_eq!(known, !takes);
            drop(leases);
            case.lab.stop().await;
        }
    }
}

/// A device that leaves the question which instance it is unanswered: it is
/// left out of the polls after the first that lost it, the address isn't
/// marked as refusing it, and nothing is read in smaller requests for it.
#[tokio::test(start_paused = true)]
async fn an_unanswered_identity_row_is_left_out() {
    for requests in REQUESTS {
        for rpm in [true, false] {
            let case = Case::start(3, values(), requests).await;
            case.lab.quirks.refuse_rpm.store(!rpm, Ordering::Relaxed);
            case.lab.silent(|silent| silent.wildcard = true);
            case.lab.strange().await;
            let leases = case.watch(3);
            let all: Vec<&Lease> = leases.iter().collect();
            // The first reads are lost with it, and it is asked alone twice.
            // The first poll is lost with it too, as it asks for the time of
            // restart as well.
            tokio::time::sleep(EVERY * 2 + 3 * case.budget + 2 * case.one).await;
            let from = Instant::now();
            let oldest = live(&all, HOUR / 6).await;
            assert!(oldest <= EVERY + TICK, "{requests:?} {oldest:?}");
            assert_eq!(case.lab.lost(from), [], "{requests:?} {rpm}");
            assert!(!case.lab.client.wildcard_refused(&case.lab.at));
            assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None);
            drop(leases);
            case.lab.stop().await;
        }
    }
}

/// The question left out is asked alone once an hour later. Unanswered, it
/// stays out for another; answered, it rides in the polls again.
#[tokio::test(start_paused = true)]
async fn the_question_left_out_is_asked_an_hour_later() {
    let mut case = Case::start(3, values(), REQUESTS[1]).await;
    case.lab.rest();
    let device = ObjectIdentifier::WILDCARD_INSTANCE;
    let device = ObjectIdentifier::new(ObjectType::DEVICE, device).unwrap();
    case.lab.silent(|silent| silent.wildcard = true);
    case.lab.strange().await;
    let leases = case.watch(3);
    let all: Vec<&Lease> = leases.iter().collect();
    tokio::time::sleep(EVERY * 2 + case.budget + 2 * case.one).await;
    let from = Instant::now();
    live(&all, HOUR - Duration::from_secs(60)).await;
    assert_eq!(case.lab.lost(from), [], "left out");
    live(&all, 2 * Duration::from_secs(60)).await;
    let lost = case.lab.lost(from);
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert_eq!((lost[0].service, &lost[0].objects[..]), (RP, &[device][..]));

    case.lab.silent(|silent| silent.wildcard = false);
    let from = Instant::now();
    live(&all, HOUR + 2 * EVERY).await;
    assert_eq!(case.lab.lost(from), []);
    assert_eq!(case.lab.sent(RP, from), 1, "asked once");
    // Lost again, it is lost with the poll it rides in.
    case.lab.silent(|silent| silent.wildcard = true);
    let from = Instant::now();
    live(&all, EVERY + TICK).await;
    let lost = case.lab.lost(from);
    assert_eq!(
        lost.first().map(|l| (l.service, l.objects[0])),
        Some((RPM, device))
    );
    drop(leases);
    case.lab.stop().await;
}

/// A device that dropped large requests takes them again, but only at the
/// second attempt, and small ones at once, or so too: the test of the size
/// an hour later has the attempts for that, even where slow polls leave no
/// room for them, so the limit goes, and doesn't come back.
#[tokio::test(start_paused = true)]
async fn a_size_that_takes_longer_comes_back() {
    let timings = [
        ((1, 3, Place::Local), false),
        (REQUESTS[2], false),
        (REQUESTS[2], true),
        (REQUESTS[4], false),
    ];
    for (requests, all_slow) in timings {
        let mut case = Case::start(16, values(), requests).await;
        case.lab.rest();
        let leases = case.watch(16);
        let all: Vec<&Lease> = leases.iter().collect();
        polled_once().await;
        let above = NAME + 8 * ROW;
        case.lab.silent(|silent| silent.above = Some(above));
        live(&all, 3 * (EVERY + case.budget + case.one)).await;
        assert!(case.lab.client.rpm_limit(&case.lab.at).is_some());
        case.lab.silent(|silent| silent.above = None);
        let slow = case.one * 3 / 2;
        {
            let mut late = case.lab.quirks.late.lock().unwrap();
            late.above = Some((above, slow));
            late.all = if all_slow { slow } else { Duration::ZERO };
        }
        let from = Instant::now();
        live(&all, HOUR + 2 * EVERY).await;
        assert_eq!(
            case.lab.client.rpm_limit(&case.lab.at),
            None,
            "{requests:?}"
        );
        // Nothing was lost, and nothing more was asked than the test, and the
        // time of restart.
        assert_eq!(case.lab.lost(from), []);
        let timed = case.lab.timed(from).len();
        assert_eq!(case.lab.sent(RP, from), timed);
        assert_eq!(timed, if all_slow { 2 } else { 1 }, "each attempt of one");
        live(&all, 6 * EVERY).await;
        assert_eq!(
            case.lab.client.rpm_limit(&case.lab.at),
            None,
            "{requests:?}"
        );
        drop(leases);
        case.lab.stop().await;
    }
}
