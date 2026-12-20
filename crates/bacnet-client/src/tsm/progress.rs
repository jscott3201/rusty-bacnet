//! Request-side timer progress, carried in the transaction's shared owner.
//!
//! The TSM publishes a phase change (SEGMENTED_CONF entered, segment
//! activity, back to AWAIT_CONFIRMATION) and the one task waiting for the
//! response restarts its timer. This used to be a `tokio::sync::watch`
//! channel per request; its creation and the eight waiter lists it notifies
//! on drop cost several hundred instructions on every confirmed request
//! (#1727). The state now lives in the [`TransactionOwner`] allocation each
//! transaction already makes, behind one short-held mutex and one `Notify`.
//!
//! Every publish bumps a version, as `watch::Sender::send_replace` did, so a
//! publish that leaves the value unchanged still reads as a change. When the
//! transaction leaves the TSM nothing is published: the response oneshot,
//! which every waiter selects alongside [`ProgressReceiver::changed`],
//! resolves at that moment instead.

use super::TransactionOwner;
use super::held::ParkedLease;
use bacnet_transport::port::DataAttribute;
use bacnet_types::sync::MutexExt;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use tokio::sync::Notify;

/// Request-side timer state delivered to the task waiting for a response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransactionProgress {
    AwaitingResponse,
    SegmentedResponse { generation: u64 },
}

#[derive(Debug)]
struct ProgressState {
    /// Bumped by every publish; the receiver compares it with what it saw.
    version: u64,
    value: TransactionProgress,
}

/// Progress state shared by the TSM entry and its waiting task.
#[derive(Debug)]
pub(super) struct TransactionShared {
    // Held only to copy two words in or out, never across an await.
    state: Mutex<ProgressState>,
    notify: Notify,
    /// What few transactions have, made only for one that has it: a
    /// request without leaves this empty and pays for neither part. Boxed,
    /// so the allocation every transaction makes is no larger for it.
    rare: OnceLock<Box<Rare>>,
}

/// The parts of a transaction's shared state that few transactions have.
/// They share one cell so that a request with neither pays what it did for
/// the data attributes alone: one check where it reads them, and one where
/// the state is dropped.
#[derive(Debug, Default)]
struct Rare {
    /// The data attributes every frame of the request carries (#2723), set
    /// once, at registration, for a request made with some. The request's
    /// sends (its first, its retries and its segments) all hold this owner,
    /// so none of their futures carries them.
    data_attributes: OnceLock<Arc<[DataAttribute]>>,
    /// The lease of a transaction a mass cancel ended (#3024), dropped
    /// with the last owner: no send of the request can be in progress
    /// after that, and the drop starts the lease's timed hold.
    parked: Mutex<Option<ParkedLease>>,
    /// The device ended the transaction with an Abort PDU of its own
    /// (#3149). Kept only for a request whose record is being made, which
    /// makes this cell at registration: any other request has none to mark.
    peer_abort: std::sync::atomic::AtomicBool,
}

impl Rare {
    /// Out of line: the common request has no `Rare` to ask.
    #[inline(never)]
    fn attributes(&self) -> &[DataAttribute] {
        match self.data_attributes.get() {
            Some(attributes) => attributes,
            None => &[],
        }
    }
}

impl TransactionShared {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(ProgressState {
                version: 0,
                value: TransactionProgress::AwaitingResponse,
            }),
            notify: Notify::new(),
            rare: OnceLock::new(),
        }
    }

    fn rare(&self) -> &Rare {
        self.rare.get_or_init(Box::default)
    }

    pub(super) fn set_data_attributes(&self, attributes: Arc<[DataAttribute]>) {
        let _ = self.rare().data_attributes.set(attributes);
    }

    #[inline]
    pub(super) fn data_attributes(&self) -> &[DataAttribute] {
        match self.rare.get() {
            Some(rare) => rare.attributes(),
            None => &[],
        }
    }

    fn snapshot(&self) -> (u64, TransactionProgress) {
        let state = self.state.locked();
        (state.version, state.value)
    }

    fn version(&self) -> u64 {
        self.state.locked().version
    }
}

/// Which transaction something is for, without being one of its owners.
///
/// A [`TransactionOwner`] kept somewhere that can outlive the request
/// would hold up what waits for the last owner to go (a lease on hold
/// after a stop, #3024). This names the same allocation and keeps only
/// its address reserved, so, as with an owner, no later transaction can
/// be taken for this one while it is kept.
#[derive(Debug, Clone)]
pub(crate) struct TransactionIdentity(Weak<TransactionShared>);

