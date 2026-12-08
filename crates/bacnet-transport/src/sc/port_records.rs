//! The connection records a BACnet/SC link keeps for its Network Port
//! (#2852): one for each of its two hubs and one for each direct connection
//! it initiated or accepted, as SC_Primary_Hub_Connection_Status,
//! SC_Failover_Hub_Connection_Status and
//! SC_Direct_Connect_Connection_Status serve them (Addendum 135-2020cc,
//! Clauses 12.56.Y12, Y13 and Y22).
//!
//! The recorder is fed where the link's observer and its direct membership
//! registry already act: a connect, a failed attempt, a disconnect, a
//! failover, a primary restore. Nothing here runs for a frame sent or
//! received. It is not a subscriber to the event stream, which loses
//! events to a slow reader; a status row must not.
//!
//! **Bounded memory.** Two hub records, and direct records up to what the
//! operator configured: one for each connection the dial pool and the
//! direct listener may hold at once, and [`ENDED_RECORDS_KEPT`] more for
//! those that ended or never connected, and never more than a port serves
//! ([`MAX_DIRECT_CONNECTIONS_SERVED`]). The list is in the order of each
//! record's last event, and a full one gives up the record that ended
//! longest ago for a new one. A live connection's record is never given
//! up, and no failure a peer can cause displaces one: while at least as
//! many connections are up as the list holds, a failure is not recorded.
//! A record holds
//! codes, addresses and identifiers this node parsed itself, and a detail
//! string built here from the cause, of at most [`MAX_ERROR_DETAILS`]
//! characters. The one string a peer supplies is the URI of a connection
//! this node dialled, which came from that peer's Address-Resolution-ACK:
//! one that doesn't fit a row ([`uri_fits_row`]) is kept as an empty string
//! and counted.
//!
//! **Dates.** The link has no wall clock. A device lends one
//! ([`ScPortRecorder::lend_clock`]) and each event is dated once, when it
//! happens. An event the link has no date for, from before any clock or
//! under one that had none to give, keeps its monotonic instant and is
//! dated from its age by the next clock lent that has a date. Until then,
//! its date and time read unspecified.
//!
//! **Locks.** Two leaf mutexes, the clock's and then the records'. An event
//! reads the clock under the first alone, so a slow clock never holds the
//! records, and a read of a row, which runs under the object database's
//! guard, takes only the second, for a copy.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use bacnet_types::constructed::{
    BACnetHostNPort, BACnetSCDirectConnection, BACnetSCHubConnection, UNSPECIFIED_DATE_TIME,
};
use bacnet_types::enums::{ErrorClass, ErrorCode, ScConnectionState as RowState};
use bacnet_types::primitives::{Date, Time};
use bacnet_types::sc_port::{
    MAX_DIRECT_CONNECTIONS_SERVED, MAX_ERROR_DETAILS, ScPortClock, uri_fits_row,
};
use bacnet_types::sync::MutexExt;
use tokio::time::Instant;

use super::{ScActiveHub, ScDisconnectCause};
use crate::sc_frame::Vmac;
use crate::warn_throttle::WarnThrottle;

/// The records kept for direct connections that ended or never connected,
/// beyond one for each connection the link may hold at once.
pub(crate) const ENDED_RECORDS_KEPT: usize = 16;

/// When something happened, as far as the recorder can say yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stamp {
    /// It hasn't.
    Never,
    /// With no clock lent, or under one that had no date to give: dated
    /// from its age by the next clock lent that has one.
    Undated(Instant),
    /// Dated by the clock.
    Dated((Date, Time)),
}

impl Stamp {
    fn shown(self) -> (Date, Time) {
        match self {
            Self::Dated(when) => when,
            Self::Never | Self::Undated(_) => UNSPECIFIED_DATE_TIME,
        }
    }
}

/// The error a record carries, and the few words on it.
type Fault = ((ErrorClass, ErrorCode), String);

/// One hub's record.
#[derive(Clone, Debug)]
struct HubRecord {
    state: RowState,
    connected: Stamp,
    disconnected: Stamp,
    fault: Option<Fault>,
}

impl HubRecord {
    const NEVER: Self = Self {
        state: RowState::NOT_CONNECTED,
        connected: Stamp::Never,
        disconnected: Stamp::Never,
        fault: None,
    };
}

