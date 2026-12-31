//! The settings `BACnetServer.add_audit_reporter` gives a node's source
//! Audit Reporter, and the calls a node with one refuses (#2617).
//!
//! A target Reporter gets its settings from `configure_audit_reporters`. A
//! node's source Reporter, which reports what the node itself sends
//! (Clause 12.63.9), is in no such list, and neither a peer nor the program
//! can set its Audit_Level later, so it brings its settings as it is added.
//! The node's constructor fixes which
//! Reporter that is, and an added object can't be taken back, so a Reporter
//! that could not work is refused as it is added: the source without its
//! settings, and any other with them, whose Audit_Level nothing would audit
//! at (#2886).

use bacnet_types::bitstring::{AuditOperationFlags, BACnetPriorityFilter};
use bacnet_types::enums::AuditLevel;
use bacnet_types::primitives::ObjectIdentifier;
use pyo3::exceptions::PyValueError;

use super::*;

/// A Reporter's Audit_Level, Auditable_Operations and
/// Issue_Confirmed_Notifications, given as it is added.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ReporterSettings {
    pub(crate) level: AuditLevel,
    pub(crate) operations: AuditOperationFlags,
    pub(crate) confirmed: bool,
}

impl ReporterSettings {
    /// The Audit Reporter `instance`, named `name`, with these settings.
    pub(crate) fn reporter(self, instance: u32, name: &str) -> PyResult<AuditReporterObject> {
        let mut reporter = AuditReporterObject::new(instance, name).map_err(to_py_err)?;
        reporter
            .audit_reporter_mut()
            .ok_or_else(|| PyValueError::new_err("Audit Reporter lacks its capability"))?
            .configure(
                self.level,
                self.operations,
                self.confirmed,
                None,
                BACnetPriorityFilter::all(),
                None,
            )
            .map_err(to_py_err)?;
        Ok(reporter)
    }
}

/// Check that `source`, the Reporter a node's `source_audit_reporter` names,
/// is among the objects a start is about to take. The program can still add
/// it, so this waits for the start; its settings were checked as it was
/// added.
pub(super) fn check_source_added(
    pending: &[Box<dyn BACnetObject + Send>],
    source: Option<ObjectIdentifier>,
) -> PyResult<()> {
    let Some(source) = source else {
        return Ok(());
    };
    if pending
        .iter()
        .any(|object| object.object_identifier() == source)
    {
        return Ok(());
    }
    let instance = source.instance_number();
    Err(PyValueError::new_err(format!(
        "source_audit_reporter names Audit Reporter {instance}, which was not added: call \
         node.server.add_audit_reporter({instance}, name, audit_level=..., \
         auditable_operations=...) before start()"
    )))
}

impl BACnetServer {
    /// Refuse `call`, which configures target Audit, on a node with a source
    /// Reporter: the Device has one Audit recipient, the node's
    /// `audit_recipient`, so the Rust node takes no target Reporters beside
    /// it, and no call clears the configuration.
    pub(super) fn check_no_source_reporter(&self, call: &str) -> PyResult<()> {
        let Some(source) = self.source_reporter else {
            return Ok(());
        };
        Err(PyValueError::new_err(format!(
            "{call} is for target Audit, which a node with a source_audit_reporter (Audit \
             Reporter {}) can't have: its Device's one Audit recipient is the node's \
             audit_recipient",
            source.instance_number()
        )))
    }
}

#[pymethods]
impl BACnetServer {
    /// Add an Audit Reporter object to the server (before starting).
    ///
    /// A target Reporter is added by instance and name, and
    /// `configure_audit_reporters` gives it its settings. The Reporter a
    /// `BACnetNode`'s `source_audit_reporter` names needs `audit_level`
    /// ("none", "audit_config" or "audit_all") and `auditable_operations`
    /// (bit n for AuditOperation n) here, with
    /// `issue_confirmed_notifications` beside them; neither peers nor the
    /// program can change them later. ValueError for that Reporter without
    /// both, and for any other with one of the three.
    #[pyo3(signature = (
        instance, name, *,
        audit_level=None, auditable_operations=None, issue_confirmed_notifications=false
    ))]
    fn add_audit_reporter(
        &self,
        instance: u32,
        name: &str,
        audit_level: Option<&str>,
        auditable_operations: Option<&Bound<'_, PyAny>>,
        issue_confirmed_notifications: bool,
    ) -> PyResult<()> {
        let source = self.source_reporter.map(|source| source.instance_number());
        let reporter = match (audit_level, auditable_operations) {
            (Some(level), Some(operations)) if source == Some(instance) => ReporterSettings {
                level: reporter_audit_level(level)?,
                operations: crate::types::audit_operation_flags(
                    operations,
                    "auditable_operations",
                )?,
                confirmed: issue_confirmed_notifications,
            }
            .reporter(instance, name)?,
            _ if source == Some(instance) => {
                return Err(PyValueError::new_err(format!(
                    "Audit Reporter {instance} is the node's source_audit_reporter: give it \
                     audit_level and auditable_operations, which nothing can set later"
                )));
            }
            (None, None) if !issue_confirmed_notifications => {
                AuditReporterObject::new(instance, name).map_err(to_py_err)?
            }
            _ => {
                let whose = match source {
                    Some(source) => format!("this node's is Audit Reporter {source}"),
                    None => "this server has none".to_string(),
                };
                return Err(PyValueError::new_err(format!(
                    "audit_level, auditable_operations and issue_confirmed_notifications are \
                     for the Reporter a BACnetNode's source_audit_reporter names, and {whose}: \
                     configure_audit_reporters sets a target Reporter's"
                )));
            }
        };
        self.push_pending(Box::new(reporter))
    }
}
