//! What a BACnet/SC link lends its Network Port object (#2852).
//!
//! An SC port's rows (Addendum 135-2020cc, Clause 12.56 and Table 12-71.8)
//! report the link: the hub URIs and timers it was started with, the
//! connector's state now, the VMAC its latest connection used, and a record
//! of each hub and direct connection. The transport layer owns all of that
//! and the object layer serves it, and neither crate depends on the other,
//! so the contract between them lives here, as the B/IP one does
//! ([`bip_port`](crate::bip_port)).
//!
//! The link lends a live view, [`ScPortStatus`], which the object reads on
//! each property read: under the database guard, so it answers at once,
//! does no I/O and holds its own lock only for a copy. The settings the
//! link started with don't change while it runs, so the object copies them
//! once, when the port is published ([`ScPortStatus::settings`]); the
//! connector state, the VMAC and the connection records are read live.
//!
//! **One row, one snapshot.** Each read of a row takes its own copy, so a
//! connection record never mixes two connections. Two rows read in one
//! request are two copies and may straddle a change: the connector state
//! can say connected while the primary hub's record, copied a moment
//! earlier, still says otherwise. The BBMD rows give the same guarantee.
//!
//! **What a peer can put in a record.** A hub, a direct peer or anyone who
//! can open a connection decides some of what the records hold: an error,
//! a VMAC, a device UUID (each as the peer claimed it, not verified), an
//! address, and for a connection the link dialled, the URI, which came from
//! the peer's Address-Resolution-ACK. An implementation keeps every string
//! bounded ([`MAX_URI_OCTETS`], [`MAX_ERROR_DETAILS`]) and every list
//! bounded by what its operator configured, never by what peers do, and
//! the object bounds them again when it serves them
//! ([`MAX_DIRECT_CONNECTIONS_SERVED`]). Any reader of the port learns those
//! addresses and identifiers.
//!
//! **A hub on the port.** A device that runs the hub function on its
//! BACnet/SC port lends the port a second view, [`ScHubFunctionStatus`],
//! which the hub implements: whether it is running, the connections it
//! accepted and the connection requests it refused. The same rules hold
//! for it. A port with no hub lent has no hub function rows: a hub the
//! device runs elsewhere is not this port's.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::time::Duration;

use crate::constructed::{
    BACnetSCDirectConnection, BACnetSCFailedConnectionRequest, BACnetSCHubConnection,
    BACnetSCHubFunctionConnection,
};
use crate::enums::{ErrorClass, ErrorCode, PropertyIdentifier, ScHubConnectorState};
use crate::primitives::{Date, Time};

/// The longest URI a BACnet/SC port's row shows, in octets.
pub const MAX_URI_OCTETS: usize = 256;

/// The longest error detail a connection record carries, in characters.
pub const MAX_ERROR_DETAILS: usize = 64;

/// The most direct connection records a port's
/// SC_Direct_Connect_Connection_Status serves, whatever its link hands it.
/// A link's own bound is its configuration: the connections it may hold
/// and a fixed few that have ended, and no more than this. Handed more,
/// the object serves connections that are up before any other record,
/// and of the others the latest. Handed more that are up than this, it
/// serves the first of them in the list's order, the longest-standing,
/// and none of the others: the newest connections are then not shown.
pub const MAX_DIRECT_CONNECTIONS_SERVED: usize = 1024;

/// The most records of accepted connections a port's
/// SC_Hub_Function_Connection_Status serves, whatever the hub lent to it
/// hands it. A hub's own bound is its client limit and a fixed few that
/// ended, and no more than this. Handed more, the object cuts the list as
/// it cuts the direct connections ([`MAX_DIRECT_CONNECTIONS_SERVED`]).
pub const MAX_HUB_FUNCTION_CONNECTIONS_SERVED: usize = 1024;

/// The most refused connection requests a port's
/// SC_Failed_Connection_Requests serves: those its hub function kept and
/// those its direct listener kept, each a fixed few, the hub's first.
/// Handed more, the object serves the last of each list, which keeps them
/// in the order they came.
pub const MAX_FAILED_REQUESTS_SERVED: usize = 64;

