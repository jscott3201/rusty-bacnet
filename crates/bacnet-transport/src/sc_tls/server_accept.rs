//! A server's TLS accept, the hub's and the direct listener's, and under
//! `prefer-hybrid` its choice between two server configurations from the
//! ClientHello (#2871; the direct listener since #2887).
//!
//! A rustls server takes the first group in the *client's* order that it
//! supports, so one configuration listing every group would give a classical
//! session to a client that lists a classical group first and a hybrid
//! later. Under `prefer-hybrid` the server therefore reads the ClientHello
//! first, with tokio-rustls's own [`LazyConfigAcceptor`], and hands the
//! handshake to a configuration that lists only the hybrid groups whenever
//! the client offered one of them. The TLS library then asks the client for
//! the hybrid's key share if it sent none (one more round trip). Nothing is
//! parsed here: rustls reads the ClientHello and this module compares the
//! group code points it reports.
//!
//! The caller's accept slot and TLS deadline wrap [`ServerAcceptor::accept`]
//! as a whole, so they cover the wait for the ClientHello, the retry and the
//! rest of the handshake.

use std::{io, sync::Arc};

use rustls::{NamedGroup, ServerConfig};
use tokio::net::TcpStream;
use tokio_rustls::{LazyConfigAcceptor, TlsAcceptor};

use super::ScTlsConfigError;
use super::key_exchange::{self, KeyExchange};
use super::material::Material;
use super::session::Local;
use crate::sc::{ScKeyExchangePolicy, ScPeerChainLimit, ScSignatureScheme};

/// The server's side of an accepted TLS connection.
pub(crate) type TlsStream = tokio_rustls::server::TlsStream<TcpStream>;

/// A finished accept: the stream, and the scheme of the client's
/// CertificateVerify as the client verifier's wrapper noted it once the
/// verifier had accepted the signature (#2904); `None` on a resumed
/// session, which carries none.
pub(crate) type Accepted = (TlsStream, Option<ScSignatureScheme>);

/// How one hub or direct listener accepts TLS. Clones share the
/// configurations.
#[derive(Clone)]
pub(crate) struct ServerAcceptor {
    main: TlsAcceptor,
    /// Under `prefer-hybrid` only: the choice made from each ClientHello.
    selection: Option<Selection>,
    /// The server's policy, for the hub's refusal count, its log and the
    /// check after the handshake.
    pub(crate) key_exchange: KeyExchange,
    /// The limit the configurations were built with, which each session
    /// they accept records (#2902).
    peer_chain_limit: ScPeerChainLimit,
}

/// The two configurations a `prefer-hybrid` server chooses between. They
/// share one session store and differ only in their key-exchange groups.
#[derive(Clone)]
struct Selection {
    /// Every group of the policy, for a client that names no hybrid.
    main: Arc<ServerConfig>,
    /// Only the hybrid groups, for a client that names one.
    hybrid_only: Arc<ServerConfig>,
    /// The groups `hybrid_only` lists.
    hybrid_groups: Arc<[NamedGroup]>,
}

impl ServerAcceptor {
    pub(crate) fn new(
        main: Arc<ServerConfig>,
        hybrid_only: Option<Arc<ServerConfig>>,
        key_exchange: KeyExchange,
        peer_chain_limit: ScPeerChainLimit,
    ) -> Self {
        let selection = hybrid_only.map(|hybrid_only| Selection {
            main: Arc::clone(&main),
            hybrid_groups: hybrid_only
                .crypto_provider()
                .kx_groups
                .iter()
                .map(|group| group.name())
                .collect(),
            hybrid_only,
        });
        Self {
            main: TlsAcceptor::from(main),
            selection,
            key_exchange,
            peer_chain_limit,
        }
    }

    /// The settings each session this server accepts records (#2902).
    pub(crate) fn local(&self) -> Local {
        Local {
            key_exchange: self.key_exchange,
            peer_chain_limit: self.peer_chain_limit,
        }
    }

    /// Run the TLS handshake on `tcp`. A failure hands the socket back after
    /// the library wrote its alert, so the caller can close it in a way that
    /// lets the peer read the alert. tokio-rustls 0.26 gives the socket back
    /// after every failure, an unreadable ClientHello's included (its
    /// `LazyConfigAcceptor` parts with the socket only on success); the
    /// `Option` stays so that a later release cannot make this panic.
    ///
    /// The handshake runs in an observation scope of its own, so the scheme
    /// noted by the client verifier's wrapper is this connection's alone.
    pub(crate) async fn accept(
        &self,
        tcp: TcpStream,
    ) -> Result<Accepted, (io::Error, Option<TcpStream>)> {
        let (result, attempt) = super::attempt_capture::capture(self.handshake(tcp)).await;
        result.map(|stream| (stream, attempt.signature_scheme))
    }

    async fn handshake(&self, tcp: TcpStream) -> Result<TlsStream, (io::Error, Option<TcpStream>)> {
        let returned = |(error, tcp)| (error, Some(tcp));
        let Some(selection) = &self.selection else {
            return self
                .main
                .accept(tcp)
                .into_fallible()
                .await
                .map_err(returned);
        };
        let mut hello = LazyConfigAcceptor::new(rustls::server::Acceptor::default(), tcp);
        let start = match (&mut hello).await {
            Ok(start) => start,
            Err(error) => return Err((error, hello.take_io())),
        };
        let offered = start.client_hello().named_groups();
        let config = if offers_any(offered, &selection.hybrid_groups) {
            &selection.hybrid_only
        } else {
            &selection.main
        };
        start
            .into_stream(Arc::clone(config))
            .into_fallible()
            .await
            .map_err(returned)
    }

