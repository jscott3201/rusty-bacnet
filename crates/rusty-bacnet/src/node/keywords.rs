//! What `BACnetNode`'s constructors take besides their link's keywords
//! (#2617, design note §8.2): the Device keywords, `BACnetServer`'s server
//! keywords and `BACnetClient`'s high-level ones, and the rule that a
//! silent node takes neither a Device keyword nor a server keyword.
//!
//! A keyword with a default is read as a [`Given`], so a silent node can
//! refuse one given its default value too: the refusal says the keyword
//! has nothing to act on, whatever its value.

use bacnet_types::primitives::ObjectIdentifier;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use super::class::NodeDevice;
use super::links::NodeLink;
use super::source_audit::{BindingAddress, SourceAuditKeywords};
use crate::mutation_policy::MutationSetting;
use crate::types::{PyObjectIdentifier, PySegmentation};

/// A keyword's value, and whether the caller gave it. Its default is
/// [`Given::unset`].
#[derive(Clone, Debug)]
pub(crate) struct Given<T> {
    pub(crate) value: T,
    pub(crate) given: bool,
}

impl<T> Given<T> {
    /// The default, `value`, for a keyword the caller left out.
    pub(crate) fn unset(value: T) -> Self {
        Self {
            value,
            given: false,
        }
    }
}

impl<'a, 'py, T: FromPyObject<'a, 'py>> FromPyObject<'a, 'py> for Given<T> {
    type Error = T::Error;

    fn extract(value: Borrowed<'a, 'py, PyAny>) -> Result<Self, Self::Error> {
        T::extract(value).map(|value| Self { value, given: true })
    }
}

/// `mutation_policy`, read as `BACnetServer` reads it.
pub(crate) fn mutation_policy(value: &Bound<'_, PyAny>) -> PyResult<Given<MutationSetting>> {
    crate::mutation_policy::parse(value).map(|value| Given { value, given: true })
}

/// Whether the node has a Device: `device_instance`, or `silent=True` for
/// none. Exactly one of the two, else ValueError.
pub(crate) fn device_instance(device_instance: Option<u32>, silent: bool) -> PyResult<Option<u32>> {
    match (device_instance, silent) {
        (Some(instance), false) => Ok(Some(instance)),
        (None, true) => Ok(None),
        (None, false) => Err(PyValueError::new_err(
            "give a device_instance for a node with a Device, or silent=True for a node with \
             none",
        )),
        (Some(_), true) => Err(PyValueError::new_err(
            "a silent node has no Device: give device_instance or silent=True, not both",
        )),
    }
}

/// Refuse the first of `given`, keywords a silent node has no use for:
/// they describe its Device, or (`server`) configure its server.
pub(crate) fn refuse_on_silent(given: &[(&str, bool)], server: bool) -> PyResult<()> {
    match given.iter().find(|(_, given)| *given) {
        None => Ok(()),
        Some((name, _)) => Err(PyValueError::new_err(if server {
            format!("{name} configures the node's server, and a silent node (silent=True) has none")
        } else {
            format!("{name} describes the node's Device, and a silent node (silent=True) has none")
        })),
    }
}

/// The client keywords, `BACnetClient`'s high-level ones, read.
pub(crate) struct ClientKeywords {
    pub(crate) seat: crate::client::SeatSettings,
    pub(crate) accept_complex_ack_for_simple_services: bool,
}

impl ClientKeywords {
    /// Read them as `BACnetClient()` does.
    pub(crate) fn parse(
        write_policy: Option<PyRef<'_, crate::high_level::PyWritePolicy>>,
        resolve_scope: Option<&Bound<'_, PyAny>>,
        accept_complex_ack_for_simple_services: bool,
        (watch_lifetime_ms, watch_poll_interval_ms, watch_subscribe): (u64, u64, bool),
    ) -> PyResult<Self> {
        Ok(Self {
            seat: crate::client::SeatSettings {
                write_policy: write_policy.map_or_else(Default::default, |policy| policy.0),
                resolve_scope: crate::high_level::resolve_scope_arg(resolve_scope)?,
                watch_settings: Some(crate::high_level::client_settings(
                    watch_lifetime_ms,
                    watch_poll_interval_ms,
                    watch_subscribe,
                )?),
            },
            accept_complex_ack_for_simple_services,
        })
    }
}

