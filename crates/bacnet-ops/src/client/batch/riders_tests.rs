//! What a read says of its batches when the device fails one with a row that
//! only rides in it (#2603, #2833).

use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{AbortReason, ObjectType};

use super::super::read_many_tests::{Script, Service, scripted};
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
        let riders = read.riders_refused.expect("the first batch was failed");
        assert_eq!(riders.blamed, answered);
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
