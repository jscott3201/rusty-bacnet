//! What the list says of watched devices that restarted (#3233): a line in the
//! log for each, with the time that it gives, and one notice in the footer. A
//! notice replaces the one before it and is gone in seconds, so it names every
//! device that restarted lately and still has a row: after a power cut they come
//! back one by one.

use std::collections::BTreeMap;
use std::time::Duration;

use bacnet_ops::format::timestamp_text;
use bacnet_types::primitives::BACnetTimeStamp;
use tokio::time::Instant;

/// How long after its last restart was found a device is named in the notices.
const LATELY: Duration = Duration::from_secs(60);

/// A device that restarted lately.
#[derive(Debug)]
struct Device {
    /// As the list names it.
    label: String,
    /// The time that it gave.
    at: BACnetTimeStamp,
    /// When that was found.
    found: Instant,
}

/// The devices that restarted lately, the last first.
#[derive(Debug, Default)]
pub(super) struct Restarts(Vec<Device>);

impl Restarts {
    /// Rows were told by `now` that these devices restarted, each at the time
    /// it gives itself. The notice for that, unless all of it was said: the
    /// rows of one device may be told a tick apart.
    pub(super) fn told(
        &mut self,
        restarted: BTreeMap<String, BACnetTimeStamp>,
        now: Instant,
    ) -> Option<String> {
        let devices = &mut self.0;
        devices.retain(|device| now - device.found <= LATELY);
        let mut news = false;
        for (label, at) in restarted {
            let mut known = devices.iter();
            if known.any(|device| device.label == label && device.at == at) {
                continue;
            }
            let text = timestamp_text(&at);
            tracing::info!("device {label} restarted ({text}, as it says itself)");
            devices.retain(|device| device.label != label);
            let found = now;
            devices.insert(0, Device { label, at, found });
            news = true;
        }
        news.then(|| self.notice())
    }

    /// The list has no row of the device `label` any more.
    pub(super) fn forget(&mut self, label: &str) {
        self.0.retain(|device| device.label != label);
    }

    /// Short enough for the footer at 80 columns, which cuts the end: with
    /// several devices that is the last of their names.
    fn notice(&self) -> String {
        let names: Vec<&str> = self.0.iter().map(|device| device.label.as_str()).collect();
        match names.as_slice() {
            [device] => format!("Device {device} restarted: commands may be lost."),
            names => format!(
                "{} devices restarted, commands may be lost: {}",
                names.len(),
                names.join(", ")
            ),
        }
    }
}

#[cfg(test)]
#[path = "restarts_tests.rs"]
mod tests;