/// Whether a row can show `uri`: at most [`MAX_URI_OCTETS`] of printable
/// ASCII, with no user information (an `@`), which could carry a password
/// to every peer that reads the row. A URI that fails is shown as an empty
/// string.
pub fn uri_fits_row(uri: &str) -> bool {
    uri.len() <= MAX_URI_OCTETS && uri.bytes().all(|b| b.is_ascii_graphic() && b != b'@')
}

/// The most octets of PEM one certificate of a BACnet/SC port takes, in a
/// File object or in storage: room for one ML-DSA-87 certificate (about
/// 11 kB of PEM) several times over.
pub const MAX_CERTIFICATE_PEM_OCTETS: usize = 64 * 1024;

/// Whether `pem` is one PEM block labelled `label` and nothing else, in
/// the one form a certificate File takes: ASCII text of at most
/// [`MAX_CERTIFICATE_PEM_OCTETS`] whose first line is the block's `BEGIN`
/// line and whose last is its `END` line, with one or more base64 lines
/// between them and no blank line among them. Padding (`=`, at most two)
/// may only end the last of those lines. Blank lines before the block and
/// after it, and spaces around a line, are passed over.
///
/// It reads the framing alone, never what the block holds, which is the TLS
/// library's to decode. A second block, a private key beside a
/// certificate, stray text and the tail a longer file leaves behind a
/// shorter one written over it all fail, so none of them can reach a File
/// peers read or a trust store.
pub fn is_one_pem_block(pem: &[u8], label: &str) -> bool {
    if pem.len() > MAX_CERTIFICATE_PEM_OCTETS || !pem.is_ascii() {
        return false;
    }
    let Ok(text) = core::str::from_utf8(pem) else {
        return false;
    };
    let mut lines = text.trim_ascii().lines().map(str::trim_ascii);
    let marks = |line: &str, edge: &str| {
        line.strip_prefix("-----")
            .and_then(|rest| rest.strip_suffix("-----"))
            .and_then(|rest| rest.strip_prefix(edge))
            .and_then(|rest| rest.strip_prefix(' '))
            == Some(label)
    };
    let (Some(first), Some(last)) = (lines.next(), lines.next_back()) else {
        return false;
    };
    if !marks(first, "BEGIN") || !marks(last, "END") {
        return false;
    }
    let mut body = lines.peekable();
    if body.peek().is_none() {
        return false;
    }
    while let Some(line) = body.next() {
        let data = match body.peek() {
            Some(_) => line,
            // Only the last line may be padded.
            None => line.trim_end_matches('='),
        };
        let digits = (data.bytes()).all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'));
        if data.is_empty() || !digits || line.len() - data.len() > 2 {
            return false;
        }
    }
    true
}

/// Which of the two configured hubs a hub connection is to (Annex AB.5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScActiveHub {
    /// The primary hub.
    Primary,
    /// The failover hub, used while the primary cannot be reached.
    Failover,
}

/// The clock a device lends its BACnet/SC link to date its connection
/// records with: the device's local date and time as it was the given time
/// ago, or `None` with no wall clock.
///
/// The link calls it from its own tasks, which may run while a request
/// holds the object database, so the function must never take the database
/// guard or any lock a request holds.
pub type ScPortClock = Box<dyn Fn(Duration) -> Option<(Date, Time)> + Send + Sync>;

