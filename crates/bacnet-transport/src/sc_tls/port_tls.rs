//! The TLS configuration a BACnet/SC port's link runs on, shared by its hub
//! dials and its port (#2852, design note §6.5 and §6.6).
//!
//! [`ScPortTls`] holds the configuration in effect. A link dials its hub
//! through it ([`ScPortTls::connect`], or an
//! [`ScHubDialer`](crate::sc::ScHubDialer)), and the port reads and changes it
//! through the link's [`ScPortStatus`](bacnet_types::sc_port::ScPortStatus):
//!
//! - **Before the first connection**, [`ScPortTls::restore_stored`] puts
//!   the set the port's storage holds in force, through the TLS library's
//!   start verdict, with its direct-connect settings. A set it refuses
//!   never runs, and nothing has connected yet. Once anything has dialled
//!   or accepted, it refuses: the stored set must be in force before the
//!   link's first connection, never after it.
//! - **At the server's start**, the port asks the link to run the stored
//!   set again ([`ScPortTls::restore_at_start`]). The set restored before
//!   the first connection runs already, so nothing changes; any other set
//!   is refused, since the link has connected under what it runs.
//! - **At an activation**, [`ScPortTls::prepare`] builds the new
//!   configuration through the candidate's verdict
//!   ([`ScNodeTlsConfig::prepare_port_changes`]) and runs the hub-chain
//!   check on it, with no guard held. The swap replaces the configuration
//!   and moves the generation on, at once. Its reconnect, run after the
//!   reply, tells the receive loop to give up the hub connection, which
//!   recovery dials again under the new configuration, and retires each
//!   direct connection the port no longer admits. A swap of the
//!   direct-connect settings alone leaves the generation but moves a swap
//!   count: every preparation made before any other swap is refused.
//!
//! **Direct connections** go through it too, on a link that dials them
//! with [`ScTransport::with_direct_port_tls`] and accepts them with a
//! listener from [`DirectAcceptConfig::for_port`]: each dial and accept
//! takes the configuration in effect, and the direct-connect settings in
//! effect turn each role on or off. A role turned off refuses new
//! connections from the swap on, and its reconnect retires those it has;
//! a connection admitted under the configuration in effect stays.
//!
//! **Generations.** Each configuration the swap installs has its own TLS
//! configurations, so no session made under the old trust is resumed.
//! A hub dial notes the generation it started under; one that finishes
//! after a swap is closed before the transport takes it, and one admitted
//! before the swap is given up by the reconnect. A direct dial or accept
//! notes it too, and the direct registry admits it only while that
//! generation is in effect and its role is on, checked under the
//! registry's lock, so a connection made across a swap is closed before
//! any NPDU crosses it.
//!
//! **Locks.** One mutex, held for a copy or a replacement only: no I/O,
//! no verification and no await under it. The direct registry takes it
//! inside its own, to admit a connection; nothing here takes the
//! registry's while holding it.
//!
//! [`ScTransport::with_direct_port_tls`]: crate::sc::ScTransport::with_direct_port_tls
//! [`DirectAcceptConfig::for_port`]: super::DirectAcceptConfig::for_port

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier};
use bacnet_types::error::Error;
use bacnet_types::sc_port::{
    ScPortCertificatePems, ScPortChanges, ScPortReconnect, ScPortRefusal, ScPortRestore, ScPortSwap,
};
use bacnet_types::sync::MutexExt;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio::sync::watch;
use tracing::info;

use super::{ScNodeTlsConfig, TlsWebSocket};
use crate::sc::direct_membership::{DirectMembership, DirectRole};
use crate::sc::{ScConnectError, ScTransport, ScWebSocketErrorKind};
use crate::sc_frame::Vmac;