/// One direct connection's record.
#[derive(Clone, Debug)]
struct DirectRecord {
    /// Whether this node dialled it.
    initiated: bool,
    /// The peer this node dialled or accepted: what a later record for the
    /// same peer and role replaces. Shown only once the Connect exchange
    /// confirmed it.
    peer: Vmac,
    /// The membership generation of the established connection; `None` for
    /// a dial that failed.
    generation: Option<u64>,
    uri: String,
    state: RowState,
    connected: Stamp,
    disconnected: Stamp,
    address: Option<SocketAddr>,
    uuid: Option<[u8; 16]>,
    fault: Option<Fault>,
}

#[derive(Debug)]
struct Records {
    primary: HubRecord,
    failover: HubRecord,
    direct: VecDeque<DirectRecord>,
}

impl Records {
    const fn new() -> Self {
        Self {
            primary: HubRecord::NEVER,
            failover: HubRecord::NEVER,
            direct: VecDeque::new(),
        }
    }

    fn hub(&mut self, hub: ScActiveHub) -> &mut HubRecord {
        match hub {
            ScActiveHub::Primary => &mut self.primary,
            ScActiveHub::Failover => &mut self.failover,
        }
    }

    /// Put `record` at the back, in the place of the one for the same peer
    /// and role if there is one, within `capacity`; whether it was kept.
    ///
    /// The list is in the order of each record's last event (a record that
    /// ends goes to the back too), so its first ended record is the one
    /// that ended longest ago.
    ///
    /// The held record stays when it is of a later connection (generations
    /// only grow, and two commits may record out of order), or when it is
    /// up and `record` is a failed dial, which says nothing about it. A
    /// full list gives up the records that ended longest ago. While at
    /// least as many are up as the capacity, a failure is not kept, and
    /// gives nothing up: nothing a peer does displaces a connection that
    /// is up. A connection that is up always is kept: the capacity counts
    /// one for each the link may hold, so it finds an ended record to
    /// replace, and where the link may hold more than the capacity (a
    /// listener's cap past what a port serves) the list grows by that
    /// connection rather than hide it. It comes back within the capacity
    /// not as those end but at the next record for a new peer, which
    /// gives up ended records until it fits.
    fn put(&mut self, record: DirectRecord, capacity: usize) -> bool {
        let up = |held: &DirectRecord| held.state == RowState::CONNECTED;
        let same =
            |held: &DirectRecord| held.initiated == record.initiated && held.peer == record.peer;
        if let Some(at) = self.direct.iter().position(same) {
            let held = &self.direct[at];
            let later = held.generation > record.generation && record.generation.is_some();
            let failure_over_live = record.generation.is_none() && up(held);
            if later || failure_over_live {
                return false;
            }
            self.direct.remove(at);
            self.direct.push_back(record);
            return true;
        }
        if !up(&record) {
            let live = self.direct.iter().filter(|held| up(held)).count();
            if live >= capacity {
                return false;
            }
        }
        while self.direct.len() >= capacity {
            let Some(ended) = self.direct.iter().position(|held| !up(held)) else {
                break;
            };
            self.direct.remove(ended);
        }
        self.direct.push_back(record);
        true
    }

    fn stamps(&mut self) -> impl Iterator<Item = &mut Stamp> {
        let hubs = [&mut self.primary, &mut self.failover]
            .into_iter()
            .flat_map(|hub| [&mut hub.connected, &mut hub.disconnected]);
        let direct = self
            .direct
            .iter_mut()
            .flat_map(|record| [&mut record.connected, &mut record.disconnected]);
        hubs.chain(direct)
    }
}

/// A direct connection that completed its Connect exchange.
pub(crate) struct DirectUp {
    /// Its membership generation, which its end is recorded by.
    pub(crate) generation: u64,
    /// The URI this node dialled; `None` for a connection it accepted.
    pub(crate) uri: Option<String>,
    /// The peer's VMAC, as the Connect exchange gave it.
    pub(crate) vmac: Vmac,
    /// The peer's device UUID, as the Connect exchange gave it.
    pub(crate) uuid: [u8; 16],
    /// The peer's address, when the socket reports one.
    pub(crate) address: Option<SocketAddr>,
}

