//! What the workspace's own crates use of the client to host one on a node
//! (#2929): `bacnet-endpoint` seats a full client on its node's link and
//! carries out that client's confirmed requests through the node's source
//! Audit Reporter (#2617, Clause 19.6).
//!
//! **Not a supported API.** Everything here is outside this crate's semver
//! promise: it changes with the crates that use it, in any release.
//! Applications start a client with
//! [`BACnetClient`]'s builders, or a node with `bacnet-endpoint`, and use
//! their public API instead.
//!
//! [`NodeClient`] is sealed: only this crate's client implements it.
//! [`SourceAuditor`] is a callback, which the node implements.
//!
//! - [`NodeClient`]: starting a client whose requests its node audits.
//! - [`SourceAuditor`]: the node's side, which such a client hands each
//!   request its Reporter may cover.
//! - [`AuditedRequest`], [`AuditTarget`] and [`AuditedOutcome`]: that
//!   request, what it names, and what it came back with.
//! - [`with_origin`]: `bacnet-ops`'s watch hub runs its polls and check
//!   reads under it, so their request records name them (#3164).
//! - [`with_attempts`]: the watch hub's probes and its asks of one object
//!   run under it, so each ends after an APDU timeout or two, and the hub
//!   learns how often a device had to be asked (#3188).
//! - [`with_known_router`]: a subscription started by it goes a way that
//!   its owner kept, though the client has forgotten the device. It is there
//!   for the watch hub (#3188).
//! - [`renewal_error`]: it tells a device that refused a renewal from one
//!   that didn't answer it, and from a renewal that never went out. It is
//!   there for the watch hub (#3188).
//! - [`device_table_full_for`] and [`device_answer_dropped`]: how
//!   `bacnet-ops`'s placement of a device by its instance tells an answer
//!   the full discovery table dropped from a device that didn't answer, and
//!   learns of one dropped after it placed the device (#2833).

use std::future::Future;
use std::num::NonZeroU8;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::sync::atomic::AtomicU8;
use std::time::Instant;

use bacnet_endpoint_core::seat::ClientSeat;
use bacnet_transport::port::TransportPort;
use bacnet_types::MacAddr;
use bacnet_types::error::Error;

use crate::client::outcome::Origin;
pub use crate::client::source_audit::{AuditedRequest, SourceAuditor};
pub use crate::client::source_audit_targets::{AuditTarget, AuditedOutcome};
use crate::client::{
    BACnetClient, ClientConfig, ClientOptions, ManagedCovSubscription,
    ManagedCovSubscriptionOptions,
};

/// Run `request`, work the stack does for itself, so that the record of
/// every request the client sends while polling it names `origin`
/// ([`RequestRecord::origin`](crate::client::outcome::RequestRecord::origin)).
/// A scope inside another takes its place while it runs. Records are made
/// only by a client with a sink; without one this only polls `request`.
///
/// For the workspace's own crates: an application's requests are its
/// caller's ([`Origin::Caller`]), told apart by the account it runs them
/// under.
pub fn with_origin<F: Future>(origin: Origin, request: F) -> impl Future<Output = F::Output> {
    crate::client::outcome::own(origin, request)
}

/// Run `requests` with `most` attempts each, or as many as the client's
/// [`RequestSettings`](crate::client::RequestSettings) allow if that is
/// `None` or more: a confirmed request the client sends while polling them,
/// sent so often, is not sent again when its timer runs out, and ends as a
/// timeout then (#3188). `resent` is set to 0 here, and then to how often
/// the last request that was sent again was, so it says how many attempts
/// one request that was answered took: one more than that.
///
/// The timer runs from the moment the frame is out, so a wait before that
/// (for the client's pacing, or for the path to a network behind a router)
/// is no part of it. An answer that comes in segments is not cut off, and a
/// router that says it is busy is named in the error as for any request. A
/// request that is answered in time costs what it costs without the scope.
///
/// For the workspace's own crates: how often an application's requests are
/// sent again is its client's setting.
pub fn with_attempts<F: Future>(
    most: Option<NonZeroU8>,
    resent: &Arc<AtomicU8>,
    requests: F,
) -> impl Future<Output = F::Output> {
    crate::client::attempts::scope(most, resent, requests)
}

/// `options` for a managed subscription to a station named by its address
/// ([`Station::Remote`](crate::client::Station::Remote)) that goes through
/// `router` while the discovery table has no row for the station (#3188):
/// the first request too, which fails with [`Error::UnknownDevice`]
/// otherwise. A row that is there, then or before a later renewal, names the
/// router instead. A station named in another form needs none, and doesn't
/// take it.
///
/// For the workspace's own crates: an application names a router it knows
/// itself ([`Station::Routed`](crate::client::Station::Routed)), and the
/// renewals keep to it.
pub fn with_known_router(
    mut options: ManagedCovSubscriptionOptions,
    router: MacAddr,
) -> ManagedCovSubscriptionOptions {
    options.known_router = Some(router);
    options
}

/// Why `managed`'s renewal failed: the error whose text
/// [`ManagedCovSubscriptionEvent::RenewalFailed`] carries, there once that
/// event is.
///
/// For the workspace's own crates.
///
/// [`ManagedCovSubscriptionEvent::RenewalFailed`]: crate::client::ManagedCovSubscriptionEvent::RenewalFailed
pub fn renewal_error(managed: &ManagedCovSubscription) -> Option<&Error> {
    managed.renewal_error()
}

/// Whether an answer to `client`'s Who-Is for `instance` alone, sent at
/// `since` or later, may have been dropped because the discovery table had
/// no row for it: one was, though rows may have gone since, or the table is
/// full
/// ([`BACnetClient::device_table_full`]), and so are the rows it keeps for
/// such answers, or it keeps none for this Who-Is (sent more than 30
/// seconds ago, or while 256 other instances were looked for). `since` is
/// by the discovery table's clock, `bacnet_transport::runtime_clock`.
pub fn device_table_full_for<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    instance: u32,
    since: Instant,
) -> bool {
    client.device_table_full_for(instance, since)
}

/// Whether an I-Am for `instance`, which `client` looked for by a Who-Is for
/// it alone, was dropped `within` a window because the discovery table had
/// no row for it: a fifth new address, one past the 1,024 rows kept for such
/// answers, or one later than they are kept. No device event tells of it.
///
/// The table remembers the first drop since the latest such Who-Is, and the
/// last one. For a window that began no later than that Who-Is the answer is
/// exact, however late it is asked. After another Who-Is for the instance, a
/// drop from before it is missed once another follows. The window is by the
/// clock [`device_table_full_for`] names.
pub fn device_answer_dropped<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    instance: u32,
    within: &RangeInclusive<Instant>,
) -> bool {
    client.device_answer_dropped(instance, within)
}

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
