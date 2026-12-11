//! The SC screen's messages (#967): what the SC worker reports about the hub
//! connector, as plain data the app can hold and tests can build.
//!
//! The transport's own types (`ScEvent`, `ScLinkStatus`, `ScDisconnectCause`)
//! are mostly non-exhaustive, so they are converted here once, in the worker,
//! and the app, the views and the doctor see only these.
//!
//! - [`crate::sc_doctor`]: which phase of a hub dial failed, and a
//!   plain-language hint; `sc-check --connect` reads it too.
//! - [`credentials`]: this node's own certificates and key, as the pre-dial
//!   lint read them (#968).

// Only an `sc-tls` build inspects credentials; without it the view says so.
#[cfg_attr(not(feature = "sc-tls"), allow(dead_code))]
pub(crate) mod credentials;

use std::time::Duration;

use bacnet_transport::sc::{ScActiveHub, ScConnectionState};
use bacnet_types::constructed::BACnetSCHubConnection;
use bacnet_types::enums::ErrorCode;

use crate::sc_doctor::{CertSummary, Fault, ScFailure};

/// What a session dials, from its connection settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScIdentity {
    /// The primary hub's URL.
    pub(crate) primary: String,
    /// The failover hub's URL, when one is set.
    pub(crate) failover: Option<String>,
    /// The VMAC this node asks for.
    pub(crate) vmac: [u8; 6],
    /// The device UUID, persisted in the profile (Annex AB.1.5.3).
    pub(crate) uuid: [u8; 16],
}

impl ScIdentity {
    /// The URL of `hub`.
    pub(crate) fn url(&self, hub: ScActiveHub) -> Option<&str> {
        match hub {
            ScActiveHub::Primary => Some(&self.primary),
            ScActiveHub::Failover => self.failover.as_deref(),
        }
    }
}

/// The hub link as one status poll saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LinkSnapshot {
    /// The connection state.
    pub(crate) state: ScConnectionState,
    /// The hub in use, or being dialled.
    pub(crate) hub: Option<ScActiveHub>,
    /// The connected hub's VMAC.
    pub(crate) hub_vmac: Option<[u8; 6]>,
    /// Time since the hub last sent anything.
    pub(crate) heartbeat_age: Option<Duration>,
    /// Round trip of the latest answered heartbeat.
    pub(crate) heartbeat_rtt: Option<Duration>,
}

impl From<bacnet_transport::sc::ScLinkStatus> for LinkSnapshot {
    fn from(status: bacnet_transport::sc::ScLinkStatus) -> Self {
        Self {
            state: status.state,
            hub: status.active_hub,
            hub_vmac: status.hub_vmac,
            heartbeat_age: status.heartbeat_age,
            heartbeat_rtt: status.heartbeat_rtt,
        }
    }
}

/// This node's records of its connection to each hub, as its Network Port
/// object would serve them (SC_Primary_Hub_Connection_Status and
/// SC_Failover_Hub_Connection_Status, #2852), dated by the UTC clock the
/// worker lends the link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HubRecords {
    /// The primary hub's.
    pub(crate) primary: BACnetSCHubConnection,
    /// The failover hub's.
    pub(crate) failover: BACnetSCHubConnection,
}

/// A hub-connector event, from `ScEvent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LinkEvent {
    /// Connected to `hub`, whose VMAC is `hub_vmac`.
    Connected {
        /// The hub.
        hub: ScActiveHub,
        /// Its VMAC from Connect-Accept.
        hub_vmac: [u8; 6],
    },
    /// The connection to `hub` ended.
    Disconnected {
        /// The hub.
        hub: ScActiveHub,
        /// Why.
        fault: Fault,
        /// The BACnet error code that names it, when one does.
        code: Option<ErrorCode>,
    },
    /// A dial to `hub` failed.
    ConnectFailed {
        /// The hub.
        hub: ScActiveHub,
        /// Why.
        fault: Fault,
        /// The BACnet error code that names it, when one does.
        code: Option<ErrorCode>,
    },
    /// Dialling `hub` again after `backoff`.
    Reconnecting {
        /// The hub.
        hub: ScActiveHub,
        /// Attempt number, from 1.
        attempt: u32,
        /// The delay waited before it.
        backoff: Duration,
    },
    /// The primary could not be reached; turning to the failover hub.
    FailoverEngaged,
    /// The primary is back and took over.
    PrimaryRestored,
    /// A probe of the primary, made from the failover hub, failed.
    PrimaryRestoreFailed {
        /// Why.
        fault: Fault,
        /// The BACnet error code that names it, when one does.
        code: Option<ErrorCode>,
    },
    /// Reconnection stopped.
    GaveUp {
        /// Attempts made.
        attempts: u32,
    },
}

