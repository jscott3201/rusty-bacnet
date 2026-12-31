//! The notice's words, and which devices it names.

use super::*;

const TICK: Duration = Duration::from_millis(250);

fn told(devices: &[(&str, u64)]) -> BTreeMap<String, BACnetTimeStamp> {
    let told = devices.iter();
    told.map(|(device, times)| {
        let at = BACnetTimeStamp::SequenceNumber(u16::try_from(*times).unwrap());
        (device.to_string(), at)
    })
    .collect()
}

/// Devices found within a minute of one another are named together, the last
/// first, and each once however often it restarts. What was said isn't said
/// again.
#[test]
fn devices_that_restart_together_are_named_together() {
    let mut restarts = Restarts::default();
    let start = Instant::now();
    let said = restarts.told(told(&[("2:2001", 3)]), start).unwrap();
    assert_eq!(said, "Device 2:2001 restarted: commands may be lost.");
    // Another row of it, a tick later.
    assert_eq!(restarts.told(told(&[("2:2001", 3)]), start + TICK), None);
    assert_eq!(restarts.told(told(&[]), start + TICK), None);
    let soon = start + LATELY;
    let said = restarts.told(told(&[("700", 1)]), soon).unwrap();
    assert_eq!(
        said,
        "2 devices restarted, commands may be lost: 700, 2:2001"
    );
    let said = restarts.told(told(&[("2:2001", 4)]), soon + TICK).unwrap();
    assert_eq!(
        said,
        "2 devices restarted, commands may be lost: 2:2001, 700"
    );
    let later = soon + TICK * 2 + LATELY;
    let said = restarts.told(told(&[("9", 1)]), later).unwrap();
    assert_eq!(said, "Device 9 restarted: commands may be lost.");
}

/// Each device is named for a minute from its own last restart, however often
/// another restarts meanwhile.
#[test]
fn a_device_leaves_the_notice_a_minute_after_its_own_restart() {
    let mut restarts = Restarts::default();
    let start = Instant::now();
    restarts.told(told(&[("700", 1)]), start).unwrap();
    let both = "2 devices restarted, commands may be lost: 2:2001, 700";
    let alone = "Device 2:2001 restarted: commands may be lost.";
    for (times, seconds) in [(1, 20), (2, 40), (3, 60), (4, 61), (5, 80), (6, 100)] {
        let now = start + Duration::from_secs(seconds);
        let said = restarts.told(told(&[("2:2001", times)]), now).unwrap();
        let expected = if seconds <= 60 { both } else { alone };
        assert_eq!(said, expected, "{seconds} s");
    }
    // It restarted at 100 s for the last time.
    let now = start + Duration::from_secs(160);
    let said = restarts.told(told(&[("700", 2)]), now).unwrap();
    assert_eq!(
        said,
        "2 devices restarted, commands may be lost: 700, 2:2001"
    );
}

/// One that has no row any more is named no more.
#[test]
fn a_device_without_rows_leaves_the_notice() {
    let mut restarts = Restarts::default();
    let start = Instant::now();
    let three = [("2:2001", 1), ("700", 1), ("9", 1)];
    restarts.told(told(&three), start).unwrap();
    restarts.forget("700");
    let said = restarts.told(told(&[("9", 2)]), start + TICK).unwrap();
    assert_eq!(said, "2 devices restarted, commands may be lost: 9, 2:2001");
}
