//! What a request's audit holds on the heap: the record of the write in
//! progress and, for a request that would change a BACnet/SC port, its
//! decisions (#2852).
//!
//! One pointer in the audit, empty for a read and for nearly every write,
//! so the audit a ReadProperty builds, moves and drops is no larger and
//! does no more than before the decisions had a place. Two earlier places
//! cost every ReadProperty (`perf-counts`, #2852): a second field with a
//! drop of its own made the audit's drop too large to inline into the
//! handlers (33 instructions), and a borrowed cell made the audit one
//! word larger (14). Here the release of a filled slot is out of line and
//! the drop a handler inlines is one test.

use super::PendingWrite;
use crate::server::sc_port_gate::ScPortWrites;

/// The audit's one heap slot. See the module.
pub(super) struct PendingSlot(Option<Box<Held>>);

struct Held {
    /// The record of the write in progress, from its `before` to its
    /// completion.
    write: Option<PendingWrite>,
    /// The request's decisions on BACnet/SC port changes: set once, kept
    /// until the audit drops, so they end with the request.
    sc_port: Option<ScPortWrites>,
}

impl PendingSlot {
    pub(super) const fn empty() -> Self {
        Self(None)
    }

    /// Forget the write in progress. The request's decisions stay.
    #[inline]
    pub(super) fn clear(&mut self) {
        if self.0.is_some() {
            self.clear_held();
        }
    }

    #[inline(never)]
    fn clear_held(&mut self) {
        match &mut self.0 {
            Some(held) if held.sc_port.is_some() => held.write = None,
            _ => self.0 = None,
        }
    }

    /// Hold `write` as the write in progress.
    pub(super) fn set(&mut self, write: PendingWrite) {
        match &mut self.0 {
            Some(held) => held.write = Some(write),
            None => {
                self.0 = Some(Box::new(Held {
                    write: Some(write),
                    sc_port: None,
                }));
            }
        }
    }

    /// The write in progress, which the slot no longer holds.
    pub(super) fn take(&mut self) -> Option<PendingWrite> {
        let held = self.0.as_mut()?;
        let write = held.write.take();
        if held.sc_port.is_none() {
            self.0 = None;
        }
        write
    }

    pub(super) fn as_ref(&self) -> Option<&PendingWrite> {
        self.0.as_ref()?.write.as_ref()
    }

    pub(super) fn as_mut(&mut self) -> Option<&mut PendingWrite> {
        self.0.as_mut()?.write.as_mut()
    }

    /// The request's decisions on BACnet/SC port changes, if it made any.
    #[inline]
    pub(super) fn sc_port(&self) -> Option<&ScPortWrites> {
        self.0.as_ref()?.sc_port.as_ref()
    }

    /// Keep `writes` until the audit drops. The first call of a request
    /// counts; a later one changes nothing.
    #[inline(never)]
    pub(super) fn keep_sc_port(&mut self, writes: ScPortWrites) {
        match &mut self.0 {
            Some(held) => {
                debug_assert!(held.sc_port.is_none(), "one set of decisions a request");
                if held.sc_port.is_none() {
                    held.sc_port = Some(writes);
                }
            }
            None => {
                self.0 = Some(Box::new(Held {
                    write: None,
                    sc_port: Some(writes),
                }));
            }
        }
    }
}

impl Drop for PendingSlot {
    #[inline]
    fn drop(&mut self) {
        if let Some(held) = self.0.take() {
            release(held);
        }
    }
}

/// Out of line: what a handler inlines for an empty slot is the test.
#[inline(never)]
fn release(held: Box<Held>) {
    drop(held);
}
