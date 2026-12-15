//! `BACnetNode`'s constructors, one per link (#2617, design note §8.1):
//! `BACnetNode.bip(...)` and `BACnetNode.ipv6(...)`. Each takes its link's
//! keywords, unprefixed, and the keyword groups every link shares (§8.2):
//! the Device's, `BACnetServer`'s server keywords and `BACnetClient`'s
//! high-level ones. One macro writes the shared groups into each
//! constructor, so they keep one list of names and defaults.

use std::net::{Ipv4Addr, Ipv6Addr};

use bacnet_endpoint::identity::DeviceIdentity;
use bacnet_endpoint::link::{Bip6Link, BipLink};
use bacnet_transport::bip::{BipMode, BipMulticast, BipTransport};
use bacnet_transport::bip6::{Bip6ForeignDeviceConfig, Bip6Transport, Bip6Vmac};
use bacnet_transport::port::TransportPort;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use super::class::{NodeConfig, PyBACnetNode, Served, open};
use super::keywords::{
    ClientKeywords, DeviceKeywords, Given, RequestKeywords, ServerKeywords, refuse_on_silent,
};
use super::running::{Running, Session};
use super::source_audit::{AuditLink, BindingAddress};
use crate::client::ClientInner;
use crate::types::{PyObjectIdentifier, PySegmentation};

/// A node's link, validated at construction.
#[derive(Clone)]
pub(crate) enum NodeLink {
    // Boxed: a B/IP link's mode holds its BBMD settings.
    Bip(Box<BipNode>),
    Ipv6(Ipv6Node),
}

/// A B/IP link's settings.
#[derive(Clone)]
pub(crate) struct BipNode {
    interface: Ipv4Addr,
    port: u16,
    broadcast: Ipv4Addr,
    share_port_by_address: bool,
    share_wildcard_port: bool,
    mode: BipMode,
    multicast: Option<BipMulticast>,
}

/// A B/IPv6 link's settings.
#[derive(Clone)]
pub(crate) struct Ipv6Node {
    interface: Ipv6Addr,
    port: u16,
    share_wildcard_port: bool,
    foreign_device: Option<Bip6ForeignDeviceConfig>,
}

impl NodeLink {
    /// The link's name, as `status()` gives it and as `BACnetClient`'s
    /// `transport` names it.
    pub(crate) fn transport(&self) -> &'static str {
        match self {
            Self::Bip(_) => "bip",
            Self::Ipv6(_) => "ipv6",
        }
    }

    /// The link's address settings, for `repr()`.
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::Bip(link) => format!("{}:{}", link.interface, link.port),
            Self::Ipv6(link) => format!("[{}]:{}", link.interface, link.port),
        }
    }

    /// The B/IP broadcast address a recipient is checked against, `None`
    /// on other links.
    pub(crate) fn bip_broadcast(&self) -> Option<Ipv4Addr> {
        match self {
            Self::Bip(link) => Some(link.broadcast),
            Self::Ipv6(_) => None,
        }
    }

    /// Before a start takes anything: bind what the transport will bind
    /// and let it go, so a port in use is refused with the objects still
    /// on the server. The real bind stays authoritative.
    pub(crate) fn probe(&self) -> PyResult<()> {
        match self {
            Self::Bip(link) => {
                let mut probe = BipTransport::new(link.interface, link.port, link.broadcast);
                probe.set_share_port_by_address(link.share_port_by_address);
                probe.set_share_wildcard_port(link.share_wildcard_port);
                probe.check_bind().map_err(crate::errors::to_py_err)
            }
            Self::Ipv6(_) => Ok(()),
        }
    }

    /// The largest APDU the link can receive, which the identity's is
    /// resolved against.
    pub(super) fn capacity(&self, instance: u32) -> u16 {
        match self {
            Self::Bip(link) => BipTransport::new(link.interface, link.port, link.broadcast)
                .local_receive_apdu_capacity(),
            Self::Ipv6(link) => Bip6Transport::new(link.interface, link.port, Some(instance))
                .local_receive_apdu_capacity(),
        }
    }

    /// `identity` with the Network Port that stands for this link.
    pub(super) fn with_port(
        &self,
        identity: DeviceIdentity,
        instance: u32,
        network_number: u32,
    ) -> PyResult<DeviceIdentity> {
        let identity = match self {
            Self::Bip(link) => {
                identity.with_bip_port(instance, network_number, link.interface, link.port)
            }
            Self::Ipv6(link) => {
                identity.with_bip6_port(instance, network_number, link.interface, link.port)
            }
        };
        identity.map_err(|error| PyValueError::new_err(error.to_string()))
    }

    /// Refuse a `registered_network_port` that can't be this link's: it
    /// must be the declared port, 1 to 255, on a concrete interface.
    pub(super) fn check_registered_port(&self, selected: u32, declared: u32) -> PyResult<()> {
        let concrete = match self {
            Self::Bip(link) => {
                !(link.interface.is_unspecified()
                    || link.interface.is_multicast()
                    || link.interface.is_broadcast()
                    || link.interface == link.broadcast)
            }
            Self::Ipv6(link) => !(link.interface.is_unspecified() || link.interface.is_multicast()),
        };
        if !(1..=255).contains(&selected) || selected != declared || !concrete {
            return Err(PyValueError::new_err(
                "registered_network_port must select the declared 1..255 port on a concrete \
                 unicast interface",
            ));
        }
        Ok(())
    }

    /// What source Audit bindings are checked against on this link.
    pub(super) fn audit_link(&self, instance: u32) -> PyResult<AuditLink> {
        match self {
            Self::Bip(link) => Ok(AuditLink::Bip(link.broadcast)),
            Self::Ipv6(_) => bacnet_transport::bip6::vmac_from_device_instance(instance)
                .map(|vmac| AuditLink::Bip6(vmac.octets()))
                .map_err(|error| PyValueError::new_err(error.to_string())),
        }
    }

    /// The Rust node for one start, on this link.
    pub(crate) async fn build(
        &self,
        config: &NodeConfig,
        served: Option<Served>,
    ) -> Result<Session, bacnet_endpoint::StartError> {
        match self {
            Self::Bip(link) => {
                let spec = BipLink::new(link.interface, link.port, link.broadcast)
                    .share_port_by_address(link.share_port_by_address)
                    .share_wildcard_port(link.share_wildcard_port)
                    .mode(link.mode.clone())
                    .multicast(link.multicast);
                open(
                    bacnet_endpoint::Node::builder(spec),
                    config,
                    served,
                    |builder, source| source.select(builder, Some, |_| None),
                )
                .await
            }
            Self::Ipv6(link) => {
                let mut spec = Bip6Link::new(link.interface, link.port)
                    .share_wildcard_port(link.share_wildcard_port);
                if let Some(foreign) = &link.foreign_device {
                    spec = spec.foreign_device(foreign.clone());
                }
                open(
                    bacnet_endpoint::Node::builder(spec),
                    config,
                    served,
                    |builder, source| {
                        source.select(
                            builder,
                            |_| None,
                            |mac| <[u8; 3]>::try_from(mac.as_slice()).ok().map(Bip6Vmac::new),
                        )
                    },
                )
                .await
            }
        }
    }

    /// The running node's address: `"ip:port"` on B/IP, the VMAC as
    /// `"bip6:0x..."` on B/IPv6, which the node's client sends from.
    pub(crate) async fn local_address(
        &self,
        running: &Running,
        client: &ClientInner,
    ) -> Option<String> {
        match self {
            Self::Bip(_) => running
                .bip_local_address()
                .map(|address| address.to_string()),
            Self::Ipv6(_) => {
                let mac = client.local_mac().await?;
                let vmac = <[u8; 3]>::try_from(mac.as_slice()).ok()?;
                Some(bacnet_transport::bip6::format_vmac_text(Bip6Vmac::new(
                    vmac,
                )))
            }
        }
    }
}

