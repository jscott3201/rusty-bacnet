//! Fixtures for the authentication policy's tests (#2872): sites of one key
//! algorithm, and TLS run in memory between two rustls configurations, so a
//! test reads what a configuration puts on the wire (the signature schemes
//! of its ClientHello and of its CertificateRequest) and how a handshake
//! between two of them ends, without a socket.

use std::sync::{Arc, Mutex};

use bacnet_test_pki::{Ca, KeyAlg, Leaf, Spec};
use bacnet_types::sync::MutexExt;
use rustls::client::ResolvesClientCert;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::sign::CertifiedKey;
use rustls::{ClientConfig, ClientConnection, ServerConfig, ServerConnection, SignatureScheme};

use super::ScNodeTlsConfig;
use crate::sc::{ScAuthenticationPolicy, ScKeyExchangePolicy};
use crate::sc_hub::ScHubTlsConfig;

/// The two schemes `ml-dsa-required` leaves, in the library's order.
pub(crate) const ML_DSA_ONLY: [SignatureScheme; 2] =
    [SignatureScheme::ML_DSA_65, SignatureScheme::ML_DSA_87];

/// One site: a CA with a key of one algorithm, and the identities it
/// issues, which name `localhost`.
pub(crate) struct Site {
    pub(crate) ca: Ca,
    pub(crate) keys: KeyAlg,
}

impl Site {
    pub(crate) fn new(keys: KeyAlg) -> Self {
        Self {
            ca: Ca::root(Spec::new().key(keys)),
            keys,
        }
    }

    /// A leaf of the site's CA with a key of `keys`.
    pub(crate) fn leaf_with(&self, keys: KeyAlg) -> Leaf {
        self.ca
            .leaf(Spec::names(["localhost", "127.0.0.1"]).key(keys))
    }

    pub(crate) fn leaf(&self) -> Leaf {
        self.leaf_with(self.keys)
    }

    /// A node of the site in the default configuration.
    pub(crate) fn node(&self) -> ScNodeTlsConfig {
        node(&[self.ca.der()], &self.leaf())
    }

    /// A hub of the site in the default configuration.
    pub(crate) fn hub(&self) -> ScHubTlsConfig {
        hub(&[self.ca.der()], &self.leaf())
    }

    /// A node of the site under `ml-dsa-required`.
    pub(crate) fn node_required(&self) -> ScNodeTlsConfig {
        required_node(self.node())
    }

    /// A hub of the site under `ml-dsa-required`.
    pub(crate) fn hub_required(&self) -> ScHubTlsConfig {
        required_hub(self.hub())
    }
}

