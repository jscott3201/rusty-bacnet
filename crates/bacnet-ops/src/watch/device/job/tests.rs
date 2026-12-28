//! What becomes of a quiet job that is put off, on a scheduler built bare
//! (#3188).

use std::time::Duration;

use bacnet_transport::test_transport::TestTransport;
use bacnet_types::error::Error;
use tokio::time::Instant;

use super::super::bare::{add, bare, entry, lab};
use super::super::{Device, Holder, Mode};
use super::Job;
use crate::client::REMEMBERED_FOR;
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

/// The hourly test of a size the device's silence taught is due again at
/// once if it was put off, and not an hour later.
#[tokio::test(start_paused = true)]
async fn a_size_test_put_off_is_due_again() {
    let lab = lab(None).await;
    let mut device = routed(&lab, 8);
    device.batch_missed(16);
    assert!(device.batch_missed(16), "no limit was made");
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
        device.batch_missed(16);
        device.batch_missed(16);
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
