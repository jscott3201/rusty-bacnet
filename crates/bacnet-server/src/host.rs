//! What the workspace's own crates use of the server to host one on a node
//! (#2929): `bacnet-endpoint` seats a full server on its node's link, sends
//! its source Audit through the server's notification pool, and builds the
//! node's network-number store and Network Port publication from the same
//! pieces the server uses.
//!
//! **Not a supported API.** Everything here is outside this crate's semver
//! promise: it changes with the crates that use it, in any release.
//! Applications build a server with [`ServerBuilder`](crate::server::ServerBuilder),
//! or a node with `bacnet-endpoint`, and use their public API instead.
//!
//! The traits are sealed: they are implemented for this crate's own builders
//! and server only, and run where those types keep their state.
//!
//! A type of another crate can hold a seated builder and call a sealed
//! trait's methods on it:
//!
//! ```
//! use bacnet_server::host::{NodeSeatedServerBuilder, ReinitializeAudit};
//! use bacnet_server::server::SeatedServerBuilder;
//! use bacnet_transport::bip::BipTransport;
//! use bacnet_types::primitives::ObjectIdentifier;
//!
//! struct Mine(SeatedServerBuilder<BipTransport>);
//!
//! impl Mine {
//!     fn node_registered_port(self, oid: ObjectIdentifier) -> Self {
//!         Self(self.0.node_registered_port(oid))
//!     }
//!     fn on_accepted_reinitialize(self, observer: ReinitializeAudit) -> Self {
//!         Self(self.0.on_accepted_reinitialize(observer))
//!     }
//! }
//! ```
//!
//! but it can't implement one. This is the same example with the trait's
//! `impl` in place of the inherent one:
//!
//! ```compile_fail,E0277
//! use bacnet_server::host::{NodeSeatedServerBuilder, ReinitializeAudit};
//! use bacnet_server::server::SeatedServerBuilder;
//! use bacnet_transport::bip::BipTransport;
//! use bacnet_types::primitives::ObjectIdentifier;
//! use tokio::sync::oneshot;
//!
//! struct Mine(SeatedServerBuilder<BipTransport>);
//!
//! impl NodeSeatedServerBuilder for Mine {
//!     fn node_identity(self, identity: bacnet_objects::DeviceIdentity) -> Self {
//!         Self(self.0.node_identity(identity))
//!     }
//!     fn hold_requests_until(self, gate: oneshot::Receiver<()>) -> Self {
//!         Self(self.0.hold_requests_until(gate))
//!     }
//!     fn node_registered_port(self, oid: ObjectIdentifier) -> Self {
//!         Self(self.0.node_registered_port(oid))
//!     }
//!     fn on_accepted_reinitialize(self, observer: ReinitializeAudit) -> Self {
//!         Self(self.0.on_accepted_reinitialize(observer))
//!     }
//! }
//! ```
//!
//! - [`caller_waits`]: an application's call that needs a lock the server's
//!   own work takes too, without the wait in the call's task (#2772).
//! - [`network_port_registration`]: the registered B/IP or B/IPv6 Network
//!   Port's address checks and post-bind publication (#1940).
//! - [`NodeNumber`]: a node's network-number store for the shared Number
//!   owner.
//! - [`NotificationTransactions`] and the items around it: the pool a
//!   server's confirmed notifications lease their invoke IDs and run their
//!   workers from, which a node's source Audit shares (#2617).
//! - [`NodeServerBuilder`], [`NodeSeatedServerBuilder`] and [`NodeServer`]:
//!   what a node does with a server builder and a seated server.
//! - [`start_refused`], [`valid_bip_audit_address`] and
//!   [`recipient_change_record`]: refusals and Audit records a node makes as
//!   the server does.

use std::future::Future;
use std::sync::Arc;

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::host::AuditWriteSource;
use bacnet_objects::network_port::ScPortAtStart;
use bacnet_types::constructed::{AuditPropertyReference, BACnetAuditNotification, BACnetRecipient};
use bacnet_types::enums::{AuditOperation, PropertyIdentifier};
use bacnet_types::error::Error;
use bacnet_types::primitives::{BACnetTimeStamp, ObjectIdentifier};
use bacnet_types::sc_port::ScPortBeforeDial;
use tokio::sync::{RwLock, oneshot};

use crate::server::StartError;

#[path = "caller_waits.rs"]
pub mod caller_waits;
#[path = "network_port_registration.rs"]
pub mod network_port_registration;

pub use crate::network_number::NodeNumber;
pub use crate::server::audit_reporter::valid_bip_audit_address;
pub use crate::server::notification_transactions::{
    AuditFailureBatch, AuditFailureContext, AuditFailureQueue, AuditFailureTicket,
    AuditFailureWorker, NotificationOperation, NotificationReserveError, NotificationTransactions,
    NotificationWorkerResult, run_notification_worker,
};
pub use crate::server::reinitialize::ReinitializeAudit;
pub use crate::server::server_seat::{NodeBuilderFacts, NodeLink};

/// A [`StartError`] for a node's refusal (#2766): `error`, with the database
/// the node's build or start took, if any, which goes off the runtime when
/// the error drops.
pub fn start_refused(error: Error, database: Option<ObjectDatabase>) -> StartError {
    StartError::new(error, database)
}

