//! The target writes a Staging object's stage change queues for the
//! server (Clause 12.62). Reached through [`host`](crate::host).

use alloc::vec::Vec;

use bacnet_types::primitives::ObjectIdentifier;

/// One server-owned local target mutation selected by a Staging transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagingTargetWrite {
    /// Local target object.
    pub object_identifier: ObjectIdentifier,
    /// Whether the target receives ACTIVE rather than INACTIVE.
    pub active: bool,
}

/// Guarded work emitted after a Staging source mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagingWritePlan {
    /// Staging source whose generation guards completion.
    pub source: ObjectIdentifier,
    /// Source generation that selected this work.
    pub generation: u64,
    /// BACnet priority used for every target write.
    pub priority: u8,
    /// Initialized local targets in configured order.
    pub writes: Vec<StagingTargetWrite>,
}