/// The TLS configuration a BACnet/SC port's link runs on, shared by the
/// link's hub dials and its port. Clones share it.
///
/// A link built through [`connect`](Self::connect) dials its hub, and
/// redials it, with the configuration in effect here, and dials and
/// accepts direct connections through it when it is given them
/// ([`ScTransport::with_direct_port_tls`],
/// [`DirectAcceptConfig::for_port`](super::DirectAcceptConfig::for_port)).
/// Such a link puts the set its port's storage holds in force before it
/// first connects ([`restore_stored`](Self::restore_stored)), and, once
/// started with reconnects on, takes its port's certificate and
/// direct-connect changes. A link given another connector, a failover hub
/// or a direct dial or listener of another configuration takes none.
#[derive(Clone)]
pub struct ScPortTls {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    /// The generation each reconnect asks the hub connection to be made
    /// under; the receive loop gives up its connection when it moves.
    sweeps: watch::Sender<u64>,
    /// Whether direct connections are initiated, and accepted: the
    /// settings in effect, on until a stored set or a change turns one
    /// off. Written under `state`'s lock; read without it on the send
    /// path, and under it where a connection is admitted.
    initiates: AtomicBool,
    accepts: AtomicBool,
}

struct State {
    config: ScNodeTlsConfig,
    /// The certificates `config` runs on, as the port's Files hold them;
    /// refused when they don't fit there (a chain, or more than two CAs).
    certificates: Result<ScPortCertificatePems, ScPortRefusal>,
    /// Moved on by each swap that changes `config`.
    generation: u64,
    /// Moved on by every swap, of the configuration or of the direct
    /// settings alone: a preparation made before another swap is
    /// refused, since what it checked (whether the port accepts, for
    /// one) may have changed since.
    swaps: u64,
    /// The stored set [`ScPortTls::restore_stored`] put in force, and the
    /// refusal its date alone made.
    restored: Option<(ScPortChanges, Option<ScPortRefusal>)>,
    /// Whether a hub dial, a direct dial or a direct accept has begun.
    dialled: bool,
    /// The chain the hub presented on the latest attempt that got one,
    /// accepted or refused. A resumed dial gives the chain of the session
    /// it resumes, which the TLS library keeps with the ticket.
    hub_chain: Option<HubChain>,
    /// The chain of the latest dial that came through, kept beside the
    /// latest, so a stranger who answers after the real hub can't hide
    /// the real hub's chain from the check.
    taken_chain: Option<HubChain>,
    /// The direct registries of the links that connect through this; a
    /// reconnect retires their members.
    directs: Vec<Weak<DirectMembership>>,
}

/// What a link was built with: its direct functions, which a
/// direct-connect setting may turn on, and the device UUID a signing
/// request names.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BuiltWith {
    pub(crate) initiate: bool,
    pub(crate) accept: bool,
    pub(crate) device_uuid: [u8; 16],
}

/// The configuration a direct connection was made through, and its
/// generation then: the registry admits the connection only while that is
/// the one in effect and the connection's role is on.
#[derive(Clone, Debug)]
pub(crate) struct PortTrust {
    port: ScPortTls,
    generation: u64,
}

impl PortTrust {
    /// Whether a connection of `role` made under this may be admitted now.
    pub(crate) fn admits(&self, role: DirectRole) -> bool {
        let state = self.port.shared.state.locked();
        state.generation == self.generation && self.port.role_on(role)
    }
}

/// The chain a hub presented on one dial, and what that dial made of it.
#[derive(Clone)]
struct HubChain {
    chain: Vec<CertificateDer<'static>>,
    /// The name the hub was dialled at.
    name: ServerName<'static>,
    /// The generation of the configuration the dial ran under.
    generation: u64,
    /// Whether that configuration took the hub: the dial came through. A
    /// dial the hub itself refused after this end's check passed counts
    /// as not taken, which only lets an activation go ahead.
    accepted: bool,
}

