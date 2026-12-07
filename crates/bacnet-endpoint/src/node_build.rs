//! What [`NodeBuilder::build`] does: the checks that need no I/O, then the
//! node composed over the opened link (#2617).

use bacnet_server::server::{BACnetServer, NodeBuilderFacts, ServerBuilder};
use bacnet_transport::link::{LinkHandles, LinkNode, LinkSpec, OpenLink};
use bacnet_transport::port::GroupDestinations;
use bacnet_types::MacAddr;
use bacnet_types::data_link::DataLink;

use super::node_builder::NodeSettings;
use super::*;
use crate::source_audit::recipient::{SourceLink, SourceRoutes};

/// A refused setting of a node's builder.
fn refused(why: &'static str) -> Error {
    Error::invalid_config(why)
}

/// The transport and the handles of an opened link.
pub(crate) fn open_parts<T>(open: OpenLink<T>) -> (T, LinkHandles) {
    let OpenLink {
        transport, handles, ..
    } = open;
    (transport, handles)
}

/// A six-octet B/IP MAC as the socket address it encodes.
fn bip_socket(mac: &[u8]) -> Option<std::net::SocketAddrV4> {
    let octets: [u8; 6] = mac.try_into().ok()?;
    let [a, b, c, d, high, low] = octets;
    Some(std::net::SocketAddrV4::new(
        std::net::Ipv4Addr::new(a, b, c, d),
        u16::from_be_bytes([high, low]),
    ))
}

/// The server a node runs when its builder was given none.
#[derive(Clone, Copy)]
enum DefaultServer {
    /// A silent client, or a client-only session: no server.
    None,
    /// A node with a Device: the standalone default.
    Standalone,
    /// A session with a server role made through the endpoint builders:
    /// the read-only stance a session had without a builder.
    ReadOnly,
}

/// A node's settings once every check that needs no I/O has passed.
pub(crate) struct Prepared {
    settings: Box<NodeSettings>,
    default_server: DefaultServer,
    /// The MACs of the identity's BACnet/SC ports, for a BACnet/SC link.
    sc_ports: Vec<MacAddr>,
    /// The link is IPv4 B/IP, whose bindings the node keeps as socket
    /// addresses.
    bip: bool,
}

impl NodeSettings {
    /// The role of the session the node is: the endpoint builders' own, or
    /// both roles with a Device and the client's alone without.
    fn role(&self) -> SessionRole {
        self.legacy_role.unwrap_or(if self.identity.is_some() {
            SessionRole::Both
        } else {
            SessionRole::ClientOnly
        })
    }

    fn default_server(&self) -> DefaultServer {
        match self.legacy_role {
            Some(SessionRole::ServerOnly | SessionRole::Both) => DefaultServer::ReadOnly,
            Some(SessionRole::ClientOnly) => DefaultServer::None,
            None if self.identity.is_some() => DefaultServer::Standalone,
            None => DefaultServer::None,
        }
    }

    /// What the node is, and what may not stand beside that (the note's
    /// §4.2). A session made through the endpoint builders is checked at
    /// its start instead.
    fn check_shape(&self, server: Option<&NodeBuilderFacts>) -> Result<(), Error> {
        match (&self.identity, self.silent) {
            (None, false) => {
                return Err(refused(
                    "a node is either given a Device or made a silent client: call device() \
                     for a node that serves a Device and can ask, or silent_client() for one \
                     that only asks and answers nothing",
                ));
            }
            (Some(_), true) => {
                return Err(refused(
                    "a node is either given a Device or made a silent client: device() and \
                     silent_client() were both called",
                ));
            }
            _ => {}
        }
        if self.mapped_after_server {
            return Err(refused(
                "map_transport() came after server(): a server builder is typed by the \
                 transport it runs on, so call map_transport() first and give server() a \
                 builder for the mapped transport",
            ));
        }
        let Some(identity) = &self.identity else {
            return self.check_silent(server.is_some());
        };
        if let Some(path) = &self.device_storage_path
            && self.database.is_some()
        {
            return Err(device_identity::storage_refused(
                path,
                "the node was given a database, whose Device brings its own storage",
            ));
        }
        device_identity::segment_timeout_agrees(identity, self.requests)?;
        if let Some(facts) = server {
            self.check_server(facts)?;
        }
        if self.source_audit_reporter.is_some() {
            // The standalone default lets any peer write.
            if !server.is_some_and(|facts| facts.decides_mutations) {
                return Err(refused(
                    "source_audit_reporter() needs a server whose policy decides mutations, so \
                     that no peer rewrites the audited Device's recipient unasked: give \
                     server() a builder with such a policy (a ServerPolicy whose \
                     decides_mutations is true, MutationPolicy::DenyAll, or \
                     read_only_server())",
                ));
            }
            if self.database.is_none() {
                return Err(refused(
                    "source_audit_reporter() names an object of the node's database: give it \
                     with database()",
                ));
            }
        }
        Ok(())
    }