/// The settings a BACnet/SC link runs with, as its Network Port reports
/// them: the values behind the port's configuration rows (Addendum
/// 135-2020cc, Clause 12.56.Y2 to Y10, Y18 to Y20).
///
/// [`Default`] is what a port with no link lent reports: no hub URI, the
/// stack's default timers and limits, and no direct connections. A field
/// added later keeps that rule, so a value built from the default and then
/// changed field by field stays valid.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScPortSettings {
    /// The primary hub's URI; empty when the link was given a socket the
    /// application dialled, whose URI it never learned.
    pub primary_hub_uri: String,
    /// The failover hub's URI; empty when there is none.
    pub failover_hub_uri: String,
    /// The first wait before a reconnect attempt.
    pub minimum_reconnect: Duration,
    /// The longest wait between reconnect attempts.
    pub maximum_reconnect: Duration,
    /// Whether the link reconnects at all. A link that doesn't still
    /// reports the two reconnect waits it would use.
    pub reconnects: bool,
    /// How long a connect attempt may take before it counts as failed.
    pub connect_wait: Duration,
    /// How long the link waits for a Disconnect-ACK.
    pub disconnect_wait: Duration,
    /// The idle time after which the connecting side sends a
    /// Heartbeat-Request (Annex AB.6.3).
    pub heartbeat: Duration,
    /// The largest BVLC message the link accepts, in octets.
    pub max_bvlc_length: u32,
    /// The largest NPDU the link accepts, in octets.
    pub max_npdu_length: u32,
    /// Whether the link initiates direct connections to other nodes.
    pub direct_initiate: bool,
    /// The URIs the link accepts direct connections on, when it accepts
    /// them; `None` when it doesn't.
    pub direct_accept_uris: Option<Vec<String>>,
    /// The device UUID the link connects with (Annex AB.1.5.3); all zero
    /// when unknown.
    pub device_uuid: [u8; 16],
}

impl Default for ScPortSettings {
    fn default() -> Self {
        Self {
            primary_hub_uri: String::new(),
            failover_hub_uri: String::new(),
            minimum_reconnect: Duration::from_secs(10),
            maximum_reconnect: Duration::from_secs(600),
            reconnects: false,
            connect_wait: Duration::from_secs(10),
            disconnect_wait: Duration::from_secs(1),
            heartbeat: Duration::from_secs(30),
            max_bvlc_length: 5705,
            max_npdu_length: 1478,
            direct_initiate: false,
            direct_accept_uris: None,
            device_uuid: [0; 16],
        }
    }
}

impl ScPortSettings {
    /// Refuse a timer that is not a whole number of seconds, naming its
    /// row: the rows count whole seconds (Addendum 135-2020cc, Clauses
    /// 12.56.Y6 to Y10), so one that claims protocol revision 24 or later
    /// could not show it as it runs (design note §3.5).
    pub fn check_whole_seconds(&self) -> Result<(), ScPortRefusal> {
        let timers = [
            (
                self.minimum_reconnect,
                PropertyIdentifier::SC_MINIMUM_RECONNECT_TIME,
                "the first wait before a reconnect",
            ),
            (
                self.maximum_reconnect,
                PropertyIdentifier::SC_MAXIMUM_RECONNECT_TIME,
                "the longest wait before a reconnect",
            ),
            (
                self.connect_wait,
                PropertyIdentifier::SC_CONNECT_WAIT_TIMEOUT,
                "the connect timeout",
            ),
            (
                self.disconnect_wait,
                PropertyIdentifier::SC_DISCONNECT_WAIT_TIMEOUT,
                "the disconnect wait",
            ),
            (
                self.heartbeat,
                PropertyIdentifier::SC_HEARTBEAT_TIMEOUT,
                "the heartbeat interval",
            ),
        ];
        for (time, property, timer) in timers {
            if time.subsec_nanos() != 0 {
                let details = format!(
                    "{timer} is {time:?}, and its row counts whole seconds: set a whole number \
                     of seconds"
                );
                return Err(ScPortRefusal::unfit(details).with_property(property));
            }
        }
        Ok(())
    }
}

/// A BACnet/SC link's live state, lent to its Network Port object.
///
/// Called under the database guard on every read of a live row, so an
/// implementation answers at once: no I/O, no waiting on the link's
/// connection lock, its own lock held only for a copy.
pub trait ScPortStatus: Send + Sync {
    /// The hub connector's state now (Clause 12.56.Y11):
    /// NO_HUB_CONNECTION unless a hub connection is up, and then which hub
    /// it is to.
    fn hub_connector_state(&self) -> ScHubConnectorState;

    /// The VMAC the latest hub connection used; `None` before the first.
    /// A hub that refuses a VMAC as a duplicate makes the node draw another
    /// (Annex AB.6.2.2), so this can differ from the one configured.
    fn vmac(&self) -> Option<[u8; 6]>;