/// The Audit record of a change to a Device's
/// Audit_Notification_Recipient (Clause 12.11.66): the old and new recipients as
/// its current and target values, the writer's device and invoke ID when a
/// request made it, and `device` as the target. The server's target Audit
/// and a node's source Audit report the same change with it.
pub fn recipient_change_record(
    device: ObjectIdentifier,
    current: &BACnetRecipient,
    new: &BACnetRecipient,
    source: Option<&AuditWriteSource>,
    timestamp: BACnetTimeStamp,
) -> Result<BACnetAuditNotification, Error> {
    let mut old_value = bytes::BytesMut::new();
    let mut new_value = bytes::BytesMut::new();
    bacnet_encoding::constructed::encode_recipient(&mut old_value, current)?;
    bacnet_encoding::constructed::encode_recipient(&mut new_value, new)?;
    Ok(BACnetAuditNotification {
        source_timestamp: None,
        target_timestamp: Some(timestamp),
        source_device: source.map_or(BACnetRecipient::Device(device), |source| {
            source.device.clone()
        }),
        source_object: None,
        operation: AuditOperation::WRITE,
        source_comment: None,
        target_comment: None,
        invoke_id: source.map(|source| source.invoke_id),
        source_user_id: None,
        source_user_role: None,
        target_device: BACnetRecipient::Device(device),
        target_object: Some(device),
        target_property: Some(AuditPropertyReference {
            property_identifier: PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT,
            property_array_index: None,
        }),
        target_priority: None,
        target_value: Some(new_value.to_vec()),
        current_value: Some(old_value.to_vec()),
        result: None,
    })
}

/// Keeps the host traits to this crate's own types.
pub(crate) mod sealed {
    /// Implemented beside each implementation of a host trait.
    pub trait Sealed {}
}

/// What a node asks of a [`ServerBuilder`](crate::server::ServerBuilder)
/// before its link starts (#2617), so a refusal leaves the link unstarted.
pub trait NodeServerBuilder: sealed::Sealed {
    /// What the node checks of the builder before its link starts.
    fn node_facts(&self) -> NodeBuilderFacts;

    /// Refuse, before a node's link starts, what a seated build of this
    /// builder would refuse without the started link, so the node stays as
    /// it was: an identity, `cov_retry_timeout_ms` or
    /// `notification_retries` that contradicts the node's, a database
    /// Device, the node's own `db`, that declares other APDU timing, and
    /// whatever every start checks of its settings (its policies and
    /// budgets, the Device's segment timeout, the device bindings against
    /// the link's group rule, the Audit Reporters and their routes), on the
    /// settings the seat gives the server. Checking the Audit routes marks
    /// each Reporter's route as a start does, which the start marks again.
    fn check_node(
        &self,
        identity: &bacnet_objects::DeviceIdentity,
        node: bacnet_endpoint_core::host::NodeDevice,
        link: &NodeLink<'_>,
        db: Option<&mut ObjectDatabase>,
    ) -> Result<(), Error>;

    /// Before the first dial of `link`, the node's BACnet/SC link: refuse a
    /// claim of protocol revision 24 the link or this builder can't back,
    /// and put what this builder's storage holds for the node's port in
    /// force on the link, so no connection is made under anything else
    /// (#2852). `ports` are the BACnet/SC ports of the node's database
    /// ([`ScPortStartup::sc_ports_at_start`](bacnet_objects::host::ScPortStartup::sc_ports_at_start)),
    /// which may hold nothing else yet. The SC server builder's own rule, with the
    /// refusals of the server's start.
    fn restore_sc_ports_before_dial(
        &self,
        ports: &[ScPortAtStart],
        link: &dyn ScPortBeforeDial,
    ) -> impl Future<Output = Result<(), Error>> + Send;
}

/// What a node sets on a
/// [`SeatedServerBuilder`](crate::server::SeatedServerBuilder) before it
/// builds the server on its seat (#2617).
pub trait NodeSeatedServerBuilder: sealed::Sealed + Sized {
    /// The node's Device identity, which the server serves when the seat
    /// carries the node's device settings (the endpoint's node gives
    /// both).
    fn node_identity(self, identity: bacnet_objects::DeviceIdentity) -> Self;

    /// Take nothing from the seat's queue until `gate` is sent or dropped:
    /// the node finishes its own start first, and what arrives meanwhile
    /// waits in the queue, which the node's ingress bounds. The hold delays
    /// only the server's reading of its queue: its stop and drop end its
    /// dispatch whether or not the node has let go.
    fn hold_requests_until(self, gate: oneshot::Receiver<()>) -> Self;

    /// Serve `oid`, the registered Network Port the node reserved and
    /// published, for wildcard reads.
    fn node_registered_port(self, oid: ObjectIdentifier) -> Self;

    /// Tell `observer` of each ReinitializeDevice the server accepts: the
    /// node's source Audit records it.
    fn on_accepted_reinitialize(self, observer: ReinitializeAudit) -> Self;
}

/// What a node does with the server on its seat (#2617, #2766).
pub trait NodeServer: sealed::Sealed + Sized {
    /// The pool the server's confirmed notifications take their invoke IDs
    /// and workers from: on a node's seat, the node's source Audit sends
    /// through it too, so the server completes and joins those records.
    /// What it offers outside this crate is what that Audit needs: leases,
    /// Audit permits and commits, workers, and the Audit owner's seal. Its
    /// closing and the completion of answers stay the server's.
    fn notification_pool(&self) -> &Arc<NotificationTransactions>;

    /// Hand back the server's handle on the database once what a drop
    /// would join has let go of theirs, where a drop leaves that to a task
    /// (#2766). The node's own handle is then the only one, so its refused
    /// start can give the database to its caller. Cancelled before it
    /// returns, the server drops as any server does.
    ///
    /// A server that is not on a node's seat is handed back as it is: its
    /// drop moves the database off the runtime, and nothing would take
    /// that over from it.
    fn into_database(
        self,
    ) -> impl Future<Output = Result<Arc<RwLock<ObjectDatabase>>, Self>> + Send;
}
