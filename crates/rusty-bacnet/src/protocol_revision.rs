//! The `protocol_revision` keyword of `BACnetServer` and the endpoints
//! (#2846, #2847): the Protocol_Revision the device claims, one of the
//! stack's ladder, 22 unless given.
//!
//! The claim is checked where it is given, so each refusal is a ValueError
//! at the call that caused it: a revision off the ladder and a claim of 24
//! on a BACnet/SC link (#2852) at the constructor, and an object or
//! property a later revision added at its `add_*` call. Each message is the
//! Rust refusal's own, which names the revision to claim.

use bacnet_objects::property_metadata::check_revision;
use bacnet_objects::traits::BACnetObject;
use bacnet_types::enums::ObjectType;
use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};
use pyo3::exceptions::PyValueError;
use pyo3::{PyErr, PyResult};

fn refusal(error: RevisionError) -> PyErr {
    PyValueError::new_err(error.to_string())
}

/// The claim a constructor's `protocol_revision` keyword names, for a
/// device whose link is BACnet/SC when `secure_connect`.
pub(crate) fn parse(protocol_revision: u16, secure_connect: bool) -> PyResult<ProtocolRevision> {
    let claimed = ProtocolRevision::new(protocol_revision).map_err(refusal)?;
    if secure_connect {
        RevisionError::check_secure_connect(claimed).map_err(refusal)?;
    }
    Ok(claimed)
}

/// Refuse an object of `object_type` for a device claiming `claimed`,
/// before the object is built: a builder with storage calls this before it
/// opens a file.
pub(crate) fn check_type(claimed: ProtocolRevision, object_type: ObjectType) -> PyResult<()> {
    claimed.check_object_type(object_type).map_err(refusal)
}

/// Refuse `object` for a device claiming `claimed`: its type, or the first
/// of its property rows, that a later revision added.
pub(crate) fn check_object(claimed: ProtocolRevision, object: &dyn BACnetObject) -> PyResult<()> {
    check_revision(
        claimed,
        object.object_identifier().object_type(),
        &object.property_metadata(),
    )
    .map_err(refusal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(result: PyResult<ProtocolRevision>) -> String {
        pyo3::Python::initialize();
        let error = result.unwrap_err();
        pyo3::Python::attach(|py| {
            assert!(error.is_instance_of::<PyValueError>(py));
            error.value(py).to_string()
        })
    }

    #[test]
    fn the_keyword_takes_the_ladder_and_names_it_otherwise() {
        for step in ProtocolRevision::LADDER {
            assert_eq!(parse(step.get(), false).unwrap(), *step);
        }
        for off in [0, 1, 21, 25, 30, u16::MAX] {
            let text = message(parse(off, false));
            assert!(
                text.contains(&off.to_string()) && text.contains("22 23 24"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_secure_connect_link_stops_at_23() {
        assert_eq!(parse(22, true).unwrap(), ProtocolRevision::R22);
        assert_eq!(parse(23, true).unwrap(), ProtocolRevision::R23);
        let text = message(parse(24, true));
        assert!(text.contains("BACnet/SC") && text.contains("23"), "{text}");
        // Off the ladder comes first.
        assert!(message(parse(25, true)).contains("22 23 24"));
    }
}