    /// The settings the link started with; `None` before it starts.
    fn settings(&self) -> Option<ScPortSettings>;

    /// The record of the connector's connection to `hub` (Clauses
    /// 12.56.Y12 and Y13), one consistent copy. The default is a link that
    /// keeps none: never connected.
    fn hub_connection(&self, hub: ScActiveHub) -> BACnetSCHubConnection {
        let _ = hub;
        BACnetSCHubConnection::NEVER
    }

    /// The records of the direct connections the link initiated and
    /// accepted (Clause 12.56.Y22), one consistent copy, bounded by the
    /// link's configuration, in the order of each record's latest event:
    /// the record whose latest event is the earliest comes first. The
    /// object relies on that order where it has to cut the list
    /// ([`MAX_DIRECT_CONNECTIONS_SERVED`]). The default is a link that
    /// keeps none.
    fn direct_connections(&self) -> Vec<BACnetSCDirectConnection> {
        Vec::new()
    }

    /// The connection requests the link's direct listener refused (Clause
    /// 12.56.Y23), one consistent copy of a fixed few, the earliest first:
    /// at most one for each source the latest of them came from. The
    /// default is a link that keeps none.
    fn failed_requests(&self) -> Vec<BACnetSCFailedConnectionRequest> {
        Vec::new()
    }

    /// Lend the link `clock`, the device's, to date its records with. A
    /// record made before any clock was lent is dated then, from its age;
    /// with no clock lent, every date and time reads unspecified. A clock
    /// lent later replaces this one for the records still to come. The
    /// default is a link that keeps no records and drops the clock.
    fn lend_clock(&self, clock: ScPortClock) {
        drop(clock);
    }

    /// Whether the link can put written settings into effect, so its port
    /// takes writes to them: `true` only for a link that implements
    /// [`prepare`](Self::prepare). The default, `false`, keeps the port's
    /// rows read-only.
    fn can_change(&self) -> bool {
        false
    }

    /// Check the written values waiting on the port, changing nothing:
    /// `Ok` when [`prepare`](Self::prepare) would take them. The port's
    /// VALIDATE_CHANGES command (Clause 12.56.14) asks it about a copy of
    /// what waits. Always called with no database guard held, so it may
    /// take the time a TLS library's verification takes. The default asks
    /// `prepare` and drops what it builds, so the two answer alike; a link
    /// that can check without building may answer here for less.
    fn check(&self, changes: &ScPortChanges) -> Result<(), ScPortRefusal> {
        self.prepare(changes).map(drop)
    }

    /// Get ready to put `changes` into effect, as an allowed
    /// ReinitializeDevice ACTIVATE_CHANGES or WARMSTART asks (Clause
    /// 12.56.13): check them as [`check`](Self::check) does and build all
    /// the link would run on, changing nothing the link runs on now. Called
    /// with no database guard held, ahead of the activation's guard, so the
    /// verification and any building happen here; what comes back is
    /// swapped in under the guard ([`ScPortSwap::swap`]), or dropped
    /// unused when the activation is refused. The default refuses.
    fn prepare(&self, changes: &ScPortChanges) -> Result<Box<dyn ScPortSwap>, ScPortRefusal> {
        let _ = changes;
        Err(ScPortRefusal::not_changeable())
    }

    /// The certificates the link runs on now, as its port's certificate
    /// Files hold them (Clauses 12.56.Y24 and Y25): the operational
    /// certificate and the issuers, each one PEM block, an empty issuer
    /// slot empty. The device fills the Files with them while no activated
    /// certificates run in their place (its storage holds none, or the port
    /// lends a hub), compares them with those at a start, and keeps them in
    /// storage once it can activate changes and holds no others. Public
    /// material only, never a key. Refused, saying why, when what the link
    /// runs on does not fit the Files (one operational certificate with no
    /// intermediates, and at most two issuers). The default is a link
    /// that does not say. Either way the start can keep nothing of what
    /// it runs, so the port takes no changes, and a server refuses to
    /// start with it at protocol revision 24 or later.
    fn certificates(&self) -> Result<ScPortCertificatePems, ScPortRefusal> {
        Err(ScPortRefusal::unfit(
            "the link names no certificates it runs",
        ))
    }

