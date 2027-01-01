//! A node's run: the Rust node one start made, and what that start still
//! has to finish (#2617).
//!
//! Every node runs over [`AppTransport`], the type a standalone
//! `BACnetClient`'s link has, so its full client is a Python
//! `BACnetClient`'s. A start fills `node.client` with it and a close
//! empties it: the close stops the Rust node, then the client (the `stop`
//! of its lifecycle `Session` impl). `node.server` borrows the running
//! node's full server through the session lock on each call
//! ([`crate::server::ServerHost`]); the node's stop stops it.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bacnet_endpoint::Node;
use bacnet_transport::sc::ScEvent;
use bacnet_types::error::Lifecycle;
use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use tokio::sync::broadcast;

use crate::app_transport::AppTransport;
use crate::client::ClientInner;
use crate::errors::{lifecycle_error, to_py_err};

#[cfg(test)]
#[path = "running_tests.rs"]
mod tests;

/// A node's session: over [`AppTransport`], so its full client is a Python
/// `BACnetClient`'s.
pub(crate) type Session = Node<AppTransport>;

/// A running session, and the state of `node.client` it fills.
pub(crate) struct Running {
    /// Taken only by a refused start, for the database it keeps,
    /// once nothing else can reach this run (`Running`'s
    /// [`Session::start`](super::lifecycle::Session::start)).
    session: Option<Session>,
    /// `node.client`'s state, once the start has filled it.
    client: Option<ClientInner>,
    /// What the start finishes once the node runs, `None` once it is done.
    start: Option<NodeStart>,
    /// The flag that says a node's server runs, which this run's stop
    /// clears: `node.server` takes objects again.
    server_started: Option<Arc<AtomicBool>>,
}

/// What a node's start finishes once its Rust node has started (#2617): the
/// server's start, which hands back the registrations on a
/// refusal and publishes the server on success, and `node.client`, which
/// the run fills.
pub(crate) struct NodeStart {
    /// `None` on a silent node, which has no server.
    pub(crate) server: Option<crate::server::TakenStart>,
    /// `node.client`'s state.
    pub(crate) client: ClientInner,
    pub(crate) settings: crate::client::SeatSettings,
    /// On a BACnet/SC link, its connection events since the node was built,
    /// for the client's first `connection_events()` call.
    pub(crate) first_sc_events: Option<broadcast::Receiver<ScEvent>>,
}

impl Running {
    /// The run of `session`, which its start finishes with `start`.
    pub(crate) fn new(session: Session, start: NodeStart) -> Self {
        Self {
            session: Some(session),
            client: None,
            start: Some(start),
            server_started: None,
        }
    }

    /// Fill `node.client` with this run's full client. A client whose stop
    /// failed at the node's last close is stopped first: the node starts
    /// and stops it, so its next start finishes that stop.
    async fn seat_node_client(&mut self, start: &mut NodeStart) -> PyResult<()> {
        if start.client.stop_unfinished() {
            crate::client::close(Arc::clone(&start.client))
                .await
                .map_err(|error| {
                    lifecycle_error(
                        Lifecycle::Stopping,
                        format!(
                            "the node's client failed to stop at its last close ({error}), and \
                             failed again at this start: start the node again to retry"
                        ),
                    )
                })?;
        }
        let core = (**self).client().map_err(to_py_err)?;
        let own_instance = self.identity().map(|identity| identity.instance());
        // After that stop, which drops what an earlier run left untaken.
        if let Some(events) = start.first_sc_events.take() {
            start.client.keep_first_sc_events(events);
        }
        if !start.client.seat(core, own_instance, &start.settings).await {
            return Err(lifecycle_error(
                Lifecycle::AlreadyStarted,
                "the node's client is already started",
            ));
        }
        self.client = Some(Arc::clone(&start.client));
        Ok(())
    }
}

#[cfg(test)]
impl Running {
    /// The objects' claim of a node's start not finished yet.
    pub(super) fn take_start_for_test(&mut self) -> Option<crate::server::TakenStart> {
        self.start.take().and_then(|start| start.server)
    }
}

impl Deref for Running {
    type Target = Session;

    fn deref(&self) -> &Session {
        self.session.as_ref().expect(TAKEN)
    }
}

impl DerefMut for Running {
    fn deref_mut(&mut self) -> &mut Session {
        self.session.as_mut().expect(TAKEN)
    }
}

/// Why a run's session is always there: only a refused start takes
/// it, and the lifecycle drops that run without another call.
const TAKEN: &str = "a run's session is taken only by its refused start";

impl Running {
    /// Stop the node a start can't finish, for `error`, and give `server`
    /// its objects back: what the start raises.
    pub(super) async fn undo_start(
        &mut self,
        server: Option<crate::server::TakenStart>,
        error: PyErr,
    ) -> PyErr {
        let stopped = (**self).stop().await.err();
        let kept = match server {
            Some(server) => give_back(server, None, self.session.take()).await,
            None => Kept::Back,
        };
        refused_start(error, stopped, kept)
    }
}

/// Whether a refused start gave `node.server` its objects back.
enum Kept {
    /// It did, or the node has no server.
    Back,
    /// It couldn't: something else still holds the run's database, and the
    /// objects go with it.
    Lost,
}

