//! `BACnetServer`'s constructors, one per link (#2930), written by one
//! macro over the link keywords [`link_keywords`] lists for the node, the
//! client and the server alike.

use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::types::{PyDict, PyTuple, PyType};

use super::super::*;
use crate::node::NodeLink;
use crate::node::links::link_keywords::link_keywords;
use crate::node::links::sc_only_link;
use crate::sc_port::ScPortKeywords;

/// The Device's keywords, and the server's own, as given.
struct DeviceArgs<'a> {
    device_instance: u32,
    device_name: &'a str,
    registered_network_port: Option<u32>,
    device_storage_path: Option<String>,
    segmentation_supported: crate::types::PySegmentation,
    apdu_segment_timeout_ms: u64,
    protocol_revision: i128,
}

/// The server every constructor makes from its link, with the keywords of
/// its BACnet/SC port there, and the keywords every link shares.
fn construct(
    (link, sc_port): (NodeLink, ScPortKeywords),
    device: DeviceArgs<'_>,
    server: crate::server::ServerKeywordArgs<'_, '_>,
) -> PyResult<BACnetServer> {
    // The same check a node makes through its identity: an instance past
    // 4194303, or 4194303 itself, which no object may have (#2171), is a
    // ValueError now rather than a failed start().
    bacnet_objects::DeviceIdentity::new(device.device_instance, 555)
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    // The claimed Protocol_Revision, one of the ladder (#2846).
    let protocol_revision = crate::protocol_revision::parse(device.protocol_revision)?;
    let segmentation_supported = super::constructor_budgets::segmentation(
        device.segmentation_supported,
        device.apdu_segment_timeout_ms,
    )?;
    super::constructor_budgets::registered_network_port(device.registered_network_port, &link)?;
    let mut settings = server.parse()?;
    sc_port.check_policy(protocol_revision, &settings.mutation)?;
    settings.sc_port = sc_port;
    let mut server = BACnetServer::unconfigured(ServerHost::own(), link, device.device_instance);
    server.device_name = device.device_name.to_string();
    server.protocol_revision = protocol_revision;
    server.segmentation_supported = segmentation_supported;
    server.apdu_segment_timeout_ms = device.apdu_segment_timeout_ms;
    server.registered_network_port = device.registered_network_port;
    server.device_storage = crate::object_options::device_storage(device.device_storage_path)?;
    server.settings = settings;
    Ok(server)
}

/// One `BACnetServer` constructor: `$method`, documented by `$doc`. It
/// takes the link's keywords `$lk`, which `$read` checks
/// ([`link_keywords`] gives both), the keywords `$xk` that only a server on
/// this link has, then those every link shares; `$link` makes
/// [`construct`]'s link of what `$read` returned and of the server's own
/// keywords.
macro_rules! server_constructor {
    (
        $method:ident,
        $doc:literal,
        { $( $xk:ident : $xt:ty $( = $xd:tt )? ),* $(,)? },
        $link:expr,
        $read:path { $( $lk:ident : $lt:ty $( = $ld:tt )? ),* $(,)? }
    ) => {
        #[pymethods]
        impl BACnetServer {
            #[doc = $doc]
            #[classmethod]
            #[pyo3(signature = (
                device_instance,
                *,
                $( $lk $( = $ld )?, )*
                $( $xk $( = $xd )?, )*
                device_name="BACnet Device",
                registered_network_port=None,
                segmentation_supported=crate::types::PySegmentation {
                    inner: bacnet_types::enums::Segmentation::SEGMENTED_BOTH
                },
                apdu_segment_timeout_ms=5000,
                protocol_revision=22,
                device_storage_path=None,
                mutation_policy=crate::mutation_policy::MutationSetting::default(),
                dcc_password=None,
                dcc_policy="deny_all",
                dcc_source_restriction=None,
                dcc_disable_rate_limit=None,
                reinit_password=None,
                password_throttle=None,
                on_reinitialize=None,
                after_reinitialize=None,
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
                cov_policy=None,
                time_sync_policy=None,
                utc_offset_minutes=0,
                daylight_savings=false,
                clock_zone_writable=false
            ))]
            #[allow(clippy::too_many_arguments)]
            fn $method(
                _cls: &Bound<'_, PyType>,
                py: Python<'_>,
                device_instance: u32,
                $( $lk: $lt, )*
                $( $xk: $xt, )*
                device_name: &str,
                registered_network_port: Option<u32>,
                segmentation_supported: crate::types::PySegmentation,
                apdu_segment_timeout_ms: u64,
                protocol_revision: i128,
                device_storage_path: Option<String>,
                #[pyo3(from_py_with = crate::mutation_policy::parse)]
                mutation_policy: crate::mutation_policy::MutationSetting,
                dcc_password: Option<String>,
                dcc_policy: &str,
                dcc_source_restriction: Option<Vec<(Option<u16>, Vec<u8>)>>,
                dcc_disable_rate_limit: Option<(u32, u64)>,
                reinit_password: Option<String>,
                password_throttle: Option<&Bound<'_, PyDict>>,
                on_reinitialize: Option<&Bound<'_, PyAny>>,
                after_reinitialize: Option<&Bound<'_, PyAny>>,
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
                cov_policy: Option<&Bound<'_, PyDict>>,
                time_sync_policy: Option<&Bound<'_, PyDict>>,
                utc_offset_minutes: i16,
                daylight_savings: bool,
                clock_zone_writable: bool,
            ) -> PyResult<Self> {
                construct(
                    ($link)($read(py, $( $lk ),*)?, $( $xk ),*)?,
                    DeviceArgs {
                        device_instance,
                        device_name,
                        registered_network_port,
                        device_storage_path,
                        segmentation_supported,
                        apdu_segment_timeout_ms,
                        protocol_revision,
                    },
                    crate::server::ServerKeywordArgs {
                        mutation_policy,
                        dcc_password,
                        dcc_policy,
                        dcc_source_restriction,
                        dcc_disable_rate_limit,
                        reinit_password,
                        password_throttle,
                        on_reinitialize,
                        after_reinitialize,
                        budgets: super::constructor_budgets::BudgetKeywords {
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
                        cov_policy,
                        time_sync_policy,
                        utc_offset_minutes,
                        daylight_savings,
                        clock_zone_writable,
                    },
                )
            }
        }
    };
}