    /// A silent client has no Device: what describes or serves one would be
    /// taken and then do nothing (#2886).
    fn check_silent(&self, server: bool) -> Result<(), Error> {
        if server {
            return Err(refused(
                "server() needs device(): a silent client serves nothing",
            ));
        }
        if self.database.is_some() {
            return Err(refused(
                "database() needs device(): a silent client serves no objects",
            ));
        }
        if self.device_storage_path.is_some() {
            return Err(refused(
                "device_storage_path() needs device(): a silent client has no Device for \
                 peers to write",
            ));
        }
        if self.registered_network_port.is_some() {
            return Err(refused(
                "registered_network_port() needs device(): a silent client has no Network \
                 Port object",
            ));
        }
        if self.source_audit_reporter.is_some() {
            return Err(refused(
                "source_audit_reporter() needs device(): a silent client has no Audit Reporter",
            ));
        }
        Ok(())
    }

    /// What a server builder may not bring to a node: each is the node's.
    fn check_server(&self, facts: &NodeBuilderFacts) -> Result<(), Error> {
        if facts.transport {
            return Err(refused(
                "server(): the builder has a transport, and the node's server runs on the \
                 node's link",
            ));
        }
        if facts.database {
            return Err(refused(
                "server(): the builder has a database; give it to the node with database(), \
                 whose objects the server serves",
            ));
        }
        if facts.registered_network_port {
            return Err(refused(
                "server(): the builder names a registered Network Port; name it on the node \
                 with registered_network_port(), which reserves and publishes it",
            ));
        }
        if facts.device_storage {
            return Err(refused(
                "server(): the builder names a Device storage path; name it on the node with \
                 device_storage_path(), which builds the node's Device",
            ));
        }
        if self.source_audit_reporter.is_some() && facts.audit_reporters {
            return Err(refused(
                "server(): the builder has Audit Reporters beside the node's \
                 source_audit_reporter(), and the Device has one Audit recipient",
            ));
        }
        Ok(())
    }

    /// The source Audit bindings against the link's own address, when the
    /// link knows it before it is open: `reference`, the address a binding
    /// may not name. The start checks them again on the started link.
    fn check_bindings(
        &self,
        kind: Option<DataLink>,
        reference: Option<&MacAddr>,
    ) -> Result<(), Error> {
        let Some(reference) = reference else {
            return Ok(());
        };
        let link = match (kind, bip_socket(reference)) {
            (Some(DataLink::Bip), Some(broadcast)) => SourceLink::Bip(broadcast),
            _ => SourceLink::Other {
                local: reference.clone(),
                groups: GroupDestinations::unknown(),
            },
        };
        SourceRoutes::for_link(&self.bindings, link)?
            .bind_routed(&self.routed)
            .map(drop)
    }

    /// The MACs of the identity's BACnet/SC ports, once they agree with a
    /// BACnet/SC link's VMAC (#2852): what the link is told, and checks
    /// again. No other kind of link reads them.
    fn sc_ports(
        &self,
        kind: Option<DataLink>,
        vmac: Option<&MacAddr>,
    ) -> Result<Vec<MacAddr>, Error> {
        let (Some(identity), Some(DataLink::Sc)) = (&self.identity, kind) else {
            return Ok(Vec::new());
        };
        let ports = identity.network_ports();
        bacnet_objects::device_identity::check_sc_link_ports(ports, vmac.map(MacAddr::as_slice))?;
        Ok(bacnet_objects::device_identity::sc_link_ports(ports)?
            .map(|port| port.mac.clone())
            .collect())
    }