impl ScPortTls {
    /// Hold `config` as the configuration in effect.
    pub fn new(config: ScNodeTlsConfig) -> Self {
        let certificates = port_certificates(&config);
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    config,
                    certificates,
                    generation: 0,
                    swaps: 0,
                    restored: None,
                    dialled: false,
                    hub_chain: None,
                    taken_chain: None,
                    directs: Vec::new(),
                }),
                sweeps: watch::Sender::new(0),
                initiates: AtomicBool::new(true),
                accepts: AtomicBool::new(true),
            }),
        }
    }

    /// The configuration in effect.
    pub fn config(&self) -> ScNodeTlsConfig {
        self.shared.state.locked().config.clone()
    }

    /// The certificates in effect, as a port's certificate Files hold them:
    /// the operational certificate and up to two issuers, one PEM block
    /// each. Refused, saying which, when the configuration does not fit
    /// there: a chain longer than the operational certificate, or more than
    /// two CAs.
    pub fn certificates(&self) -> Result<ScPortCertificatePems, ScPortRefusal> {
        self.shared.state.locked().certificates.clone()
    }

    /// A certificate signing request for the key in effect, with the
    /// names of the operational certificate in effect:
    /// [`ScNodeTlsConfig::signing_request`] of [`config`](Self::config).
    /// What a BACnet/SC port serves in its signing request File from its
    /// server's start, and again after each activation that changes the
    /// operational certificate (#2852).
    pub fn signing_request(
        &self,
        device_uuid: [u8; 16],
    ) -> Result<String, super::ScSigningRequestError> {
        self.config().signing_request(device_uuid)
    }

    /// Put `stored`, the set a BACnet/SC port is to run because a change was
    /// activated on it, in force before the link's first connection: its
    /// three certificates and both direct-connect settings, all given.
    ///
    /// **Not a storage record as it was loaded.** A start saves its
    /// configuration to storage too, and a record handed over whole would
    /// keep a CA that was since taken out of the configuration. The server's
    /// builders and nodes work the set out themselves; an application that
    /// dials its own link has `bacnet-objects` work it out, by the same
    /// rules, with `ScPortInForce::before_dial` (in
    /// `bacnet_objects::network_port`) over [`before_dial`](Self::before_dial),
    /// and hands this its `to_dial()`, when there is one:
    ///
    /// - the certificates come from the record only when its
    ///   `certificates_origin` is `Changed`, and otherwise from
    ///   [`certificates`](Self::certificates);
    /// - the two settings come from it only when its `settings_origin` is
    ///   `Changed`, and otherwise as the link was built for them;
    /// - a port that lends a hub always takes the certificates from
    ///   [`certificates`](Self::certificates);
    /// - with nothing taken from the record, this is not called.
    ///
    /// The certificates are judged by
    /// the TLS library's start verdict, by the system clock
    /// ([`ScNodeTlsConfig::restore_port_certificates`]): the refusal the
    /// operational certificate's date alone makes comes back for the
    /// caller to report, and every other fault refuses. A setting stored
    /// off keeps that role from connecting at all; one stored on for a
    /// function the link is not built with is the start's to refuse.
    ///
    /// Refused once a dial or an accept has begun: the set must be in
    /// force before the first connection. Call it with no database guard
    /// held.
    pub fn restore_stored(
        &self,
        stored: &ScPortChanges,
    ) -> Result<Option<ScPortRefusal>, ScPortRefusal> {
        let running = {
            let state = self.shared.state.locked();
            if state.dialled {
                return Err(connected_first());
            }
            state.config.clone()
        };
        let (config, expired) = running.restore_port_certificates(stored, false)?;
        let mut state = self.shared.state.locked();
        if state.dialled {
            return Err(connected_first());
        }
        state.config = config;
        if let Some(certificates) = &stored.certificates {
            state.certificates = Ok(certificates.clone());
        }
        state.restored = Some((stored.clone(), expired.clone()));
        self.set_roles(stored);
        Ok(expired)
    }

    /// Turn each role on or off as `changes` says; called under the lock.
    fn set_roles(&self, changes: &ScPortChanges) {
        if let Some(on) = changes.direct_initiate {
            self.shared.initiates.store(on, Ordering::Release);
        }
        if let Some(on) = changes.direct_accept {
            self.shared.accepts.store(on, Ordering::Release);
        }
    }

    /// Whether `role` is on.
    fn role_on(&self, role: DirectRole) -> bool {
        match role {
            DirectRole::Outbound => self.shared.initiates.load(Ordering::Acquire),
            DirectRole::Accepted => self.shared.accepts.load(Ordering::Acquire),
        }
    }

    /// Whether direct connections are initiated now: the setting in
    /// effect. Read with no lock, on the send path; the registry's
    /// admission checks it again under the lock.
    pub(crate) fn initiates(&self) -> bool {
        self.role_on(DirectRole::Outbound)
    }

    /// Whether direct connections are accepted now.
    pub(crate) fn accepts(&self) -> bool {
        self.role_on(DirectRole::Accepted)
    }

    /// The configuration a direct connection of `role` is to be made
    /// through now, and what its registry admits it by; `None` while the
    /// role is off. Counts as a connection begun.
    pub(crate) fn for_direct(&self, role: DirectRole) -> Option<(ScNodeTlsConfig, PortTrust)> {
        let mut state = self.shared.state.locked();
        if !self.role_on(role) {
            return None;
        }
        state.dialled = true;
        let trust = PortTrust {
            port: self.clone(),
            generation: state.generation,
        };
        Some((state.config.clone(), trust))
    }

    /// Retire the members of `membership` from each reconnect on.
    pub(crate) fn bind_direct(&self, membership: &Arc<DirectMembership>) {
        let mut state = self.shared.state.locked();
        state.directs.retain(|bound| bound.strong_count() > 0);
        if !(state.directs.iter()).any(|bound| bound.as_ptr() == Arc::as_ptr(membership)) {
            state.directs.push(Arc::downgrade(membership));
        }
    }

    /// Stop retiring the members of `membership`: its link dials through
    /// another configuration now.
    pub(crate) fn unbind_direct(&self, membership: &Arc<DirectMembership>) {
        let mut state = self.shared.state.locked();
        state
            .directs
            .retain(|bound| bound.as_ptr() != Arc::as_ptr(membership));
    }

    /// Whether this retires the members of `membership`.
    #[cfg(test)]
    pub(crate) fn binds_direct(&self, membership: &Arc<DirectMembership>) -> bool {
        let state = self.shared.state.locked();
        (state.directs.iter()).any(|bound| bound.as_ptr() == Arc::as_ptr(membership))
    }

    /// Whether `other` is this configuration, not one like it.
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }

    /// Dial the hub at `hub_url` through this configuration, and give the
    /// unstarted transport on it, which redials its hub the same way: the
    /// hub URI is set as its primary, and nothing else.
    pub async fn connect(
        &self,
        hub_url: &str,
        vmac: Vmac,
    ) -> Result<ScTransport<TlsWebSocket>, Error> {
        let ws = self.dial_hub(hub_url).await?;
        let port = self.clone();
        let url = hub_url.to_owned();
        let transport = ScTransport::new(ws, vmac)
            .with_hub_uris(hub_url, String::new())
            .with_connector(move || {
                let port = port.clone();
                let url = url.clone();
                async move { port.dial_hub(&url).await }
            });
        transport.bind_port_tls(self.clone());
        Ok(transport)
    }

    /// Dial the hub at `url` with the configuration in effect, keep the
    /// chain the hub presented and whether the dial took it, and close a
    /// connection whose configuration a swap replaced while it was being
    /// made.
    pub(crate) async fn dial_hub(&self, url: &str) -> Result<TlsWebSocket, Error> {
        let (config, generation) = {
            let mut state = self.shared.state.locked();
            state.dialled = true;
            (state.config.clone(), state.generation)
        };
        let name = super::parse_wss_uri(url).and_then(|uri| super::tls_server_name_from_uri(&uri));
        let dialled = TlsWebSocket::connect(url, config).await;
        let chain = match &dialled {
            Ok(ws) => Some(ws.peer_info().certificates()),
            Err(error) => (ScConnectError::from_error(error))
                .and_then(ScConnectError::untrusted_peer_info)
                .map(|peer| peer.certificates()),
        };
        let chain = chain.map(|certificates| {
            let ders = certificates.iter();
            ders.map(|cert| CertificateDer::from(cert.der().to_vec()))
                .collect::<Vec<_>>()
        });
        let mut state = self.shared.state.locked();
        if let (Some(chain), Ok(name)) = (chain.filter(|chain| !chain.is_empty()), name) {
            let kept = HubChain {
                chain,
                name,
                generation,
                accepted: dialled.is_ok(),
            };
            if kept.accepted {
                state.taken_chain = Some(kept.clone());
            }
            state.hub_chain = Some(kept);
        }
        if dialled.is_ok() && state.generation != generation {
            return Err(ScConnectError::websocket(
                ScWebSocketErrorKind::TlsHandshake,
                "the hub connection was made under a TLS configuration an activation \
                 replaced; closed",
            )
            .into_bacnet_error());
        }
        dialled
    }

    /// What a link's receive loop watches: a change means its hub
    /// connection is to be made again under the configuration now in
    /// effect.
    pub(crate) fn sweeps(&self) -> watch::Receiver<u64> {
        self.shared.sweeps.subscribe()
    }

    /// Run `stored` from the start, as the port asks once the link has
    /// started: the set [`restore_stored`](Self::restore_stored) put in
    /// force runs already, so the swap changes nothing. Any other set is
    /// refused: the link has connected under what it runs.
    pub(crate) fn restore_at_start(
        &self,
        stored: &ScPortChanges,
    ) -> Result<ScPortRestore, ScPortRefusal> {
        match &self.shared.state.locked().restored {
            Some((restored, expired)) if restored == stored => {
                Ok(ScPortRestore::new(Box::new(Unchanged), expired.clone()))
            }
            _ => Err(connected_first()),
        }
    }

    /// Check `changes` and build what would run them, with no guard held:
    /// a direct-connect setting turned on for a function `built` lacks is
    /// refused; then the candidate's verdict on the certificates, and the
    /// hub-chain check under the new configuration (design note §6.5).
    pub(crate) fn prepare(
        &self,
        changes: &ScPortChanges,
        built: BuiltWith,
    ) -> Result<Box<dyn ScPortSwap>, ScPortRefusal> {
        refuse_unbuilt(changes, built)?;
        let (running, generation, chains) = {
            let state = self.shared.state.locked();
            let chains = (state.taken_chain.clone(), state.hub_chain.clone());
            (
                state.config.clone(),
                (state.generation, state.swaps),
                chains,
            )
        };
        // Read after the swap count, so a swap that changes it in between
        // is caught at the swap.
        let (generation, swaps) = generation;
        let accepting = built.accept && self.accepts();
        let config = running.prepare_port_changes(changes, accepting)?;
        if let Some(config) = &config {
            check_hub(config, generation, chains)?;
        }
        let roles = [
            (DirectRole::Outbound, changes.direct_initiate),
            (DirectRole::Accepted, changes.direct_accept),
        ];
        let moves =
            |(role, on): (DirectRole, Option<bool>)| on.is_some_and(|on| on != self.role_on(role));
        if config.is_none() && !roles.into_iter().any(moves) {
            return Ok(Box::new(Unchanged));
        }
        Ok(Box::new(Swap {
            port: self.clone(),
            swaps,
            config,
            changes: changes.clone(),
            device_uuid: built.device_uuid,
        }))
    }
}

