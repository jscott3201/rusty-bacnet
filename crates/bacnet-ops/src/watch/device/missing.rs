//! A start that finds no way to its device: the discovery table knows no
//! router to the network of a point behind one. What becomes of the point
//! is the hub's setting ([`MissingDevice`]). A device there was a way to
//! isn't missing, though the table has no row for it any more: the hub keeps
//! that way ([`contact`](crate::client::contact)).
//!
//! Only the row of a device behind a router says which router that is, so a
//! full table may be why there is none (#3248). The notes of the points
//! named by the address say so then, each time a way is looked for
//! ([`Device::no_route`]); their states and reasons are the same. A
//! following point's note doesn't: its device is asked for by its instance,
//! and the table keeps room for that answer.

use std::sync::Arc;
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::super::Why;
use super::super::hub::{Phase, Source};
use super::super::options::MissingDevice;
use super::{Device, Mode};

impl<T: TransportPort + 'static> Device<T> {
    /// That the table names no way to the device.
    fn no_router(&self) -> String {
        let address = &self.address;
        format!(
            "no route to {address}: the discovery table knows no router to network {}",
            address.network()
        )
    }

    /// The start of `process` found no way to the device: the point is given
    /// up, or waits to be started again.
    pub(super) fn no_route(&mut self, process: u32) {
        let poll_backoff = self.inner.options.poll_backoff;
        let plain = self.no_router();
        let full = self.inner.client.low_level().device_table_full();
        let seq = &self.inner.registry.seq;
        let Some(row) = self.rows.get_mut(&process) else {
            return;
        };
        let shared = Arc::clone(&row.shared);
        if row.removing || shared.is_stopped() {
            let row = self.rows.remove(&process).expect("looked up above");
            self.cancel(row, None);
            return;
        }
        let note = match full && row.pinned() {
            true => format!(
                "{plain}, and is full (4,096 addresses), so an I-Am from the device may have \
                 been dropped"
            ),
            false => plain,
        };
        match self.inner.options.missing {
            MissingDevice::Fail => {
                // Nothing was ever sent there, so there is nothing to cancel.
                row.mode = Mode::Gone;
                row.resubscribe = None;
                shared.lock().snapshot.why = Some(Why::Missing);
                shared.set_state(seq, None, Phase::Gone, Some(note));
            }
            MissingDevice::Poll => {
                let previous = match row.mode {
                    Mode::Starting => row.resubscribe.map_or(Duration::ZERO, |(_, w)| w),
                    _ => Duration::ZERO,
                };
                let wait = poll_backoff.next(previous);
                row.mode = Mode::Waiting;
                row.resubscribe = Some((Instant::now() + wait, wait));
                shared.lock().snapshot.why = Some(Why::Missing);
                shared.set_state(seq, Some(Source::Poll), Phase::Unreachable, Some(note));
            }
        }
    }
}