    /// A certificate signing request for the key the link runs on now,
    /// as one PEM block (`CERTIFICATE REQUEST`): what its port's signing
    /// request File serves from the start (Clause 12.56.Y26). It holds the
    /// public key, the device UUID and the names of the operational
    /// certificate, and never the key. Called with no database guard held,
    /// since it signs. Refused, naming the key's type, for a key no
    /// request can be signed with; the default is a link that makes none.
    fn signing_request(&self) -> Result<Vec<u8>, ScPortRefusal> {
        Err(ScPortRefusal::no_signing_request())
    }

    /// Get ready to run, from the start, the set the port is to run because
    /// an activation left some of it in the port's storage (`stored`: every
    /// field given, the three certificates and both direct-connect
    /// settings). Each part an activation left there wins over what the link
    /// was built with, and the other is what the link was built with (design
    /// note §6.6). The checks are an activation's
    /// ([`prepare`](Self::prepare)), but with the TLS library's start
    /// verdict: an operational certificate whose only fault is its date
    /// (it expired since, say) is run all the same, and the refusal that
    /// date alone would make comes back beside the swap, for the start to
    /// report; every other fault refuses, and so does a setting turned on
    /// for a function the link was not built with.
    ///
    /// Called once the link has started, with no database guard held,
    /// before the database is served; the swap is made at once, and its
    /// reconnect run then. By then the link has connected, so a link that
    /// implements this must already run the stored set from before its
    /// first connection (the hub dial and any direct accept), and refuse
    /// any set it did not: the BACnet/SC transport puts it in force
    /// through its port's TLS configuration before the first dial, and
    /// here only confirms it. The default refuses: a link that can't
    /// change can't run a stored set, and a start never falls back to
    /// other certificates.
    fn restore(&self, stored: &ScPortChanges) -> Result<ScPortRestore, ScPortRefusal> {
        let _ = stored;
        Err(ScPortRefusal::not_changeable())
    }
}

/// What a link prepared to run its port's stored set from the start
/// ([`ScPortStatus::restore`]).
#[non_exhaustive]
pub struct ScPortRestore {
    /// What the link built, swapped in at once.
    pub swap: Box<dyn ScPortSwap>,
    /// The refusal the operational certificate's date alone would make
    /// (CERTIFICATE_EXPIRED): the set is run all the same, and the start
    /// reports this. `None` when the date is in order.
    pub outside_validity: Option<ScPortRefusal>,
}

impl ScPortRestore {
    /// What a link built, and the refusal its date alone would make.
    pub fn new(swap: Box<dyn ScPortSwap>, outside_validity: Option<ScPortRefusal>) -> Self {
        Self {
            swap,
            outside_validity,
        }
    }
}

impl core::fmt::Debug for ScPortRestore {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ScPortRestore")
            .field("outside_validity", &self.outside_validity)
            .finish_non_exhaustive()
    }
}

/// A BACnet/SC link before it opens, as its port's owner asks about it
/// (#2852): what an owner that keeps the port's stored set puts it in
/// force on, so no connection is made under anything else, and what it
/// checks a claim of protocol revision 24 against before anything is
/// dialled. Free of any feature, so both compile wherever a link can name
/// one.
pub trait ScPortBeforeDial: Send + Sync {
    /// The settings the link will start with, as
    /// [`ScPortStatus::settings`] gives them once it has.
    fn settings(&self) -> ScPortSettings;

    /// The certificates in effect, as the port's certificate Files hold
    /// them; refused, saying why, when they don't fit there.
    fn certificates(&self) -> Result<ScPortCertificatePems, ScPortRefusal>;

    /// [`ScPortStatus::signing_request`], of the key in effect.
    fn signing_request(&self) -> Result<Vec<u8>, ScPortRefusal>;