/// The hub-chain check (§6.5): the chain the hub presented, under
/// `config`, the new configuration. It refuses only a change that would
/// cut off a hub the running configuration took: when the chain of the
/// latest dial that came through, under the running `generation`, is
/// refused, unless a later chain the running trust refused is taken (a
/// hub reissued under issuers this end is only now given). Any other
/// chain refuses nothing: one the running trust refused (a stranger at
/// the hub's address), or one taken before the latest swap.
fn check_hub(
    config: &ScNodeTlsConfig,
    generation: u64,
    (taken, latest): (Option<HubChain>, Option<HubChain>),
) -> Result<(), ScPortRefusal> {
    let taken = taken.filter(|taken| taken.generation == generation);
    let refused_later = latest.filter(|latest| !latest.accepted);
    match (taken, refused_later) {
        (Some(taken), later) => match check_hub_chain(config, &taken.chain, &taken.name) {
            Ok(()) => Ok(()),
            Err(refusal) => match later {
                Some(later) if check_hub_chain(config, &later.chain, &later.name).is_ok() => {
                    info!(
                        "BACnet/SC port: the new issuers refuse the hub's last chain the running \
                         configuration took, but take a later one it refused: the hub was \
                         reissued; the change goes ahead"
                    );
                    Ok(())
                }
                _ => Err(refusal),
            },
        },
        (None, Some(later)) => {
            if check_hub_chain(config, &later.chain, &later.name).is_err() {
                info!(
                    "BACnet/SC port: the new issuers would refuse the hub's last certificate \
                     chain, which the running configuration did not take either; the change \
                     goes ahead"
                );
            }
            Ok(())
        }
        (None, None) => {
            info!(
                "BACnet/SC port: no hub certificate chain taken under the running \
                 configuration is held, so the new issuers were not checked against the hub's"
            );
            Ok(())
        }
    }
}