/// Hand `server` its objects back from the database a refused start
/// returned, or from the one the stopped `session` still has.
async fn give_back(
    mut server: crate::server::TakenStart,
    database: Option<bacnet_objects::database::ObjectDatabase>,
    session: Option<Session>,
) -> Kept {
    let database = match (database, session) {
        (Some(database), _) => Some(database),
        (None, Some(session)) => Box::pin(session.into_database()).await.ok(),
        (None, None) => None,
    };
    match database {
        Some(database) => {
            server.take_back(database);
            Kept::Back
        }
        None => Kept::Lost,
    }
}

/// What a refused start raises: `error`, why it was refused, when the
/// clean-up after it did all it should. Otherwise a RuntimeError that says
/// what it didn't do, with `error` in its text and as its `__cause__`: the
/// node's stop failed (`stopped`), or the objects are gone and the program
/// must add them again.
fn refused_start(error: PyErr, stopped: Option<bacnet_types::error::Error>, kept: Kept) -> PyErr {
    let mut also = Vec::new();
    if let Some(stopped) = stopped {
        also.push(format!("stopping the node failed ({stopped})"));
    }
    if let Kept::Lost = kept {
        also.push(
            "the objects added to node.server were not given back, because something still \
             holds the stopped node's database: add them again before the next start"
                .to_string(),
        );
    }
    if also.is_empty() {
        return error;
    }
    // Attached, as reading `error`'s text takes the interpreter.
    crate::py_async::attach(|py| {
        let raised = PyRuntimeError::new_err(format!(
            "the node's start was refused: {error}; and {}",
            also.join("; and ")
        ));
        raised.set_cause(py, Some(error));
        Ok(raised)
    })
    .unwrap_or_else(|exiting| exiting)
}

/// Session cleanup is awaited by the private lifecycle worker, never its waiter.
impl super::lifecycle::Session for Running {
    type Error = PyErr;

    async fn start(&mut self) -> PyResult<()> {
        if let Err(error) = (**self).start().await {
            let (error, database) = error.into_parts();
            // Start errors before role setup leave no spawned transport workers;
            // role-setup errors already clean up. Settle Running before dropping.
            let stopped = if self.is_running() {
                (**self).stop().await.err()
            } else {
                None
            };
            // The node's server takes back the registrations, from the
            // database the start handed back or the one the node kept, so
            // its `add_*` calls need not be made again.
            let kept = match self.start.take().and_then(|start| start.server) {
                Some(server) => give_back(server, database, self.session.take()).await,
                None => Kept::Back,
            };
            return Err(refused_start(to_py_err(error), stopped, kept));
        }
        // The start is done once its client is filled, and then its
        // server publishes: nothing fails after that. A client that can't
        // be filled stops the run, and the server takes its objects back.
        if let Some(mut start) = self.start.take() {
            if let Err(error) = self.seat_node_client(&mut start).await {
                return Err(self.undo_start(start.server, error).await);
            }
            if let Some(server) = start.server {
                self.server_started = Some(server.started_flag());
                server.publish();
            }
        }
        Ok(())
    }

    /// Stop the session, then close the client on its link.
    ///
    /// The session stops with its full client alive (#2617): its one stop
    /// closes the roles, ends the client's tasks, fails its open requests
    /// and stops the link. Closing the Python client then ends its
    /// iterators and handles and drops the Rust client. A client whose own
    /// stop fails keeps its state; the error says the link is released.
    async fn stop(&mut self) -> PyResult<()> {
        let stopped = (**self).stop().await.map(drop).map_err(to_py_err);
        let closed = match self.client.take() {
            Some(client) => crate::client::close(client).await.map_err(|error| {
                PyRuntimeError::new_err(format!(
                    "the link is stopped and released, but its client failed to stop \
                     ({error}): the node's next start stops it first"
                ))
            }),
            None => Ok(()),
        };
        if let Some(started) = self.server_started.take() {
            started.store(false, Ordering::Release);
        }
        stopped.and(closed)
    }
}

/// The two seats, as a node's `status()` shows them: the APDUs handed
/// to the full client and to the full server, and those dropped at once
/// because a seat's queue was full, never waited for (and the same for the
/// client's network controls), and the confirmed COV notifications the
/// server acknowledged while no client was attached (#3029). The counts
/// cover the session's whole run.
#[derive(Clone, Copy)]
pub(crate) struct SeatCounts {
    apdus: u64,
    full_drops: u64,
    control_full_drops: u64,
    server_apdus: u64,
    server_full_drops: u64,
    server_unclaimed_cov_notifications: u64,
}

impl SeatCounts {
    /// Put the counts in a `status()` dict.
    pub(crate) fn add_to(self, dict: &Bound<'_, pyo3::types::PyDict>) -> PyResult<()> {
        dict.set_item("client_seat_apdus", self.apdus)?;
        dict.set_item("client_seat_full_drops", self.full_drops)?;
        dict.set_item("client_seat_control_full_drops", self.control_full_drops)?;
        dict.set_item("server_seat_apdus", self.server_apdus)?;
        dict.set_item("server_seat_full_drops", self.server_full_drops)?;
        dict.set_item(
            "server_seat_unclaimed_cov_notifications",
            self.server_unclaimed_cov_notifications,
        )?;
        Ok(())
    }
}

impl Running {
    /// The seats' counts now.
    pub(crate) fn seat_counts(&self) -> SeatCounts {
        let counters = self.client_seat_counters();
        let server = self.server_seat_counters();
        SeatCounts {
            apdus: counters.apdus,
            full_drops: counters.full_drops,
            control_full_drops: counters.control_full_drops,
            server_apdus: server.apdus,
            server_full_drops: server.full_drops,
            server_unclaimed_cov_notifications: server.unclaimed_cov_notifications,
        }
    }
}