/// The request keywords both kinds of node take: the client's requests
/// and, on a node with a Device, the server's confirmed notifications.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RequestKeywords {
    pub(crate) apdu_timeout_ms: u64,
    pub(crate) apdu_retries: u8,
    pub(crate) apdu_segment_timeout_ms: u64,
    pub(crate) min_request_interval_ms: u64,
    pub(crate) queue_capacity: usize,
    pub(crate) max_apdu: u16,
}

impl RequestKeywords {
    /// Check them as `BACnetClient()` does.
    pub(crate) fn parse(self) -> PyResult<Self> {
        if self.queue_capacity == 0 {
            return Err(PyValueError::new_err(
                "queue_capacity must be greater than zero",
            ));
        }
        Ok(Self {
            apdu_timeout_ms: crate::client::parse_apdu_timeout_ms(self.apdu_timeout_ms)?,
            min_request_interval_ms: crate::client::parse_min_request_interval_ms(
                self.min_request_interval_ms,
            )?,
            ..self
        })
    }

    /// What only a silent node's settings must hold: an APDU the client can
    /// receive of at least 50 octets, the least a request can state, and a
    /// segment timeout. On a node with a Device the identity is held to both.
    pub(crate) fn check_silent(&self) -> PyResult<()> {
        let least = bacnet_encoding::apdu::MINIMUM_MESSAGE_SIZE;
        if self.max_apdu < least {
            return Err(PyValueError::new_err(format!(
                "max_apdu must be at least {least}, got {}",
                self.max_apdu
            )));
        }
        self.settings(true)
            .validate()
            .map_err(|error| PyValueError::new_err(error.to_string()))
    }

    /// The node's request settings: on a silent node with the segment
    /// timeout, which a node with a Device takes from its identity.
    pub(crate) fn settings(&self, silent: bool) -> bacnet_endpoint::RequestSettings {
        use std::time::Duration;
        let settings = bacnet_endpoint::RequestSettings::new()
            .with_apdu_timeout(Duration::from_millis(self.apdu_timeout_ms))
            .with_apdu_retries(self.apdu_retries)
            .with_min_request_interval(Duration::from_millis(self.min_request_interval_ms));
        if silent {
            settings.with_segment_timeout(Duration::from_millis(self.apdu_segment_timeout_ms))
        } else {
            settings
        }
    }
}

/// The Device keywords as given.
pub(crate) struct DeviceKeywords<'a, 'py> {
    pub(crate) device_name: Given<String>,
    pub(crate) vendor_id: Given<u16>,
    pub(crate) device_uuid: Option<Vec<u8>>,
    pub(crate) network_number: Given<u32>,
    pub(crate) network_port_instance: Given<u32>,
    pub(crate) registered_network_port: Option<u32>,
    pub(crate) segmentation_supported: Given<PySegmentation>,
    pub(crate) protocol_revision: Given<i128>,
    pub(crate) device_storage_path: Option<String>,
    pub(crate) source_audit_reporter: Option<PyObjectIdentifier>,
    pub(crate) audit_recipient: Option<&'a Bound<'py, PyAny>>,
    pub(crate) audit_device_bindings: Option<Vec<(PyObjectIdentifier, BindingAddress)>>,
}