impl super::DirectAcceptConfig {
    /// [`new`](Self::new), accepting through `port`, a BACnet/SC port's
    /// TLS configuration (#2852): each accept takes the configuration in
    /// effect there when it begins, and none is taken while the port's
    /// accept setting is off. A connection accepted under a configuration
    /// an activation has replaced since is closed before any NPDU crosses
    /// it, and the activation's reconnect retires the rest. A link whose
    /// listener accepts through the configuration it dials its hub with
    /// ([`ScPortTls::connect`]) takes its port's
    /// changes.
    pub fn for_port(
        bind_addr: std::net::SocketAddr,
        local_vmac: Vmac,
        device_uuid: [u8; 16],
        port: &ScPortTls,
    ) -> Self {
        let mut config = Self::new(bind_addr, local_vmac, device_uuid, port.config());
        config.port = Some(port.clone());
        config
    }

    /// The port configuration this accepts through, if any.
    pub(crate) fn port(&self) -> Option<&ScPortTls> {
        self.port.as_ref()
    }

    /// The TLS configuration an accept beginning now runs on, and the
    /// port's admission of it; `None` while the port accepts nothing.
    pub(super) fn tls_now(&self) -> Option<(ScNodeTlsConfig, Option<PortTrust>)> {
        match &self.port {
            None => Some((self.tls.clone(), None)),
            Some(port) => {
                (port.for_direct(DirectRole::Accepted)).map(|(tls, trust)| (tls, Some(trust)))
            }
        }
    }
}