link_keywords!(
    bip,
    server_constructor! {
        bip,
        "A server on one B/IP UDP socket. See the class docs for the keywords \
         every link shares.",
        {},
        |link| PyResult::Ok((link, ScPortKeywords::default())),
    }
);

link_keywords!(
    ipv6,
    server_constructor! {
        ipv6,
        "A server on one B/IPv6 UDP socket. Its VMAC is its `device_instance` \
         (Clause H.7.2). See the class docs for the keywords every link shares.",
        {},
        |link| PyResult::Ok((NodeLink::Ipv6(link), ScPortKeywords::default())),
    }
);

link_keywords!(
    sc,
    server_constructor! {
        sc,
        "A server on one BACnet/SC hub connection. See the class docs for the \
         keywords every link shares.",
        {
            port_change_policy: Option<&Bound<'_, PyAny>> = None,
            certificate_storage: Option<String> = None,
        },
        |settings, policy: Option<&Bound<'_, PyAny>>, storage| {
            ScPortKeywords::parse(policy, storage).map(|port| (sc_only_link(settings), port))
        },
    }
);

link_keywords!(
    mstp,
    server_constructor! {
        mstp,
        "A server on one MS/TP serial port, as one master station. See the class \
         docs for the keywords every link shares.",
        {},
        |link| PyResult::Ok((link, ScPortKeywords::default())),
    }
);

#[pymethods]
impl BACnetServer {
    /// Refused: a server is made by its link's constructor,
    /// `BACnetServer.bip(...)`, `.ipv6(...)`, `.sc(...)` or `.mstp(...)`.
    #[new]
    #[pyo3(signature = (*_args, **_kwargs))]
    fn py_new(_args: &Bound<'_, PyTuple>, _kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        Err(PyTypeError::new_err(
            "BACnetServer is made by its link's constructor: BACnetServer.bip(...), \
             BACnetServer.ipv6(...), BACnetServer.sc(...) or BACnetServer.mstp(...); a device on \
             a BACnetRouter is a BACnetNode.router(...)",
        ))
    }

    /// The Protocol_Revision this server's device claims (#2846): the
    /// constructor's `protocol_revision`, 22 unless given, and for a
    /// node's server the node's. The Device's Protocol_Revision
    /// reads the same.
    #[getter]
    fn protocol_revision(&self) -> u16 {
        self.protocol_revision.get()
    }

    /// Test seam for verifying that fallible startup leaves registrations intact.
    // Hidden because it is the Python suite's own hook, not part of the API or
    // the stub (#3189).
    #[doc(hidden)]
    fn _pending_registration_count(&self) -> PyResult<usize> {
        Ok(self.lock_pending().len())
    }
}
