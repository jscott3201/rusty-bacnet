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
//! **Bounded memory.** One record for each client the hub may hold at once
//! (its `max_clients`) and [`ENDED_RECORDS_KEPT`] more for those that
//! ended, and never more than a port serves
//! ([`MAX_HUB_FUNCTION_CONNECTIONS_SERVED`]). The list is in the order of
//! each record's last event. A new connection takes the place of the
//! record of the same device UUID, or of the record that ended longest
//! ago once the list is full; a connection that is up is never given up
//! for another. The refused requests are a fixed ring
//! ([`FailedRequests`]). A record holds addresses and identifiers the hub
//! parsed itself and words chosen here; none of a peer's text.
//!
//! **Identifiers are claims.** The VMAC and device UUID are what the
//! node's Connect-Request said. With certificate bindings the hub holds
//! them to the node's certificate; without, any node the hub's CA vouches
//! for can claim any pair that is free.
//!
//! **Locks.** Two leaf mutexes, the clock's and then the records'
//! (`record_dates`). A connection is recorded and ended under the hub's
//! client registry lock, so the registry and the list agree; neither leaf
//! is held across an await, and a read of a row takes only the records'.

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

/// The connection ended on the node's fault: a receive error, a frame that
/// is not binary, or a second Connect-Request.
pub(super) const PEER_FAULT: Fault = (
    (ErrorClass::COMMUNICATION, ErrorCode::OTHER),
    "ended on a receive error or a protocol fault",
);

/// One accepted connection's record.
#[derive(Debug)]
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
            max_clients: AtomicUsize::new(super::DEFAULT_MAX_CLIENTS),
            running: AtomicBool::new(false),
        }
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

    /// The most connection records kept.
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
            while list.len() >= capacity {
                let ended = list
                    .iter()
                    .position(|held| held.state != RowState::CONNECTED);
                let Some(ended) = ended else { break };
                list.remove(ended);
            }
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
            }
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
        let records = self.records.locked();
        (records.connections.iter())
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
    /// and no task alive.
    ///
    /// The records are bounded by the hub's configuration: one for each
    /// client it may hold and 16 that ended (1,024 at most), and the
    /// latest refused request of each of 16 sources.
    pub fn port_status(&self) -> Arc<dyn ScHubFunctionStatus> {
        Arc::clone(&self.clients.port) as Arc<dyn ScHubFunctionStatus>
    }
}

#[cfg(test)]
#[path = "port_records_tests.rs"]
mod tests;