/// A node trusting `trust` and presenting `leaf`, in the default
/// configuration.
pub(crate) fn node(trust: &[CertificateDer<'static>], leaf: &Leaf) -> ScNodeTlsConfig {
    ScNodeTlsConfig::from_der(trust.to_vec(), leaf.chain(), leaf.key().der()).unwrap()
}

/// A hub trusting `trust` and presenting `leaf`, in the default
/// configuration.
pub(crate) fn hub(trust: &[CertificateDer<'static>], leaf: &Leaf) -> ScHubTlsConfig {
    ScHubTlsConfig::from_der(trust.to_vec(), leaf.chain(), leaf.key().der()).unwrap()
}

/// `node` under `hybrid-required` and `ml-dsa-required`, set in the one
/// order the pairing allows.
pub(crate) fn required_node(node: ScNodeTlsConfig) -> ScNodeTlsConfig {
    node.with_key_exchange_policy(ScKeyExchangePolicy::HybridRequired)
        .unwrap()
        .with_authentication_policy(ScAuthenticationPolicy::MlDsaRequired)
        .unwrap()
}

/// `hub` under `hybrid-required` and `ml-dsa-required`.
pub(crate) fn required_hub(hub: ScHubTlsConfig) -> ScHubTlsConfig {
    hub.with_key_exchange_policy(ScKeyExchangePolicy::HybridRequired)
        .unwrap()
        .with_authentication_policy(ScAuthenticationPolicy::MlDsaRequired)
        .unwrap()
}

fn localhost() -> ServerName<'static> {
    ServerName::try_from("localhost").unwrap()
}

/// Move every TLS byte `from` has ready into `to`, and have `to` act on it.
fn flow<A, B>(
    from: &mut rustls::ConnectionCommon<A>,
    to: &mut rustls::ConnectionCommon<B>,
) -> Result<(), rustls::Error> {
    let mut wire = Vec::new();
    while from.wants_write() {
        from.write_tls(&mut wire).unwrap();
    }
    let mut unread = &wire[..];
    while !unread.is_empty() {
        to.read_tls(&mut unread).unwrap();
        to.process_new_packets()?;
    }
    Ok(())
}

/// How a handshake between two configurations ended: each side's error, if
/// it had one. In TLS 1.3 a client is done before the server has judged
/// its certificate, so the exchange runs on until the server's alert, if
/// any, has reached the client.
pub(crate) struct Ended {
    pub(crate) client: Option<rustls::Error>,
    pub(crate) server: Option<rustls::Error>,
    /// Both ends as the exchange left them, to read what was negotiated.
    pub(crate) connections: (ClientConnection, ServerConnection),
}

impl Ended {
    /// Whether both sides finished the handshake without an error.
    pub(crate) fn connected(&self) -> bool {
        self.client.is_none()
            && self.server.is_none()
            && !self.connections.0.is_handshaking()
            && !self.connections.1.is_handshaking()
    }
}

/// Run a TLS handshake in memory between `client` and `server`.
pub(crate) fn handshake(client: &Arc<ClientConfig>, server: &Arc<ServerConfig>) -> Ended {
    let mut client = ClientConnection::new(Arc::clone(client), localhost()).unwrap();
    let mut server = ServerConnection::new(Arc::clone(server)).unwrap();
    let (mut client_error, mut server_error) = (None, None);
    // A full handshake with a retry is four flights; the rounds after it
    // carry an alert, or nothing.
    for _ in 0..8 {
        if server_error.is_none() {
            server_error = flow(&mut client, &mut server).err();
        }
        if client_error.is_none() {
            client_error = flow(&mut server, &mut client).err();
        }
    }
    Ended {
        client: client_error,
        server: server_error,
        connections: (client, server),
    }
}

/// The signature schemes `config` offers in its ClientHello, read from the
/// bytes it writes by the TLS library's own acceptor.
pub(crate) fn offered_by_client(config: &Arc<ClientConfig>) -> Vec<SignatureScheme> {
    let mut client = ClientConnection::new(Arc::clone(config), localhost()).unwrap();
    let mut hello = Vec::new();
    while client.wants_write() {
        client.write_tls(&mut hello).unwrap();
    }
    let mut acceptor = rustls::server::Acceptor::default();
    let mut unread = &hello[..];
    while !unread.is_empty() {
        acceptor.read_tls(&mut unread).unwrap();
    }
    let accepted = acceptor
        .accept()
        .unwrap_or_else(|(error, _)| panic!("an unreadable ClientHello: {error}"))
        .expect("a whole ClientHello");
    accepted.client_hello().signature_schemes().to_vec()
}

/// A client certificate resolver that records the signature schemes the
/// server's CertificateRequest names, and presents nothing.
#[derive(Debug, Default)]
struct Recording(Mutex<Option<Vec<SignatureScheme>>>);

impl ResolvesClientCert for Recording {
    fn resolve(&self, _hints: &[&[u8]], schemes: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        *self.0.locked() = Some(schemes.to_vec());
        None
    }

    fn has_certs(&self) -> bool {
        true
    }
}

/// The signature schemes `config` asks a client to sign with, as a client
/// that trusts `trust` is handed them from the CertificateRequest. The
/// client offers every key-exchange group and verifies every algorithm, so
/// the server gets as far as asking.
pub(crate) fn requested_by_server(
    config: &Arc<ServerConfig>,
    trust: &[CertificateDer<'static>],
) -> Vec<SignatureScheme> {
    let mut roots = rustls::RootCertStore::empty();
    for anchor in trust {
        roots.add(anchor.clone()).unwrap();
    }
    let recording = Arc::new(Recording::default());
    let provider = Arc::new(super::key_exchange::provider(
        ScKeyExchangePolicy::PreferHybrid,
        ScAuthenticationPolicy::AnySupported,
    ));
    let client = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_client_cert_resolver(Arc::clone(&recording) as Arc<dyn ResolvesClientCert>);
    let _ = handshake(&Arc::new(client), config);
    let asked = recording.0.locked().take();
    asked.expect("the server asked for a client certificate")
}

/// The schemes of a provider's handshake list, and how many algorithms its
/// chain list holds.
pub(crate) fn verified(config: &rustls::crypto::CryptoProvider) -> (Vec<SignatureScheme>, usize) {
    let list = config.signature_verification_algorithms;
    (list.supported_schemes(), list.all.len())
}
