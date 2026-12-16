//! The settings `BACnetServer.add_audit_reporter` gives a Reporter of its
//! own, and who may hold them (#2617).
//!
//! A target Reporter gets its settings from `configure_audit_reporters`. A
//! node's source Reporter, which reports what the node itself sends
//! (Clause 12.63.9), is in no such list, and neither a peer nor the program
//! can set its Audit_Level later, so it brings its settings as it is added,
//! as the endpoint classes' Reporters do. A Reporter that brings them and
//! isn't the source would state an Audit_Level at which nothing audits, so
//! it is refused (#2886).

use std::collections::BTreeSet;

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
    /// Read the three keywords: `None` when none was given. The level and
    /// the operations go together, and `issue_confirmed_notifications=True`
    /// needs both; ValueError names what is missing.
    fn parse(
        audit_level: Option<&str>,
        auditable_operations: Option<&Bound<'_, PyAny>>,
        confirmed: bool,
    ) -> PyResult<Option<Self>> {
        let missing = match (audit_level, auditable_operations) {
            (Some(level), Some(operations)) => {
                return Ok(Some(Self {
                    level: reporter_audit_level(level)?,
                    operations: reporter_auditable_operations(operations)?,
                    confirmed,
                }));
            }
            (Some(_), None) => "audit_level needs auditable_operations",
            (None, Some(_)) => "auditable_operations needs audit_level",
            (None, None) if confirmed => {
                "issue_confirmed_notifications needs audit_level and auditable_operations"
            }
            (None, None) => return Ok(None),
        };
        Err(PyValueError::new_err(format!(
            "{missing}: a Reporter's own settings are given together"
        )))
    }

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

/// Why `reporter` can't be both a Reporter with settings of its own and one
/// `configure_audit_reporters` names.
pub(super) fn configured_twice(reporter: ObjectIdentifier) -> PyErr {
    PyValueError::new_err(format!(
        "Audit Reporter {} has two sets of settings: add_audit_reporter gave it audit_level and \
         configure_audit_reporters names it. Leave audit_level and auditable_operations out of \
         add_audit_reporter for a target Reporter",
        reporter.instance_number()
    ))
}

/// Check the Reporters a start is about to take against `source`, the one a
/// node's `source_audit_reporter` names: it was added, with settings of its
/// own, and no other Reporter has them. `own` holds the Reporters added
/// with settings, some perhaps in an earlier run.
pub(super) fn check_source(
    pending: &[Box<dyn BACnetObject + Send>],
    own: &BTreeSet<ObjectIdentifier>,
    source: Option<ObjectIdentifier>,
) -> PyResult<()> {
    let added = |reporter: &ObjectIdentifier| {
        pending
            .iter()
            .any(|object| object.object_identifier() == *reporter)
    };
    if let Some(source) = source {
        let instance = source.instance_number();
        if !added(&source) {
            return Err(PyValueError::new_err(format!(
                "source_audit_reporter names Audit Reporter {instance}, which was not added: \
                 call node.server.add_audit_reporter({instance}, name, audit_level=..., \
                 auditable_operations=...) before start()"
            )));
        }
        if !own.contains(&source) {
            return Err(PyValueError::new_err(format!(
                "source_audit_reporter names Audit Reporter {instance}, which was added without \
                 audit_level and would record nothing: give add_audit_reporter audit_level and \
                 auditable_operations"
            )));
        }
    }
    match own
        .iter()
        .find(|reporter| Some(**reporter) != source && added(reporter))
    {
        Some(reporter) => Err(PyValueError::new_err(format!(
            "Audit Reporter {} was added with audit_level, which only the Reporter a \
             BACnetNode's source_audit_reporter names uses: leave it out and name the Reporter \
             in configure_audit_reporters, or make it the node's source",
            reporter.instance_number()
        ))),
        None => Ok(()),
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
    /// program can change them later. ValueError for a setting given without
    /// the others it needs, and for one `configure_audit_reporters` already
    /// names. A start refuses a Reporter with these settings that is not the
    /// node's source.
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
        let settings = ReporterSettings::parse(
            audit_level,
            auditable_operations,
            issue_confirmed_notifications,
        )?;
        let reporter = match settings {
            Some(settings) => settings.reporter(instance, name)?,
            None => AuditReporterObject::new(instance, name).map_err(to_py_err)?,
        };
        let identifier = reporter.object_identifier();
        self.admit_pending_with(
            (identifier.object_type(), instance, name),
            || Ok(()),
            || Ok(Box::new(reporter)),
            || {
                let mut audit = self.audit.locked();
                if settings.is_none() {
                    // One added with settings for an earlier run may be
                    // remembered.
                    audit.own_settings.remove(&identifier);
                    return Ok(());
                }
                if audit.configures(identifier) {
                    return Err(configured_twice(identifier));
                }
                audit.own_settings.insert(identifier);
                Ok(())
            },
        )
    }
}
