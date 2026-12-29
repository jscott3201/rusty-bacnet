//! The five constructors, written by one macro: each link's keywords and
//! the groups every link shares.

use pyo3::prelude::*;

use super::NodeLink;
use super::bip::bip_link;
use super::ipv6::ipv6_link;
use super::mstp::MstpLinkKeywords;
use super::router::router_link;
use super::sc::{ScLinkKeywords, sc_link};
use crate::node::class::{NodeConfig, PyBACnetNode};
use crate::node::keywords::{
    ClientKeywords, DeviceKeywords, Given, RequestKeywords, ServerKeywords, refuse_on_silent,
};
use crate::node::source_audit::BindingAddress;
use crate::types::{PyObjectIdentifier, PySegmentation};

/// The node every constructor makes from its link and the shared groups.
fn construct(
    py: Python<'_>,
    (device_instance, silent): (Option<u32>, bool),
    link: NodeLink,
    device: DeviceKeywords<'_, '_>,
    server: ServerKeywords<'_, '_>,
    requests: RequestKeywords,
    client: ClientKeywords,
) -> PyResult<PyBACnetNode> {
    let instance = crate::node::keywords::device_instance(device_instance, silent)?;
    let requests = requests.parse()?;
    let (device, settings) = match instance {
        None => {
            refuse_on_silent(&device.given(), false)?;
            refuse_on_silent(link.device_keywords(), false)?;
            server.refuse_on_silent()?;
            if let Some(port) = link.sc_port_keywords() {
                refuse_on_silent(&port.given(), true)?;
            }
            requests.check_silent()?;
            (None, None)
        }
        Some(instance) => {
            let mut settings = server.parse()?;
            let device = device.parse(
                instance,
                &link,
                &requests,
                settings.mutation.decides_mutations(),
            )?;
            if let Some(port) = link.sc_port_keywords() {
                port.check_policy(device.identity.protocol_revision(), &settings.mutation)?;
                settings.sc_port = port.clone();
            }
            (Some(device), Some(settings))
        }
    };
    PyBACnetNode::new(
        py,
        NodeConfig {
            link,
            device,
            requests,
            accept_complex_ack_for_simple_services: client.accept_complex_ack_for_simple_services,
        },
        settings,
        client.seat,
    )
}