/// A link's connection records; see the module docs.
pub(crate) struct ScPortRecorder {
    /// The device's clock, once lent. Held while an event is recorded, so
    /// an event is dated by the clock or kept for it, never neither.
    clock: StdMutex<Option<ScPortClock>>,
    /// Taken after `clock`, or alone.
    records: StdMutex<Records>,
    /// Dialled URIs kept empty because they don't fit a row.
    blanked_uris: AtomicU64,
    blanked: WarnThrottle,
    /// The most direct connections the link's listener holds at once, as
    /// configured; zero with no listener.
    accepted_cap: AtomicUsize,
}

impl ScPortRecorder {
    pub(crate) fn new() -> Self {
        Self {
            clock: StdMutex::new(None),
            records: StdMutex::new(Records::new()),
            blanked_uris: AtomicU64::new(0),
            blanked: WarnThrottle::default(),
            accepted_cap: AtomicUsize::new(0),
        }
    }

    /// The link's direct listener holds at most `cap` connections at once:
    /// the list has room for each of them.
    #[cfg(any(test, feature = "sc-tls"))]
    pub(crate) fn accepts_up_to(&self, cap: usize) {
        self.accepted_cap.store(cap, Ordering::Relaxed);
    }

    /// The most direct records kept: what the operator configured (the dial
    /// pool's cap and the listener's) and a fixed few that ended, and no
    /// more than a port serves, so a record kept is a record a reader can
    /// be shown.
    pub(crate) fn capacity(&self) -> usize {
        super::direct_discovery::DIRECT_POOL_MAX_ENTRIES
            .saturating_add(self.accepted_cap.load(Ordering::Relaxed))
            .saturating_add(ENDED_RECORDS_KEPT)
            .min(MAX_DIRECT_CONNECTIONS_SERVED)
    }

    /// Record one event: `change` gets the records and the event's stamp,
    /// read from the clock before the records are locked. With no clock,
    /// or one that has no date now, the event keeps its instant for a
    /// later clock to date.
    fn record(&self, change: impl FnOnce(&mut Records, Stamp)) {
        let clock = self.clock.locked();
        let now = match clock.as_ref().and_then(|clock| clock(Duration::ZERO)) {
            Some(when) => Stamp::Dated(when),
            None => Stamp::Undated(Instant::now()),
        };
        change(&mut self.records.locked(), now);
    }

    /// Take `clock` as the device's, and date with it every event still
    /// waiting for a date, each from its age. An event the clock has no
    /// date for goes on waiting, for a clock lent later.
    pub(crate) fn lend_clock(&self, clock: ScPortClock) {
        let mut held = self.clock.locked();
        let undated: Vec<Instant> = (self.records.locked().stamps())
            .filter_map(|stamp| match stamp {
                Stamp::Undated(at) => Some(*at),
                _ => None,
            })
            .collect();
        let now = Instant::now();
        let dated: Vec<(Instant, Option<(Date, Time)>)> = undated
            .into_iter()
            .map(|at| (at, clock(now.saturating_duration_since(at))))
            .collect();
        for stamp in self.records.locked().stamps() {
            if let Stamp::Undated(at) = *stamp
                && let Some((_, Some(when))) = dated.iter().find(|(dated, _)| *dated == at)
            {
                *stamp = Stamp::Dated(*when);
            }
        }
        *held = Some(clock);
    }

    /// The start failed before it connected: the records read as before
    /// it, never connected (#3027).
    pub(crate) fn reset(&self) {
        *self.records.locked() = Records::new();
    }

    /// A connection to `hub` is up.
    pub(crate) fn hub_connected(&self, hub: ScActiveHub) {
        self.record(|records, now| {
            let record = records.hub(hub);
            record.state = RowState::CONNECTED;
            record.connected = now;
            record.fault = None;
        });
    }

    /// The connection to `hub` ended: in order when `cause` is this node's
    /// close or the hub's Disconnect-Request, with an error otherwise.
    pub(crate) fn hub_disconnected(&self, hub: ScActiveHub, cause: &ScDisconnectCause) {
        let fault = fault(cause);
        self.record(|records, now| {
            let record = records.hub(hub);
            record.state = ended_state(&fault);
            record.disconnected = now;
            record.fault = fault;
        });
    }