    /// Put `stored` in force before the first connection, giving the
    /// refusal its date alone made; refused once anything has connected.
    /// `stored` is the set the port runs, worked out from its storage's
    /// record (`ScPortInForce::before_dial` in `bacnet-objects`), never the
    /// record as it was loaded.
    fn restore_stored(
        &self,
        stored: &ScPortChanges,
    ) -> Result<Option<ScPortRefusal>, ScPortRefusal>;
}

/// What a link prepared for one activation ([`ScPortStatus::prepare`]):
/// the values checked and everything built to run on them, held until the
/// activation's guard.
pub trait ScPortSwap: Send + Sync {
    /// Put what was prepared into effect, all of it or none and a refusal.
    /// Called under the database guard, so it answers at once: no I/O, no
    /// verification (that was the preparation's), no wait on the link's
    /// connections. A link refuses when what it runs on changed since the
    /// preparation (it was stopped or started again, say).
    ///
    /// What comes back is the work on the link's connections, which the
    /// caller runs once, after the reply to the request that activated
    /// has gone out.
    fn swap(self: Box<Self>) -> Result<ScPortReconnect, ScPortRefusal>;

    /// A certificate signing request for what was prepared, as
    /// [`ScPortStatus::signing_request`] gives one for what runs now.
    /// Asked with the preparation, with no guard held, when the operational
    /// certificate changes, and served once the swap is made. A refusal
    /// does not stop the activation: the port keeps the request it had.
    /// The default makes none.
    fn signing_request(&self) -> Result<Vec<u8>, ScPortRefusal> {
        Err(ScPortRefusal::no_signing_request())
    }
}

/// Work on a BACnet/SC link's connections after an activation: drop the
/// connections made under what was in effect and make them again under
/// what is now, once. The caller runs it after the reply has gone out, so
/// the reply leaves on the connection the request came in on.
///
/// The server runs it on a Tokio worker thread, with no lock held, so the
/// work must not block: a link with connections to close and open spawns
/// a task for that and returns.
#[must_use = "an activation's connections are made again once its reply is out"]
pub struct ScPortReconnect(Option<Box<dyn FnOnce() + Send>>);

impl ScPortReconnect {
    /// Run `work` once the reply is out.
    pub fn new(work: impl FnOnce() + Send + 'static) -> Self {
        Self(Some(Box::new(work)))
    }

    /// Nothing to do on the connections.
    pub fn none() -> Self {
        Self(None)
    }

    /// Run the work, if there is any.
    pub fn run(self) {
        if let Some(work) = self.0 {
            work();
        }
    }
}

impl core::fmt::Debug for ScPortReconnect {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("ScPortReconnect")
            .field(&self.0.is_some())
            .finish()
    }
}

/// The values written to a BACnet/SC port that wait for activation
/// (Addendum 135-2020cc, Clause 12.56.Y18, Y19, Y24 and Y25): `None` for
/// a setting nothing was written to. A field added later keeps that rule.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScPortChanges {
    /// Whether the link is to initiate direct connections.
    pub direct_initiate: Option<bool>,
    /// Whether the link is to accept direct connections.
    pub direct_accept: Option<bool>,
    /// The certificates the link is to run on, while any of the port's
    /// certificate Files differs from what is in effect: all three as the
    /// Files hold them, the unchanged ones included, so the link judges
    /// the set it would run on and not a part of it.
    pub certificates: Option<ScPortCertificatePems>,
}

impl ScPortChanges {
    /// Whether nothing waits.
    pub fn is_empty(&self) -> bool {
        self.direct_initiate.is_none()
            && self.direct_accept.is_none()
            && self.certificates.is_none()
    }
}

/// The PEM text of a BACnet/SC port's operational certificate and of its
/// two issuer certificates, as its certificate Files hold them (Clauses
/// 12.56.Y24 and Y25): each one PEM block labelled as a certificate, which
/// any peer may read back. A File with nothing in it gives no octets.
///
/// What a File holds was written by a peer the device's policy allowed, so
/// a link takes none of it on trust: it decodes and verifies each with its
/// TLS library before it runs on any. `Debug` gives each one's length, not
/// its text.
#[non_exhaustive]
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ScPortCertificatePems {
    /// The operational certificate File's octets.
    pub operational: Vec<u8>,
    /// The two issuer certificate Files' octets.
    pub issuers: [Vec<u8>; 2],
}

