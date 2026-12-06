use super::super::*;

#[pymethods]
impl BACnetServer {
    #[new]
    #[pyo3(signature = (
        device_instance,
        device_name="BACnet Device",
        interface="0.0.0.0",
        port=0xBAC0,
        broadcast_address="255.255.255.255",
        transport="bip",
        sc_hub=None,
        sc_vmac=None,
        sc_ca_cert=None,
        sc_client_cert=None,
        sc_client_key=None,
        sc_heartbeat_interval_ms=None,
        sc_heartbeat_timeout_ms=None,
        ipv6_interface=None,
        dcc_password=None,
        reinit_password=None,
        *,
        mutation_policy=crate::mutation_policy::MutationSetting::default(),
        dcc_policy="deny_all",
        dcc_source_restriction=None,
        dcc_disable_rate_limit=None,
        serial_port=None,
        mstp_baud=38400,
        mstp_mac=1,
        mstp_max_master=127,
        mstp_max_info_frames=1,
        mstp_extended_frames=false,
        mstp_echo=false,
        mstp_echo_grace_ms=None,
        mstp_transmit_latency_pad_ms=None,
        mstp_usage_timeout_ms=None,
        mstp_reply_timeout_ms=None,
        max_confirmed_in_flight=64,
        max_unconfirmed_in_flight=32,
        max_confirmed_in_flight_per_peer=16,
        max_unconfirmed_in_flight_per_peer=8,
        confirmed_recovery_reserve=4,
        max_recovery_in_flight_per_peer=1,
        max_segmented_responses_per_peer=8,
        rpm_max_result_elements=256,
        rpm_max_service_ack_bytes=16384,
        alarm_summary_max_objects=4096,
        alarm_summary_max_service_ack_bytes=16384,
        enrollment_summary_max_objects=4096,
        enrollment_summary_max_service_ack_bytes=16384,
        atomic_read_file_max_requested_stream_octets=16384,
        atomic_read_file_max_requested_records=256,
        atomic_read_file_max_service_ack_bytes=16384,
        atomic_write_file_max_stream_payload_octets=16384,
        atomic_write_file_max_records=256,
        atomic_write_file_max_record_payload_bytes=16384,
        read_range_max_returned_items=256,
        read_range_max_service_ack_bytes=16384,
        event_information_max_objects=4096,
        event_information_max_returned_summaries=256,
        event_information_max_service_ack_bytes=16384,
        sc_device_uuid=None,
        registered_network_port=None,
        cov_policy=None,
        time_sync_policy=None,
        password_throttle=None,
        utc_offset_minutes=0,
        daylight_savings=false,
        clock_zone_writable=false,
        device_storage_path=None,
        share_port_by_address=false,
        share_wildcard_port=false,
        segmentation_supported=crate::types::PySegmentation { inner: bacnet_types::enums::Segmentation::SEGMENTED_BOTH },
        apdu_segment_timeout_ms=5000,
        bbmd=None,
        foreign_device=None,
        multicast=None,
        sc_npdu_per_origin_limit=None,
        sc_control_rate_limit=None,
        on_reinitialize=None,
        after_reinitialize=None,
        router=None,
        protocol_revision=22,
        sc_key_exchange=None,
        sc_peer_chain_limit=None,
        sc_hub_name_check=None,
        sc_hub_key_pins=None,
        sc_authentication=None
    ))]
    fn new(
        py: Python<'_>,
        device_instance: u32,
        device_name: &str,
        interface: &str,
        port: u16,
        broadcast_address: &str,
        transport: &str,
        sc_hub: Option<String>,
        sc_vmac: Option<Vec<u8>>,
        sc_ca_cert: Option<String>,
        sc_client_cert: Option<String>,
        sc_client_key: Option<String>,
        sc_heartbeat_interval_ms: Option<u64>,
        sc_heartbeat_timeout_ms: Option<u64>,
        ipv6_interface: Option<String>,
        dcc_password: Option<String>,
        reinit_password: Option<String>,
        #[pyo3(from_py_with = crate::mutation_policy::parse)]
        mutation_policy: crate::mutation_policy::MutationSetting,
        dcc_policy: &str,
        dcc_source_restriction: Option<Vec<(Option<u16>, Vec<u8>)>>,
        dcc_disable_rate_limit: Option<(u32, u64)>,
        serial_port: Option<String>,
        mstp_baud: u32,
        mstp_mac: u8,
        mstp_max_master: u8,
        mstp_max_info_frames: u8,
        mstp_extended_frames: bool,
        mstp_echo: bool,
        mstp_echo_grace_ms: Option<u32>,
        mstp_transmit_latency_pad_ms: Option<u32>,
        mstp_usage_timeout_ms: Option<u32>,
        mstp_reply_timeout_ms: Option<u32>,
        max_confirmed_in_flight: usize,
        max_unconfirmed_in_flight: usize,
        max_confirmed_in_flight_per_peer: usize,
        max_unconfirmed_in_flight_per_peer: usize,
        confirmed_recovery_reserve: usize,
        max_recovery_in_flight_per_peer: usize,
        max_segmented_responses_per_peer: usize,
        rpm_max_result_elements: usize,
        rpm_max_service_ack_bytes: usize,
        alarm_summary_max_objects: usize,
        alarm_summary_max_service_ack_bytes: usize,
        enrollment_summary_max_objects: usize,
        enrollment_summary_max_service_ack_bytes: usize,
        atomic_read_file_max_requested_stream_octets: usize,
        atomic_read_file_max_requested_records: usize,
        atomic_read_file_max_service_ack_bytes: usize,
        atomic_write_file_max_stream_payload_octets: usize,
        atomic_write_file_max_records: usize,
        atomic_write_file_max_record_payload_bytes: usize,
        read_range_max_returned_items: usize,
        read_range_max_service_ack_bytes: usize,
        event_information_max_objects: usize,
        event_information_max_returned_summaries: usize,
        event_information_max_service_ack_bytes: usize,
        sc_device_uuid: Option<Vec<u8>>,
        registered_network_port: Option<u32>,
        cov_policy: Option<&Bound<'_, pyo3::types::PyDict>>,
        time_sync_policy: Option<&Bound<'_, pyo3::types::PyDict>>,
        password_throttle: Option<&Bound<'_, pyo3::types::PyDict>>,
        utc_offset_minutes: i16,
        daylight_savings: bool,
        clock_zone_writable: bool,
        device_storage_path: Option<String>,
        share_port_by_address: bool,
        share_wildcard_port: bool,
        segmentation_supported: crate::types::PySegmentation,
        apdu_segment_timeout_ms: u64,
        bbmd: Option<PyRef<'_, crate::bip_options::PyBbmd>>,
        foreign_device: Option<PyRef<'_, crate::bip_options::PyForeignDevice>>,
        multicast: Option<PyRef<'_, crate::bip_options::PyMulticast>>,
        sc_npdu_per_origin_limit: Option<usize>,
        sc_control_rate_limit: Option<(u32, u32)>,
        on_reinitialize: Option<&Bound<'_, PyAny>>,
        after_reinitialize: Option<&Bound<'_, PyAny>>,
        router: Option<PyRef<'_, crate::router::PyBACnetRouter>>,
        protocol_revision: i128,
        sc_key_exchange: Option<&str>,
        sc_peer_chain_limit: Option<usize>,
        sc_hub_name_check: Option<&str>,
        sc_hub_key_pins: Option<Vec<String>>,
        sc_authentication: Option<&str>,
    ) -> PyResult<Self> {
        // The same check the endpoints make through their identity: an
        // instance past 4194303, or 4194303 itself, which no object may
        // have (#2171), is a ValueError now rather than a failed start().
        bacnet_objects::DeviceIdentity::new(device_instance, 555)
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
        // The claimed Protocol_Revision, one of the ladder, and no higher
        // than a BACnet/SC link allows (#2846, #2852).
        let protocol_revision =
            crate::protocol_revision::parse(protocol_revision, transport == "sc")?;
        let router = crate::router::application::stack_router(
            transport,
            router,
            crate::router::application::Role::Server,
            apdu_segment_timeout_ms,
            "apdu_segment_timeout_ms",
        )?;
        let reinitialize = crate::reinitialize::parse(on_reinitialize, after_reinitialize)?;
        let sc_npdu_admission_policy =
            crate::sc_npdu::policy(transport, sc_npdu_per_origin_limit, sc_control_rate_limit)?;
        let segmentation_supported = super::constructor_budgets::segmentation(
            segmentation_supported,
            apdu_segment_timeout_ms,
        )?;
        crate::bip_options::only_on_bip("share_port_by_address", share_port_by_address, transport)?;
        crate::bip_options::share_wildcard_port(share_wildcard_port, transport)?;
        let crate::bip_options::IpModes {
            bip: bip_mode,
            bip6_foreign,
        } = crate::bip_options::ip_modes(transport, bbmd, foreign_device)?;
        let interface = if transport == "bip" {
            crate::bip_options::interface_ipv4(py, interface)?
        } else {
            std::net::Ipv4Addr::UNSPECIFIED
        };
        let multicast = crate::bip_options::bip_multicast(
            transport,
            interface,
            port,
            share_port_by_address,
            &bip_mode,
            multicast,
        )?;
        super::constructor_budgets::registered_network_port(registered_network_port, transport)?;
        let crate::mutation_policy::MutationSetting {
            mode: mutation_policy,
            callback: mutation_callback,
        } = mutation_policy;
        let super::constructor_budgets::DccConfiguration {
            policy: dcc_policy,
            source_restriction: dcc_source_restriction,
            disable_rate_limit: dcc_disable_rate_limit,
        } = super::constructor_budgets::dcc_configuration(
            dcc_policy,
            &dcc_password,
            dcc_source_restriction,
            dcc_disable_rate_limit,
        )?;
        crate::reinitialize::password_limit("reinit_password", &reinit_password)?;
        let super::constructor_budgets::Budgets {
            request_admission_policy,
            read_property_multiple_budget,
            get_alarm_summary_budget,
            get_enrollment_summary_budget,
            atomic_read_file_budget,
            atomic_write_file_budget,
            read_range_budget,
            get_event_information_budget,
        } = super::constructor_budgets::budgets(super::constructor_budgets::BudgetKeywords {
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
        })?;
        let cov_policy = super::cov_policy::cov_policy(cov_policy)?;
        let time_sync_policy = super::time_sync_policy::time_sync_policy(time_sync_policy)?;
        let password_throttle = super::password_throttle::password_throttle(password_throttle)?;
        let clock_zone = server::ClockConfig::new(utc_offset_minutes, daylight_savings)
            .map_err(|error| pyo3::exceptions::PyValueError::new_err(error.to_string()))?;
        let device_storage = crate::object_options::device_storage(device_storage_path)?;
        if transport == "sc" {
            crate::tls::required_sc_credentials(
                sc_ca_cert.as_deref(),
                sc_client_cert.as_deref(),
                sc_client_key.as_deref(),
            )
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
        }
        let sc_device_uuid = crate::sc_identity::device_uuid(transport, sc_device_uuid)?;
        Ok(Self {
            inner: ServerHost::own(),
            device_instance,
            protocol_revision,
            segmentation_supported,
            apdu_segment_timeout_ms,
            device_name: device_name.to_string(),
            transport_type: transport.to_string(),
            interface,
            port,
            broadcast_address: broadcast_address.to_string(),
            share_port_by_address,
            share_wildcard_port,
            bip_mode,
            bip6_foreign,
            multicast,
            registered_network_port,
            sc_hub,
            sc_vmac,
            sc_device_uuid,
            sc_npdu_admission_policy,
            sc_ca_cert,
            sc_client_cert,
            sc_client_key,
            sc_heartbeat_interval_ms,
            sc_heartbeat_timeout_ms,
            sc_tls: crate::tls::sc_tls_settings_arg(
                transport,
                crate::tls::ScNodeTlsArgs {
                    key_exchange: sc_key_exchange,
                    authentication: sc_authentication,
                    peer_chain_limit: sc_peer_chain_limit,
                    hub_name_check: sc_hub_name_check,
                    hub_key_pins: sc_hub_key_pins,
                },
            )?,
            ipv6_interface,
            mstp: crate::mstp_py::MstpOptions {
                serial_port,
                baud: mstp_baud,
                mac: mstp_mac,
                max_master: mstp_max_master,
                max_info_frames: mstp_max_info_frames,
                extended_frames: mstp_extended_frames,
                echo: mstp_echo,
                echo_grace_ms: mstp_echo_grace_ms,
                timing: crate::mstp_py::MstpTiming {
                    transmit_latency_pad_ms: mstp_transmit_latency_pad_ms,
                    usage_timeout_ms: mstp_usage_timeout_ms,
                    reply_timeout_ms: mstp_reply_timeout_ms,
                },
            },
            dcc_password,
            mutation_policy,
            mutation_callback,
            dcc_policy,
            dcc_source_restriction,
            dcc_disable_rate_limit,
            reinit_password,
            password_throttle,
            reinitialize,
            request_admission_policy,
            read_property_multiple_budget,
            get_alarm_summary_budget,
            get_enrollment_summary_budget,
            atomic_read_file_budget,
            atomic_write_file_budget,
            read_range_budget,
            get_event_information_budget,
            cov_policy,
            time_sync_policy,
            clock_zone,
            clock_zone_writable,
            device_storage,
            audit_notification_sink: None,
            audit_reporters: None,
            audit_recipient: Arc::new(std::sync::Mutex::new(None)),
            audit_recipient_policy: Default::default(),
            device_bindings: std::collections::BTreeMap::new(),
            forwarding_configuration_started: Arc::new(AtomicBool::new(false)),
            start_in_flight: Arc::new(AtomicBool::new(false)),
            started: Arc::new(AtomicBool::new(false)),
            pending_objects: Arc::new(std::sync::Mutex::new(Vec::new())),
            pending_forwarder_save_counters: Arc::new(std::sync::Mutex::new(Vec::new())),
            forwarder_save_counters: Arc::new(std::sync::Mutex::new(Vec::new())),
            router,
        })
    }

    /// The Protocol_Revision this server's device claims (#2846): the
    /// constructor's `protocol_revision`, 22 unless given, and for an
    /// endpoint's server the endpoint's. The Device's Protocol_Revision
    /// reads the same.
    #[getter]
    fn protocol_revision(&self) -> u16 {
        self.protocol_revision.get()
    }

    /// Test seam for verifying that fallible startup leaves registrations intact.
    #[doc(hidden)]
    fn _pending_registration_count(&self) -> PyResult<usize> {
        Ok(self.lock_pending().len())
    }
}