    /// An attempt to connect to `hub` failed.
    pub(crate) fn hub_connect_failed(&self, hub: ScActiveHub, cause: &ScDisconnectCause) {
        let fault = fault(cause).unwrap_or_else(|| unexplained(cause));
        self.record(|records, now| {
            let record = records.hub(hub);
            record.state = RowState::FAILED_TO_CONNECT;
            record.connected = now;
            record.fault = Some(fault);
        });
    }

    /// A dial of `uri` for the peer `dest` failed, or reached a node this
    /// one gave up. A connection to that peer that is up keeps its record
    /// (a second dial that raced it and lost says nothing about it), and so
    /// does every other one that is up.
    pub(crate) fn direct_dial_failed(&self, dest: Vmac, uri: &str, cause: &ScDisconnectCause) {
        let fault = fault(cause).unwrap_or_else(|| unexplained(cause));
        self.keep(
            uri,
            DirectRecord {
                initiated: true,
                peer: dest,
                generation: None,
                uri: String::new(),
                state: RowState::FAILED_TO_CONNECT,
                connected: Stamp::Never,
                disconnected: Stamp::Never,
                address: None,
                uuid: None,
                fault: Some(fault),
            },
        );
    }

    /// A direct connection completed its Connect exchange.
    pub(crate) fn direct_established(&self, up: DirectUp) {
        self.keep(
            up.uri.as_deref().unwrap_or(""),
            DirectRecord {
                initiated: up.uri.is_some(),
                peer: up.vmac,
                generation: Some(up.generation),
                uri: String::new(),
                state: RowState::CONNECTED,
                connected: Stamp::Never,
                disconnected: Stamp::Never,
                address: up.address,
                uuid: Some(up.uuid),
                fault: None,
            },
        );
    }

    /// Keep `record`, dated now, with `uri` as a row shows it: itself when
    /// it fits a row, empty when it doesn't. An empty one is counted and
    /// logged only for a record that was kept; the log line gives its
    /// length, never the text, which is the peer's.
    fn keep(&self, uri: &str, mut record: DirectRecord) {
        let fits = uri_fits_row(uri);
        if fits {
            uri.clone_into(&mut record.uri);
        }
        let capacity = self.capacity();
        let mut kept = false;
        self.record(|records, now| {
            record.connected = now;
            kept = records.put(record, capacity);
        });
        if kept && !fits {
            self.blanked_uris.fetch_add(1, Ordering::Relaxed);
            crate::warn_throttled!(
                self.blanked,
                octets = uri.len(),
                "a direct connection's URI is too long for its Network Port row, or not \
                 printable ASCII; the row shows it empty"
            );
        }
    }

    /// The direct connection of `generation` ended: in order with no
    /// `cause`, with an error otherwise. Its first end is the one kept, and
    /// a record a later connection replaced is left alone. The record
    /// goes to the back of the list, the place of the latest event.
    pub(crate) fn direct_ended(&self, generation: u64, cause: Option<&ScDisconnectCause>) {
        let fault = cause.map(|cause| fault(cause).unwrap_or_else(|| unexplained(cause)));
        self.record(|records, now| {
            let live = records.direct.iter().position(|record| {
                record.generation == Some(generation) && record.state == RowState::CONNECTED
            });
            if let Some(mut record) = live.and_then(|at| records.direct.remove(at)) {
                record.state = ended_state(&fault);
                record.disconnected = now;
                record.fault = fault;
                records.direct.push_back(record);
            }
        });
    }

    /// How many records keep a dialled URI empty because it didn't fit a
    /// row, counted as each was kept.
    pub(crate) fn blanked_uris(&self) -> u64 {
        self.blanked_uris.load(Ordering::Relaxed)
    }

    /// One copy of `hub`'s record.
    pub(crate) fn hub_connection(&self, hub: ScActiveHub) -> BACnetSCHubConnection {
        let records = self.records.locked();
        let record = match hub {
            ScActiveHub::Primary => &records.primary,
            ScActiveHub::Failover => &records.failover,
        };
        BACnetSCHubConnection {
            connection_state: record.state,
            connect_timestamp: record.connected.shown(),
            disconnect_timestamp: record.disconnected.shown(),
            error: record.fault.as_ref().map(|(error, _)| *error),
            error_details: record.fault.as_ref().map(|(_, details)| details.clone()),
        }
    }

