//! [`NodeCounters`]: a node's counters in one sample.

use bacnet_endpoint_core::seat::{ClientSeatCounters, ServerSeatCounters};

use super::PolicyCountersSnapshot;

/// One sample of a node's counters ([`Node::counters`](super::Node::counters)).
///
/// A request or an answer goes to the seat of the role it is for, and that
/// seat counts it; the classifier counts what no role took and what its own
/// full queues dropped. Each count saturates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct NodeCounters {
    /// What the node's classifier did with what no role took: policy
    /// outcomes, requests with no server to take them, answers no request
    /// holds, and what its full queues had no room for.
    pub classifier: PolicyCountersSnapshot,
    /// What the client's seat was handed, and what it dropped because the
    /// client had left its queue full.
    pub client_seat: ClientSeatCounters,
    /// What the server's seat was handed, what it dropped because the
    /// server had left its queue full, and the confirmed COV notifications
    /// the server acknowledged and dropped while no client was attached
    /// ([`ServerSeatCounters::unclaimed_cov_notifications`], #3029). All
    /// zero on a silent client.
    pub server_seat: ServerSeatCounters,
}
