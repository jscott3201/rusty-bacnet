//! What a hub keeps for the Network Port of the device that runs it
//! (#2852): a record of each connection it accepted and of the connection
//! requests it refused, as SC_Hub_Function_Connection_Status and
//! SC_Failed_Connection_Requests serve them (Addendum 135-2020cc, Clauses
//! 12.56.Y17 and Y23), and whether it is running (Y14).
//!
//! A device lends its hub to its port with
//! [`ScHub::port_status`](super::ScHub::port_status). A hub that is lent
//! to no port keeps the same records, which nobody reads: their cost is
//! one short critical section for each connection made, ended or refused,
//! and nothing for a frame relayed.
//!
//! **Bounded memory.** The list never holds more than the hub's
//! `max_clients` and [`ENDED_RECORDS_KEPT`] records, a bound the hub's
//! configuration sets and no peer can move. Within it: a connection that
//! is up always has a record, which is never given up for another, and
//! records of connections that ended are kept only while the list is
//! shorter than its target, `max_clients` and [`ENDED_RECORDS_KEPT`] or
//! what a port serves ([`MAX_HUB_FUNCTION_CONNECTIONS_SERVED`]),
//! whichever is less. So the room for ended records shrinks to nothing
//! as live ones fill the target, and a hub configured for more clients
//! than a port serves keeps, while that many are connected, a record for
//! each and none that ended. The port then serves the first 1,024 of the
//! live ones in the list's order, the longest-connected (the rule of the
//! direct connection records). The list is in the order of each record's
//! last event. A new connection takes the place of the record of the same
//! device UUID, and the records that ended longest ago go first. The
//! refused requests are a fixed ring ([`FailedRequests`]). A record holds
//! addresses and identifiers the hub parsed itself and words chosen
//! here; none of a peer's text.
//!
//! **Identifiers are claims.** The VMAC and device UUID are what the
//! node's Connect-Request said. With certificate bindings the hub holds
//! them to the node's certificate; without, any node the hub's CA vouches
//! for can claim any pair that is free.
//!
//! **Locks.** Two leaf mutexes, the clock's and then the records'
//! (`record_dates`). A connection is recorded and ended under the hub's
//! client registry lock, so the registry and the list agree; neither leaf
//! is held across an await, and a read of a row takes only the records',
//! for one copy of the list: the row's strings are built after it is let
//! go, so a reader never holds up a registration for an allocation each.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use bacnet_types::constructed::{
    BACnetHostNPort, BACnetSCFailedConnectionRequest, BACnetSCHubFunctionConnection,
};
use bacnet_types::enums::{ErrorClass, ErrorCode, ScConnectionState as RowState};
use bacnet_types::sc_port::{
    MAX_HUB_FUNCTION_CONNECTIONS_SERVED, ScHubFunctionStatus, ScPortClock,
};
use bacnet_types::sync::MutexExt;

use super::{DeviceUuid, Vmac};
use crate::sc::failed_requests::{FailedRequest, FailedRequests, RequestFailure};
use crate::sc::port_records::ENDED_RECORDS_KEPT;
use crate::sc::record_dates::{Dater, Stamp};

