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
    let soon = start + TOGETHER;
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
    let later = soon + TICK * 2 + TOGETHER;
    let said = restarts.told(told(&[("9", 1)]), later).unwrap();
    assert_eq!(said, "Device 9 restarted: commands may be lost.");
}