/// One `BACnetNode` constructor: `$method`, documented by `$doc`, taking
/// the link keywords `$lk` (a type, and a default unless the keyword is
/// required) that `$link` reads into a [`NodeLink`], then the shared
/// groups. `device_uuid` is a shared Device keyword; a link that has one of
/// its own (BACnet/SC) says so with `own device_uuid`, lists it among its
/// link keywords and answers for it ([`NodeLink::device_uuid`]). A link that
/// is an object the program has already made, a router, is no keyword but
/// the first argument: `first (name: type)`, in the keywords' place.
macro_rules! node_constructor {
    ($method:ident, $doc:literal, own device_uuid $link_keywords:tt, $link:expr) => {
        node_constructor!(@build [] () $method, $doc, $link_keywords, $link);
    };
    ($method:ident, $doc:literal, first ( $first:ident : $ft:ty ), $link:expr) => {
        node_constructor!(@build [device_uuid] ($first: $ft) $method, $doc, {}, $link);
    };
    ($method:ident, $doc:literal, $link_keywords:tt, $link:expr) => {
        node_constructor!(@build [device_uuid] () $method, $doc, $link_keywords, $link);
    };
    (
        @build [$( $uuid:ident )?] ( $( $first:ident : $ft:ty )? )
        $method:ident,
        $doc:literal,
        { $( $lk:ident : $lt:ty $( = $ld:tt )? ),* $(,)? },
        $link:expr
    ) => {
        #[pymethods]
        impl PyBACnetNode {
            #[doc = $doc]
            #[classmethod]
            #[pyo3(signature = (
                $( $first, )?
                device_instance=None,
                *,
                $( $lk $( = $ld )?, )*
                silent=false,
                device_name=Given::unset("BACnet Device".to_string()),
                vendor_id=Given::unset(555),
                $( $uuid=None, )?
                network_number=Given::unset(0),
                network_port_instance=Given::unset(1),
                registered_network_port=None,
                max_apdu=None,
                segmentation_supported=Given::unset(PySegmentation {
                    inner: bacnet_types::enums::Segmentation::SEGMENTED_BOTH
                }),
                apdu_timeout_ms=6000,
                apdu_retries=3,
                apdu_segment_timeout_ms=5000,
                min_request_interval_ms=0,
                queue_capacity=256,
                protocol_revision=Given::unset(22),
                device_storage_path=None,
                source_audit_reporter=None,
                audit_recipient=None,
                audit_device_bindings=None,
                mutation_policy=Given::unset(crate::mutation_policy::MutationSetting::default()),
                dcc_password=None,
                dcc_policy=Given::unset("deny_all".to_string()),
                dcc_source_restriction=None,
                dcc_disable_rate_limit=None,
                reinit_password=None,
                password_throttle=None,
                on_reinitialize=None,
                after_reinitialize=None,
                max_confirmed_in_flight=Given::unset(64),
                max_unconfirmed_in_flight=Given::unset(32),
                max_confirmed_in_flight_per_peer=Given::unset(16),
                max_unconfirmed_in_flight_per_peer=Given::unset(8),
                confirmed_recovery_reserve=Given::unset(4),
                max_recovery_in_flight_per_peer=Given::unset(1),
                max_segmented_responses_per_peer=Given::unset(8),
                rpm_max_result_elements=Given::unset(256),
                rpm_max_service_ack_bytes=Given::unset(16384),
                alarm_summary_max_objects=Given::unset(4096),
                alarm_summary_max_service_ack_bytes=Given::unset(16384),
                enrollment_summary_max_objects=Given::unset(4096),
                enrollment_summary_max_service_ack_bytes=Given::unset(16384),
                atomic_read_file_max_requested_stream_octets=Given::unset(16384),
                atomic_read_file_max_requested_records=Given::unset(256),
                atomic_read_file_max_service_ack_bytes=Given::unset(16384),
                atomic_write_file_max_stream_payload_octets=Given::unset(16384),
                atomic_write_file_max_records=Given::unset(256),
                atomic_write_file_max_record_payload_bytes=Given::unset(16384),
                read_range_max_returned_items=Given::unset(256),
                read_range_max_service_ack_bytes=Given::unset(16384),
                event_information_max_objects=Given::unset(4096),
                event_information_max_returned_summaries=Given::unset(256),
                event_information_max_service_ack_bytes=Given::unset(16384),
                cov_policy=None,
                time_sync_policy=None,
                utc_offset_minutes=Given::unset(0),
                daylight_savings=Given::unset(false),
                clock_zone_writable=Given::unset(false),
                write_policy=None,
                resolve_scope=None,
                accept_complex_ack_for_simple_services=false,
                watch_lifetime_ms=300000,
                watch_poll_interval_ms=10000,
                watch_subscribe=true
            ))]
            #[allow(clippy::too_many_arguments)]
            fn $method(
                _cls: &Bound<'_, pyo3::types::PyType>,
                py: Python<'_>,
                $( $first: $ft, )?
                device_instance: Option<u32>,
                $( $lk: $lt, )*
                silent: bool,
                device_name: Given<String>,
                vendor_id: Given<u16>,
                $( $uuid: Option<Vec<u8>>, )?
                network_number: Given<u32>,
                network_port_instance: Given<u32>,
                registered_network_port: Option<u32>,
                max_apdu: Option<u16>,
                segmentation_supported: Given<PySegmentation>,
                apdu_timeout_ms: u64,
                apdu_retries: u8,
                apdu_segment_timeout_ms: u64,
                min_request_interval_ms: u64,
                queue_capacity: usize,
                protocol_revision: Given<i128>,
                device_storage_path: Option<String>,
                source_audit_reporter: Option<PyObjectIdentifier>,
                audit_recipient: Option<&Bound<'_, PyAny>>,
                audit_device_bindings: Option<Vec<(PyObjectIdentifier, BindingAddress)>>,
                #[pyo3(from_py_with = crate::node::keywords::mutation_policy)]
                mutation_policy: Given<crate::mutation_policy::MutationSetting>,
                dcc_password: Option<String>,
                dcc_policy: Given<String>,
                dcc_source_restriction: Option<Vec<(Option<u16>, Vec<u8>)>>,
                dcc_disable_rate_limit: Option<(u32, u64)>,
                reinit_password: Option<String>,
                password_throttle: Option<&Bound<'_, pyo3::types::PyDict>>,
                on_reinitialize: Option<&Bound<'_, PyAny>>,
                after_reinitialize: Option<&Bound<'_, PyAny>>,
                max_confirmed_in_flight: Given<usize>,
                max_unconfirmed_in_flight: Given<usize>,
                max_confirmed_in_flight_per_peer: Given<usize>,
                max_unconfirmed_in_flight_per_peer: Given<usize>,
                confirmed_recovery_reserve: Given<usize>,
                max_recovery_in_flight_per_peer: Given<usize>,
                max_segmented_responses_per_peer: Given<usize>,
                rpm_max_result_elements: Given<usize>,
                rpm_max_service_ack_bytes: Given<usize>,
                alarm_summary_max_objects: Given<usize>,
                alarm_summary_max_service_ack_bytes: Given<usize>,
                enrollment_summary_max_objects: Given<usize>,
                enrollment_summary_max_service_ack_bytes: Given<usize>,
                atomic_read_file_max_requested_stream_octets: Given<usize>,
                atomic_read_file_max_requested_records: Given<usize>,
                atomic_read_file_max_service_ack_bytes: Given<usize>,
                atomic_write_file_max_stream_payload_octets: Given<usize>,
                atomic_write_file_max_records: Given<usize>,
                atomic_write_file_max_record_payload_bytes: Given<usize>,
                read_range_max_returned_items: Given<usize>,
                read_range_max_service_ack_bytes: Given<usize>,
                event_information_max_objects: Given<usize>,
                event_information_max_returned_summaries: Given<usize>,
                event_information_max_service_ack_bytes: Given<usize>,
                cov_policy: Option<&Bound<'_, pyo3::types::PyDict>>,
                time_sync_policy: Option<&Bound<'_, pyo3::types::PyDict>>,
                utc_offset_minutes: Given<i16>,
                daylight_savings: Given<bool>,
                clock_zone_writable: Given<bool>,
                write_policy: Option<PyRef<'_, crate::high_level::PyWritePolicy>>,
                resolve_scope: Option<Bound<'_, PyAny>>,
                accept_complex_ack_for_simple_services: bool,
                #[pyo3(from_py_with = crate::high_level::watch_lifetime_ms_arg)]
                watch_lifetime_ms: u64,
                #[pyo3(from_py_with = crate::high_level::watch_poll_ms_arg)]
                watch_poll_interval_ms: u64,
                #[pyo3(from_py_with = crate::high_level::watch_subscribe_arg)]
                watch_subscribe: bool,
            ) -> PyResult<PyBACnetNode> {
                let link = ($link)(py, $( $first, )? $( $lk ),*)?;
                let max_apdu = link.max_apdu(max_apdu)?;
                construct(
                    py,
                    (device_instance, silent),
                    link,
                    DeviceKeywords {
                        device_name,
                        vendor_id,
                        device_uuid: None$( .or($uuid) )?,
                        network_number,
                        network_port_instance,
                        registered_network_port,
                        segmentation_supported,
                        protocol_revision,
                        device_storage_path,
                        source_audit_reporter,
                        audit_recipient,
                        audit_device_bindings,
                    },
                    ServerKeywords {
                        mutation_policy,
                        dcc_password,
                        dcc_policy,
                        dcc_source_restriction,
                        dcc_disable_rate_limit,
                        reinit_password,
                        password_throttle,
                        on_reinitialize,
                        after_reinitialize,
                        budgets: [
                            ("max_confirmed_in_flight", max_confirmed_in_flight),
                            ("max_unconfirmed_in_flight", max_unconfirmed_in_flight),
                            ("max_confirmed_in_flight_per_peer", max_confirmed_in_flight_per_peer),
                            ("max_unconfirmed_in_flight_per_peer", max_unconfirmed_in_flight_per_peer),
                            ("confirmed_recovery_reserve", confirmed_recovery_reserve),
                            ("max_recovery_in_flight_per_peer", max_recovery_in_flight_per_peer),
                            ("max_segmented_responses_per_peer", max_segmented_responses_per_peer),
                            ("rpm_max_result_elements", rpm_max_result_elements),
                            ("rpm_max_service_ack_bytes", rpm_max_service_ack_bytes),
                            ("alarm_summary_max_objects", alarm_summary_max_objects),
                            ("alarm_summary_max_service_ack_bytes", alarm_summary_max_service_ack_bytes),
                            ("enrollment_summary_max_objects", enrollment_summary_max_objects),
                            ("enrollment_summary_max_service_ack_bytes", enrollment_summary_max_service_ack_bytes),
                            ("atomic_read_file_max_requested_stream_octets", atomic_read_file_max_requested_stream_octets),
                            ("atomic_read_file_max_requested_records", atomic_read_file_max_requested_records),
                            ("atomic_read_file_max_service_ack_bytes", atomic_read_file_max_service_ack_bytes),
                            ("atomic_write_file_max_stream_payload_octets", atomic_write_file_max_stream_payload_octets),
                            ("atomic_write_file_max_records", atomic_write_file_max_records),
                            ("atomic_write_file_max_record_payload_bytes", atomic_write_file_max_record_payload_bytes),
                            ("read_range_max_returned_items", read_range_max_returned_items),
                            ("read_range_max_service_ack_bytes", read_range_max_service_ack_bytes),
                            ("event_information_max_objects", event_information_max_objects),
                            ("event_information_max_returned_summaries", event_information_max_returned_summaries),
                            ("event_information_max_service_ack_bytes", event_information_max_service_ack_bytes),
                        ],
                        cov_policy,
                        time_sync_policy,
                        utc_offset_minutes,
                        daylight_savings,
                        clock_zone_writable,
                    },
                    RequestKeywords {
                        apdu_timeout_ms,
                        apdu_retries,
                        apdu_segment_timeout_ms,
                        min_request_interval_ms,
                        queue_capacity,
                        max_apdu,
                    },
                    ClientKeywords::parse(
                        write_policy,
                        resolve_scope.as_ref(),
                        accept_complex_ack_for_simple_services,
                        (watch_lifetime_ms, watch_poll_interval_ms, watch_subscribe),
                    )?,
                )
            }
        }
    };
}