    /// What the link is told of the node: its Device's instance and UUID
    /// and the MACs of its BACnet/SC ports, or nothing of a node without a
    /// Device.
    fn link_node<'a>(&self, sc_ports: &'a [MacAddr]) -> LinkNode<'a> {
        match &self.identity {
            Some(identity) => LinkNode::device(identity.instance())
                .with_device_uuid(identity.device_uuid())
                .with_sc_port_macs(sc_ports),
            None => LinkNode::silent(),
        }
    }

    /// Every check that needs no I/O, in the order a refusal is reported:
    /// what the node is, the node's own settings, its source Audit
    /// bindings, the link's settings, `extra` (an endpoint builder's own
    /// wording of a refusal), then the identity against the link. Gives the
    /// MACs the link is told.
    pub(crate) fn check<L: LinkSpec>(
        &self,
        link: &L,
        server: Option<&NodeBuilderFacts>,
        extra: impl FnOnce() -> Result<(), Error>,
    ) -> Result<Vec<MacAddr>, Error> {
        if self.legacy_role.is_none() {
            self.check_shape(server)?;
        }
        if self.queue_capacity == 0 {
            return Err(refused(
                "endpoint session queue capacity must be greater than zero",
            ));
        }
        self.requests.validate()?;
        let kind = link.data_link();
        let reference = link
            .binding_reference()
            .map(|reference| L::peer_mac(&reference));
        self.check_bindings(kind, reference.as_ref())?;
        link.validate(LinkNode::silent())?;
        extra()?;
        if let (None, Some(identity), Some(kind)) = (self.legacy_role, &self.identity, kind) {
            identity.protocol_revision().check_data_link(kind)?;
        }
        let sc_ports = self.sc_ports(kind, reference.as_ref())?;
        link.validate(self.link_node(&sc_ports))?;
        Ok(sc_ports)
    }
}

/// A checked builder taken apart: its link, the server builder it was
/// given, and the rest.
pub(crate) type Parts<L> = (
    L,
    Option<Box<ServerBuilder<<L as LinkSpec>::Transport>>>,
    Prepared,
);

impl<L: LinkSpec> NodeBuilder<L> {
    /// Checks everything that needs no I/O and takes the builder apart: its
    /// link to open, the server builder it was given and the rest, ready to
    /// compose the node over the opened link. A refusal hands back the
    /// database.
    pub(crate) fn prepare(self) -> Result<Parts<L>, StartError> {
        self.prepare_with(|_| Ok(()))
    }

    /// [`prepare`](Self::prepare), with an endpoint builder's own wording
    /// of a refusal, `extra`, made before the identity meets the link.
    #[inline(never)]
    pub(crate) fn prepare_with(
        self,
        extra: impl FnOnce(&NodeSettings) -> Result<(), Error>,
    ) -> Result<Parts<L>, StartError> {
        let Self {
            link,
            mut settings,
            server,
        } = self;
        let facts = server.as_deref().map(ServerBuilder::node_facts);
        match settings.check(&link, facts.as_ref(), || extra(&settings)) {
            Ok(sc_ports) => {
                let prepared = Prepared {
                    default_server: settings.default_server(),
                    bip: link.data_link() == Some(DataLink::Bip),
                    settings,
                    sc_ports,
                };
                Ok((link, server, prepared))
            }
            Err(error) => Err(start_refused(error, settings.database.take())),
        }
    }

    /// Builds the node without waiting, over the transport `open` makes of
    /// the link: for the endpoint builders, whose links open at once and
    /// which may wrap the transport in another type. They give the builder
    /// no server.
    pub(crate) fn build_with<U: TransportPort + 'static>(
        self,
        open: impl FnOnce(L, LinkNode<'_>) -> Result<(U, LinkHandles), Error>,
    ) -> Result<Node<U>, StartError> {
        let (link, server, prepared) = self.prepare()?;
        debug_assert!(server.is_none(), "an endpoint builder holds no server");
        match open(link, prepared.link_node()) {
            Ok((transport, handles)) => prepared.finish(transport, handles, None),
            Err(error) => Err(prepared.refused(error)),
        }
    }
}

