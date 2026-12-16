//! A BACnet/SC port whose certificates and settings peers may change, from
//! Protocol_Revision 24 (#2852): the two keywords that configure it, and
//! the open of its link.
//!
//! `BACnetServer(sc_port_change_policy=..., sc_certificate_storage=...)`
//! and `BACnetNode.sc(port_change_policy=..., certificate_storage=...)`
//! take the same values ([`ScPortKeywords`]). The policy is a callable
//! that receives a frozen `ScPortChangeContext` and returns a bool, or
//! `"deny_all"`, which is also what a server given none runs: a peer
//! changes nothing. The callable stands in for the Rust
//! `ServerPolicy::authorize_sc_port_change` and runs as `mutation_policy`'s
//! does ([`PolicyCallable`]): on Tokio's blocking pool with no database
//! guard held, an exception or anything but a bool denying.
//!
//! [`open`] is the one way a Python server's or node's BACnet/SC hub link
//! opens: the Rust server builder's own rule checks the claim and puts the
//! stored certificates in force before the first dial (Decision (lead,
//! 2026-12-16)).

use std::sync::Arc;

use bacnet_objects::network_port::{FileScPortPersistence, ScPortAtStart, check_sc_link_has_port};
use bacnet_server::host::NodeServerBuilder;
use bacnet_server::sc_port_change::{ScPortChangeContext, ScPortChangeKind};
use bacnet_server::server::ServerBuilder;
use bacnet_transport::link::{LinkNode, LinkSpec, OpenLink, ScHubLink};
use bacnet_transport::sc::ScTransport;
use bacnet_transport::sc_tls::TlsWebSocket;
use bacnet_types::MacAddr;
use bacnet_types::protocol_revision::ProtocolRevision;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyString, PyTuple};

use crate::app_transport::AppTransport;
use crate::errors::to_py_err;
use crate::mutation_policy::{MutationSetting, PolicyCallable, provenance_kind};

#[cfg(test)]
#[path = "sc_port_tests.rs"]
mod tests;

/// The keywords' names on `BACnetServer`: the policy's, then the storage's.
pub(crate) const SERVER_KEYWORDS: [&str; 2] = ["sc_port_change_policy", "sc_certificate_storage"];

/// Their names on `BACnetNode.sc`, whose link keywords take no prefix.
pub(crate) const NODE_KEYWORDS: [&str; 2] = ["port_change_policy", "certificate_storage"];

