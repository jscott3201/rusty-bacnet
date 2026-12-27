//! What a silent device is asked, one probe after each wait: every second
//! time which instance it is, so that a device most of whose points are gone
//! is found soon, and its points in turn.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::ObjectIdentifier;
use tokio::time::Instant;

use super::super::hub::Lease;
use super::super::test_lab::ai;
use super::{Case, EVERY, is_live, is_unreachable, polling, wait};

const MINUTE: Duration = Duration::from_secs(60);

/// The question which instance the device is.
fn question() -> ObjectIdentifier {
    let device = ObjectIdentifier::WILDCARD_INSTANCE;
    ObjectIdentifier::new(ObjectType::DEVICE, device).unwrap()
}

/// What each probe since `from` asked for, none of which was answered.
fn probes(case: &Case, from: Instant) -> Vec<ObjectIdentifier> {
    let lost = case.lab.lost(from).into_iter();
    lost.map(|lost| {
        assert_eq!(lost.objects.len(), 1, "{lost:?}");
        lost.objects[0]
    })
    .collect()
}

/// `inputs` points of a device that answers, and then nothing.
async fn silent(inputs: u32, ignores: bool) -> (Case, Vec<Lease>) {
    let case = Case::start(inputs, polling(), (1, 0)).await;
    case.lab.silent(|silent| silent.wildcard = ignores);
    case.lab.client.low_level().clear_devices().await;
    let leases = case.watch(inputs);
    wait(MINUTE, "started", || leases.iter().all(is_live)).await;
    tokio::time::sleep(3 * EVERY).await;
    case.lab.quirks.muted.store(true, Ordering::Relaxed);
    let gone = || leases.iter().all(is_unreachable);
    wait(MINUTE, "silent", gone).await;
    (case, leases)
}

/// Every second probe is the question, and the others go to one point after
/// another. The fourth, eighth and so on have every attempt: those take
/// turns too, so every other one of them goes to a point. A device known to
/// leave the question unanswered is asked for its points, and that in its
/// turn.
#[tokio::test(start_paused = true)]
async fn every_second_probe_asks_which_instance_it_is() {
    let answers = [
        [
            Some(1),
            None,
            Some(2),
            Some(1),
            Some(3),
            None,
            Some(4),
            None,
        ],
        // The point asked with every attempt is the second by now.
        [
            Some(5),
            None,
            Some(6),
            Some(2),
            Some(1),
            None,
            Some(3),
            None,
        ],
    ];
    // The first request, lost, asked for points 1 to 3, so the probe that
    // found it silent went to the fourth.
    let ignores = [
        [1, 2, 3, 1, 5, 6].map(Some).to_vec(),
        vec![None, Some(2), Some(4), Some(3)],
    ];
    for (expected, ignored) in [(answers.concat(), false), (ignores.concat(), true)] {
        let (case, leases) = silent(6, ignored).await;
        // Noted from here on.
        case.lab.silent(|silent| silent.reads = true);
        case.lab.quirks.muted.store(false, Ordering::Relaxed);
        let from = Instant::now();
        tokio::time::sleep(18 * MINUTE).await;
        let asked = probes(&case, from);
        let expected = expected.into_iter();
        let expected: Vec<_> = expected
            .map(|input| input.map_or_else(question, ai))
            .collect();
        assert_eq!(asked[..expected.len()], expected[..], "ignored: {ignored}");
        drop(leases);
        case.lab.stop().await;
    }
}

/// A device that is back without the first eight of its 28 points, wherever
/// in its silence that is: it is found by the question, after four probes at
/// most, and the twenty others are read again within the polls that find
/// out about the eight.
#[tokio::test(start_paused = true)]
async fn a_device_is_found_with_its_first_points_gone() {
    for after in [1, 15, 35, 100, 200, 300, 400, 900] {
        let (case, leases) = silent(28, false).await;
        tokio::time::sleep(Duration::from_secs(after)).await;
        case.lab
            .silent(|silent| silent.objects = (1..=8).map(ai).collect());
        case.lab.quirks.muted.store(false, Ordering::Relaxed);
        let from = Instant::now();
        let read = |lease: &Lease| is_live(lease) && lease.snapshot().updated >= Some(from);
        let healthy = || leases[8..].iter().all(read);
        let within = 4 * (MINUTE + case.one) + 4 * EVERY;
        wait(within, "found", healthy).await;
        drop(leases);
        case.lab.stop().await;
    }
}

/// A device that never answers the question is found by whichever point
/// answers alone: within one turn of all there is to ask if it is known to
/// leave that unanswered, and within two if the hub has had no answer from
/// it, as the question then takes every second probe.
#[tokio::test(start_paused = true)]
async fn a_device_that_ignores_the_question_is_found_by_its_points() {
    const POINTS: u32 = 6;
    // The points and the question in turn, three of four probes.
    let turn = (MINUTE + Duration::from_secs(1)) * (POINTS + 1) * 4 / 3;
    for known in [true, false] {
        for alive in 1..=POINTS {
            let (case, leases) = if known {
                silent(POINTS, true).await
            } else {
                let case = Case::start(POINTS, polling(), (1, 0)).await;
                case.lab.client.low_level().clear_devices().await;
                case.lab.quirks.muted.store(true, Ordering::Relaxed);
                let leases = case.watch(POINTS);
                (case, leases)
            };
            tokio::time::sleep(10 * MINUTE).await;
            case.lab.silent(|silent| {
                silent.wildcard = true;
                silent.objects = (1..=POINTS).filter(|n| *n != alive).map(ai).collect();
            });
            case.lab.quirks.muted.store(false, Ordering::Relaxed);
            let within = if known { turn } else { 2 * turn };
            let point = &leases[alive as usize - 1];
            wait(within + 2 * EVERY, "found", || is_live(point)).await;
            drop(leases);
            case.lab.stop().await;
        }
    }
}
