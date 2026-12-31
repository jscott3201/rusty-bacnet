//! `node.client` (#2617): a `BACnetClient` on a node's link. It is the
//! standalone class, running on the node's full client, so every method
//! works the same; only its lifetime differs. The node starts and stops it.

use super::*;

impl BACnetClient {
    /// An empty client for a node on a `transport` link (`"bip"`, `"ipv6"`,
    /// `"sc"`, `"mstp"` or `"router"`), which takes the addresses that
    /// link's standalone client takes. The node fills it with its full
    /// client at each start ([`state::ClientState::seat`]). The start
    /// keywords of a standalone client have no use here; they keep their
    /// defaults.
    pub(crate) fn for_node(transport: &str) -> Self {
        Self {
            inner: Arc::new(state::ClientState::for_node()),
            table_reads: Default::default(),
            transport_type: transport.to_string(),
            interface: std::net::Ipv4Addr::UNSPECIFIED,
            port: 0,
            broadcast_address: String::new(),
            share_port_by_address: false,
            share_wildcard_port: false,
            bip_mode: bacnet_transport::bip::BipMode::default(),
            bip6_foreign: None,
            multicast: None,
            apdu_timeout_ms: 0,
            sc_hub: None,
            sc_vmac: None,
            sc_device_uuid: [0; 16],
            sc_npdu_admission_policy: bacnet_transport::sc::ScNpduAdmissionPolicy::default(),
            sc_ca_cert: None,
            sc_client_cert: None,
            sc_client_key: None,
            sc_heartbeat_interval_ms: None,
            sc_heartbeat_timeout_ms: None,
            reconnect: None,
            sc_failover_hub: None,
            sc_connect_timeout_ms: None,
            sc_tls: Default::default(),
            ipv6_interface: None,
            ipv6_device_instance: None,
            mstp: crate::mstp_py::MstpOptions {
                serial_port: None,
                baud: 0,
                mac: 0,
                max_master: 0,
                max_info_frames: 0,
                extended_frames: false,
                echo: false,
                echo_grace_ms: None,
                timing: crate::mstp_py::MstpTiming::default(),
            },
            router: None,
            min_request_interval_ms: 0,
            write_policy: bacnet_ops::WritePolicy::default(),
            resolve_scope: bacnet_ops::ResolveScope::Local,
            watch_settings: bacnet_ops::WatchSettings::default(),
            // The node's config set its client's (#2721).
            accept_complex_ack_for_simple_services: false,
        }
    }

    /// The state the node keeps, to fill this client and close it.
    pub(crate) fn state(&self) -> ClientInner {
        Arc::clone(&self.inner)
    }
}
