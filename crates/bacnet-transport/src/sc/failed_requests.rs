//! The connection requests a BACnet/SC hub or direct listener refused, as
//! its Network Port's SC_Failed_Connection_Requests serves them (Addendum
//! 135-2020cc, Clause 12.56.Y23, #2852).
//!
//! Anyone who can open a TCP connection to the listener can cause a
//! failure, so what is kept is small and fixed:
//!
//! - **A ring of [`FAILED_REQUESTS_KEPT`] entries, one for each source.** A
//!   source is an IPv4 address, or the /64 of an IPv6 address (an
//!   IPv4-mapped IPv6 address counts as its IPv4 address). A new failure
//!   from a source already held takes that entry's place; from a new
//!   source, the entry whose failure is the oldest goes. The ring holds the
//!   latest failure of each of the latest distinct sources and no more: a
//!   peer with many sources (a routed IPv6 prefix, say) can push the others
//!   out. The listener's counters keep the totals and its throttled log the
//!   detail; the ring is a convenience for an operator, not a record.
//! - **No text of the peer's.** An entry holds the peer's address and
//!   port, the VMAC and device UUID its Connect-Request claimed when it got
//!   that far, an error class and code, and a few words chosen here from a
//!   fixed set ([`RequestFailure`] takes a `&'static str` only).
//!
//! The clause asks only for failures of the BVLC exchange. Failures of the
//! TLS handshake and the WebSocket upgrade are kept too, since they are
//! most of what an operator looks for, and so is a connection dropped at a
//! listener's cap.

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use bacnet_types::constructed::{BACnetHostNPort, BACnetSCFailedConnectionRequest};
use bacnet_types::enums::{ErrorClass, ErrorCode};

use super::record_dates::Stamp;
use crate::sc_frame::Vmac;

/// The refused requests a hub keeps, and a direct listener: the latest of
/// each of that many sources. The clause asks for room for one.
pub(crate) const FAILED_REQUESTS_KEPT: usize = 16;

/// Why a connection request failed: an error and a few fixed words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RequestFailure {
    error: (ErrorClass, ErrorCode),
    details: &'static str,
}

impl RequestFailure {
    const fn new(class: ErrorClass, code: ErrorCode, details: &'static str) -> Self {
        Self {
            error: (class, code),
            details,
        }
    }

    const fn communication(code: ErrorCode, details: &'static str) -> Self {
        Self::new(ErrorClass::COMMUNICATION, code, details)
    }

    /// The listener was at one of its connection caps.
    pub(crate) const AT_CAPACITY: Self = Self::new(
        ErrorClass::RESOURCES,
        ErrorCode::OTHER,
        "dropped at accept: a connection cap was reached",
    );
    /// The TLS handshake did not finish within its wait.
    pub(crate) const TLS_TIMEOUT: Self =
        Self::communication(ErrorCode::TIMEOUT, "TLS handshake not finished in time");
    /// The peer offered no key-exchange group the policy allows, or the
    /// handshake settled outside it.
    pub(crate) const TLS_KEY_EXCHANGE: Self = Self::communication(
        ErrorCode::TLS_ERROR,
        "TLS: no key exchange the policy allows",
    );
    /// The authentication policy refused the peer.
    pub(crate) const TLS_AUTHENTICATION: Self = Self::communication(
        ErrorCode::TLS_CLIENT_AUTHENTICATION_FAILED,
        "TLS: refused by the authentication policy",
    );
    /// The peer presented more certificates than the chain limit.
    pub(crate) const TLS_PEER_CHAIN: Self = Self::communication(
        ErrorCode::TLS_CLIENT_CERTIFICATE_ERROR,
        "TLS: more certificates than the chain limit",
    );
    /// The peer left no verified certificate to name it by.
    pub(crate) const TLS_NO_CERTIFICATE: Self = Self::communication(
        ErrorCode::TLS_CLIENT_CERTIFICATE_ERROR,
        "TLS: no verified client certificate",
    );
    /// The WebSocket upgrade failed or was refused.
    pub(crate) const UPGRADE_FAILED: Self =
        Self::communication(ErrorCode::HTTP_ERROR, "WebSocket upgrade failed");
    /// The WebSocket upgrade did not finish within its wait.
    pub(crate) const UPGRADE_TIMEOUT: Self = Self::communication(
        ErrorCode::HTTP_RESPONSE_TIMEOUT,
        "WebSocket upgrade not finished in time",
    );
    /// No Connect-Request came within the wait.
    pub(crate) const CONNECT_TIMEOUT: Self =
        Self::communication(ErrorCode::TIMEOUT, "no Connect-Request in time");
    /// What came in place of a Connect-Request was not one, could not be
    /// decoded, or was not a binary frame.
    pub(crate) const NOT_A_CONNECT_REQUEST: Self = Self::communication(
        ErrorCode::OTHER,
        "the first message was not a Connect-Request",
    );
    /// The socket failed before a Connect-Request came.
    pub(crate) const RECEIVE_ERROR: Self = Self::communication(
        ErrorCode::OTHER,
        "the connection failed before a Connect-Request",
    );

