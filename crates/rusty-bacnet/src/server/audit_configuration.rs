use super::*;

use bacnet_types::bitstring::{AuditOperationFlags, BACnetPriorityFilter};
use bacnet_types::constructed::BACnetObjectSelector;
use bacnet_types::enums::{AuditLevel, ObjectType};
use bacnet_types::primitives::ObjectIdentifier;
use pyo3::exceptions::{PyOverflowError, PyTypeError, PyValueError};
use pyo3::types::{PyBool, PyDict, PyInt, PyList};

use crate::types::PyObjectType;

fn monitored_object_selectors(
    value: Option<&Bound<'_, PyAny>>,
) -> PyResult<Option<Vec<BACnetObjectSelector>>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let selectors = value
        .cast_exact::<PyList>()
        .map_err(|_| PyTypeError::new_err("monitored_objects must be a list or None"))?;
    selectors
        .iter()
        .enumerate()
        .map(|(index, selector)| {
            if selector.is_none() {
                Ok(BACnetObjectSelector::None)
            } else { match selector.extract::<PyObjectIdentifier>() { Ok(object) => {
                Ok(BACnetObjectSelector::Object(object.to_rust()))
            } _ => { match selector.extract::<PyObjectType>() { Ok(kind) => {
                Ok(BACnetObjectSelector::ObjectType(kind.to_rust()))
            } _ => {
                Err(PyTypeError::new_err(format!(
                    "monitored_objects[{index}] must be ObjectIdentifier, ObjectType, or None"
                )))
            }}}}}
        })
        .collect::<PyResult<Vec<_>>>()
        .map(Some)
}

fn priority_filter(value: Option<&Bound<'_, PyAny>>) -> PyResult<BACnetPriorityFilter> {
    let Some(value) = value else {
        return Ok(BACnetPriorityFilter::all());
    };
    if value.is_instance_of::<PyBool>() || !value.is_instance_of::<PyInt>() {
        return Err(PyTypeError::new_err(
            "audit_priority_filter must be an integer (not bool) or None",
        ));
    }
    let bits = value
        .extract::<u16>()
        .map_err(|_| PyOverflowError::new_err("audit_priority_filter must be in 0..=65535"))?;
    Ok(BACnetPriorityFilter::from_bits(bits))
}

fn instance_identifier(
    instance: &Bound<'_, PyAny>,
    name: &str,
    object_type: ObjectType,
) -> PyResult<ObjectIdentifier> {
    let invalid = || {
        PyValueError::new_err(format!(
            "{name} must be an integer in 0..=4194303 (not bool)"
        ))
    };
    if instance.is_instance_of::<PyBool>() || !instance.is_instance_of::<PyInt>() {
        return Err(invalid());
    }
    // Outside unsigned32 overflows (#1360); past 4194303 is out of range.
    let instance = instance.extract::<u32>().map_err(|_| {
        PyOverflowError::new_err(format!("{name} must be 0..=4294967295, got {instance}"))
    })?;
    ObjectIdentifier::new(object_type, instance).map_err(|_| invalid())
}

pub(super) fn pending_audit_log_index(
    objects: &[Box<dyn BACnetObject + Send>],
    object_id: ObjectIdentifier,
) -> PyResult<usize> {
    // Each identifier is kept once: `add_*` refuses a repeat (#2748).
    let index = objects
        .iter()
        .position(|object| object.object_identifier() == object_id)
        .ok_or_else(|| {
            PyValueError::new_err(format!(
                "no pending Audit Log object with instance {}",
                object_id.instance_number()
            ))
        })?;
    let object = &objects[index];
    if object.audit_log().is_none() {
        return Err(PyValueError::new_err(
            "selected Audit Log does not support Audit storage",
        ));
    }
    Ok(index)
}

