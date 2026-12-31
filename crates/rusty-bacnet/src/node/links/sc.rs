//! The BACnet/SC link of the `.sc(...)` constructors (#2617, #2930), and its
//! keywords' reader.

use std::time::Duration;

use bacnet_endpoint::link::{LinkNode, OpenLink, ScHubLink};
use bacnet_objects::network_port::ScPortProfile;
use bacnet_transport::sc::{ScHubDialer, ScNpduAdmissionPolicy, ScReconnectConfig, ScTransport};
use bacnet_transport::sc_tls::TlsWebSocket;
use bacnet_types::MacAddr;
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;

use super::NodeLink;
use crate::sc_port::{ScPortKeywords, ScPortStart};

/// The largest APDU a BACnet/SC link can receive.
pub(crate) const CAPACITY: u16 = ScTransport::<TlsWebSocket>::LOCAL_RECEIVE_APDU_CAPACITY;

/// The BACnet/SC link keywords as given.
pub(crate) struct ScLinkKeywords<'a> {
    pub(crate) hub: &'a str,
    pub(crate) vmac: &'a [u8],
    pub(crate) device_uuid: Vec<u8>,
    pub(crate) ca_cert: &'a str,
    pub(crate) client_cert: &'a str,
    pub(crate) client_key: &'a str,
    pub(crate) heartbeat_interval_ms: u64,
    pub(crate) heartbeat_timeout_ms: u64,
    pub(crate) reconnect: Option<ScReconnectConfig>,
    pub(crate) failover_hub: Option<String>,
    pub(crate) connect_timeout_ms: Option<u64>,
    pub(crate) key_exchange: &'a str,
    pub(crate) peer_chain_limit: usize,
    pub(crate) hub_name_check: &'a str,
    pub(crate) hub_key_pins: Option<Vec<String>>,
    pub(crate) authentication: &'a str,
    pub(crate) npdu_admission_policy: ScNpduAdmissionPolicy,
}

/// A BACnet/SC link's settings, checked without I/O: the TLS files are read
/// and the hub dialed when the link opens.
#[derive(Clone)]
pub(crate) struct ScLinkSettings {
    hub: String,
    vmac: [u8; 6],
    device_uuid: [u8; 16],
    ca_cert: String,
    client_cert: String,
    client_key: String,
    heartbeat_interval: Duration,
    heartbeat_timeout: Duration,
    /// The `reconnect` keyword's policy, if any (#1946).
    reconnect: Option<ScReconnectConfig>,
    /// The failover hub's URL, if any; needs `reconnect`.
    failover_hub: Option<String>,
    /// The bound on each dial, if given; the dialer's 10 s if not.
    connect_timeout_ms: Option<u64>,
    /// The key-exchange (#2871) and authentication (#2872) policies, the
    /// peer chain limit (#2891), the hub name check and the hub key pins
    /// (#2855) of every hub dial.
    tls: crate::tls::ScNodeTlsSettings,
    npdu_admission_policy: ScNpduAdmissionPolicy,
}

impl ScLinkKeywords<'_> {
    /// Check the keywords, reading no file and dialing nothing.
    pub(crate) fn parse(self) -> PyResult<ScLinkSettings> {
        let key_exchange = crate::tls::key_exchange_arg("key_exchange", self.key_exchange)?;
        let tls = crate::tls::ScNodeTlsSettings {
            tls: crate::tls::ScTlsSettings {
                key_exchange,
                authentication: crate::tls::authentication_arg(
                    ("authentication", self.authentication),
                    ("key_exchange", key_exchange),
                )?,
                peer_chain_limit: crate::tls::peer_chain_limit_arg(self.peer_chain_limit)?,
            },
            hub_name_check: crate::tls::hub_name_check_arg("hub_name_check", self.hub_name_check)?,
            hub_key_pins: crate::tls::hub_key_pins_arg(
                "hub_key_pins",
                self.hub_key_pins.unwrap_or_default(),
            )?,
        };
        crate::sc_reconnect::hub_options(
            "",
            "sc",
            self.reconnect.is_some(),
            self.failover_hub.as_deref(),
            self.connect_timeout_ms,
        )?;
        // Credential presence first (mirrors hub/client ordering).
        let [ca_cert, client_cert, client_key] = crate::tls::required_sc_credentials(
            "",
            Some(self.ca_cert),
            Some(self.client_cert),
            Some(self.client_key),
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
        // VMAC: length is RuntimeError (hub parity), reservation ValueError.
        let vmac = <[u8; 6]>::try_from(self.vmac)
            .map_err(|_| PyRuntimeError::new_err("vmac must be exactly 6 bytes"))?;
        if vmac == [0; 6] || vmac == [0xff; 6] {
            return Err(PyValueError::new_err(
                "vmac must not be UNKNOWN (all zero) or BROADCAST (all ff)",
            ));
        }
        let device_uuid = crate::node::identity::parse_device_uuid(self.device_uuid, true)?;
        // Heartbeat range without hub I/O (mirrors ScTransport validation).
        let (interval, timeout) = (self.heartbeat_interval_ms, self.heartbeat_timeout_ms);
        if !(3_000..=300_000).contains(&interval) {
            return Err(PyValueError::new_err(format!(
                "heartbeat_interval_ms must be 3000..=300000, got {interval}"
            )));
        }
        if timeout <= interval {
            return Err(PyValueError::new_err(format!(
                "heartbeat_timeout_ms must exceed interval, got interval={interval} \
                 timeout={timeout}"
            )));
        }
        Ok(ScLinkSettings {
            hub: self.hub.to_string(),
            vmac,
            device_uuid,
            ca_cert: ca_cert.to_string(),
            client_cert: client_cert.to_string(),
            client_key: client_key.to_string(),
            heartbeat_interval: Duration::from_millis(interval),
            heartbeat_timeout: Duration::from_millis(timeout),
            reconnect: self.reconnect,
            failover_hub: self.failover_hub,
            connect_timeout_ms: self.connect_timeout_ms,
            tls,
            npdu_admission_policy: self.npdu_admission_policy,
        })
    }
}