    /// The TLS handshake failed, for the reason `code` names.
    pub(crate) const fn tls(code: ErrorCode) -> Self {
        Self::communication(code, "TLS handshake failed")
    }

    /// The Connect-Request was malformed and answered with a NAK carrying
    /// `error`, or dropped where the rules for responses allow no answer.
    pub(crate) const fn malformed(error: (ErrorClass, ErrorCode)) -> Self {
        Self::new(error.0, error.1, "malformed Connect-Request")
    }

    /// The Connect-Request was refused with a NAK carrying `error`.
    pub(crate) const fn refused(error: (ErrorClass, ErrorCode)) -> Self {
        Self::new(error.0, error.1, "Connect-Request refused")
    }
}

/// One connection request that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FailedRequest {
    /// The remote TCP endpoint, which may be a proxy.
    pub(crate) peer: SocketAddr,
    /// The VMAC and device UUID the Connect-Request claimed, when one came.
    pub(crate) claimed: Option<(Vmac, [u8; 16])>,
    /// Why it failed.
    pub(crate) failure: RequestFailure,
}

/// What an entry is kept under: see the module docs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    V4(Ipv4Addr),
    V6Net(u64),
}

impl Source {
    fn of(peer: IpAddr) -> Self {
        match peer.to_canonical() {
            IpAddr::V4(v4) => Self::V4(v4),
            IpAddr::V6(v6) => Self::V6Net((v6.to_bits() >> 64) as u64),
        }
    }
}

/// One connection attempt's turn at the ring: the first cause kept for
/// it stands. A later one (the Connect wait running out while the NAK of
/// a refusal is still being written, say) would only hide why it failed.
#[derive(Debug, Default)]
pub(crate) struct FirstFailure(std::sync::atomic::AtomicBool);

impl FirstFailure {
    /// Whether a failure may be kept for this attempt: true once.
    pub(crate) fn take(&self) -> bool {
        !self.0.swap(true, std::sync::atomic::Ordering::AcqRel)
    }
}

#[derive(Debug)]
struct Entry {
    source: Source,
    at: Stamp,
    request: FailedRequest,
}

/// The ring; see the module docs. The earliest failure is at the front.
#[derive(Debug)]
pub(crate) struct FailedRequests {
    entries: VecDeque<Entry>,
}

impl FailedRequests {
    pub(crate) const fn new() -> Self {
        Self {
            entries: VecDeque::new(),
        }
    }

    /// Keep `request`, which failed at `at`: in the place of the entry of
    /// its source, or of the oldest entry once the ring is full.
    pub(crate) fn put(&mut self, at: Stamp, request: FailedRequest) {
        let source = Source::of(request.peer.ip());
        if let Some(held) = self.entries.iter().position(|entry| entry.source == source) {
            self.entries.remove(held);
        } else if self.entries.len() >= FAILED_REQUESTS_KEPT {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry {
            source,
            at,
            request,
        });
    }

    /// Every stamp kept, for a clock lent later to date.
    pub(crate) fn stamps(&mut self) -> impl Iterator<Item = &mut Stamp> {
        self.entries.iter_mut().map(|entry| &mut entry.at)
    }

    /// One copy, as the row's elements, the earliest failure first.
    pub(crate) fn shown(&self) -> Vec<BACnetSCFailedConnectionRequest> {
        (self.entries.iter())
            .map(|entry| BACnetSCFailedConnectionRequest {
                timestamp: entry.at.shown(),
                peer_address: BACnetHostNPort::from_socket_addr(entry.request.peer),
                peer_vmac: entry.request.claimed.map(|(vmac, _)| vmac),
                peer_uuid: entry.request.claimed.map(|(_, uuid)| uuid),
                error: entry.request.failure.error,
                error_details: Some(entry.request.failure.details.to_owned()),
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "failed_requests_tests.rs"]
mod tests;