pub(super) fn pending_audit_reporter_index(
    objects: &[Box<dyn BACnetObject + Send>],
    object_id: ObjectIdentifier,
) -> PyResult<usize> {
    // Each identifier is kept once: `add_*` refuses a repeat (#2748).
    let index = objects
        .iter()
        .position(|object| object.object_identifier() == object_id)
        .ok_or_else(|| {
            PyValueError::new_err(format!(
                "no pending Audit Reporter object with instance {}",
                object_id.instance_number()
            ))
        })?;
    let object = &objects[index];
    if object.audit_reporter().is_none() {
        return Err(PyValueError::new_err(
            "selected object does not support the Audit Reporter capability",
        ));
    }
    Ok(index)
}

/// A server's Audit configuration: the server's, not a run's (#2617). Each
/// start reads all of it at one point, as it takes the registrations and
/// under the same lock, so a call made before that point applies to the
/// run and one made after it is refused until the run ends.
#[derive(Clone, Default)]
pub(crate) struct AuditSettings {
    pub(super) notification_sink: Option<AuditNotificationSink>,
    pub(super) reporters: Option<server::AuditReportersConfig>,
    /// The settings `configure_audit_reporters` gave its Reporters, which
    /// each start gives them again: the Reporters added after a stop are
    /// new objects.
    pub(super) reporter_configs: Vec<ReporterConfiguration>,
    /// The Reporters `add_audit_reporter` last added with settings of their
    /// own, for a node's source Audit. Changed with the registrations, under
    /// their lock; one that a run took stays here until it is added again.
    pub(super) own_settings: std::collections::BTreeSet<ObjectIdentifier>,
    /// The parents `configure_audit_log_parent` gave Audit Logs, by log,
    /// which each start gives them again, as for the Reporters.
    pub(super) log_parents:
        std::collections::BTreeMap<ObjectIdentifier, BACnetDeviceObjectReference>,
    pub(super) recipient: Option<bacnet_types::constructed::BACnetRecipient>,
    /// The Device's Audit_Level and Auditable_Operations, set beside the
    /// recipient (`configure_audit_recipient`, #2960).
    pub(super) recipient_policy: bacnet_objects::audit::ObjectAuditPolicy,
    pub(super) device_bindings: std::collections::BTreeMap<u32, server::DeviceBinding>,
}

impl AuditSettings {
    /// Whether `configure_audit_reporters` named `reporter`.
    pub(super) fn configures(&self, reporter: ObjectIdentifier) -> bool {
        self.reporter_configs
            .iter()
            .any(|config| config.identifier == reporter)
    }
}

/// Owned pre-start configuration; request authorization never enters Python.
#[derive(Clone, Copy)]
pub(super) struct AuditNotificationSink {
    pub object_id: ObjectIdentifier,
    pub allow_all: bool,
}

impl AuditNotificationSink {
    pub(super) fn validate(&self, objects: &[Box<dyn BACnetObject + Send>]) -> PyResult<()> {
        pending_audit_log_index(objects, self.object_id).map(|_| ())
    }
}

impl BACnetServer {
    /// Refuse a change to the Audit configuration while a start holds it or
    /// the server runs. Between runs it may change, and what was given
    /// stays in force for the next start (lead decision, 2026-12-15).
    fn check_forwarding_configuration(&self) -> PyResult<()> {
        if self.start_in_flight.load(Ordering::Acquire) || self.started.load(Ordering::Acquire) {
            return Err(already_started(
                "cannot configure bindings or Audit settings while start() is in progress or \
                 the server runs",
            ));
        }
        Ok(())
    }
}

