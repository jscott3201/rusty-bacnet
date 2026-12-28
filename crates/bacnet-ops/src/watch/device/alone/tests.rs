//! What an ask alone makes of a device that the client knows no way to, on a
//! scheduler built bare (#3188).

use std::time::Duration;

use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::PropertyIdentifier;
use tokio::time::Instant;

use super::super::Device;
use super::super::bare::{add, bare, lab, subscribed};
use super::{Mode, Purpose};
use crate::client::REMEMBERED_FOR;
use crate::watch::Why;
use crate::watch::hub::{Phase, Source};
use crate::watch::test_lab::{Lab, RP, routed_at};

/// A scheduler of a station behind a router that the discovery table holds
/// no row for, with AI 1 and AI 2 subscribed there: healthy and quiet, so
/// that nothing of it kept the row.
async fn forgotten(lab: &Lab) -> Device<TestTransport> {
    let mut device = bare(lab);
    for process in [1, 2] {
        subscribed(lab, &mut device, process).await;
    }
    device.address = routed_at();
    device.answered();
    device
}

/// Send what is asked alone next, and take in what came. Whether that was
/// anything.
async fn ask(device: &mut Device<TestTransport>) -> bool {
    let Some(job) = device.next_alone(Instant::now()) else {
        return false;
    };
    let done = job.await;
    device.done(done, None);
    true
}

/// The states of AI 1 and AI 2.
fn states(device: &Device<TestTransport>) -> [Phase; 2] {
    [1, 2].map(|process| device.rows[&process].shared.snapshot().state)
}

/// An ask of a silent object, of a property left out and of the question
/// that finds no way to the device was never sent. So it says nothing: no
/// point is unreachable for it, and it goes again after a first wait.
#[tokio::test(start_paused = true)]
async fn an_ask_with_no_way_to_go_is_put_off() {
    let first = Duration::from_secs(10);
    for asked in ["object", "property", "question"] {
        let lab = lab(None).await;
        let mut device = forgotten(&lab).await;
        let due = match asked {
            "object" => {
                // Polled, as a subscribed one is asked only by checks.
                add(&mut device, 3, 3, Mode::Polled);
                device.object_silent(3, "no answer");
                first
            }
            "property" => {
                let flags = (PropertyIdentifier::STATUS_FLAGS, None);
                let row = device.rows.get_mut(&1).unwrap();
                let until = Instant::now() + REMEMBERED_FOR;
                row.alone.silence([flags], until);
                REMEMBERED_FOR
            }
            _ => {
                device.line.nameless();
                REMEMBERED_FOR
            }
        };
        assert!(!ask(&mut device).await, "{asked}: not yet");
        tokio::time::sleep(due).await;
        let from = Instant::now();
        for _ in 0..3 {
            assert!(ask(&mut device).await, "{asked}: due");
            assert!(!device.line.is_silent(), "{asked}");
            assert_eq!(states(&device), [Phase::Live; 2], "{asked}");
            assert!(!ask(&mut device).await, "{asked}: put off");
            tokio::time::sleep(first).await;
        }
        assert_eq!(lab.sent(RP, from), 0, "{asked}: there is no way");
        // With a way there it is sent.
        lab.route().await;
        assert!(ask(&mut device).await, "{asked}");
        assert!(lab.sent(RP, from) > 0, "{asked}");
        drop(device);
        lab.stop().await;
    }
}

/// The ask of a point whose renewal just went unanswered is another matter:
/// with no way left the device is gone.
#[tokio::test(start_paused = true)]
async fn no_way_after_a_failed_renewal_is_the_devices_silence() {
    let lab = lab(None).await;
    let mut device = forgotten(&lab).await;
    let row = device.rows.get_mut(&1).unwrap();
    row.mode = Mode::Polled;
    row.alone.unproven();
    let why = Why::Lapsed(Some("no answer".to_string()));
    row.shared.lock().snapshot.why = Some(why.clone());
    let (seq, polled) = (&lab.hub.inner.registry.seq, Some(Source::Poll));
    row.shared.set_state(seq, polled, Phase::Unreachable, None);
    let job = device.next_alone(Instant::now()).unwrap();
    let done = job.await;
    assert!(matches!(done, super::Done::Alone(Purpose::Proof, ..)));
    device.done(done, None);
    assert!(device.line.is_silent());
    assert_eq!(states(&device), [Phase::Unreachable; 2]);
    assert_eq!(device.rows[&1].shared.snapshot().why, Some(why));
    drop(device);
    lab.stop().await;
}
