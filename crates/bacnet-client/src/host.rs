//! What the workspace's own crates use of the client to host one on a node
//! (#2929): `bacnet-endpoint` seats a full client on its node's link and
//! carries out that client's confirmed requests through the node's source
//! Audit Reporter (#2617, Clause 19.6).
//!
//! **Not a supported API.** Everything here is outside this crate's semver
//! promise: it changes with the crates that use it, in any release.
//! Applications start a client with
//! [`BACnetClient`](crate::client::BACnetClient)'s builders, or a node with
//! `bacnet-endpoint`, and use their public API instead.
//!
//! [`NodeClient`] is sealed: only this crate's client implements it.
//! [`SourceAuditor`] is a callback, which the node implements.
//!
//! - [`NodeClient`]: starting a client whose requests its node audits.
//! - [`SourceAuditor`]: the node's side, which such a client hands each
//!   request its Reporter may cover.
//! - [`AuditedRequest`], [`AuditTarget`] and [`AuditedOutcome`]: that
//!   request, what it names, and what it came back with.

use std::sync::Arc;

use bacnet_endpoint_core::seat::ClientSeat;
use bacnet_transport::port::TransportPort;
use bacnet_types::error::Error;

pub use crate::client::source_audit::{AuditedRequest, SourceAuditor};
pub use crate::client::source_audit_targets::{AuditTarget, AuditedOutcome};
use crate::client::{ClientConfig, ClientOptions};

/// Keeps [`NodeClient`] to this crate's own client.
pub(crate) mod sealed {
    /// Implemented beside each implementation of a host trait.
    pub trait Sealed {}
}

/// What a node does with the client it starts on its seat (#2617).
pub trait NodeClient<T: TransportPort + 'static>: sealed::Sealed + Sized {
    /// Start a client on `seat` as a seated build does, on a node whose
    /// source Audit Reporter covers the client's requests: each confirmed
    /// request of a service Table 19-5 maps to READ or WRITE goes to
    /// `auditor`, and every other one runs as it is.
    ///
    /// # Errors
    ///
    /// What a start on a seat refuses.
    fn start_on_audited_seat(
        config: ClientConfig,
        seat: ClientSeat<T>,
        options: ClientOptions,
        auditor: Arc<dyn SourceAuditor>,
    ) -> Result<Self, Error>;
}