impl DeviceKeywords<'_, '_> {
    /// Which were given, by name, for a silent node's refusal.
    pub(super) fn given(&self) -> [(&'static str, bool); 12] {
        [
            ("device_name", self.device_name.given),
            ("vendor_id", self.vendor_id.given),
            ("device_uuid", self.device_uuid.is_some()),
            ("network_number", self.network_number.given),
            ("network_port_instance", self.network_port_instance.given),
            (
                "registered_network_port",
                self.registered_network_port.is_some(),
            ),
            ("segmentation_supported", self.segmentation_supported.given),
            ("protocol_revision", self.protocol_revision.given),
            ("device_storage_path", self.device_storage_path.is_some()),
            (
                "source_audit_reporter",
                self.source_audit_reporter.is_some(),
            ),
            ("audit_recipient", self.audit_recipient.is_some()),
            (
                "audit_device_bindings",
                self.audit_device_bindings.is_some(),
            ),
        ]
    }

    /// The node's Device on `link`, whose own UUID it takes where the link
    /// has one, `decides_mutations` saying whether its
    /// server's policy decides writes, as a source Audit Reporter needs.
    pub(super) fn parse(
        self,
        instance: u32,
        link: &NodeLink,
        requests: &RequestKeywords,
        decides_mutations: bool,
    ) -> PyResult<NodeDevice> {
        link.check_port_keywords(&[
            ("network_number", self.network_number.given),
            ("network_port_instance", self.network_port_instance.given),
            (
                "registered_network_port",
                self.registered_network_port.is_some(),
            ),
        ])?;
        let uuid = match link.device_uuid() {
            Some(uuid) => uuid,
            None => match self.device_uuid {
                Some(uuid) => super::identity::parse_device_uuid(uuid, false)?,
                None => [0; 16],
            },
        };
        let identity = super::identity::build_identity(
            instance,
            &self.device_name.value,
            self.vendor_id.value,
            requests.max_apdu,
            self.segmentation_supported.value.inner,
            requests.apdu_segment_timeout_ms,
            uuid,
            self.protocol_revision.value,
        )?
        .resolve(link.capacity(instance))
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let identity = link.with_port(
            identity,
            self.network_port_instance.value,
            self.network_number.value,
        )?;
        let registered_network_port = match self.registered_network_port {
            Some(selected) => {
                link.check_registered_port(selected, self.network_port_instance.value)?;
                Some(
                    ObjectIdentifier::new(bacnet_types::enums::ObjectType::NETWORK_PORT, selected)
                        .map_err(|error| PyValueError::new_err(error.to_string()))?,
                )
            }
            None => None,
        };
        let source_audit = SourceAuditKeywords::parse(
            self.source_audit_reporter,
            self.audit_recipient,
            self.audit_device_bindings,
            instance,
            link.audit_link(instance)?,
            decides_mutations,
        )?;
        Ok(NodeDevice {
            identity,
            registered_network_port,
            device_storage: crate::object_options::device_storage(self.device_storage_path)?,
            source_audit,
        })
    }
}

/// `BACnetServer`'s server keywords as given, those with a default read
/// as [`Given`].
pub(crate) struct ServerKeywords<'a, 'py> {
    pub(crate) mutation_policy: Given<crate::mutation_policy::MutationSetting>,
    pub(crate) dcc_password: Option<String>,
    pub(crate) dcc_policy: Given<String>,
    pub(crate) dcc_source_restriction: Option<Vec<(Option<u16>, Vec<u8>)>>,
    pub(crate) dcc_disable_rate_limit: Option<(u32, u64)>,
    pub(crate) reinit_password: Option<String>,
    pub(crate) password_throttle: Option<&'a Bound<'py, pyo3::types::PyDict>>,
    pub(crate) on_reinitialize: Option<&'a Bound<'py, PyAny>>,
    pub(crate) after_reinitialize: Option<&'a Bound<'py, PyAny>>,
    pub(crate) budgets: [(&'static str, Given<usize>); 24],
    pub(crate) cov_policy: Option<&'a Bound<'py, pyo3::types::PyDict>>,
    pub(crate) time_sync_policy: Option<&'a Bound<'py, pyo3::types::PyDict>>,
    pub(crate) utc_offset_minutes: Given<i16>,
    pub(crate) daylight_savings: Given<bool>,
    pub(crate) clock_zone_writable: Given<bool>,
}

impl ServerKeywords<'_, '_> {
    /// The first one given, for a silent node's refusal.
    pub(super) fn refuse_on_silent(&self) -> PyResult<()> {
        let mut given = vec![
            ("mutation_policy", self.mutation_policy.given),
            ("dcc_password", self.dcc_password.is_some()),
            ("dcc_policy", self.dcc_policy.given),
            (
                "dcc_source_restriction",
                self.dcc_source_restriction.is_some(),
            ),
            (
                "dcc_disable_rate_limit",
                self.dcc_disable_rate_limit.is_some(),
            ),
            ("reinit_password", self.reinit_password.is_some()),
            ("password_throttle", self.password_throttle.is_some()),
            ("on_reinitialize", self.on_reinitialize.is_some()),
            ("after_reinitialize", self.after_reinitialize.is_some()),
            ("cov_policy", self.cov_policy.is_some()),
            ("time_sync_policy", self.time_sync_policy.is_some()),
            ("utc_offset_minutes", self.utc_offset_minutes.given),
            ("daylight_savings", self.daylight_savings.given),
            ("clock_zone_writable", self.clock_zone_writable.given),
        ];
        given.extend(
            self.budgets
                .iter()
                .map(|(name, value)| (*name, value.given)),
        );
        refuse_on_silent(&given, true)
    }

    /// Read them with `BACnetServer()`'s one parser.
    pub(super) fn parse(self) -> PyResult<crate::server::ServerSettings> {
        let [
            max_confirmed_in_flight,
            max_unconfirmed_in_flight,
            max_confirmed_in_flight_per_peer,
            max_unconfirmed_in_flight_per_peer,
            confirmed_recovery_reserve,
            max_recovery_in_flight_per_peer,
            max_segmented_responses_per_peer,
            rpm_max_result_elements,
            rpm_max_service_ack_bytes,
            alarm_summary_max_objects,
            alarm_summary_max_service_ack_bytes,
            enrollment_summary_max_objects,
            enrollment_summary_max_service_ack_bytes,
            atomic_read_file_max_requested_stream_octets,
            atomic_read_file_max_requested_records,
            atomic_read_file_max_service_ack_bytes,
            atomic_write_file_max_stream_payload_octets,
            atomic_write_file_max_records,
            atomic_write_file_max_record_payload_bytes,
            read_range_max_returned_items,
            read_range_max_service_ack_bytes,
            event_information_max_objects,
            event_information_max_returned_summaries,
            event_information_max_service_ack_bytes,
        ] = self.budgets.map(|(_, value)| value.value);
        crate::server::ServerKeywordArgs {
            mutation_policy: self.mutation_policy.value,
            dcc_password: self.dcc_password,
            dcc_policy: &self.dcc_policy.value,
            dcc_source_restriction: self.dcc_source_restriction,
            dcc_disable_rate_limit: self.dcc_disable_rate_limit,
            reinit_password: self.reinit_password,
            password_throttle: self.password_throttle,
            on_reinitialize: self.on_reinitialize,
            after_reinitialize: self.after_reinitialize,
            budgets: crate::server::BudgetKeywords {
                max_confirmed_in_flight,
                max_unconfirmed_in_flight,
                max_confirmed_in_flight_per_peer,
                max_unconfirmed_in_flight_per_peer,
                confirmed_recovery_reserve,
                max_recovery_in_flight_per_peer,
                max_segmented_responses_per_peer,
                rpm_max_result_elements,
                rpm_max_service_ack_bytes,
                alarm_summary_max_objects,
                alarm_summary_max_service_ack_bytes,
                enrollment_summary_max_objects,
                enrollment_summary_max_service_ack_bytes,
                atomic_read_file_max_requested_stream_octets,
                atomic_read_file_max_requested_records,
                atomic_read_file_max_service_ack_bytes,
                atomic_write_file_max_stream_payload_octets,
                atomic_write_file_max_records,
                atomic_write_file_max_record_payload_bytes,
                read_range_max_returned_items,
                read_range_max_service_ack_bytes,
                event_information_max_objects,
                event_information_max_returned_summaries,
                event_information_max_service_ack_bytes,
            },
            cov_policy: self.cov_policy,
            time_sync_policy: self.time_sync_policy,
            utc_offset_minutes: self.utc_offset_minutes.value,
            daylight_savings: self.daylight_savings.value,
            clock_zone_writable: self.clock_zone_writable.value,
        }
        .parse()
    }
}
