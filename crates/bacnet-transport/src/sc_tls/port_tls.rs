//! The TLS configuration a BACnet/SC port's link runs on, shared by its hub
//! dials and its port (#2852, design note §6.5 and §6.6).
//!
//! [`ScPortTls`] holds the configuration in effect. A link dials its hub
//! through it ([`ScPortTls::connect`]), and the port reads and changes it
//! through the link's [`ScPortStatus`](bacnet_types::sc_port::ScPortStatus):
//!
//! - **Before the first connection**, [`ScPortTls::restore_stored`] puts
//!   the set the port's storage holds in force, through the TLS library's
//!   start verdict. A set it refuses never runs, and nothing has dialled
//!   yet. Once anything has dialled, it refuses: the stored set must be in
//!   force before the link's first connection, never after it.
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
//!   recovery dials again under the new configuration.
//!
//! **Generations.** Each configuration the swap installs has its own TLS
//! configurations, so no session made under the old trust is resumed.
//! A hub dial notes the generation it started under; one that finishes
//! after a swap is closed before the transport takes it, and one admitted
//! before the swap is given up by the reconnect.
//!
//! **Locks.** One leaf mutex, held for a copy or a replacement only: no
//! I/O, no verification and no await under it.

use std::sync::{Arc, Mutex};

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
use crate::sc::{ScConnectError, ScTransport, ScWebSocketErrorKind};
use crate::sc_frame::Vmac;

/// The TLS configuration a BACnet/SC port's link runs on, shared by the
/// link's hub dials and its port. Clones share it.
///
/// A link built through [`connect`](Self::connect) dials its hub, and
/// redials it, with the configuration in effect here. Such a link puts the
/// set its port's storage holds in force before it first connects
/// ([`restore_stored`](Self::restore_stored)), and, once started with
/// reconnects on and no direct connections, takes its port's certificate
/// changes. A link given another connector, a failover hub or a direct
/// function takes none.
#[derive(Clone)]
pub struct ScPortTls {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    /// The generation each reconnect asks the hub connection to be made
    /// under; the receive loop gives up its connection when it moves.
    sweeps: watch::Sender<u64>,
}