impl LinkEvent {
    /// Convert a transport event; `None` for a kind this screen doesn't know.
    pub(crate) fn from_event(event: bacnet_transport::sc::ScEvent) -> Option<Self> {
        use bacnet_transport::sc::ScEvent as E;
        Some(match event {
            E::Connected { hub, hub_vmac, .. } => Self::Connected { hub, hub_vmac },
            E::Disconnected { hub, cause, .. } => Self::Disconnected {
                hub,
                code: cause.error_code(),
                fault: cause.into(),
            },
            E::ConnectFailed { hub, cause, .. } => Self::ConnectFailed {
                hub,
                code: cause.error_code(),
                fault: cause.into(),
            },
            E::ReconnectAttempt {
                hub,
                attempt,
                backoff,
                ..
            } => Self::Reconnecting {
                hub,
                attempt,
                backoff,
            },
            E::FailoverEngaged => Self::FailoverEngaged,
            E::PrimaryRestored => Self::PrimaryRestored,
            E::PrimaryRestoreFailed { cause, .. } => Self::PrimaryRestoreFailed {
                code: cause.error_code(),
                fault: cause.into(),
            },
            E::ReconnectGaveUp { attempts, .. } => Self::GaveUp { attempts },
            _ => return None,
        })
    }
}

/// SC worker to UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ScReport {
    /// A session is about to dial with these settings.
    Dialing(ScIdentity),
    /// The client build failed.
    Failed(Box<ScFailure>),
    /// The link, polled once a second and after a resync.
    Status(LinkSnapshot),
    /// The port's hub connection records, polled with the link.
    Records(Box<HubRecords>),
    /// A hub-connector event.
    Event(LinkEvent),
    /// The worker fell behind the event stream and lost this many events;
    /// a [`ScReport::Status`] follows to resync.
    Gap {
        /// Events lost.
        missed: u64,
    },
    /// The certificates the connected hub presented, leaf first, and what
    /// the TLS handshake with it negotiated (#2871).
    Chain(
        Vec<CertSummary>,
        Option<Box<bacnet_ops::sc_report::ScTlsReport>>,
    ),
    /// This node's credentials as the pre-dial lint read them, or why the
    /// lint could not read them. Sent before the dial.
    #[cfg_attr(not(feature = "sc-tls"), allow(dead_code))]
    Credentials(Box<Result<credentials::Credentials, String>>),
}

/// `hub` in words.
pub(crate) fn hub_name(hub: ScActiveHub) -> &'static str {
    match hub {
        ScActiveHub::Primary => "primary",
        ScActiveHub::Failover => "failover",
    }
}

/// A UUID in its 8-4-4-4-12 form, as the shared formatter writes one.
pub(crate) use bacnet_ops::format::sc_port::uuid_text;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::profile::sc::Vmac;

    #[test]
    fn identities_print_as_operators_write_them() {
        assert_eq!(Vmac([2, 0, 0, 0, 0, 0x1a]).to_string(), "02:00:00:00:00:1a");
        let uuid = [
            0x6f, 0x1c, 0x2a, 0x9e, 0x44, 0x07, 0x4b, 0x3d, 0x9a, 0x51, 0x0e, 0x7c, 0x88, 0x21,
            0xd4, 0x0b,
        ];
        assert_eq!(uuid_text(&uuid), "6f1c2a9e-4407-4b3d-9a51-0e7c8821d40b");
    }
}