/// Give the selected Reporters among `pending` their settings: each is
/// checked before any changes. Called by `configure_audit_reporters` and
/// again by each start, for the Reporters added since the last run.
pub(super) fn apply_reporters(
    pending: &mut [Box<dyn BACnetObject + Send>],
    configs: &[ReporterConfiguration],
) -> PyResult<()> {
    let indices = configs
        .iter()
        .map(|value| pending_audit_reporter_index(pending, value.identifier))
        .collect::<PyResult<Vec<_>>>()?;
    for index in &indices {
        pending[*index]
            .audit_reporter_mut()
            .ok_or_else(|| {
                PyValueError::new_err("selected object lacks concrete Reporter authority")
            })?
            .validate_installation()
            .map_err(to_py_err)?;
    }
    for (config, index) in configs.iter().zip(indices) {
        pending[index]
            .audit_reporter_mut()
            .ok_or_else(|| {
                PyValueError::new_err("selected object lacks concrete Reporter authority")
            })?
            .configure(
                config.level,
                config.operations,
                config.confirmed,
                config.selectors.clone(),
                config.priorities,
                config.maximum_send_delay,
            )
            .map_err(to_py_err)?;
    }
    Ok(())
}

/// Give each Audit Log among `pending` the parent configured for it, if
/// any: a log not added again since the last run keeps its entry for a
/// later one.
pub(super) fn apply_audit_log_parents(
    pending: &mut [Box<dyn BACnetObject + Send>],
    parents: &std::collections::BTreeMap<ObjectIdentifier, BACnetDeviceObjectReference>,
) -> PyResult<()> {
    for object in pending.iter_mut() {
        let Some(parent) = parents.get(&object.object_identifier()) else {
            continue;
        };
        if let Some(log) = object.audit_log_mut() {
            log.set_parent(parent.clone()).map_err(to_py_err)?;
        }
    }
    Ok(())
}

#[pymethods]
impl BACnetServer {
    /// Configure one through 64 registered target Reporters before start().
    /// Each dict owns one complete configuration; the entire list is validated
    /// before any pending object changes. A later valid call replaces the set.
    fn configure_audit_reporters(&mut self, reporters: &Bound<'_, PyAny>) -> PyResult<()> {
        let configs = parse_reporters(reporters)?;
        let identities = configs.iter().map(|value| value.identifier).collect();
        let mut pending = self.lock_pending();
        self.check_forwarding_configuration()?;
        let mut audit = self.audit.locked();
        // A Reporter with settings of its own is a node's source, not a
        // target; one only an earlier run had is refused as not added.
        let twice = configs
            .iter()
            .map(|config| config.identifier)
            .find(|reporter| {
                audit.own_settings.contains(reporter)
                    && pending_audit_reporter_index(&pending, *reporter).is_ok()
            });
        if let Some(reporter) = twice {
            return Err(super::reporter_settings::configured_twice(reporter));
        }
        apply_reporters(&mut pending, &configs)?;
        audit.reporters = Some(server::AuditReportersConfig {
            reporters: identities,
        });
        // Kept for each later start, which gives the Reporters added again
        // after a stop the same settings.
        audit.reporter_configs = configs;
        Ok(())
    }

    /// Provision the Device-owned target recipient before startup. The input is
    /// copied; live changes use the Device property and notify both destinations.
    ///
    /// The Device serves Audit_Level and Auditable_Operations beside the
    /// recipient (#2960). `audit_level` and `auditable_operations` take the
    /// forms `add_analog_value` takes; each left out keeps its default:
    /// `"default"`, which inherits the Reporter's level, and every operation
    /// but READ, NOTIFICATION and SUBSCRIPTION.
    #[pyo3(signature = (recipient, *, audit_level=None, auditable_operations=None))]
    fn configure_audit_recipient(
        &mut self,
        recipient: &Bound<'_, PyAny>,
        audit_level: Option<&str>,
        auditable_operations: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        let value = crate::types::audit_recipient_from_py(recipient, "recipient")?;
        let policy = crate::object_audit_policy::parse(audit_level, auditable_operations, None)?;
        self.validate_audit_recipient_input(&value)?;
        // Under the registrations' lock, as a start takes the configuration.
        let _pending = self.lock_pending();
        self.check_forwarding_configuration()?;
        let mut audit = self.audit.locked();
        audit.recipient = Some(value);
        audit.recipient_policy = policy;
        Ok(())
    }

