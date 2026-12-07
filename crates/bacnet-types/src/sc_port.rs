//! What a BACnet/SC link lends its Network Port object (#2852).
//!
//! An SC port's rows (Addendum 135-2020cc, Clause 12.56 and Table 12-71.8)
//! report the link: the hub URIs and timers it was started with, the
//! connector's state now, and the VMAC its latest connection used. The
//! transport layer owns all of that and the object layer serves it, and
//! neither crate depends on the other, so the contract between them lives
//! here, as the B/IP one does ([`bip_port`](crate::bip_port)).
//!
//! The link lends a live view, [`ScPortStatus`], which the object reads on
//! each property read: under the database guard, so it answers at once,
//! does no I/O and holds its own lock only for a copy. The settings the
//! link started with don't change while it runs, so the object copies them
//! once, when the port is published ([`ScPortStatus::settings`]); the
//! connector state and the VMAC are read live. Two rows read in one request
//! are two reads and may straddle a change, as the BBMD rows may.

use alloc::string::String;
use alloc::vec::Vec;
use core::time::Duration;

use crate::enums::ScHubConnectorState;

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
}
