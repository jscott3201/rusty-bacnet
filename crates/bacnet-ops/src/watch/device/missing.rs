//! A start that finds no way to its device: the discovery table knows no
//! router to the network of a point behind one. What becomes of the point
//! is the hub's setting ([`MissingDevice`]), if no way was ever known. A
//! device there was a way to isn't missing: it is silent from there on, its
//! points unreachable for the reasons they had, and the start waits with
//! the others until a probe finds a way again ([`presence`](super::presence)).

use std::sync::Arc;
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::super::Why;
use super::super::hub::{Phase, Source};
use super::super::options::MissingDevice;
use super::{Device, Mode, Op};

impl<T: TransportPort + 'static> Device<T> {
    /// The start of `process` found no way to the device: the point is given
    /// up, or waits to be started again.
    pub(super) fn no_route(&mut self, process: u32) {
        let poll_backoff = self.inner.options.poll_backoff;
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
        let address = &self.address;
        let note = format!(
            "no route to {address}: the discovery table knows no router to network {}",
            address.network()
        );
        if self.line.placed {
            row.mode = Mode::Queued;
            self.ops.push_front(Op::Start(process));
            return self.went_silent(&note);
        }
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