impl ScPortCertificatePems {
    /// The operational certificate File's octets and the two issuer
    /// certificate Files'.
    pub fn new(operational: Vec<u8>, issuers: [Vec<u8>; 2]) -> Self {
        Self {
            operational,
            issuers,
        }
    }
}

impl core::fmt::Debug for ScPortCertificatePems {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ScPortCertificatePems")
            .field("operational_octets", &self.operational.len())
            .field("issuer_octets", &self.issuers.each_ref().map(Vec::len))
            .finish()
    }
}

/// Why a link won't take a port's written values: what the port's
/// Command_Validation_Result reports (Clause 12.56.Y28). The details are
/// the link's own words, never a peer's, and never key material: any
/// reader of the port reads them. They may name what the link looked at
/// (which file, which setting), so they are owned when they need to be.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScPortRefusal {
    /// The error class and code.
    pub error: (ErrorClass, ErrorCode),
    /// The property whose value is at fault, when one is.
    pub property: Option<PropertyIdentifier>,
    /// A few words on the refusal.
    pub details: Cow<'static, str>,
}

impl ScPortRefusal {
    /// A refusal with `error` and a few words on it, naming no property.
    pub fn new(error: (ErrorClass, ErrorCode), details: impl Into<Cow<'static, str>>) -> Self {
        Self {
            error,
            property: None,
            details: details.into(),
        }
    }

    /// The same refusal, naming the property whose value is at fault.
    #[must_use]
    pub fn with_property(mut self, property: PropertyIdentifier) -> Self {
        self.property = Some(property);
        self
    }

    /// A refusal of what a link runs on, which its port can't show or
    /// can't work with: PROPERTY / INVALID_CONFIGURATION_DATA, with a few
    /// words on it.
    pub fn unfit(details: impl Into<Cow<'static, str>>) -> Self {
        let error = (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA);
        Self::new(error, details)
    }

    /// The refusal of a link that makes no certificate signing request.
    fn no_signing_request() -> Self {
        Self::unfit("the link makes no certificate signing request")
            .with_property(PropertyIdentifier::CERTIFICATE_SIGNING_REQUEST_FILE)
    }

    /// The refusal of a link that takes no changes.
    pub const fn not_changeable() -> Self {
        Self {
            error: (ErrorClass::PROPERTY, ErrorCode::WRITE_ACCESS_DENIED),
            property: None,
            details: Cow::Borrowed("the link takes no changes"),
        }
    }
}

/// The hub function a device runs on its BACnet/SC port, lent to that
/// port's Network Port object (Addendum 135-2020cc, Clauses 12.56.Y14, Y17
/// and Y23).
///
/// Called under the database guard on every read of a hub function row,
/// so an implementation answers at once, as an [`ScPortStatus`] does. What
/// it reports is what its peers did: every reader of the port learns the
/// address, VMAC and device UUID of each node the hub accepted and of each
/// peer it refused. A site that must not show them does not lend the hub.
pub trait ScHubFunctionStatus: Send + Sync {
    /// Whether the hub function is running now (Clause 12.56.Y14).
    fn enabled(&self) -> bool;

    /// The records of the connections the hub accepted (Clause 12.56.Y17),
    /// one consistent copy, bounded by the hub's client limit, in the order
    /// of each record's latest event, as
    /// [`ScPortStatus::direct_connections`] is.
    fn connections(&self) -> Vec<BACnetSCHubFunctionConnection>;

    /// The connection requests the hub refused (Clause 12.56.Y23), as
    /// [`ScPortStatus::failed_requests`] gives a listener's.
    fn failed_requests(&self) -> Vec<BACnetSCFailedConnectionRequest>;

    /// Lend the hub `clock`, the device's, to date its records with, as
    /// [`ScPortStatus::lend_clock`] does for a link. The default drops it.
    fn lend_clock(&self, clock: ScPortClock) {
        drop(clock);
    }
}

#[cfg(test)]
#[path = "sc_port_tests.rs"]
mod tests;