    /// Add one direct B/IP (IPv4) Device binding before start(), using IPv4:port or six hex bytes.
    /// Duplicate Device identifiers are rejected, never overwritten. No routed bindings.
    #[pyo3(signature = (device_instance, address))]
    fn add_device_binding(
        &mut self,
        device_instance: &Bound<'_, PyAny>,
        address: &str,
    ) -> PyResult<()> {
        let device = instance_identifier(device_instance, "device_instance", ObjectType::DEVICE)?;
        let mac = crate::types::parse_address(address)?;
        let _pending = self.lock_pending();
        self.check_forwarding_configuration()?;
        if self.transport_type != "bip" {
            return Err(PyValueError::new_err(
                "device bindings require BACnetServer transport='bip' (IPv4)",
            ));
        }
        if mac.len() != 6 {
            return Err(PyValueError::new_err(
                "B/IP device binding address must encode exactly 6 bytes (IPv4 and port)",
            ));
        }
        let binding = server::DeviceBinding::local(device, mac)
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let mut audit = self.audit.locked();
        if audit
            .device_bindings
            .contains_key(&device.instance_number())
        {
            return Err(PyValueError::new_err(
                "duplicate configured Device identifier",
            ));
        }
        audit
            .device_bindings
            .insert(device.instance_number(), binding);
        Ok(())
    }

    /// Set a registered Audit Log's parent before start(). Valid calls replace the previous parent.
    /// Invalid/missing/duplicate local instances leave the registered object unchanged.
    #[pyo3(signature = (instance, *, parent_device_instance, parent_audit_log_instance))]
    fn configure_audit_log_parent(
        &mut self,
        instance: &Bound<'_, PyAny>,
        parent_device_instance: &Bound<'_, PyAny>,
        parent_audit_log_instance: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let object_id = instance_identifier(instance, "instance", ObjectType::AUDIT_LOG)?;
        let device = instance_identifier(
            parent_device_instance,
            "parent_device_instance",
            ObjectType::DEVICE,
        )?;
        let parent_log = instance_identifier(
            parent_audit_log_instance,
            "parent_audit_log_instance",
            ObjectType::AUDIT_LOG,
        )?;
        if device.instance_number() == self.device_instance {
            return Err(PyValueError::new_err("parent Device must be remote"));
        }
        let parent = BACnetDeviceObjectReference {
            device_identifier: Some(device),
            object_identifier: parent_log,
        };
        let mut pending = self.lock_pending();
        self.check_forwarding_configuration()?;
        let index = pending_audit_log_index(&pending, object_id)?;
        pending[index]
            .audit_log_mut()
            .map_or_else(
                || Err(bacnet_objects::traits::not_supported()),
                |log| log.set_parent(parent.clone()),
            )
            .map_err(to_py_err)?;
        // Kept for each later start, which gives the log the same parent
        // when it is added again after a stop.
        self.audit.locked().log_parents.insert(object_id, parent);
        Ok(())
    }

    /// Select one registered Audit Log before start(), with an explicit static policy.
    ///
    /// policy must be 'deny_all' or 'allow_all'. Unconfigured servers deny receipt.
    /// This is transport admission only: payload identities remain peer-reported.
    /// Invalid configuration raises ValueError without replacing the previous choice.
    /// A running server raises RuntimeError; no runtime policy mutation is supported.
    #[pyo3(signature = (instance, *, policy))]
    fn configure_audit_notification_sink(
        &mut self,
        instance: &Bound<'_, PyAny>,
        policy: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let object_id = instance_identifier(instance, "instance", ObjectType::AUDIT_LOG)?;
        let invalid_policy = || PyValueError::new_err("policy must be 'deny_all' or 'allow_all'");
        let allow_all = match policy.extract::<&str>().map_err(|_| invalid_policy())? {
            "deny_all" => false,
            "allow_all" => true,
            _ => return Err(invalid_policy()),
        };
        let sink = AuditNotificationSink {
            object_id,
            allow_all,
        };
        let objects = self.lock_pending();
        self.check_start_not_in_flight()?;
        if self.started.load(Ordering::Acquire) {
            return Err(already_started(
                "cannot configure Audit receipt after start() — server is already running",
            ));
        }
        sink.validate(&objects)?;
        self.audit.locked().notification_sink = Some(sink);
        Ok(())
    }
}

