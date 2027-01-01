//! Hub warnings a peer could otherwise set off once per connection or frame
//! (#1950), each through a hub-wide throttle that warns once per
//! [`WARNING_INTERVAL`](crate::warn_throttle::WARNING_INTERVAL) with the
//! count since the last warning and logs the rest at debug.
//!
//! - A refused Connect-Request ends its connection, so a peer that
//!   reconnects over and over could set one off per connection. These go
//!   through
//!   [`AdmissionRuntime::connection_warning`](super::admission::AdmissionRuntime::connection_warning).
//! - A failed broadcast relay to a client that stops reading would set one
//!   off per frame relayed to it. These go through
//!   [`ClientRegistry::relay_warning`](super::client::ClientRegistry::relay_warning),
//!   as the unicast, opaque and Result relay failures do.

use crate::sc::failed_requests::RequestFailure;
use std::net::SocketAddr;

use super::client::ClientRegistry;
use crate::sc_frame::Vmac;
use crate::warn_throttle::WarnThrottle;

/// Log a failed or timed-out broadcast relay to `target`.
pub(super) fn relay_failed(clients: &ClientRegistry, target: Vmac) -> Option<u64> {
    crate::warn_throttled!(
        clients.relay_warning,
        "Hub: broadcast relay failed to {target:02x?}"
    )
}

/// Why the hub refused a Connect-Request.
#[derive(Clone, Copy, Debug)]
pub(super) enum ConnectRefusal {
    /// The client already registered under this VMAC sent another.
    AlreadyConnected(Vmac),
    /// Its VMAC is the hub's own, or another client's.
    VmacCollision(Vmac),
    /// The certificate bindings or the admission policy denied it.
    AdminDenied,
    /// The hub already serves as many clients as it may.
    MaxClients,
}

/// Keep `failure` of the connection request from `peer` for the port's
/// failed-request row (#2852), unless the connection is registered (its
/// own record then says how it ended) or a cause is already kept for it.
pub(super) fn request_failed(
    clients: &super::Clients,
    lease: &mut super::retirement::Lease,
    peer: SocketAddr,
    claimed: Option<(Vmac, super::DeviceUuid)>,
    failure: RequestFailure,
) {
    if lease.vmac.is_none() && lease.first_request_failure() {
        clients.port.request_failed(peer, claimed, failure);
    }
}

/// Keep a malformed Connect-Request from `peer`, with the error its NAK
/// carries. Its claimed VMAC and device UUID are not read: the payload may
/// be too short to hold them.
pub(super) fn malformed_connect(
    clients: &super::Clients,
    lease: &mut super::retirement::Lease,
    peer: SocketAddr,
    request: &crate::sc_frame::ScMessage,
) {
    use bacnet_types::enums::{ErrorClass, ErrorCode};
    let code = crate::sc_frame::connect_message_error(request).unwrap_or(ErrorCode::OTHER);
    let failure = RequestFailure::malformed((ErrorClass::COMMUNICATION, code));
    request_failed(clients, lease, peer, None, failure);
}

/// Keep a frame that is not binary, sent where the Connect-Request was due.
pub(super) fn non_binary(
    c: &super::Clients,
    lease: &mut super::retirement::Lease,
    peer: SocketAddr,
) {
    request_failed(c, lease, peer, None, RequestFailure::NOT_A_CONNECT_REQUEST);
}

/// Keep a receive error that came before any Connect-Request.
pub(super) fn receive_error(
    c: &super::Clients,
    lease: &mut super::retirement::Lease,
    peer: SocketAddr,
) {
    request_failed(c, lease, peer, None, RequestFailure::RECEIVE_ERROR);
}

impl ConnectRefusal {
    /// What the port's failed-request row keeps of this refusal (#2852),
    /// with the error its NAK carried. A second Connect-Request on a
    /// registered connection is no failed request: the row is of requests
    /// to connect that failed (Addendum 135-2020cc, Clause 12.56.Y23), and
    /// this node's request succeeded. The repeat ends that connection,
    /// whose own record says so (Y17).
    pub(super) fn failure(self) -> Option<RequestFailure> {
        use bacnet_types::enums::{ErrorClass, ErrorCode};
        match self {
            Self::AlreadyConnected(_) => None,
            Self::VmacCollision(_) => Some(RequestFailure::refused((
                ErrorClass::COMMUNICATION,
                ErrorCode::NODE_DUPLICATE_VMAC,
            ))),
            Self::AdminDenied | Self::MaxClients => Some(RequestFailure::refused((
                ErrorClass::RESOURCES,
                ErrorCode::OTHER,
            ))),
        }
    }
}

/// Log `refusal` of a Connect-Request from `peer` through `warning`.
/// Returns the occurrences reported, when it warns.
pub(super) fn connect_refused(
    warning: &WarnThrottle,
    peer: SocketAddr,
    refusal: ConnectRefusal,
) -> Option<u64> {
    match refusal {
        ConnectRefusal::AlreadyConnected(vmac) => crate::warn_throttled!(
            warning,
            "Hub: ConnectRequest from already connected client {peer} (vmac={vmac:02x?}), closing"
        ),
        ConnectRefusal::VmacCollision(vmac) => {
            crate::warn_throttled!(warning, "Hub: VMAC collision for {vmac:02x?} from {peer}")
        }
        ConnectRefusal::AdminDenied => crate::warn_throttled!(
            warning,
            "Hub: admin admission denied ConnectRequest from {peer}"
        ),
        ConnectRefusal::MaxClients => crate::warn_throttled!(
            warning,
            "SC Hub: max clients reached, rejecting connection from {peer}"
        ),
    }
}