/// Why a registered connection ended, when not in order: an error and a
/// few fixed words.
pub(super) type Fault = ((ErrorClass, ErrorCode), &'static str);

/// The node answered no heartbeat probe in time.
pub(super) const HEARTBEAT_TIMEOUT: Fault = (
    (ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT),
    "no Heartbeat-ACK in time",
);

/// The hub's Heartbeat-Request could not be written to the node, or not
/// in the time a send has.
pub(super) const HEARTBEAT_SEND_FAILED: Fault = (
    (ErrorClass::COMMUNICATION, ErrorCode::OTHER),
    "Heartbeat-Request could not be sent",
);

/// The hub ran out of heartbeat generations for this registration, a
/// limit of ours and no fault of the node's: it must connect again.
pub(super) const HEARTBEAT_EXHAUSTED: Fault = (
    (ErrorClass::DEVICE, ErrorCode::INTERNAL_ERROR),
    "heartbeat counter exhausted",
);

/// The connection ended on the node's fault: a receive error, a frame that
/// is not binary, or a second Connect-Request.
pub(super) const PEER_FAULT: Fault = (
    (ErrorClass::COMMUNICATION, ErrorCode::OTHER),
    "ended on a receive error or a protocol fault",
);

/// One accepted connection's record.
#[derive(Clone, Copy, Debug)]
struct Connection {
    /// Which registration this is: what its end is recorded by.
    id: u64,
    state: RowState,
    connected: Stamp,
    disconnected: Stamp,
    address: SocketAddr,
    vmac: Vmac,
    uuid: DeviceUuid,
    fault: Option<Fault>,
}

#[derive(Debug)]
struct Records {
    connections: VecDeque<Connection>,
    failed: FailedRequests,
}

/// A hub's records for a Network Port; see the module docs.
pub(super) struct HubPortRecorder {
    clock: Dater,
    /// Taken after the clock's, or alone.
    records: StdMutex<Records>,
    next_id: AtomicU64,
    /// Registrations with an id below this were ended together
    /// ([`end_all`](Self::end_all)); their tokens have nothing left to do.
    all_ended_before: AtomicU64,
    /// The most clients the hub holds at once, as configured.
    max_clients: AtomicUsize,
    /// Whether the hub's accept loop runs.
    running: AtomicBool,
}

impl Default for HubPortRecorder {
    fn default() -> Self {
        Self {
            clock: Dater::new(),
            records: StdMutex::new(Records {
                connections: VecDeque::new(),
                failed: FailedRequests::new(),
            }),
            next_id: AtomicU64::new(0),
            all_ended_before: AtomicU64::new(0),
            max_clients: AtomicUsize::new(super::DEFAULT_MAX_CLIENTS),
            running: AtomicBool::new(false),
        }
    }
}

/// Give up the records that ended longest ago until `list` is no longer
/// than `target`, or holds only connections that are up. One pass.
fn trim(list: &mut VecDeque<Connection>, target: usize) {
    let mut excess = list.len().saturating_sub(target);
    if excess != 0 {
        list.retain(|held| {
            let goes = excess != 0 && held.state != RowState::CONNECTED;
            excess -= usize::from(goes);
            !goes
        });
    }
}

/// Marks the hub as running until its accept loop ends, however it ends.
pub(super) struct Running(Arc<HubPortRecorder>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.running.store(false, Ordering::Release);
    }
}

impl HubPortRecorder {
    /// The hub holds at most `max_clients` clients at once: the list has
    /// room for each.
    pub(super) fn holds_up_to(&self, max_clients: usize) {
        self.max_clients.store(max_clients, Ordering::Relaxed);
    }

    /// The hub starts: it is running until the guard, which its accept
    /// loop's task owns, drops.
    pub(super) fn running(self: &Arc<Self>) -> Running {
        self.running.store(true, Ordering::Release);
        Running(Arc::clone(self))
    }

    /// The length the list is trimmed to by giving up ended records; live
    /// records alone may take it past this, up to `max_clients`.
    fn capacity(&self) -> usize {
        (self.max_clients.load(Ordering::Relaxed))
            .saturating_add(ENDED_RECORDS_KEPT)
            .min(MAX_HUB_FUNCTION_CONNECTIONS_SERVED)
    }

    /// The hub registered a client: its record, CONNECTED until the token
    /// returned is dropped, which is when the registry lets the client go.
    pub(super) fn connected(
        self: &Arc<Self>,
        address: SocketAddr,
        vmac: Vmac,
        uuid: DeviceUuid,
    ) -> ConnectionRecord {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let capacity = self.capacity();
        self.clock.record(|now| {
            let list = &mut self.records.locked().connections;
            // The device's earlier record, whatever VMAC it then used.
            list.retain(|held| held.uuid != uuid);
            trim(list, capacity.saturating_sub(1));
            list.push_back(Connection {
                id,
                state: RowState::CONNECTED,
                connected: now,
                disconnected: Stamp::Never,
                address,
                vmac,
                uuid,
                fault: None,
            });
        });
        ConnectionRecord {
            id,
            recorder: Arc::clone(self),
            fault: None,
        }
    }

    /// The registration `id` ended: in order with no `fault`. Its record
    /// goes to the back of the list, the place of the latest event; one a
    /// later connection of the same device replaced is left alone.
    fn ended(&self, id: u64, fault: Option<Fault>) {
        if id < self.all_ended_before.load(Ordering::Acquire) {
            return;
        }
        let capacity = self.capacity();
        self.clock.record(|now| {
            let list = &mut self.records.locked().connections;
            let live = list.iter().position(|held| held.id == id);
            if let Some(mut record) = live.and_then(|at| list.remove(at)) {
                record.state = match fault {
                    Some(_) => RowState::DISCONNECTED_WITH_ERRORS,
                    None => RowState::NOT_CONNECTED,
                };
                record.disconnected = now;
                record.fault = fault;
                list.push_back(record);
                // With more live records than the target, none that
                // ended is kept: this one included.
                trim(list, capacity);
            }
        });
    }

