//! The parts of a write that need no device: command priorities
//! ([`Priority`]) and the analysis of what a write at a priority does
//! ([`Commandability`], [`effect`]).
//!
//! `bacnet-ops` re-exports these from its own `write` module, beside the
//! write calls, their policy and what they return.

mod command;
mod priority;

pub use command::{Commandability, Effect, Occupancy, commands, effect};
#[doc(hidden)]
pub use command::{elements, keeps_priorities};
pub use priority::{Priority, one_priority};