/// The B/IP link keywords, read as `BipEndpoint` reads them.
#[allow(clippy::too_many_arguments)]
fn bip_link(
    py: Python<'_>,
    interface: &str,
    port: u16,
    broadcast_address: &str,
    share_port_by_address: bool,
    share_wildcard_port: bool,
    bbmd: Option<PyRef<'_, crate::bip_options::PyBbmd>>,
    foreign_device: Option<PyRef<'_, crate::bip_options::PyForeignDevice>>,
    multicast: Option<PyRef<'_, crate::bip_options::PyMulticast>>,
) -> PyResult<NodeLink> {
    let mode = crate::bip_options::bip_mode("bip", bbmd, foreign_device)?;
    let interface = crate::bip_options::interface_ipv4(py, interface)?;
    let multicast = crate::bip_options::bip_multicast(
        "bip",
        interface,
        port,
        share_port_by_address,
        &mode,
        multicast,
    )?;
    let broadcast = super::identity::parse_ipv4(broadcast_address, "broadcast_address")?;
    Ok(NodeLink::Bip(Box::new(BipNode {
        interface,
        port,
        broadcast,
        share_port_by_address,
        share_wildcard_port,
        mode,
        multicast,
    })))
}

/// The B/IPv6 link keywords, read as `BACnetClient(transport="ipv6")`
/// reads its own.
fn ipv6_link(
    interface: &str,
    port: u16,
    share_wildcard_port: bool,
    foreign_device: Option<PyRef<'_, crate::bip_options::PyForeignDevice>>,
) -> PyResult<NodeLink> {
    let interface = interface
        .parse::<Ipv6Addr>()
        .map_err(|error| PyValueError::new_err(format!("invalid IPv6 interface: {error}")))?;
    let foreign_device = crate::bip_options::ip_modes("ipv6", None, foreign_device)?.bip6_foreign;
    Ok(NodeLink::Ipv6(Ipv6Node {
        interface,
        port,
        share_wildcard_port,
        foreign_device,
    }))
}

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
    let instance = super::keywords::device_instance(device_instance, silent)?;
    let requests = requests.parse()?;
    let (device, settings) = match instance {
        None => {
            refuse_on_silent(&device.given(), false)?;
            server.refuse_on_silent()?;
            (None, None)
        }
        Some(instance) => {
            let settings = server.parse()?;
            let device = device.parse(
                instance,
                &link,
                &requests,
                settings.mutation.decides_mutations(),
            )?;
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
/// groups.
macro_rules! node_constructor {
    (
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
                device_instance=None,
                *,
                $( $lk $( = $ld )?, )*
                silent=false,
                device_name=Given::unset("BACnet Device".to_string()),
                vendor_id=Given::unset(555),
                device_uuid=None,
                network_number=Given::unset(0),
                network_port_instance=Given::unset(1),
                registered_network_port=None,
                max_apdu=1476,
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
                device_instance: Option<u32>,
                $( $lk: $lt, )*
                silent: bool,
                device_name: Given<String>,
                vendor_id: Given<u16>,
                device_uuid: Option<Vec<u8>>,
                network_number: Given<u32>,
                network_port_instance: Given<u32>,
                registered_network_port: Option<u32>,
                max_apdu: u16,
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
                #[pyo3(from_py_with = super::keywords::mutation_policy)]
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
                let link = ($link)(py, $( $lk ),*)?;
                construct(
                    py,
                    (device_instance, silent),
                    link,
                    DeviceKeywords {
                        device_name,
                        vendor_id,
                        device_uuid,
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