    /// The configuration that lists every group of the policy.
    #[cfg(test)]
    pub(crate) fn main(&self) -> &Arc<ServerConfig> {
        self.main.config()
    }

    /// The configuration for a client that names a hybrid, when this
    /// server chooses.
    #[cfg(test)]
    pub(crate) fn hybrid_only(&self) -> Option<&Arc<ServerConfig>> {
        self.selection
            .as_ref()
            .map(|selection| &selection.hybrid_only)
    }
}

/// Whether the client's `supported_groups` names one of `wanted`. A
/// ClientHello without the extension offers none.
fn offers_any(offered: Option<&[NamedGroup]>, wanted: &[NamedGroup]) -> bool {
    offered.is_some_and(|offered| offered.iter().any(|group| wanted.contains(group)))
}

/// A server's rustls configurations for `policy`, and nothing else: the
/// main one and, under `PreferHybrid`, the one that lists only the hybrid
/// groups. Both come from the same trust and identity and differ only in
/// their key-exchange groups. They share one session store, so a node
/// resumes whichever of the two served it before.
#[allow(clippy::type_complexity)]
pub(crate) fn server_configs(
    material: &Material,
    policy: ScKeyExchangePolicy,
    chain_limit: ScPeerChainLimit,
) -> Result<(KeyExchange, Arc<ServerConfig>, Option<Arc<ServerConfig>>), ScTlsConfigError> {
    let key_exchange = key_exchange::resolve(policy)?;
    let (main, hybrid_only) = resolved_server_configs(material, key_exchange, chain_limit)?;
    Ok((key_exchange, main, hybrid_only))
}

/// [`server_configs`] for a policy already resolved. A rebuild that keeps
/// the policy uses it, so the FIPS guard runs, and a fall-back is logged,
/// once per configuration however often it is rebuilt.
pub(crate) fn resolved_server_configs(
    material: &Material,
    key_exchange: KeyExchange,
    chain_limit: ScPeerChainLimit,
) -> Result<(Arc<ServerConfig>, Option<Arc<ServerConfig>>), ScTlsConfigError> {
    let main = Arc::new(material.server_config(key_exchange.policy, chain_limit)?);
    let hybrids = key_exchange::has_groups(ScKeyExchangePolicy::HybridRequired);
    let hybrid_only =
        hybrid_only_config(material, key_exchange.policy, chain_limit, &main, hybrids)?;
    Ok((main, hybrid_only))
}

/// The configuration a `PreferHybrid` server hands a client that names a
/// hybrid: only the hybrid groups, and `main`'s session store. `None` under
/// the other policies, which have one list, and when this build has no
/// hybrid group to list (`hybrids` false: a FIPS-mode module that approves
/// none), where the server serves every client from `main`.
pub(crate) fn hybrid_only_config(
    material: &Material,
    policy: ScKeyExchangePolicy,
    chain_limit: ScPeerChainLimit,
    main: &Arc<ServerConfig>,
    hybrids: bool,
) -> Result<Option<Arc<ServerConfig>>, ScTlsConfigError> {
    if policy != ScKeyExchangePolicy::PreferHybrid || !hybrids {
        return Ok(None);
    }
    let mut config = material.server_config(ScKeyExchangePolicy::HybridRequired, chain_limit)?;
    config.session_storage = Arc::clone(&main.session_storage);
    Ok(Some(Arc::new(config)))
}

/// A lone acceptor under the default policy, for tests that build their own
/// server configuration. That configuration has no peer chain limit wrapper:
/// the limit its sessions record is the default, not one any verifier
/// applied, and they record no handshake signature scheme. Neither value is
/// a checked one; tests that read them build the acceptor from a node or
/// hub configuration instead.
#[cfg(test)]
impl From<TlsAcceptor> for ServerAcceptor {
    fn from(main: TlsAcceptor) -> Self {
        Self {
            main,
            selection: None,
            key_exchange: KeyExchange {
                policy: ScKeyExchangePolicy::PreferHybrid,
                fips_fallback: false,
            },
            peer_chain_limit: ScPeerChainLimit::DEFAULT,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hybrid_anywhere_in_the_offer_selects_the_hybrid_configuration() {
        let wanted = [NamedGroup::X25519MLKEM768, NamedGroup::secp256r1MLKEM768];
        let offers = |groups: &[NamedGroup]| offers_any(Some(groups), &wanted);
        assert!(offers(&[NamedGroup::X25519MLKEM768, NamedGroup::X25519]));
        assert!(offers(&[NamedGroup::X25519, NamedGroup::secp256r1MLKEM768]));
        assert!(!offers(&[NamedGroup::X25519, NamedGroup::secp256r1]));
        // Pure ML-KEM is not one of this stack's hybrids.
        assert!(!offers(&[NamedGroup::MLKEM768]));
        assert!(!offers(&[]));
        assert!(!offers_any(None, &wanted));
    }
}
