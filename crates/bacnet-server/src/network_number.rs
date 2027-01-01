//! Where a server's or an endpoint's network number lives: in a registered
//! Network Port, or in the owner's task.
//!
//! The number is learned by the network crate's one owner
//! ([`NumberOwner`](bacnet_network::network_number::NumberOwner), #2839);
//! this is its store. A registered port's number is the port's: a
//! configured one is never replaced by anything heard, and one left
//! unknown is learned into the port by the same rule as any other.
use bacnet_network::network_number::{Held, LocalNetworkNumber, NumberStore};
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::host::NetworkPorts;
use bacnet_types::network_number::NetworkNumber;
use bacnet_types::primitives::ObjectIdentifier;
use std::sync::Arc;
use tokio::sync::RwLock;

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static CONTROL_WRITERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times the Number owner on this thread has asked a registered
/// port's database for the write guard: at least once for each control it
/// takes. A test that holds the database and wants to know its own control
/// is the writer behind it waits for this to rise, not for "some writer is
/// queued": the server's own tasks queue for the guard too (#2507). Counted
/// per thread, so it is exact for a test on a current-thread runtime.
#[cfg(any(test, feature = "test-support"))]
pub fn control_writers_requested() -> usize {
    CONTROL_WRITERS.with(std::cell::Cell::get)
}

enum State {
    Registered(Arc<RwLock<ObjectDatabase>>, ObjectIdentifier),
    Unregistered(Held),
}

/// A node's network number for the shared Number owner: in its registered
/// Network Port when it has one, or else in the owner's task. The server
/// keeps its own number in one, and so does an endpoint's node.
pub struct NodeNumber {
    state: State,
    slot: LocalNetworkNumber,
}

impl NodeNumber {
    /// Explicit registration alone provides configured-number authority.
    /// The state is copied into `slot` each time it is read or changed, so
    /// senders read the local network number without the database lock.
    /// With a registered port the copy is taken from the port's state under
    /// the same write guard that changed it, so the port stays the one
    /// authority.
    pub fn new(
        selected: Option<(Arc<RwLock<ObjectDatabase>>, ObjectIdentifier)>,
        slot: LocalNetworkNumber,
    ) -> Self {
        Self {
            state: match selected {
                Some((db, oid)) => State::Registered(db, oid),
                None => State::Unregistered(Held::new(slot.clone())),
            },
            slot,
        }
    }
}

impl NumberStore for NodeNumber {
    async fn apply(&mut self, announcement: Option<(u16, u8)>) -> Option<NetworkNumber> {
        match &mut self.state {
            State::Registered(db, oid) => {
                // Counted in the poll that first asks, so a pending guard
                // means this control is the writer waiting.
                #[cfg(any(test, feature = "test-support"))]
                CONTROL_WRITERS.with(|count| count.set(count.get() + 1));
                let mut db = db.write().await;
                let state = db.network_number(*oid, announcement)?;
                self.slot.publish(state);
                Some(state)
            }
            State::Unregistered(held) => held.apply(announcement).await,
        }
    }
}

impl Drop for NodeNumber {
    /// A registered store's handle on the database goes through
    /// [`drop_database_off_runtime`](crate::server::drop_database_off_runtime),
    /// so the task owning it, finished or aborted, never drops the objects
    /// on a runtime worker should it hold the last handle (#1561).
    fn drop(&mut self) {
        let state = std::mem::replace(
            &mut self.state,
            State::Unregistered(Held::new(self.slot.clone())),
        );
        if let State::Registered(db, _) = state {
            drop(crate::server::drop_database_off_runtime(db));
        }
    }
}