impl std::fmt::Debug for ScPortTls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.shared.state.locked();
        f.debug_struct("ScPortTls")
            .field("generation", &state.generation)
            .field("restored", &state.restored.is_some())
            .field("dialled", &state.dialled)
            .finish_non_exhaustive()
    }
}

/// Whether the hub that presented `chain`, dialled at `name`, would be
/// taken under `config`: its own hub verifier, as a hub dial installs it
/// (chain limit, the library's chain and date checks, the hub name check
/// and key pins), by the system clock. A refusal names the issuers.
fn check_hub_chain(
    config: &ScNodeTlsConfig,
    chain: &[CertificateDer<'static>],
    name: &ServerName<'static>,
) -> Result<(), ScPortRefusal> {
    let (leaf, intermediates) = chain.split_first().expect("a held chain is never empty");
    match (config.hub_verifier()).verify_server_cert(
        leaf,
        intermediates,
        name,
        &[],
        UnixTime::now(),
    ) {
        Ok(_) => Ok(()),
        Err(_) => Err(ScPortRefusal::new(
            (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_INVALID),
            "the new issuers would refuse the hub's certificate",
        )
        .with_property(PropertyIdentifier::ISSUER_CERTIFICATE_FILES)),
    }
}

/// A direct-connect setting turned on for a function the link was not
/// built with: it would be taken and do nothing (#2886).
fn refuse_unbuilt(changes: &ScPortChanges, built: BuiltWith) -> Result<(), ScPortRefusal> {
    let refused = |property, function| {
        Err(ScPortRefusal::new(
            (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA),
            function,
        )
        .with_property(property))
    };
    if changes.direct_initiate == Some(true) && !built.initiate {
        return refused(
            PropertyIdentifier::SC_DIRECT_CONNECT_INITIATE_ENABLE,
            "the link was not built to initiate direct connections",
        );
    }
    if changes.direct_accept == Some(true) && !built.accept {
        return refused(
            PropertyIdentifier::SC_DIRECT_CONNECT_ACCEPT_ENABLE,
            "the link was not built to accept direct connections",
        );
    }
    Ok(())
}

/// The refusal of a stored set the link did not put in force before it
/// first connected.
fn connected_first() -> ScPortRefusal {
    ScPortRefusal::new(
        (ErrorClass::PROPERTY, ErrorCode::WRITE_ACCESS_DENIED),
        "the link connected before the stored set was in force",
    )
}

/// What an activation or a start puts in force when nothing in the TLS
/// configuration changes.
struct Unchanged;

impl ScPortSwap for Unchanged {
    fn swap(self: Box<Self>) -> Result<ScPortReconnect, ScPortRefusal> {
        Ok(ScPortReconnect::none())
    }
}

/// What an activation puts in force under the guard: a new
/// configuration, verified, when certificates change, and the
/// direct-connect settings written.
struct Swap {
    port: ScPortTls,
    /// The swap count it was prepared against.
    swaps: u64,
    config: Option<ScNodeTlsConfig>,
    changes: ScPortChanges,
    /// The UUID the link's signing request names.
    device_uuid: [u8; 16],
}

impl ScPortSwap for Swap {
    /// Replace the configuration and the settings, at once: no I/O and no
    /// verification. Refused when another swap, of either kind, was made
    /// since the preparation. The reconnect moves the sweep on when the
    /// configuration changed, and retires each direct connection the port
    /// no longer admits (made under an older configuration, or for a role
    /// now off); one admitted since the swap stays. It neither blocks nor
    /// spawns.
    fn swap(self: Box<Self>) -> Result<ScPortReconnect, ScPortRefusal> {
        let Self {
            port,
            swaps,
            config,
            changes,
            device_uuid: _,
        } = *self;
        let (next, directs) = {
            let mut state = port.shared.state.locked();
            if state.swaps != swaps {
                return Err(ScPortRefusal::new(
                    (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA),
                    "the link changed since the preparation",
                ));
            }
            state.swaps += 1;
            let renewed = config.is_some();
            if let Some(config) = config {
                state.generation += 1;
                state.config = config;
                if let Some(certificates) = &changes.certificates {
                    state.certificates = Ok(certificates.clone());
                }
            }
            port.set_roles(&changes);
            let next = renewed.then_some(state.generation);
            (next, state.directs.clone())
        };
        Ok(ScPortReconnect::new(move || {
            if let Some(next) = next {
                port.shared.sweeps.send_replace(next);
            }
            for membership in directs.iter().filter_map(Weak::upgrade) {
                membership.retire_unadmitted();
            }
        }))
    }

    /// Of the configuration prepared: the key the port keeps, with the new
    /// operational certificate's names.
    fn signing_request(&self) -> Result<Vec<u8>, ScPortRefusal> {
        match &self.config {
            Some(config) => super::port_to_dial::port_request(config, self.device_uuid),
            None => super::port_to_dial::port_request(&self.port.config(), self.device_uuid),
        }
    }
}

/// The certificates `config` runs on, as a port's Files hold them: one
/// operational certificate and at most two issuers. Anything else is
/// refused, saying what the port can't show (Decision (maintainer,
/// 2026-12-07)).
fn port_certificates(config: &ScNodeTlsConfig) -> Result<ScPortCertificatePems, ScPortRefusal> {
    let material = config.material();
    let [leaf] = material.certified.cert.as_slice() else {
        let intermediates = material.certified.cert.len().saturating_sub(1);
        return Err(ScPortRefusal::unfit(format!(
            "the operational certificate comes with {intermediates} intermediate \
             certificate(s), and the port's File holds the one certificate alone"
        ))
        .with_property(PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE));
    };
    let mut issuers = [Vec::new(), Vec::new()];
    if material.anchors.len() > issuers.len() {
        return Err(ScPortRefusal::unfit(format!(
            "the link trusts {} CA certificates, and the port has Files for two",
            material.anchors.len()
        ))
        .with_property(PropertyIdentifier::ISSUER_CERTIFICATE_FILES));
    }
    for (slot, anchor) in issuers.iter_mut().zip(material.anchors.iter()) {
        *slot = pem(anchor);
    }
    Ok(ScPortCertificatePems::new(pem(leaf), issuers))
}

/// `der` as one PEM certificate block (RFC 7468): standard base64, 64
/// characters a line. The round trip through the TLS library's PEM reader
/// is tested.
fn pem(der: &[u8]) -> Vec<u8> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut body = Vec::with_capacity(der.len().div_ceil(3) * 4);
    for chunk in der.chunks(3) {
        let octet = |at: usize| u32::from(chunk.get(at).copied().unwrap_or(0));
        let bits = octet(0) << 16 | octet(1) << 8 | octet(2);
        for at in 0..4 {
            body.push(match at <= chunk.len() {
                true => ALPHABET[(bits >> (18 - 6 * at)) as usize & 63],
                false => b'=',
            });
        }
    }
    let mut pem = b"-----BEGIN CERTIFICATE-----\n".to_vec();
    for line in body.chunks(64) {
        pem.extend_from_slice(line);
        pem.push(b'\n');
    }
    pem.extend_from_slice(b"-----END CERTIFICATE-----\n");
    pem
}

#[cfg(test)]
#[path = "port_tls_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "port_tls_direct_tests.rs"]
mod direct_tests;
