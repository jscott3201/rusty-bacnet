//! The endpoints' own registrations (#2617): what `add_*` keeps for each
//! start, and the keywords only the endpoint classes take. The identity and
//! lifecycle helpers they share with `BACnetNode` are in [`crate::node`].
//!
//! Constructors validate configuration values without I/O. Admitted async
//! preparation performs TLS/file/serial setup and reports setup errors through
//! the startup Future. No post-start configuration mutation is exposed.

use bacnet_endpoint::identity::DeviceIdentity;
use bacnet_objects::traits::BACnetObject;
use bacnet_types::bitstring::{AuditOperationFlags, BACnetPriorityFilter};
use bacnet_types::constructed::ReadAccessSpecification;
use bacnet_types::enums::ObjectType;
use bacnet_types::enums::{AuditLevel, Segmentation};
use pyo3::PyResult;
use pyo3::exceptions::PyValueError;

use crate::errors::to_py_err;
use crate::group_members;
use crate::point_registration::{Registration, Storage, admit};
use crate::types::{PyReadAccessSpec, PySegmentation};

/// Validate the server's read work limit (#1250): the result rows one
/// ReadProperty or ReadPropertyMultiple may expand, a Group's member rows
/// included, which the full server's ReadPropertyMultiple budget carries
/// (#2617).
///
/// Zero is a ValueError here, at construction, as the server's start would
/// refuse a budget of none.
pub(crate) fn parse_read_work_limit(read_work_limit: usize) -> PyResult<usize> {
    if read_work_limit == 0 {
        return Err(PyValueError::new_err(
            "read_work_limit must be greater than zero",
        ));
    }
    Ok(read_work_limit)
}

/// Map an optional segmentation override (default: SEGMENTED_BOTH, the
/// identity's default, which both of the endpoint's roles follow, #2617).
pub(crate) fn parse_segmentation(segmentation: Option<PySegmentation>) -> Segmentation {
    segmentation
        .map(|s| s.to_rust())
        .unwrap_or(Segmentation::SEGMENTED_BOTH)
}

// ---------------------------------------------------------------------------
// Rebuildable pending registrations, owned by the private lifecycle gate
// ---------------------------------------------------------------------------
// Registrations stay in the admitted worker until startup publishes or cleanup
// settles. Boxes are built fresh; failed/cancelled attempts restore the params
// only after releasing the corresponding resources.

/// Pending object parameters: one entry per pre-start `add_*` call.
///
/// `Clone` so a failed/cancelled start restores the exact registration set
/// for retry. Built into boxes at start time; the `add_*` call builds one
/// first, so a bad registration fails there. A point is the shape
/// `BACnetServer` registers and builds too (#2711, [`crate::point_registration`]).
#[derive(Clone, Debug)]
pub(crate) enum PendingObject {
    /// One of the nine point builders' registrations.
    Point(Registration),
    Group {
        instance: u32,
        name: String,
        members: Vec<ReadAccessSpecification>,
    },
    /// An endpoint's Audit Reporter, configured once here: peers can't
    /// write it through an endpoint (#2348).
    AuditReporter {
        instance: u32,
        name: String,
        level: AuditLevel,
        operations: AuditOperationFlags,
        confirmed: bool,
    },
}

mod pending_build;

/// Admit a registration under the same lock that seals registrations at
/// startup, against the Device, its declared Network Ports and the pending
/// set, then keep it. Every kind passes through [`admit`], so a point is
/// checked as `BACnetServer` checks it, in the same order (#2711). The
/// object built here only proves the registration; start builds it again.
pub(super) fn register_pending<S>(
    lifecycle: &crate::node::Lifecycle<S, PendingObject>,
    identity: &DeviceIdentity,
    candidate: PendingObject,
) -> PyResult<()> {
    let ports: Vec<(u32, String)> = identity
        .network_ports()
        .iter()
        .map(|port| (port.instance, port.object_name()))
        .collect();
    lifecycle
        .with_open_registrations(|objects| {
            let device = (ObjectType::DEVICE, identity.instance(), identity.name());
            let ports = ports
                .iter()
                .map(|(instance, name)| (ObjectType::NETWORK_PORT, *instance, name.as_str()));
            let kept = objects.iter().map(PendingObject::identity);
            admit(
                candidate.identity(),
                std::iter::once(device).chain(ports).chain(kept),
                || candidate.check(),
                || candidate.build(),
            )?;
            objects.push(candidate);
            Ok(())
        })
        .ok_or_else(|| {
            // Registrations are sealed from the start until the close ends:
            // a call only an unstarted endpoint takes (#2819).
            crate::errors::lifecycle_error(
                bacnet_types::error::Lifecycle::AlreadyStarted,
                "cannot add objects while endpoint is starting, running, or stopping",
            )
        })?
}

/// Builds boxes from borrowed params (params retained on error).
pub(crate) fn build_pending_boxes(
    params: &[PendingObject],
) -> PyResult<Vec<Box<dyn BACnetObject>>> {
    params.iter().map(PendingObject::build).collect()
}

/// Capture a Group's member specifications for validation at registration
/// and reconstruction on startup through the shared [`crate::group_members`] builder.
pub(crate) fn pending_group(
    instance: u32,
    name: &str,
    members: Option<Vec<PyReadAccessSpec>>,
) -> PendingObject {
    let members = group_members::members(members);
    PendingObject::Group {
        instance,
        name: name.to_string(),
        members,
    }
}