node_constructor!(
    bip,
    "A node on one B/IP UDP socket. See the class docs for the keywords \
     every link shares.",
    {
        interface: &str = "0.0.0.0",
        port: u16 = 0xBAC0,
        broadcast_address: &str = "255.255.255.255",
        share_port_by_address: bool = false,
        share_wildcard_port: bool = false,
        bbmd: Option<PyRef<'_, crate::bip_options::PyBbmd>> = None,
        foreign_device: Option<PyRef<'_, crate::bip_options::PyForeignDevice>> = None,
        multicast: Option<PyRef<'_, crate::bip_options::PyMulticast>> = None,
    },
    bip_link
);

node_constructor!(
    ipv6,
    "A node on one B/IPv6 UDP socket. See the class docs for the keywords \
     every link shares.",
    {
        interface: &str,
        port: u16 = 0xBAC0,
        share_wildcard_port: bool = false,
        foreign_device: Option<PyRef<'_, crate::bip_options::PyForeignDevice>> = None,
    },
    |_py, interface, port, share_wildcard_port, foreign_device| ipv6_link(
        interface,
        port,
        share_wildcard_port,
        foreign_device
    )
);

node_constructor!(
    sc,
    "A node on one BACnet/SC hub connection. See the class docs for the \
     keywords every link shares.",
    own device_uuid {
        hub: &str,
        vmac: Vec<u8>,
        device_uuid: Vec<u8>,
        ca_cert: &str,
        client_cert: &str,
        client_key: &str,
        heartbeat_interval_ms: u64 = 30000,
        heartbeat_timeout_ms: u64 = 60000,
        reconnect: Option<PyRef<'_, crate::sc_reconnect::PyScReconnect>> = None,
        failover_hub: Option<String> = None,
        connect_timeout_ms: Option<u64> = None,
        key_exchange: &str = "prefer-hybrid",
        peer_chain_limit: usize = 4,
        hub_name_check: &str = "required",
        hub_key_pins: Option<Vec<String>> = None,
        authentication: &str = "any-supported",
        npdu_per_origin_limit: Option<usize> = None,
        control_rate_limit: Option<(u32, u32)> = None,
        operational_certificate_file: Option<u32> = None,
        issuer_certificate_files: Option<(u32, u32)> = None,
        certificate_signing_request_file: Option<u32> = None,
        port_change_policy: Option<&Bound<'_, PyAny>> = None,
        certificate_storage: Option<String> = None,
    },
    |_py,
     hub: &str,
     vmac: Vec<u8>,
     device_uuid,
     ca_cert,
     client_cert,
     client_key,
     heartbeat_interval_ms,
     heartbeat_timeout_ms,
     reconnect: Option<PyRef<'_, crate::sc_reconnect::PyScReconnect>>,
     failover_hub,
     connect_timeout_ms,
     key_exchange,
     peer_chain_limit,
     hub_name_check,
     hub_key_pins,
     authentication,
     npdu_per_origin_limit,
     control_rate_limit,
     operational_certificate_file,
     issuer_certificate_files,
     certificate_signing_request_file,
     port_change_policy: Option<&Bound<'_, PyAny>>,
     certificate_storage| {
        sc_link(
            ScLinkKeywords {
                prefix: "",
                hub,
                vmac: &vmac,
                device_uuid,
                ca_cert,
                client_cert,
                client_key,
                heartbeat_interval_ms,
                heartbeat_timeout_ms,
                reconnect: reconnect.map(|options| options.config.clone()),
                failover_hub,
                connect_timeout_ms,
                key_exchange,
                peer_chain_limit,
                hub_name_check,
                hub_key_pins,
                authentication,
                npdu_admission_policy: crate::sc_npdu::policy(
                    "sc",
                    npdu_per_origin_limit,
                    control_rate_limit,
                )?,
            },
            operational_certificate_file,
            issuer_certificate_files,
            certificate_signing_request_file,
            crate::sc_port::ScPortKeywords::parse(
                crate::sc_port::NODE_KEYWORDS,
                port_change_policy,
                certificate_storage,
            )?,
        )
    }
);

