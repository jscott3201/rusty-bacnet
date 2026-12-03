//! The hub's TLS accept, and under `prefer-hybrid` its choice between two
//! server configurations from the ClientHello (#2871).
//!
//! A rustls server takes the first group in the *client's* order that it
//! supports, so one configuration listing every group would give a classical
//! session to a client that lists a classical group first and a hybrid
//! later. Under `prefer-hybrid` the hub therefore reads the ClientHello
//! first, with tokio-rustls's own [`LazyConfigAcceptor`], and hands the
//! handshake to a configuration that lists only the hybrid groups whenever
//! the client offered one of them. The TLS library then asks the client for
//! the hybrid's key share if it sent none (one more round trip). Nothing is
//! parsed here: rustls reads the ClientHello and this module compares the
//! group code points it reports.
//!
//! The caller's handshake slot and TLS deadline wrap [`HubTlsAcceptor::accept`]
//! as a whole, so they cover the wait for the ClientHello, the retry and the
//! rest of the handshake.

use std::{io, sync::Arc};

use rustls::{NamedGroup, ServerConfig};
use tokio::net::TcpStream;
use tokio_rustls::{LazyConfigAcceptor, TlsAcceptor};

use super::TlsStream;
use crate::sc_tls::key_exchange::KeyExchange;

/// How one hub accepts TLS. Clones share the configurations.
#[derive(Clone)]
pub(super) struct HubTlsAcceptor {
    main: TlsAcceptor,
    /// Under `prefer-hybrid` only: the choice made from each ClientHello.
    selection: Option<Selection>,
    /// The hub's policy, for the refusal count, the log and the check after
    /// the handshake.
    pub(super) key_exchange: KeyExchange,
}

/// The two configurations a `prefer-hybrid` hub chooses between. They share
/// one session store and differ only in their key-exchange groups.
#[derive(Clone)]
struct Selection {
    /// Every group of the policy, for a client that names no hybrid.
    main: Arc<ServerConfig>,
    /// Only the hybrid groups, for a client that names one.
    hybrid_only: Arc<ServerConfig>,
    /// The groups `hybrid_only` lists.
    hybrid_groups: Arc<[NamedGroup]>,
}

impl HubTlsAcceptor {
    pub(super) fn new(
        main: Arc<ServerConfig>,
        hybrid_only: Option<Arc<ServerConfig>>,
        key_exchange: KeyExchange,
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
        }
    }

    /// Run the TLS handshake on `tcp`. A failure hands the socket back when
    /// the TLS library still has it, after the library wrote its alert, so
    /// the caller can close it in a way that lets the peer read the alert.
    pub(super) async fn accept(
        &self,
        tcp: TcpStream,
    ) -> Result<TlsStream, (io::Error, Option<TcpStream>)> {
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
}

/// Whether the client's `supported_groups` names one of `wanted`. A
/// ClientHello without the extension offers none.
fn offers_any(offered: Option<&[NamedGroup]>, wanted: &[NamedGroup]) -> bool {
    offered.is_some_and(|offered| offered.iter().any(|group| wanted.contains(group)))
}

/// A lone acceptor under the default policy, for tests that build their own
/// server configuration.
#[cfg(test)]
impl From<TlsAcceptor> for HubTlsAcceptor {
    fn from(main: TlsAcceptor) -> Self {
        Self {
            main,
            selection: None,
            key_exchange: KeyExchange {
                policy: crate::sc::ScKeyExchangePolicy::PreferHybrid,
                fips_fallback: false,
            },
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