struct State {
    config: ScNodeTlsConfig,
    /// The certificates `config` runs on, as the port's Files hold them;
    /// `None` when they don't fit there (a chain, or more than two CAs).
    certificates: Option<ScPortCertificatePems>,
    /// Moved on by each swap that changes `config`.
    generation: u64,
    /// The stored set [`ScPortTls::restore_stored`] put in force, and the
    /// refusal its date alone made.
    restored: Option<(ScPortChanges, Option<ScPortRefusal>)>,
    /// Whether a hub dial has begun.
    dialled: bool,
    /// The chain the hub presented on the latest attempt that got one,
    /// accepted or refused. A resumed dial gives the chain of the session
    /// it resumes, which the TLS library keeps with the ticket.
    hub_chain: Option<HubChain>,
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
                    restored: None,
                    dialled: false,
                    hub_chain: None,
                }),
                sweeps: watch::Sender::new(0),
            }),
        }
    }

    /// The configuration in effect.
    pub fn config(&self) -> ScNodeTlsConfig {
        self.shared.state.locked().config.clone()
    }

    /// The certificates in effect, as a port's certificate Files hold them:
    /// the operational certificate and up to two issuers, one PEM block
    /// each. `None` when the configuration does not fit there: a chain
    /// longer than the operational certificate, or more than two CAs.
    pub fn certificates(&self) -> Option<ScPortCertificatePems> {
        self.shared.state.locked().certificates.clone()
    }

    /// Put `stored`, the set a BACnet/SC port's storage holds, in force
    /// before the link's first connection: its three certificates and both
    /// direct-connect settings, all given. The certificates are judged by
    /// the TLS library's start verdict, by the system clock
    /// ([`ScNodeTlsConfig::restore_port_certificates`]): the refusal the
    /// operational certificate's date alone makes comes back for the
    /// caller to report, and every other fault refuses, as does a setting
    /// turned on (a link dialled through this holds no direct connection).
    ///
    /// Refused once a dial has begun: the set must be in force before the
    /// first connection. Call it with no database guard held.
    pub fn restore_stored(
        &self,
        stored: &ScPortChanges,
    ) -> Result<Option<ScPortRefusal>, ScPortRefusal> {
        refuse_enables(stored)?;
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
        state.certificates = stored.certificates.clone();
        state.restored = Some((stored.clone(), expired.clone()));
        Ok(expired)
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
            state.hub_chain = Some(HubChain {
                chain,
                name,
                generation,
                accepted: dialled.is_ok(),
            });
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
        refuse_enables(stored)?;
        match &self.shared.state.locked().restored {
            Some((restored, expired)) if restored == stored => {
                Ok(ScPortRestore::new(Box::new(Unchanged), expired.clone()))
            }
            _ => Err(connected_first()),
        }
    }

    /// Check `changes` and build what would run them, with no guard held:
    /// the candidate's verdict on the certificates, then the hub-chain
    /// check under the new configuration (design note §6.5). The check
    /// refuses only a change that would cut off a hub the running
    /// configuration took: a chain its dial did not take (a stranger at
    /// the hub's address, or a hub reissued under issuers this end does
    /// not trust yet), or one taken before the latest swap, never refuses.
    pub(crate) fn prepare(
        &self,
        changes: &ScPortChanges,
    ) -> Result<Box<dyn ScPortSwap>, ScPortRefusal> {
        refuse_enables(changes)?;
        let (running, generation, hub_chain) = {
            let state = self.shared.state.locked();
            (
                state.config.clone(),
                state.generation,
                state.hub_chain.clone(),
            )
        };
        let Some(config) = running.prepare_port_changes(changes, false)? else {
            return Ok(Box::new(Unchanged));
        };
        match &hub_chain {
            Some(kept) => {
                let taken = kept.accepted && kept.generation == generation;
                match check_hub_chain(&config, &kept.chain, &kept.name) {
                    Ok(()) => {}
                    Err(refusal) if taken => return Err(refusal),
                    Err(_) => info!(
                        "BACnet/SC port: the new issuers would refuse the hub's last certificate \
                         chain, which the running configuration did not take either; the change \
                         goes ahead"
                    ),
                }
            }
            None => info!(
                "BACnet/SC port: no hub certificate chain is held yet, so the new issuers \
                 were not checked against the hub's"
            ),
        }
        Ok(Box::new(Swap {
            port: self.clone(),
            generation,
            config,
            certificates: changes.certificates.clone(),
        }))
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

/// A direct-connect setting turned on: a link dialled through
/// [`ScPortTls`] holds no direct connection, so it would be taken and do
/// nothing.
fn refuse_enables(changes: &ScPortChanges) -> Result<(), ScPortRefusal> {
    let refused = |property| {
        Err(ScPortRefusal::new(
            (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA),
            "the link was not built for direct connections",
        )
        .with_property(property))
    };
    if changes.direct_initiate == Some(true) {
        return refused(PropertyIdentifier::SC_DIRECT_CONNECT_INITIATE_ENABLE);
    }
    if changes.direct_accept == Some(true) {
        return refused(PropertyIdentifier::SC_DIRECT_CONNECT_ACCEPT_ENABLE);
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

/// A new configuration, verified, to put in force under the guard.
struct Swap {
    port: ScPortTls,
    /// The generation it was prepared against.
    generation: u64,
    config: ScNodeTlsConfig,
    certificates: Option<ScPortCertificatePems>,
}

impl ScPortSwap for Swap {
    /// Replace the configuration, at once: no I/O and no verification.
    /// Refused when another swap was made since the preparation. The
    /// reconnect moves the sweep on; it neither blocks nor spawns.
    fn swap(self: Box<Self>) -> Result<ScPortReconnect, ScPortRefusal> {
        let Self {
            port,
            generation,
            config,
            certificates,
        } = *self;
        let next = {
            let mut state = port.shared.state.locked();
            if state.generation != generation {
                return Err(ScPortRefusal::new(
                    (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA),
                    "the link changed since the preparation",
                ));
            }
            state.generation += 1;
            state.config = config;
            state.certificates = certificates;
            state.generation
        };
        Ok(ScPortReconnect::new(move || {
            port.shared.sweeps.send_replace(next);
        }))
    }
}

/// The certificates `config` runs on, as a port's Files hold them; `None`
/// when they don't fit there.
fn port_certificates(config: &ScNodeTlsConfig) -> Option<ScPortCertificatePems> {
    let material = config.material();
    let [leaf] = material.certified.cert.as_slice() else {
        return None;
    };
    let mut issuers = [Vec::new(), Vec::new()];
    if material.anchors.len() > issuers.len() {
        return None;
    }
    for (slot, anchor) in issuers.iter_mut().zip(material.anchors.iter()) {
        *slot = pem(anchor);
    }
    Some(ScPortCertificatePems::new(pem(leaf), issuers))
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