/// The two keywords as given. Left out, peers change nothing and nothing
/// is stored.
#[derive(Clone, Default)]
pub(crate) struct ScPortKeywords {
    names: [&'static str; 2],
    /// Whether the policy was given, `"deny_all"` included.
    policy_given: bool,
    policy: Option<Arc<PolicyCallable>>,
    storage: Option<Arc<FileScPortPersistence>>,
}

impl ScPortKeywords {
    /// Read them, `names` being what the class calls them. The storage's
    /// path is resolved against the current directory now, as
    /// `device_storage_path` is; nothing is opened.
    pub(crate) fn parse(
        names: [&'static str; 2],
        policy: Option<&Bound<'_, PyAny>>,
        storage: Option<String>,
    ) -> PyResult<Self> {
        let expected = || format!("{} must be 'deny_all' or a callable", names[0]);
        let callable = match policy {
            None => None,
            Some(value) => match value.cast::<PyString>() {
                Ok(name) if name.to_str()? == "deny_all" => None,
                Ok(_) => return Err(PyValueError::new_err(expected())),
                Err(_) if value.is_callable() => {
                    Some(Arc::new(PolicyCallable::new(value, names[0])))
                }
                Err(_) => return Err(PyTypeError::new_err(expected())),
            },
        };
        let storage = storage.map(|path| {
            let path = std::path::PathBuf::from(path);
            let path = std::path::absolute(&path).unwrap_or(path);
            FileScPortPersistence::new(path).map(Arc::new)
        });
        Ok(Self {
            names,
            policy_given: policy.is_some(),
            policy: callable,
            storage: storage.transpose().map_err(to_py_err)?,
        })
    }

    /// Each keyword with whether it was given.
    pub(crate) fn given(&self) -> [(&'static str, bool); 2] {
        let [policy, storage] = self.names;
        [
            (policy, self.policy_given),
            (storage, self.storage.is_some()),
        ]
    }

    /// Refuse a policy nothing would ask: below revision 24 no peer can
    /// change the port, and a `mutation_policy` that refuses every write
    /// leaves nothing to decide (#2886).
    pub(crate) fn check_policy(
        &self,
        claimed: ProtocolRevision,
        mutation: &MutationSetting,
    ) -> PyResult<()> {
        let name = self.names[0];
        if self.policy_given && claimed < ProtocolRevision::R24 {
            return Err(PyValueError::new_err(format!(
                "{name} needs protocol_revision=24 or later: below it no peer can change the \
                 BACnet/SC port"
            )));
        }
        if self.policy.is_some() && mutation.refuses_every_write() {
            return Err(PyValueError::new_err(format!(
                "{name} would never be asked: mutation_policy refuses every write it would \
                 decide"
            )));
        }
        Ok(())
    }

    /// Refuse a keyword given to a device that has no BACnet/SC port
    /// (`held`) for it to act on.
    pub(crate) fn check_port(&self, held: bool) -> PyResult<()> {
        match self.given().iter().find(|(_, given)| *given && !held) {
            None => Ok(()),
            Some((name, _)) => Err(PyValueError::new_err(format!(
                "{name} configures the server's BACnet/SC Network Port, and it has none: add \
                 one with add_sc_network_port()"
            ))),
        }
    }

    /// The callable that decides each change, if one was given.
    pub(crate) fn policy(&self) -> Option<&Arc<PolicyCallable>> {
        self.policy.as_ref()
    }

    /// Where the port's activated certificates are kept, if anywhere.
    pub(crate) fn storage(&self) -> Option<&Arc<FileScPortPersistence>> {
        self.storage.as_ref()
    }
}

/// What the open of a BACnet/SC link needs of the server it will carry.
pub(crate) struct ScPortStart<'a> {
    /// The start's server builder: its storage and its ReinitializeDevice
    /// handler.
    pub(crate) builder: &'a ServerBuilder<AppTransport>,
    /// The revision the Device claims.
    pub(crate) claimed: ProtocolRevision,
    /// The BACnet/SC ports among the objects the start will serve.
    pub(crate) ports: Vec<ScPortAtStart>,
}

/// Open `link` for `node`, dialling its hub: with a `server`, only once the
/// server's BACnet/SC port has what its claim needs and runs the
/// certificates its storage holds
/// ([`NodeServerBuilder::restore_sc_ports_before_dial`]). A refusal comes
/// before any connection.
pub(crate) async fn open(
    link: ScHubLink,
    node: LinkNode<'_>,
    server: Option<ScPortStart<'_>>,
) -> PyResult<OpenLink<ScTransport<TlsWebSocket>>> {
    if let (Some(server), Some(port)) = (server, link.sc_port()) {
        check_sc_link_has_port(server.claimed, !server.ports.is_empty()).map_err(to_py_err)?;
        server
            .builder
            .restore_sc_ports_before_dial(&server.ports, port)
            .await
            .map_err(to_py_err)?;
    }
    Box::pin(link.open(node)).await.map_err(to_py_err)
}

/// What a change changes, as `ScPortChangeContext` names it.
fn kind_name(kind: ScPortChangeKind) -> &'static str {
    match kind {
        ScPortChangeKind::DirectInitiate => "direct_initiate",
        ScPortChangeKind::DirectAccept => "direct_accept",
        ScPortChangeKind::Command(_) => "command",
        ScPortChangeKind::Activate => "activate",
        ScPortChangeKind::OperationalCertificate => "operational_certificate",
        ScPortChangeKind::IssuerCertificate(1) => "issuer_certificate_1",
        ScPortChangeKind::IssuerCertificate(2) => "issuer_certificate_2",
        // No policy is asked about a start, and a later kind has no name
        // here yet: a callable that allows by name denies it.
        _ => "other",
    }
}

/// One change to a BACnet/SC port a Python `sc_port_change_policy` callable
/// is asked to allow: a frozen copy of the redacted Rust context.
#[pyclass(
    name = "ScPortChangeContext",
    module = "rusty_bacnet",
    frozen,
    skip_from_py_object
)]
pub(crate) struct PyScPortChangeContext {
    port: u32,
    kind: ScPortChangeKind,
    pending: Vec<ScPortChangeKind>,
    source_mac: MacAddr,
    source_network: Option<(u16, MacAddr)>,
    provenance: &'static str,
    principal: Option<[u8; 32]>,
    forwarding_peer_principal: Option<[u8; 32]>,
    invoke_id: u8,
}

