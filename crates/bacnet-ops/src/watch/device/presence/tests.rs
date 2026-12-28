//! What a silent device makes of its points, on a scheduler built bare
//! (#3188).

use std::time::Duration;

use super::super::bare::{bare, lab, subscribed};
use super::Presence;
use crate::watch::Why;
use crate::watch::hub::{Phase, Source};

/// A subscribed point cut off says what the device did last: also where the
/// device was heard in between and silent again before the point was read.
/// One whose object is silent by itself keeps saying that.
#[tokio::test(start_paused = true)]
async fn a_point_cut_off_twice_says_what_the_device_did_last() {
    let lab = lab(None).await;
    let mut device = bare(&lab);
    subscribed(&lab, &mut device, 1).await;
    let shown = |device: &super::Device<_>| {
        let snapshot = device.rows[&1].shared.snapshot();
        assert_eq!(snapshot.source, Some(Source::Cov));
        assert_eq!(snapshot.state, Phase::Unreachable);
        (snapshot.why.unwrap(), snapshot.note.unwrap())
    };
    let silent = |error: &str| Why::NoAnswer(error.to_string());

    device.went_silent("no answer");
    assert_eq!(shown(&device), (silent("no answer"), "no answer".into()));
    device.answered();
    device.went_silent("timed out");
    assert_eq!(shown(&device).1, "timed out");
    // While it stays silent, nothing changes.
    device.went_silent("timed out again");
    assert_eq!(shown(&device).1, "timed out");
    // Answered in between, it says it anew.
    device.answered();
    device.went_silent("timed out again");
    assert_eq!(shown(&device).1, "timed out again");

    device.answered();
    device.object_silent(1, "not for it");
    let own = shown(&device);
    assert_eq!(own.0, Why::Unanswered);
    device.went_silent("timed out");
    assert_eq!(shown(&device), own);
    drop(device);
    lab.stop().await;
}

/// A renewal goes by the client's own request, and not as one of the hub's:
/// unanswered, it leaves the device in doubt for the hub's next requests all
/// the same.
#[tokio::test(start_paused = true)]
async fn a_renewal_left_unanswered_puts_the_device_in_doubt() {
    let lab = lab(None).await;
    let mut device = bare(&lab);
    subscribed(&lab, &mut device, 1).await;
    device.answered();
    lab.silent(|silent| silent.next = 100);
    tokio::time::sleep(Duration::from_secs(320)).await;
    assert!(!device.slot.contact.in_doubt());
    device.tick();
    assert!(device.slot.contact.in_doubt());
    assert_eq!(device.line.presence(), Presence::InDoubt);
    drop(device);
    lab.stop().await;
}