    /// The hub lets every client go at once, as its stop does: each record
    /// that is up ends in order, in one pass and in place. The clients'
    /// tokens, dropped afterwards, then find nothing to do, so a stop
    /// costs one walk of the list and not one for each client.
    pub(super) fn end_all(&self) {
        let capacity = self.capacity();
        self.clock.record(|now| {
            let list = &mut self.records.locked().connections;
            // Every registration so far has an id below the next one's.
            let next = self.next_id.load(Ordering::Acquire);
            self.all_ended_before.fetch_max(next, Ordering::AcqRel);
            for record in list.iter_mut() {
                if record.state == RowState::CONNECTED {
                    record.state = RowState::NOT_CONNECTED;
                    record.disconnected = now;
                }
            }
            trim(list, capacity);
        });
    }

    /// The hub refused a connection request from `peer`, or lost it before
    /// its Connect exchange completed. `claimed` is the VMAC and device
    /// UUID of its Connect-Request, when one came.
    pub(super) fn request_failed(
        &self,
        peer: SocketAddr,
        claimed: Option<(Vmac, DeviceUuid)>,
        failure: RequestFailure,
    ) {
        let request = FailedRequest {
            peer,
            claimed,
            failure,
        };
        self.clock
            .record(|now| self.records.locked().failed.put(now, request));
    }
}

impl ScHubFunctionStatus for HubPortRecorder {
    fn enabled(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    fn connections(&self) -> Vec<BACnetSCHubFunctionConnection> {
        // One copy under the mutex; the strings are built with it let go.
        let records: Vec<Connection> = {
            let records = self.records.locked();
            records.connections.iter().copied().collect()
        };
        (records.iter())
            .map(|record| BACnetSCHubFunctionConnection {
                connection_state: record.state,
                connect_timestamp: record.connected.shown(),
                disconnect_timestamp: record.disconnected.shown(),
                peer_address: BACnetHostNPort::from_socket_addr(record.address),
                peer_vmac: record.vmac,
                peer_uuid: record.uuid,
                error: record.fault.map(|(error, _)| error),
                error_details: record.fault.map(|(_, details)| details.to_owned()),
            })
            .collect()
    }

    fn failed_requests(&self) -> Vec<BACnetSCFailedConnectionRequest> {
        self.records.locked().failed.shown()
    }

    fn lend_clock(&self, clock: ScPortClock) {
        self.clock.lend(clock, |visit| {
            let mut records = self.records.locked();
            let Records {
                connections,
                failed,
            } = &mut *records;
            connections
                .iter_mut()
                .flat_map(|record| [&mut record.connected, &mut record.disconnected])
                .chain(failed.stamps())
                .for_each(visit);
        });
    }
}

/// A registered client's place in the hub's records: dropped with the
/// client, on every path that takes it out of the registry, which ends the
/// record. In order, unless [`fail`](Self::fail) said otherwise first.
pub(super) struct ConnectionRecord {
    id: u64,
    recorder: Arc<HubPortRecorder>,
    fault: Option<Fault>,
}

impl ConnectionRecord {
    /// The connection is about to end with `fault`.
    pub(super) fn fail(&mut self, fault: Fault) {
        self.fault = Some(fault);
    }
}

impl Drop for ConnectionRecord {
    fn drop(&mut self) {
        self.recorder.ended(self.id, self.fault);
    }
}

impl super::ScHub {
    /// The hub function's view for the Network Port of the device that
    /// runs this hub on its BACnet/SC port: whether the hub is running,
    /// the connections it accepted and the connection requests it refused
    /// (Addendum 135-2020cc, Clauses 12.56.Y14, Y17 and Y23).
    ///
    /// Lend it to the port's declaration
    /// (`bacnet_objects::network_port::ScPortProfile::with_hub_function`);
    /// the port then serves the hub function rows. Every reader of that
    /// port learns the address, VMAC and device UUID of each node this hub
    /// accepted (as the node claimed them) and of the peers it refused, so
    /// a site that must not show them does not lend the hub. The view
    /// stays readable after [`stop`](Self::stop), and keeps no connection
    /// and no task alive. A stopped hub serves only ended records: the
    /// stop ends each connection's record (NOT_CONNECTED, dated then) and
    /// the enable row reads false. A hub started in its place keeps its
    /// own records in a view of its own, which a port lent this one
    /// doesn't see.
    ///
    /// The records are bounded by the hub's configuration: at most its
    /// `max_clients` and 16 more, with a record for each client connected
    /// and, while the list is shorter than 1,024 (or `max_clients` and
    /// 16, if that is less), the latest that ended; and the latest refused
    /// request of each of 16 sources. A port serves 1,024 connection
    /// records at most: of more clients connected than that, the
    /// longest-connected.
    pub fn port_status(&self) -> Arc<dyn ScHubFunctionStatus> {
        Arc::clone(&self.clients.port) as Arc<dyn ScHubFunctionStatus>
    }
}

#[cfg(test)]
#[path = "port_records_tests.rs"]
mod tests;
