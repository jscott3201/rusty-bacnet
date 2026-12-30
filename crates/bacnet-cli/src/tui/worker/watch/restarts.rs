//! What the list says of watched devices that restarted (#3233): a line in the
//! log for each, with the time that it gives, and one notice in the footer. A
//! notice replaces the one before it and is gone in seconds, so it names every
//! device that restarted lately: after a power cut they come back one by one.

use std::collections::BTreeMap;
use std::time::Duration;

use bacnet_ops::format::timestamp_text;
use bacnet_types::primitives::BACnetTimeStamp;
use tokio::time::Instant;

/// Devices whose restarts were found no further apart are named in one notice.
const TOGETHER: Duration = Duration::from_secs(60);

/// The devices that restarted lately.
#[derive(Debug, Default)]
pub(super) struct Restarts {
    /// Each by its label with the time that it gave, the last first.
    devices: Vec<(String, BACnetTimeStamp)>,
    /// When the last was found.
    last: Option<Instant>,
}

impl Restarts {
    /// Rows were told by `now` that these devices restarted, each at the time
    /// it gives itself. The notice for that, unless all of it was said: the
    /// rows of one device may be told a tick apart.
    pub(super) fn told(
        &mut self,
        restarted: BTreeMap<String, BACnetTimeStamp>,
        now: Instant,
    ) -> Option<String> {
        if self.last.is_some_and(|last| now - last > TOGETHER) {
            self.devices.clear();
        }
        let mut news = false;
        for told in restarted {
            if self.devices.contains(&told) {
                continue;
            }
            let (device, at) = &told;
            let at = timestamp_text(at);
            tracing::info!("device {device} restarted ({at}, as it says itself)");
            self.devices.retain(|(known, _)| known != device);
            self.devices.insert(0, told);
            news = true;
        }
        news.then(|| {
            self.last = Some(now);
            self.notice()
        })
    }

    /// Short enough for the footer at 80 columns, which cuts the end: with
    /// several devices that is the last of their names.
    fn notice(&self) -> String {
        let names: Vec<&str> = self.devices.iter().map(|(name, _)| name.as_str()).collect();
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
