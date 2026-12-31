//! What a read says of its batches when the device fails one with a row that
//! only rides in it (#2603, #2833).

use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{AbortReason, ObjectType};

use super::super::read_many_tests::{Script, Service, rpms, rps, scripted};
use super::super::tests::{lab_at, lab_on, stop};
use super::*;

/// A row for the device's name, which only rides, and two of AI 1's.
fn with_a_rider() -> Vec<BatchRow<usize>> {
    let row = |key, object, property, one_by_one| BatchRow {
        key,
        object,
        wanted: vec![(property, None)],
        one_by_one,
        origin: None,
        cut: Cut::No,
    };
    let device = ObjectIdentifier::WILDCARD_INSTANCE;
    let device = ObjectIdentifier::new(ObjectType::DEVICE, device).unwrap();
    let input = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap();
    vec![
        row(0, device, PropertyIdentifier::OBJECT_IDENTIFIER, 0),
        row(1, input, PropertyIdentifier::PRESENT_VALUE, 1),
        row(2, input, PropertyIdentifier::UNITS, 1),
    ]
}

/// The device aborts the batch with the rider: that is neither an answer to
/// the other rows nor a request left unanswered. What counts as theirs is the
/// request asked again without it, answered or not.
#[tokio::test(start_paused = true)]
async fn a_batch_failed_with_its_rider_is_no_answer_to_the_others() {
    /// Fails the first ReadPropertyMultiple, and does `again` with the next.
    fn first_fails(service: Service, n: usize, again: Script) -> Script {
        match (service, n) {
            (Service::Rpm, 0) => Script::Abort(AbortReason::OUT_OF_RESOURCES),
            (Service::Rpm, _) => again,
            (Service::Rp, _) => Script::Forward,
        }
    }
    type Link = fn(LoopbackTransport) -> TestTransport;
    let answers: Link = |inner| {
        scripted(inner, |service, n, _| {
            first_fails(service, n, Script::Forward)
        })
    };
    let silent: Link = |inner| {
        scripted(inner, |service, n, _| {
            first_fails(service, n, Script::Silent)
        })
    };
    for (lab, answered) in [(answers, true), (silent, false)] {
        let (client, server) = lab_on(lab).await;
        let rows = with_a_rider();
        let (low, limits) = (client.low_level(), client.limits());
        let stopped = AtomicBool::new(false);
        let read = read_until(low, limits, &lab_at(), &rows, true, &stopped).await;
        let read = read.unwrap();
        let [rider] = &read.riders_refused[..] else {
            panic!("the first batch was failed: {:?}", read.riders_refused);
        };
        assert_eq!((rider.key, rider.blamed), (0, answered));
        assert_eq!(read.stopped.is_none(), answered);
        assert_eq!(read.rows.len(), if answered { 2 } else { 0 });
        // From which row to which.
        let together: Vec<_> = read.together.iter().map(|r| (r.start, r.end)).collect();
        let unanswered = read.unanswered.map(|lost| (lost.from, lost.rows, lost.rpm));
        match answered {
            true => assert_eq!((together, unanswered), (vec![(1, 3)], None)),
            false => assert_eq!((together, unanswered), (vec![], Some((1, 2, true)))),
        }
        stop(client, server).await;
    }
}

/// A device that fails a batch with two rows that ride, however it does: the
/// loose one leaves first, and the other only if the device fails the batch
/// without that too. The one the device answered the batch without is blamed.
/// So it is if the answer is too large, before the batch is asked a row at a
/// time, and that says nothing of its size.
#[tokio::test(start_paused = true)]
async fn the_loose_rider_leaves_a_failed_batch_first() {
    const LOOSE: usize = 9;
    /// What came of a batch: the riders that left it and whether each is
    /// blamed, the rows read, how many requests of each service that took, and
    /// whether the device's answers are too large.
    type End = (&'static [(usize, bool)], &'static [usize], [usize; 2], bool);
    /// The device fails so many batches, as too large or for another reason.
    fn link<const FAILED: usize, const LARGE: bool>(inner: LoopbackTransport) -> TestTransport {
        scripted(inner, |service, n, _| match service {
            Service::Rpm if n < FAILED => Script::Abort(match LARGE {
                true => AbortReason::BUFFER_OVERFLOW,
                false => AbortReason::OTHER,
            }),
            _ => Script::Forward,
        })
    }
    type Link = fn(LoopbackTransport) -> TestTransport;
    let cases: [(Link, End); 6] = [
        (link::<0, false>, (&[], &[LOOSE, 0, 1, 2], [1, 0], false)),
        (
            link::<1, false>,
            (&[(LOOSE, true)], &[0, 1, 2], [2, 0], false),
        ),
        (
            link::<2, false>,
            (&[(LOOSE, false), (0, true)], &[1, 2], [3, 0], false),
        ),
        // Neither is why, nor the size: one property at a time.
        (
            link::<3, false>,
            (&[(LOOSE, false), (0, false)], &[1, 2], [3, 2], false),
        ),
        (
            link::<1, true>,
            (&[(LOOSE, true)], &[0, 1, 2], [2, 0], false),
        ),
        // Too large without it as well, so it isn't why: a row at a time, the
        // first of them with the one that rides still.
        (
            link::<2, true>,
            (&[(LOOSE, false)], &[0, 1, 2], [4, 0], true),
        ),
    ];
    for (at, (link, (left, read, sent, too_large))) in cases.into_iter().enumerate() {
        let (client, server) = lab_on(link).await;
        let mut rows = with_a_rider();
        let loose = BatchRow {
            key: LOOSE,
            wanted: vec![(PropertyIdentifier::SYSTEM_STATUS, None)],
            cut: Cut::Loose,
            ..rows[0].clone()
        };
        rows.insert(0, loose);
        let (low, limits) = (client.low_level(), client.limits());
        let stopped = AtomicBool::new(false);
        let batched = read_until(low, limits, &lab_at(), &rows, true, &stopped).await;
        let batched = batched.unwrap();
        let riders = batched.riders_refused.iter();
        let riders: Vec<_> = riders.map(|rider| (rider.key, rider.blamed)).collect();
        assert_eq!(riders, left, "case {at}");
        let keys: Vec<_> = batched.rows.iter().map(|(key, _)| *key).collect();
        assert_eq!(keys, read, "case {at}");
        assert!(batched.rows.iter().all(|(_, row)| row.is_ok()), "case {at}");
        assert_eq!(batched.too_large, too_large, "case {at}");
        let link = client.low_level().transport();
        assert_eq!([rpms(link), rps(link)], sent, "case {at}");
        stop(client, server).await;
    }
}
