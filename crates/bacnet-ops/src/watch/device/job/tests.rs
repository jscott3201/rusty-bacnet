//! What becomes of a quiet job that is put off, on a scheduler built bare
//! (#3188).

use std::time::Duration;

use bacnet_transport::test_transport::TestTransport;
use bacnet_types::error::Error;
use tokio::time::Instant;

use super::super::bare::{add, bare, entry, lab};
use super::super::{Device, Holder, Mode, Op};
use super::{Job, MAKES_ROOM};
use crate::client::REMEMBERED_FOR;
use crate::client::contact::Kind;
use crate::watch::device::Running;
use crate::watch::test_lab::{Lab, routed_at};

/// A scheduler of a station behind a router, with AI 1 to AI `points`
/// polled there.
fn routed(lab: &Lab, points: u32) -> Device<TestTransport> {
    let mut device = bare(lab);
    device.address = routed_at();
    for process in 1..=points {
        add(&mut device, process, u64::from(process), Mode::Polled);
    }
    device
}

fn is_quiet(job: Option<&Job>) -> bool {
    job.is_some_and(|job| job.quiet.is_some())
}

/// A silent device's probe and a cancel go in turn. One put off has not
/// gone, so it is the probe's turn still.
#[tokio::test(start_paused = true)]
async fn a_probe_put_off_keeps_its_turn_before_a_cancel() {
    let lab = lab(None).await;
    let mut device = routed(&lab, 1);
    device.went_silent("no answer");
    let running = Running::new(&lab.hub.inner.registry);
    device.queue_cancel(&entry(2, 2), Holder::Alone(running), None);
    tokio::time::sleep(Duration::from_secs(60)).await;
    for _ in 0..3 {
        let probe = device.launch();
        assert!(is_quiet(probe.as_ref()));
        device.put_off(probe.unwrap());
    }
    assert!(is_quiet(device.launch().as_ref()));
    let cancel = device.launch();
    assert!(cancel.is_some() && !is_quiet(cancel.as_ref()));
    drop((device, cancel));
    lab.stop().await;
}

/// A silent device's probes count for the ways they take in turn, and a
/// cancel that goes between them doesn't. While the device answers, or once
/// nothing of it is watched and so nothing probes it, a cancel is as any
/// other request.
#[tokio::test(start_paused = true)]
async fn a_cancel_goes_beside_the_probes_only_while_there_are_any() {
    let lab = lab(None).await;
    for (points, silent, kind) in [
        (1, false, Kind::Usual),
        (1, true, Kind::Beside),
        (0, true, Kind::Usual),
    ] {
        let mut device = routed(&lab, points);
        if silent {
            device.went_silent("no answer");
        }
        assert_eq!(device.job(std::future::pending()).of.kind, kind);
        assert_eq!(
            device.quiet_job(std::future::pending()).of.kind,
            Kind::Quiet
        );
        drop(device);
    }
    lab.stop().await;
}

/// With the last point of a silent device gone, its cancels and what was to
/// tell whether it answers the service for that point go too: nothing is left
/// to launch.
#[tokio::test(start_paused = true)]
async fn nothing_is_left_of_a_silent_device_without_points() {
    let lab = lab(None).await;
    let mut device = routed(&lab, 0);
    device.went_silent("no answer");
    device.ops.push_back(Op::Service(1));
    device.drop_cancels();
    assert!(device.ops.is_empty());
    drop(device);
    lab.stop().await;
}

/// The hourly test of a size the device's silence taught is due again at
/// once if it was put off, and not an hour later.
#[tokio::test(start_paused = true)]
async fn a_size_test_put_off_is_due_again() {
    let lab = lab(None).await;
    let mut device = routed(&lab, 8);
    device.batch_missed((16, 0), Instant::now());
    assert!(
        device.batch_missed((16, 0), Instant::now()),
        "no limit was made"
    );
    let due = |device: &Device<_>| device.size_due().is_some_and(|due| due <= Instant::now());
    assert!(!due(&device));
    tokio::time::sleep(REMEMBERED_FOR).await;
    assert!(due(&device));
    let now = Instant::now();
    let test = device.size_job(now, now).unwrap();
    assert!(!due(&device), "it is taken");
    device.put_off(test);
    assert!(due(&device));
    drop(device);
    lab.stop().await;
}

/// A test that went with no more attempts than the device needs, as a unit
/// waited, and was left unanswered tells nothing: the next is due after a
/// first wait. One that had all of them stands for an hour.
#[tokio::test(start_paused = true)]
async fn a_size_test_cut_short_is_due_again_after_a_wait() {
    let lab = lab(None).await;
    for short in [false, true] {
        let mut device = routed(&lab, 8);
        device.batch_missed((16, 0), Instant::now());
        device.batch_missed((16, 0), Instant::now());
        tokio::time::sleep(REMEMBERED_FOR).await;
        let now = Instant::now();
        let test = device.size_job(now, now).unwrap();
        let tested = test.quiet.unwrap().test.unwrap();
        device.line.short = short;
        let lost = Error::Timeout(Duration::from_secs(6));
        device.tested(tested, Err(lost));
        let wait = match short {
            true => device.inner.options.poll_backoff.first,
            false => REMEMBERED_FOR,
        };
        assert_eq!(device.size_due(), Some(now + wait), "{short}");
        assert!(!device.line.is_silent());
    }
    lab.stop().await;
}

/// An ask that goes by a time of its own, such as the early second try of a
/// silent object, gives way to a poll that comes due while it waits, though
/// it could go at once. One of a gap, such as the test of a size, doesn't
/// once those were put off for long enough: it would never go else.
#[tokio::test(start_paused = true)]
async fn an_early_ask_gives_way_to_a_poll_and_one_of_a_gap_goes_in_the_end() {
    let lab = lab(None).await;
    let mut device = routed(&lab, 1);
    device.object_silent(1, "no answer");
    tokio::time::sleep(device.inner.options.poll_backoff.first).await;
    let early = device.early_job().unwrap();
    assert!(is_quiet(Some(&early)) && !device.gives_way(&early));
    // As one whose subscription can't be renewed.
    add(&mut device, 2, 2, Mode::Polled);
    assert!(device.gives_way(&early));
    drop((device, early));

    for made_room in [false, true] {
        let mut device = routed(&lab, 8);
        device.batch_missed((16, 0), Instant::now());
        device.batch_missed((16, 0), Instant::now());
        tokio::time::sleep(REMEMBERED_FOR).await;
        // A poll has just gone.
        let (now, every) = (Instant::now(), device.inner.options.poll_every);
        device.schedule.read_first(now, every);
        device.line.polls();
        device.line.made_room = made_room.then(|| now - MAKES_ROOM);
        let test = device.gap_job().unwrap();
        assert!(test.quiet.as_ref().unwrap().test.is_some());
        assert!(!device.gives_way(&test));
        tokio::time::sleep(every).await;
        assert_eq!(device.gives_way(&test), !made_room);
        drop((device, test));
    }
    lab.stop().await;
}