impl BACnetServer {
    pub(super) fn validate_audit_recipient_input(
        &self,
        recipient: &bacnet_types::constructed::BACnetRecipient,
    ) -> PyResult<()> {
        let broadcast = if self.transport_type == "bip" {
            Some(
                self.broadcast_address
                    .parse::<std::net::Ipv4Addr>()
                    .map_err(|_| PyValueError::new_err("invalid configured broadcast address"))?,
            )
        } else {
            None
        };
        validate_audit_recipient(recipient, self.device_instance, broadcast, "recipient")
    }
}

/// Check a Device's Audit recipient before start: a concrete remote Device,
/// or, on B/IP (`bip_broadcast` is the link's broadcast address), a direct
/// unicast IPv4 address. Shared by the server and the B/IP endpoint (#2348);
/// `name` is the keyword the ValueError names.
pub(crate) fn validate_audit_recipient(
    recipient: &bacnet_types::constructed::BACnetRecipient,
    device_instance: u32,
    bip_broadcast: Option<std::net::Ipv4Addr>,
    name: &str,
) -> PyResult<()> {
    use bacnet_types::constructed::BACnetRecipient;
    match recipient {
        BACnetRecipient::Device(device)
            if device.object_type() == ObjectType::DEVICE
                && device.instance_number() < ObjectIdentifier::MAX_INSTANCE
                && device.instance_number() != device_instance =>
        {
            Ok(())
        }
        // Network zero, or a network numbered 1 to 65534: the server
        // takes an address on its own network's number as local once it
        // knows that number, and one it does not name yet starts
        // unresolved (#1460).
        BACnetRecipient::Address(address)
            if bip_broadcast.is_some_and(|broadcast| {
                address.network_number != u16::MAX
                    && bacnet_server::host::valid_bip_audit_address(
                        &bacnet_types::constructed::BACnetAddress {
                            network_number: 0,
                            mac_address: address.mac_address.clone(),
                        },
                    )
                    && address.mac_address.as_slice()[..4] != broadcast.octets()
            }) =>
        {
            Ok(())
        }
        _ => Err(PyValueError::new_err(format!(
            "{name} must be a concrete remote Device or a supported direct unicast B/IP address"
        ))),
    }
}

/// A Reporter's `audit_level` keyword: "none", "audit_config" or
/// "audit_all". Shared with the B/IP endpoint's `add_audit_reporter`.
pub(crate) fn reporter_audit_level(value: &str) -> PyResult<AuditLevel> {
    match value {
        "none" => Ok(AuditLevel::NONE),
        "audit_config" => Ok(AuditLevel::AUDIT_CONFIG),
        "audit_all" => Ok(AuditLevel::AUDIT_ALL),
        _ => Err(PyValueError::new_err(
            "audit_level must be 'none', 'audit_config', or 'audit_all'",
        )),
    }
}

/// A Reporter's `auditable_operations` keyword: an unsigned64 bit mask, bit
/// n for AuditOperation n. Shared with the B/IP endpoint's
/// `add_audit_reporter`.
pub(crate) fn reporter_auditable_operations(
    operations: &Bound<'_, PyAny>,
) -> PyResult<AuditOperationFlags> {
    if operations.is_instance_of::<PyBool>() || !operations.is_instance_of::<PyInt>() {
        return Err(PyTypeError::new_err(
            "auditable_operations must be an integer (not bool)",
        ));
    }
    let bits = operations.extract::<u64>().map_err(|_| {
        PyOverflowError::new_err("auditable_operations must be in 0..=18446744073709551615")
    })?;
    AuditOperationFlags::from_bits(bits).map_err(|error| PyValueError::new_err(error.to_string()))
}

