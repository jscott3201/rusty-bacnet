//! Required-payload admission, deliberately separate from generic wire syntax.
use super::{ScFunction, ScMessage};

/// Whether `msg` is an Encapsulated-NPDU with no NPDU in it.
pub fn missing_npdu_payload(msg: &ScMessage) -> bool {
    msg.function == ScFunction::EncapsulatedNpdu && msg.payload.is_empty()
}