impl PyScPortChangeContext {
    pub(crate) fn new(context: &ScPortChangeContext) -> Self {
        Self {
            port: context.port,
            kind: context.kind,
            pending: context.pending.clone(),
            source_mac: context.source_mac.clone(),
            source_network: context
                .source_network
                .as_ref()
                .map(|source| (source.network, source.mac_address.clone())),
            provenance: provenance_kind(&context.provenance),
            principal: context.principal().map(|principal| principal.leaf_sha256()),
            forwarding_peer_principal: context
                .forwarding_peer_principal()
                .map(|principal| principal.leaf_sha256()),
            invoke_id: context.invoke_id,
        }
    }
}

#[pymethods]
impl PyScPortChangeContext {
    /// The Network Port that would change: its instance number.
    #[getter]
    fn port(&self) -> u32 {
        self.port
    }

    /// What would change: `"operational_certificate"`,
    /// `"issuer_certificate_1"` or `"issuer_certificate_2"` (a write to that
    /// certificate's File), `"direct_initiate"` or `"direct_accept"` (a
    /// direct-connect setting), `"command"` (a write to Command, see
    /// `command`) or `"activate"` (a ReinitializeDevice that puts what is
    /// `pending` into effect). `"other"` is a change this release has no
    /// name for.
    #[getter]
    fn kind(&self) -> &'static str {
        kind_name(self.kind)
    }

    /// The value written to Command, for `kind` `"command"`; else None.
    #[getter]
    fn command(&self) -> Option<u32> {
        match self.kind {
            ScPortChangeKind::Command(command) => Some(command.to_raw()),
            _ => None,
        }
    }

    /// For `"activate"`, what waits to go into effect, in the names `kind`
    /// uses; empty for any other kind.
    #[getter]
    fn pending<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::new(py, self.pending.iter().map(|kind| kind_name(*kind)))
    }

    /// The immediate link source: the requester, or the last router.
    #[getter]
    fn source_mac<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, &self.source_mac)
    }

    /// The originating network a routed request claims, else None.
    #[getter]
    fn source_network(&self) -> Option<u16> {
        self.source_network.as_ref().map(|(network, _)| *network)
    }

    /// The originating MAC a routed request claims, else None.
    #[getter]
    fn source_address<'py>(&self, py: Python<'py>) -> Option<Bound<'py, PyBytes>> {
        self.source_network
            .as_ref()
            .map(|(_, mac)| PyBytes::new(py, mac))
    }

    /// How the request arrived, as `MutationContext.provenance` gives it:
    /// `"relayed_origin"` through a BACnet/SC hub, whose `source_mac` is
    /// then what the hub says it is.
    #[getter]
    fn provenance(&self) -> &'static str {
        self.provenance
    }

    /// The SHA-256 of the verified leaf certificate of the peer that
    /// originated the request, when it came over a direct BACnet/SC
    /// connection without a routed source; None otherwise. A Python server
    /// has no direct SC listener, so this is None today.
    #[getter]
    fn principal<'py>(&self, py: Python<'py>) -> Option<Bound<'py, PyBytes>> {
        self.principal
            .as_ref()
            .map(|principal| PyBytes::new(py, principal))
    }

    /// The SHA-256 of the verified leaf certificate of the direct SC peer
    /// that handed the request over, a router included; None otherwise.
    #[getter]
    fn forwarding_peer_principal<'py>(&self, py: Python<'py>) -> Option<Bound<'py, PyBytes>> {
        self.forwarding_peer_principal
            .as_ref()
            .map(|principal| PyBytes::new(py, principal))
    }

    /// The request's invoke ID.
    #[getter]
    fn invoke_id(&self) -> u8 {
        self.invoke_id
    }

    fn __repr__(&self) -> String {
        format!(
            "ScPortChangeContext(port={}, kind='{}', invoke_id={})",
            self.port,
            kind_name(self.kind),
            self.invoke_id
        )
    }

    /// Refuses `copy` and `pickle`, like the other values the bindings hand
    /// to callbacks. See [`crate::types::not_picklable`].
    fn __reduce__(slf: &Bound<'_, Self>) -> PyResult<()> {
        Err(crate::types::not_picklable(slf.as_any()))
    }
}

/// Register `ScPortChangeContext` with the module.
pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyScPortChangeContext>()
}
