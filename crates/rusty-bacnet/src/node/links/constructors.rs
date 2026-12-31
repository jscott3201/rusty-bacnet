//! The five constructors, written by one macro: each link's keywords and
//! the groups every link shares.

use pyo3::prelude::*;

use super::NodeLink;
use super::link_keywords::link_keywords;
use super::router::{no_keywords, router_link};
use super::sc::ScNode;
use crate::node::class::{NodeConfig, PyBACnetNode};
use crate::node::keywords::{
    ClientKeywords, DeviceKeywords, Given, RequestKeywords, ServerKeywords, refuse_on_silent,
};
use crate::node::source_audit::BindingAddress;
use crate::sc_port::{NODE_KEYWORDS, ScPortKeywords};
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

/// One `BACnetNode` constructor: `$method`, documented by `$doc`. It takes
/// the link's keywords `$lk`, which `$read` checks ([`link_keywords`] gives
/// both), the keywords `$xk` that only a node on this link has, then the
/// shared groups; `$link` makes the [`NodeLink`] of what `$read` returned
/// and of the node's own keywords.
///
/// `[device_uuid]` is the shared Device keyword of that name; a link that
/// has one of its own (BACnet/SC) leaves the brackets empty and answers for
/// it ([`NodeLink::device_uuid`]). A link that is an object the program has
/// already made, a router, is no keyword but the first argument, `(name:
/// type)`, which `$link` takes first.
macro_rules! node_constructor {
    (
        [$( $uuid:ident )?] ( $( $first:ident : $ft:ty )? )
        $method:ident,
        $doc:literal,
        { $( $xk:ident : $xt:ty $( = $xd:tt )? ),* $(,)? },
        $link:expr,
        $read:path { $( $lk:ident : $lt:ty $( = $ld:tt )? ),* $(,)? }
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
                $( $xk $( = $xd )?, )*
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
                $( $xk: $xt, )*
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
                let link = ($link)($( $first, )? $read(py, $( $lk ),*)?, $( $xk ),*)?;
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

link_keywords!(
    bip,
    node_constructor! {
        [device_uuid] () bip,
        "A node on one B/IP UDP socket. See the class docs for the keywords \
         every link shares.",
        {},
        PyResult::Ok,
    }
);

link_keywords!(
    ipv6,
    node_constructor! {
        [device_uuid] () ipv6,
        "A node on one B/IPv6 UDP socket. See the class docs for the keywords \
         every link shares.",
        {},
        |link| PyResult::Ok(NodeLink::Ipv6(link)),
    }
);

link_keywords!(
    sc,
    node_constructor! {
        [] () sc,
        "A node on one BACnet/SC hub connection. See the class docs for the \
         keywords every link shares.",
        {
            operational_certificate_file: Option<u32> = None,
            issuer_certificate_files: Option<(u32, u32)> = None,
            certificate_signing_request_file: Option<u32> = None,
            port_change_policy: Option<&Bound<'_, PyAny>> = None,
            certificate_storage: Option<String> = None,
        },
        |settings,
         operational_certificate_file,
         issuer_certificate_files,
         certificate_signing_request_file,
         port_change_policy: Option<&Bound<'_, PyAny>>,
         certificate_storage| {
            ScNode::with_port(
                settings,
                operational_certificate_file,
                issuer_certificate_files,
                certificate_signing_request_file,
                ScPortKeywords::parse(NODE_KEYWORDS, port_change_policy, certificate_storage)?,
            )
        },
    }
);

link_keywords!(
    mstp,
    node_constructor! {
        [device_uuid] () mstp,
        "A node on one MS/TP serial port, as one master station. See the class \
         docs for the keywords every link shares.",
        {},
        PyResult::Ok,
    }
);

node_constructor! {
    [device_uuid] (router: PyRef<'_, crate::router::PyBACnetRouter>) router,
    "A node on `router`, a `BACnetRouter` made with `application=True`: the \
     router's own Device, with a client beside it. The router starts first, \
     and one node or client runs on it per router start. See the class docs \
     for the keywords every link shares.",
    {},
    |router: PyRef<'_, crate::router::PyBACnetRouter>, ()| router_link(&router, "node"),
    no_keywords {}
}