    /// One copy of the direct records, in the order of each one's last
    /// event, the earliest first.
    pub(crate) fn direct_connections(&self) -> Vec<BACnetSCDirectConnection> {
        let records = self.records.locked();
        (records.direct.iter())
            .map(|record| BACnetSCDirectConnection {
                uri: record.uri.clone(),
                connection_state: record.state,
                connect_timestamp: record.connected.shown(),
                disconnect_timestamp: record.disconnected.shown(),
                peer_address: record.address.map(BACnetHostNPort::from_socket_addr),
                // A failed dial names the peer it was for, which never
                // confirmed it: only an established connection's is shown.
                peer_vmac: record.uuid.map(|_| record.peer),
                peer_uuid: record.uuid,
                error: record.fault.as_ref().map(|(error, _)| *error),
                error_details: record.fault.as_ref().map(|(_, details)| details.clone()),
            })
            .collect()
    }
}

/// The state of a connection that ended with `fault`, or with none.
fn ended_state(fault: &Option<Fault>) -> RowState {
    match fault {
        Some(_) => RowState::DISCONNECTED_WITH_ERRORS,
        None => RowState::NOT_CONNECTED,
    }
}

/// The error and details of `cause`; `None` for an end in order: this
/// node's close, or the peer's Disconnect-Request.
///
/// The code is the one [`ScDisconnectCause::error_code`] gives (Annex
/// AB.7.5), under class COMMUNICATION. A cause it has no code for reads
/// TIMEOUT when a wait ran out and OTHER when not, since a record in an
/// error state carries an error (Clause 12.56.Y12).
fn fault(cause: &ScDisconnectCause) -> Option<Fault> {
    use ScDisconnectCause as Cause;
    if matches!(cause, Cause::LocalClose | Cause::PeerClose) {
        return None;
    }
    Some(unexplained(cause))
}

/// [`fault`] for a cause that must read as an error whatever it is: a
/// failed attempt has no end in order.
fn unexplained(cause: &ScDisconnectCause) -> Fault {
    use ScDisconnectCause as Cause;
    let code = cause.error_code().unwrap_or(match cause {
        Cause::HeartbeatTimeout
        | Cause::ConnectAcceptTimeout
        | Cause::DialTimeout { .. }
        | Cause::RejectionExpired => ErrorCode::TIMEOUT,
        _ => ErrorCode::OTHER,
    });
    ((ErrorClass::COMMUNICATION, code), details(cause))
}

/// A few words on `cause`, built here from its kind and numbers: at most
/// [`MAX_ERROR_DETAILS`] characters of printable ASCII, and none of a
/// peer's text.
fn details(cause: &ScDisconnectCause) -> String {
    use ScDisconnectCause as Cause;
    let text = match cause {
        Cause::LocalClose => "closed by this node".to_owned(),
        Cause::PeerClose => "Disconnect-Request from the peer".to_owned(),
        Cause::HeartbeatTimeout => "nothing received within the heartbeat timeout".to_owned(),
        Cause::WebSocket(kind) => format!("WebSocket: {kind:?}"),
        Cause::WebSocketClosed { close_status } => {
            format!("WebSocket closed with status {close_status}")
        }
        Cause::Tls(failure) => format!("TLS: {failure:?}"),
        Cause::Nak {
            result_for,
            error_class,
            error_code,
        } => format!(
            "NAK to {result_for:?}: class {}, code {}",
            error_class.to_raw(),
            error_code.to_raw()
        ),
        Cause::DialTimeout { stage: Some(stage) } => format!("dial timed out in {stage:?}"),
        Cause::DialTimeout { stage: None } => "dial timed out".to_owned(),
        Cause::ConnectAcceptTimeout => "no Connect-Accept within the connect wait".to_owned(),
        Cause::UpgradeRefused { http_status } => {
            format!("HTTP status {http_status} to the WebSocket upgrade")
        }
        Cause::MalformedResult => "malformed BVLC-Result".to_owned(),
        Cause::UnexpectedConnectReply => "unexpected reply to the Connect-Request".to_owned(),
        Cause::RejectionExpired => "a rejection could not be sent in time".to_owned(),
        // The text may hold what a peer sent.
        Cause::Other(_) => "another failure".to_owned(),
    };
    text.chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .take(MAX_ERROR_DETAILS)
        .collect()
}

#[cfg(test)]
#[path = "port_records_tests.rs"]
mod tests;