impl TransactionIdentity {
    /// Whether this names `owner`'s transaction.
    pub(crate) fn same_as(&self, owner: &TransactionOwner) -> bool {
        std::ptr::eq(self.0.as_ptr(), Arc::as_ptr(&owner.0))
    }
}

impl TransactionOwner {
    /// This transaction's identity, which is no owner of it.
    pub(crate) fn identity(&self) -> TransactionIdentity {
        TransactionIdentity(Arc::downgrade(&self.0))
    }

    /// Leave `parked` with this transaction's shared state, to be dropped
    /// with its last owner (#3024). Each send of the request borrows an
    /// owner, so none is in progress once the last has gone.
    pub(super) fn park(&self, parked: ParkedLease) {
        let earlier = self.0.rare().parked.locked().replace(parked);
        // Never one, as a transaction is ended once; dropped with the
        // lock let go of.
        drop(earlier);
    }

    /// Make the cell [`note_peer_abort`](Self::note_peer_abort) marks: a
    /// record of this transaction's request is being made (#3149).
    pub(crate) fn watch(&self) {
        let _ = self.0.rare();
    }

    /// The device's own Abort PDU is ending this transaction. Marks only a
    /// transaction that already has the cell, so a request nobody records
    /// allocates nothing for it.
    pub(super) fn note_peer_abort(&self) {
        if let Some(rare) = self.0.rare.get() {
            rare.peer_abort
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    /// Whether the device's own Abort PDU ended this transaction; `false`
    /// for one that was never [`watch`](Self::watch)ed.
    pub(crate) fn peer_aborted(&self) -> bool {
        self.0
            .rare
            .get()
            .is_some_and(|rare| rare.peer_abort.load(std::sync::atomic::Ordering::Acquire))
    }

    /// Whether the transaction was last receiving a segmented answer: for
    /// one that ended with an acknowledgement, whether that came in
    /// segments.
    pub(crate) fn answer_segmented(&self) -> bool {
        matches!(
            self.0.snapshot().1,
            TransactionProgress::SegmentedResponse { .. }
        )
    }

    /// Publish new progress and wake the waiting task.
    ///
    /// Called only under the TSM lock, so publishes are serialized.
    pub(super) fn publish_progress(&self, value: TransactionProgress) {
        {
            let mut state = self.0.state.locked();
            state.version = state.version.wrapping_add(1);
            state.value = value;
        }
        // `notify_one`, not `notify_waiters`: there is exactly one receiver,
        // and `notify_one` stores a permit when that receiver is between its
        // version check and its `notified().await`, so the wakeup can't be
        // lost. A permit left over after the receiver already saw the new
        // version only costs it one extra check in `changed`.
        self.0.notify.notify_one();
    }
}

/// The waiting task's view of its transaction's progress.
///
/// Deliberately not `Clone`: [`TransactionOwner::publish_progress`] wakes a
/// single waiter, which is correct only while there is a single receiver.
#[derive(Debug)]
pub(crate) struct ProgressReceiver {
    owner: TransactionOwner,
    seen: u64,
}

impl ProgressReceiver {
    pub(super) fn new(owner: TransactionOwner) -> Self {
        Self { owner, seen: 0 }
    }

    /// The current progress, marking it seen.
    pub(crate) fn borrow_and_update(&mut self) -> TransactionProgress {
        let (version, value) = self.owner.0.snapshot();
        self.seen = version;
        value
    }

    /// The current progress, without marking it seen.
    #[cfg(test)]
    pub(crate) fn current(&self) -> TransactionProgress {
        self.owner.0.snapshot().1
    }

    /// Resolve once progress has been published since the last
    /// [`borrow_and_update`](Self::borrow_and_update).
    ///
    /// Never resolves after the transaction has left the TSM; callers select
    /// it alongside the response oneshot, which resolves then. Cancel safe:
    /// it holds no lock across its await, and a dropped `Notified` that had
    /// been handed the wakeup passes it back as a stored permit.
    pub(crate) async fn changed(&mut self) {
        loop {
            if self.owner.0.version() != self.seen {
                return;
            }
            // A publish after the check above leaves a permit (see
            // `publish_progress`), so this await returns at once.
            self.owner.0.notify.notified().await;
        }
    }
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