/// The BACnet/SC link keywords, checked without I/O.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sc_link(
    _py: Python<'_>,
    hub: &str,
    vmac: Vec<u8>,
    device_uuid: Vec<u8>,
    ca_cert: &str,
    client_cert: &str,
    client_key: &str,
    heartbeat_interval_ms: u64,
    heartbeat_timeout_ms: u64,
    reconnect: Option<PyRef<'_, crate::sc_reconnect::PyScReconnect>>,
    failover_hub: Option<String>,
    connect_timeout_ms: Option<u64>,
    key_exchange: &str,
    peer_chain_limit: usize,
    hub_name_check: &str,
    hub_key_pins: Option<Vec<String>>,
    authentication: &str,
    npdu_per_origin_limit: Option<usize>,
    control_rate_limit: Option<(u32, u32)>,
) -> PyResult<ScLinkSettings> {
    ScLinkKeywords {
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
    }
    .parse()
}

/// The link of a client or a server of its own: `settings`, with nothing to
/// say of a Network Port, which a server adds itself.
pub(crate) fn sc_only_link(settings: ScLinkSettings) -> NodeLink {
    NodeLink::Sc(Box::new(ScNode {
        settings,
        profile: ScPortProfile::default(),
        certificate_files: Default::default(),
        port: ScPortKeywords::default(),
    }))
}

impl ScLinkSettings {
    /// The VMAC the link is configured with. A hub's refusal of it as a
    /// duplicate can change the one the link connects with.
    pub(crate) fn vmac(&self) -> [u8; 6] {
        self.vmac
    }

    /// The device UUID, the link's and the Device's alike.
    pub(crate) fn device_uuid(&self) -> [u8; 16] {
        self.device_uuid
    }

    /// The link these settings describe, its TLS files read now:
    /// RuntimeError when they can't be used.
    pub(crate) fn link(&self) -> PyResult<ScHubLink> {
        let tls = crate::tls::build_client_tls_config(
            Some(&self.ca_cert),
            Some(&self.client_cert),
            Some(&self.client_key),
            &self.tls,
        )
        .map_err(|error| PyRuntimeError::new_err(format!("TLS config error: {error}")))?;
        let mut hubs = ScHubDialer::new(&self.hub, tls);
        if let Some(url) = &self.failover_hub {
            hubs = hubs.failover_url(url);
        }
        if let Some(ms) = self.connect_timeout_ms {
            hubs = hubs.connect_timeout_ms(ms);
        }
        let mut link = ScHubLink::new(hubs, self.vmac, self.device_uuid)
            .heartbeat(self.heartbeat_interval, self.heartbeat_timeout)
            .npdu_admission_policy(self.npdu_admission_policy);
        if let Some(reconnect) = self.reconnect.clone() {
            link = link.reconnect(reconnect);
        }
        Ok(link)
    }
}

/// A node's BACnet/SC link.
#[derive(Clone)]
pub(crate) struct ScNode {
    pub(crate) settings: ScLinkSettings,
    /// What the Device's Network Port says of its certificate Files.
    pub(super) profile: ScPortProfile,
    /// The certificate-File keywords, and whether each was given: they
    /// describe the Device's Network Port, so a silent node refuses them.
    pub(super) certificate_files: [(&'static str, bool); 3],
    /// Who may change the port's certificates and settings, and where they
    /// are kept: the node's server's, so a silent node refuses them.
    pub(super) port: ScPortKeywords,
}

impl ScNode {
    /// The link of a node, whose Device's Network Port has the certificate
    /// Files named here and whose server lets peers change it as `port`
    /// says.
    pub(super) fn with_port(
        settings: ScLinkSettings,
        operational_certificate_file: Option<u32>,
        issuer_certificate_files: Option<(u32, u32)>,
        certificate_signing_request_file: Option<u32>,
        port: ScPortKeywords,
    ) -> PyResult<NodeLink> {
        let profile = crate::sc_identity::port_profile(
            operational_certificate_file,
            issuer_certificate_files,
            certificate_signing_request_file,
        )?;
        Ok(NodeLink::Sc(Box::new(Self {
            settings,
            profile,
            port,
            certificate_files: [
                (
                    "operational_certificate_file",
                    operational_certificate_file.is_some(),
                ),
                (
                    "issuer_certificate_files",
                    issuer_certificate_files.is_some(),
                ),
                (
                    "certificate_signing_request_file",
                    certificate_signing_request_file.is_some(),
                ),
            ],
        })))
    }

    /// Read the TLS files, then dial the hub, for the Device `instance` and
    /// its `server` or for none: the unstarted transport and its handles.
    pub(super) async fn open(
        &self,
        instance: Option<u32>,
        server: Option<ScPortStart<'_>>,
    ) -> PyResult<OpenLink<ScTransport<TlsWebSocket>>> {
        let ports = [MacAddr::from_slice(&self.settings.vmac)];
        let node = match instance {
            Some(instance) => LinkNode::device(instance)
                .with_device_uuid(self.settings.device_uuid)
                .with_sc_port_macs(&ports),
            None => LinkNode::silent(),
        };
        crate::sc_port::open(self.settings.link()?, node, server).await
    }
}