impl<L: LinkSpec> NodeBuilder<L> {
    /// The link alone, for an endpoint builder's `build_transport`, which
    /// refuses what only a session can keep: a bare transport would
    /// discard it.
    pub(crate) fn transport_only(self) -> Result<L, Error> {
        let settings = &self.settings;
        if settings.registered_network_port.is_some() {
            return Err(refused(
                "Network Port registration requires build_session()",
            ));
        }
        if settings.device_storage_path.is_some() {
            return Err(refused("a Device storage path requires build_session()"));
        }
        if !settings.bindings.is_empty() || !settings.routed.is_empty() {
            return Err(refused("source Audit route data requires build_session()"));
        }
        Ok(self.link)
    }
}

impl Prepared {
    /// What the link is told of the node as it opens.
    pub(crate) fn link_node(&self) -> LinkNode<'_> {
        self.settings.link_node(&self.sc_ports)
    }

    /// A build refused for `error`, handing back the database (#2766).
    pub(crate) fn refused(mut self, error: Error) -> StartError {
        start_refused(error, self.settings.database.take())
    }

    /// The unstarted node over the opened link: `transport`, with the
    /// link's `handles`, and `server` when the builder was given one for
    /// this transport type.
    ///
    /// A node made through [`NodeBuilder`]'s own API is checked once more
    /// here, against what only the opened link tells (a prebuilt
    /// transport's own address and kind, the links behind a router's
    /// application port), while the database is still the caller's.
    #[inline(never)]
    pub(crate) fn finish<T: TransportPort + 'static>(
        self,
        transport: T,
        handles: LinkHandles,
        server: Option<Box<ServerBuilder<T>>>,
    ) -> Result<Node<T>, StartError> {
        let Self {
            settings,
            default_server,
            bip,
            sc_ports: _,
        } = self;
        let settings = *settings;
        let config = SessionConfig {
            queue_capacity: settings.queue_capacity,
            requests: settings.requests,
            max_apdu_length: settings
                .max_apdu_length
                .unwrap_or(SessionConfig::default().max_apdu_length),
            accept_complex_ack_for_simple_services: settings.accept_complex_ack_for_simple_services,
        };
        let mut node = Node::compose(transport, handles, settings.role(), config);
        for (device, mac) in settings.bindings {
            match bip.then(|| bip_socket(&mac)).flatten() {
                Some(address) => node.source_audit_bindings.push((device, address)),
                None => node.source_audit_link_bindings.push((device, mac)),
            }
        }
        node.source_audit_routed_bindings = settings.routed;
        if settings.legacy_role.is_none()
            && let Err(error) = node.check_opened(settings.identity.as_ref())
        {
            return Err(start_refused(error, settings.database));
        }
        if let Some(db) = settings.database {
            node = node.with_database(db);
        }
        node.device_storage_path = settings.device_storage_path;
        if let Some(identity) = settings.identity {
            node = node.device(identity);
        }
        node.registered_network_port = settings.registered_network_port;
        node.source_audit_reporter = settings.source_audit_reporter;
        node.server_builder = server
            .map(|builder| *builder)
            .or_else(|| match default_server {
                DefaultServer::None => None,
                DefaultServer::Standalone => Some(BACnetServer::generic_builder()),
                DefaultServer::ReadOnly => Some(read_only_server()),
            });
        Ok(node)
    }
}

impl<T: TransportPort + 'static> Node<T> {
    /// The checks of a build that only the opened link allows, before the
    /// node takes its database: source Audit bindings by the link's exact
    /// rule, and the identity against the kinds of link the transport
    /// reports. The start makes both again.
    fn check_opened(
        &self,
        identity: Option<&crate::identity::DeviceIdentity>,
    ) -> Result<(), Error> {
        let bound = !self.source_audit_bindings.is_empty()
            || !self.source_audit_link_bindings.is_empty()
            || !self.source_audit_routed_bindings.is_empty();
        if bound {
            self.prepare_source_routes()?;
        }
        match identity {
            Some(identity) => self.check_identity_links(identity),
            None => Ok(()),
        }
    }

    /// The database of a node that is not running, when no one else holds
    /// it: as it was given, or as a refused preflight left it.
    pub(super) fn take_unshared_database(&mut self) -> Option<ObjectDatabase> {
        let db = self.database.take()?;
        match Arc::try_unwrap(db) {
            Ok(db) => Some(db.into_inner()),
            Err(shared) => {
                self.database = Some(shared);
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "node_builder_tests.rs"]
mod tests;
