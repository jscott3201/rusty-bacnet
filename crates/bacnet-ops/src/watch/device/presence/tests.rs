//! What a silent device makes of its points, on a scheduler built bare
//! (#3188).

use super::super::bare::{bare, lab, subscribed};
use crate::watch::Why;
use crate::watch::hub::{Phase, Source};

/// A subscribed point cut off says what the device did last: also where the
/// device was heard in between and silent again before the point was read.
/// One whose object is silent by itself keeps saying that.
#[tokio::test(start_paused = true)]
async fn a_point_cut_off_twice_says_what_the_device_did_last() {
    const FULL: &str = "the table is full";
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

    device.went_silent("no answer", Some(FULL.to_string()));
    assert_eq!(shown(&device), (silent("no answer"), FULL.to_string()));
    device.answered();
    device.went_silent("timed out", None);
    assert_eq!(shown(&device).1, "timed out");
    // While it stays silent, only whether the table is full counts.
    device.went_silent("timed out again", None);
    assert_eq!(shown(&device).1, "timed out");
    device.went_silent("no answer", Some(FULL.to_string()));
    assert_eq!(shown(&device).1, FULL);
    device.went_silent("timed out again", Some("still full".to_string()));
    assert_eq!(shown(&device).1, FULL);
    device.answered();
    device.went_silent("no answer", Some(FULL.to_string()));
    assert_eq!(shown(&device).1, FULL);
    // Answered in between, it says it anew, the table being full all along.
    device.answered();
    device.went_silent("timed out", Some("still full".to_string()));
    assert_eq!(shown(&device).1, "still full");

    device.answered();
    device.object_silent(1, "not for it");
    let own = shown(&device);
    assert_eq!(own.0, Why::Unanswered);
    device.went_silent("timed out", None);
    assert_eq!(shown(&device), own);
    drop(device);
    lab.stop().await;
}