/// One Reporter's settings, as `configure_audit_reporters` takes them.
#[derive(Clone)]
pub(super) struct ReporterConfiguration {
    identifier: ObjectIdentifier,
    level: AuditLevel,
    operations: AuditOperationFlags,
    confirmed: bool,
    selectors: Option<Vec<BACnetObjectSelector>>,
    priorities: BACnetPriorityFilter,
    maximum_send_delay: Option<bacnet_objects::audit::AuditSendDelay>,
}

fn parse_reporters(value: &Bound<'_, PyAny>) -> PyResult<Vec<ReporterConfiguration>> {
    let values = value
        .cast_exact::<PyList>()
        .map_err(|_| PyTypeError::new_err("reporters must be a list of configuration dicts"))?;
    if !(1..=64).contains(&values.len()) {
        return Err(PyValueError::new_err(
            "configure one through 64 target Audit Reporters",
        ));
    }
    let mut result = Vec::with_capacity(values.len());
    for value in values.iter() {
        let config = value
            .cast_exact::<PyDict>()
            .map_err(|_| PyTypeError::new_err("each Reporter configuration must be a dict"))?;
        for key in config.keys() {
            if !matches!(
                key.extract::<&str>()?,
                "instance"
                    | "audit_level"
                    | "auditable_operations"
                    | "issue_confirmed_notifications"
                    | "monitored_objects"
                    | "audit_priority_filter"
                    | "maximum_send_delay"
            ) {
                return Err(PyValueError::new_err(
                    "unknown Reporter configuration field",
                ));
            }
        }
        let required = |name| {
            config
                .get_item(name)?
                .ok_or_else(|| PyValueError::new_err(format!("missing Reporter field: {name}")))
        };
        let identifier = instance_identifier(
            &required("instance")?,
            "instance",
            ObjectType::AUDIT_REPORTER,
        )?;
        if identifier.instance_number() == ObjectIdentifier::MAX_INSTANCE {
            return Err(PyValueError::new_err(
                "Reporter instance must be concrete (0..=4194302)",
            ));
        }
        let level = reporter_audit_level(required("audit_level")?.extract::<&str>()?)?;
        let operations = reporter_auditable_operations(&required("auditable_operations")?)?;
        let confirmed = required("issue_confirmed_notifications")?;
        if !confirmed.is_instance_of::<PyBool>() {
            return Err(PyTypeError::new_err(
                "issue_confirmed_notifications must be bool",
            ));
        }
        let selectors = config
            .get_item("monitored_objects")?
            .filter(|value| !value.is_none());
        let priorities = config
            .get_item("audit_priority_filter")?
            .filter(|value| !value.is_none());
        let maximum_send_delay = config
            .get_item("maximum_send_delay")?
            .filter(|v| !v.is_none())
            .map(|v| {
                if v.is_instance_of::<PyBool>() || !v.is_instance_of::<PyInt>() {
                    return Err(PyTypeError::new_err(
                        "maximum_send_delay must be an integer (not bool) or None",
                    ));
                }
                // Outside unsigned32 overflows; past 3600 is out of range.
                let seconds = v.extract::<u32>().map_err(|_| {
                    PyOverflowError::new_err("maximum_send_delay must be in 0..=3600")
                })?;
                bacnet_objects::audit::AuditSendDelay::new(seconds)
                    .map_err(|_| PyValueError::new_err("maximum_send_delay must be in 0..=3600"))
            })
            .transpose()?;
        result.push(ReporterConfiguration {
            identifier,
            level,
            operations,
            confirmed: confirmed.extract()?,
            selectors: monitored_object_selectors(selectors.as_ref())?,
            priorities: priority_filter(priorities.as_ref())?,
            maximum_send_delay,
        });
    }
    result.sort_by_key(|value| value.identifier.instance_number());
    if result
        .windows(2)
        .any(|pair| pair[0].identifier == pair[1].identifier)
    {
        return Err(PyValueError::new_err(
            "duplicate target Audit Reporter instance",
        ));
    }
    Ok(result)
}