node_constructor!(
    mstp,
    "A node on one MS/TP serial port, as one master station. See the class \
     docs for the keywords every link shares.",
    {
        serial_port: &str,
        mac: u8 = 1,
        baud: u32 = 38400,
        max_master: u8 = 127,
        max_info_frames: u8 = 1,
        extended_frames: bool = false,
        echo: bool = false,
        echo_grace_ms: Option<u32> = None,
        transmit_latency_pad_ms: Option<u32> = None,
        usage_timeout_ms: Option<u32> = None,
        reply_timeout_ms: Option<u32> = None,
    },
    |_py,
     serial_port: &str,
     mac,
     baud,
     max_master,
     max_info_frames,
     extended_frames,
     echo,
     echo_grace_ms,
     transmit_latency_pad_ms,
     usage_timeout_ms,
     reply_timeout_ms| {
        MstpLinkKeywords {
            prefix: "",
            serial_port,
            mac,
            baud,
            max_master,
            max_info_frames,
            extended_frames,
            echo,
            echo_grace_ms,
            timing: crate::mstp_py::MstpTiming {
                transmit_latency_pad_ms,
                usage_timeout_ms,
                reply_timeout_ms,
            },
        }
        .parse()
        .map(|link| NodeLink::Mstp(Box::new(link)))
    }
);

node_constructor!(
    router,
    "A node on `router`, a `BACnetRouter` made with `application=True`: the \
     router's own Device, with a client beside it. The router starts first, \
     and one node or client runs on it per router start. See the class docs \
     for the keywords every link shares.",
    first(router: PyRef<'_, crate::router::PyBACnetRouter>),
    |_py, router: PyRef<'_, crate::router::PyBACnetRouter>| router_link(&router)
);
