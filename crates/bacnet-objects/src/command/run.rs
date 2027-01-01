//! What a Command, Channel or Timer object's run hands the server
//! (#2206): the writes it queued, and how one of them failed. Reached
//! through [`host`](crate::host).

use alloc::sync::Arc;
use alloc::vec::Vec;

use bacnet_types::constructed::BACnetActionCommand;
use bacnet_types::enums::Reliability;
use bacnet_types::primitives::ObjectIdentifier;

/// The writes a Present_Value write queued, for the server to make: a
/// Command object's selected list, or a Channel object's value for each of
/// its members. A Timer's transition queues one too, as a list of actions.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandRun {
    /// The commanding object; its generation guards every report back.
    pub source: ObjectIdentifier,
    /// The generation the write started.
    pub generation: u64,
    /// What the run writes.
    pub plan: RunPlan,
    /// The objects whose runs led to this one, outermost first. The object
    /// leaves it empty; the server fills it in when one run's write starts
    /// another, so a run that would start its own object again is caught.
    pub chain: Arc<[ObjectIdentifier]>,
}

/// What a [`CommandRun`] writes.
#[derive(Debug, Clone, PartialEq)]
pub enum RunPlan {
    /// A Command object's selected list: its commands, in the order they're
    /// made (Clause 12.10).
    Actions(Vec<BACnetActionCommand>),
    /// A Channel object's value and the members it goes to (Clause 12.53).
    Channel(crate::channel::ChannelDistribution),
}

/// Why a write a [`CommandRun`] made, or meant to make, failed. A Channel
/// reports the first failure of a run in its Reliability (Clause 12.53.9); a
/// Command keeps only whether each write succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteFailure {
    /// The target can't take the value as configured: the Channel can't
    /// coerce the value to the member's datatype, or the target says the
    /// object or property doesn't exist, or that it takes no value of this
    /// datatype.
    Configuration,
    /// The target turned the write down for another reason, or the run
    /// couldn't make it: it ended first, or the request couldn't be built or
    /// sent from here.
    Process,
    /// The target's device couldn't be reached: no binding for it, initiation
    /// disabled by DeviceCommunicationControl, or no answer to any attempt.
    Communication,
}

impl WriteFailure {
    /// The Reliability a Channel whose run failed this way reports.
    pub fn reliability(self) -> Reliability {
        match self {
            Self::Configuration => Reliability::CONFIGURATION_ERROR,
            Self::Process => Reliability::PROCESS_ERROR,
            Self::Communication => Reliability::COMMUNICATION_FAILURE,
        }
    }
}
