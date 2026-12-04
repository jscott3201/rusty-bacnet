//! Every setter carries every other setting, whatever the order of the
//! calls (#2855): the four setters applied in each of the 24 orders build
//! the same settings, and configurations that act the same on the wire. A
//! rebuild that dropped the hub key pins would fail open, so the built hub
//! configuration is run against a hub whose key is not pinned.

use std::sync::Arc;

use rcgen::{CertificateParams, Issuer, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};

use super::*;
use crate::sc::{ScCertificateRejection, ScKeyPin, ScTlsFailure};
use crate::sc_tls::hub_identity::spki_pin;

struct Site {
    params: CertificateParams,
    key: KeyPair,
    ca: CertificateDer<'static>,
}

impl Site {
    fn new() -> Self {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let key = KeyPair::generate().unwrap();
        let ca = params.self_signed(&key).unwrap().der().clone();
        Self { params, key, ca }
    }

    fn identity(&self, name: &str) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        let key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(vec![name.to_string()])
            .unwrap()
            .signed_by(&key, &Issuer::from_params(&self.params, &self.key))
            .unwrap();
        (
            leaf.der().clone(),
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
    }

    fn node(&self) -> ScNodeTlsConfig {
        let (leaf, key) = self.identity("node");
        ScNodeTlsConfig::from_der(vec![self.ca.clone()], vec![leaf], key).unwrap()
    }

    /// A server for `hub.example` presenting `extra` certificates after its
    /// leaf, and the pin of its key.
    fn hub(&self, extra: usize) -> (Arc<rustls::ServerConfig>, ScKeyPin) {
        let (leaf, key) = self.identity("hub.example");
        let pin = spki_pin(&leaf).unwrap();
        let mut chain = vec![leaf];
        chain.extend((0..extra).map(|_| Site::new().ca));
        let config =
            rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
                .with_no_client_auth()
                .with_single_cert(chain, key)
                .unwrap();
        (Arc::new(config), pin)
    }
}

/// A whole handshake in memory, as the client dialling `host` sees it.
fn handshake(
    client: &Arc<rustls::ClientConfig>,
    server: &Arc<rustls::ServerConfig>,
    host: &str,
) -> Result<(), rustls::Error> {
    let name = ServerName::try_from(host.to_owned()).unwrap();
    let mut client = rustls::ClientConnection::new(Arc::clone(client), name)?;
    let mut server = rustls::ServerConnection::new(Arc::clone(server))?;
    for _ in 0..16 {
        let mut wire = Vec::new();
        while client.wants_write() {
            client.write_tls(&mut wire).unwrap();
        }
        let mut read = &wire[..];
        while !read.is_empty() {
            server.read_tls(&mut read).unwrap();
            // The server's own refusal reaches the client as an alert.
            let _ = server.process_new_packets();
        }
        let mut wire = Vec::new();
        while server.wants_write() {
            server.write_tls(&mut wire).unwrap();
        }
        let mut read = &wire[..];
        while !read.is_empty() {
            client.read_tls(&mut read).unwrap();
            client.process_new_packets()?;
        }
        if !client.is_handshaking() {
            return Ok(());
        }
    }
    panic!("the in-memory handshake did not finish");
}

fn rejection(result: Result<(), rustls::Error>) -> ScCertificateRejection {
    let error = std::io::Error::new(std::io::ErrorKind::InvalidData, result.unwrap_err());
    match super::super::tls_failure::classify(&error) {
        Some(ScTlsFailure::PeerCertificate(rejection)) => rejection,
        other => panic!("not a certificate refusal: {other:?}"),
    }
}

/// Each order of `[0, 1, 2, 3]`.
fn orders() -> Vec<[usize; 4]> {
    let mut all = Vec::new();
    for a in 0..4 {
        for b in (0..4).filter(|b| *b != a) {
            for c in (0..4).filter(|c| *c != a && *c != b) {
                let d = 6 - a - b - c;
                all.push([a, b, c, d]);
            }
        }
    }
    all
}

#[test]
fn the_setters_in_every_order_build_the_same_configuration() {
    let site = Site::new();
    let base = site.node();
    let (pinned, pin) = site.hub(0);
    let (unpinned, _) = site.hub(0);
    let (long, long_pin) = site.hub(3);
    let three = ScPeerChainLimit::new(3).unwrap();
    let pins = ScHubKeyPins::new([pin, long_pin]).unwrap();
    let set = |config: ScNodeTlsConfig, setter: usize| match setter {
        0 => config.with_key_exchange_policy(ScKeyExchangePolicy::ClassicalOnly),
        1 => config.with_peer_chain_limit(three),
        2 => config.with_hub_name_check(ScHubNameCheck::Off),
        _ => config.with_hub_key_pins(pins.clone()),
    };
    let orders = orders();
    assert_eq!(orders.len(), 24);
    let mut first: Option<Settings> = None;
    for order in orders {
        let config = order
            .iter()
            .try_fold(base.clone(), |config, setter| set(config, *setter))
            .unwrap();
        // The same settings, whatever the order.
        let settings = config.settings().clone();
        assert_eq!(
            settings.key_exchange.policy,
            ScKeyExchangePolicy::ClassicalOnly
        );
        assert_eq!(settings.peer_chain_limit, three);
        assert_eq!(settings.hub.name_check, ScHubNameCheck::Off);
        assert_eq!(settings.hub.pins, pins);
        assert_eq!(first.get_or_insert_with(|| settings.clone()), &settings);
        // Configurations built from them, not just remembered: the key
        // exchange of both client configurations is the policy's.
        let clients = config.clients();
        assert!(!Arc::ptr_eq(&clients.hub, &clients.direct), "{order:?}");
        for client in [&clients.hub, &clients.direct] {
            let groups: Vec<u16> = (client.crypto_provider().kx_groups.iter())
                .map(|group| u16::from(group.name()))
                .collect();
            assert_eq!(groups, [29, 23, 24], "{order:?}");
        }
        // The hub configuration: the name off, and pinned. A dropped pin
        // set would take the unpinned hub; a dropped check would refuse the
        // pinned one for its name.
        handshake(&clients.hub, &pinned, "other.example")
            .unwrap_or_else(|error| panic!("{order:?}: {error}"));
        assert!(
            matches!(
                rejection(handshake(&clients.hub, &unpinned, "other.example")),
                ScCertificateRejection::KeyNotPinned { .. }
            ),
            "{order:?}"
        );
        // The chain limit of 3, not the default 4, in front of the pins.
        assert_eq!(
            rejection(handshake(&clients.hub, &long, "other.example")),
            ScCertificateRejection::TooManyCertificates {
                presented: 4,
                limit: three
            },
            "{order:?}"
        );
        // The direct configuration keeps the name check and ignores pins.
        assert_eq!(
            rejection(handshake(&clients.direct, &pinned, "other.example")),
            ScCertificateRejection::NameMismatch,
            "{order:?}"
        );
        handshake(&clients.direct, &unpinned, "hub.example").unwrap();
    }
}

/// The defaults install no wrapper: one client configuration serves hub and
/// direct dials, as before #2855, and the PICS reads the default check.
#[test]
fn the_defaults_build_one_client_configuration() {
    let site = Site::new();
    let config = site.node();
    assert!(Arc::ptr_eq(&config.clients().hub, &config.clients().direct));
    assert_eq!(config.hub_name_check(), ScHubNameCheck::Required);
    assert!(config.hub_key_pins().is_empty());
    assert_eq!(
        config.algorithms().hub_check(),
        Some(ScHubCheck::new(
            ScHubNameCheck::Required,
            &ScHubKeyPins::default()
        ))
    );
    let (pinned, pin) = site.hub(0);
    let pins = ScHubKeyPins::new([pin]).unwrap();
    let relaxed = config.with_hub_key_pins(pins.clone()).unwrap();
    assert_eq!(
        relaxed.algorithms().hub_check(),
        Some(ScHubCheck::new(ScHubNameCheck::Required, &pins))
    );
    // Pinned with the check on, the name still counts on the hub dial.
    assert_eq!(
        rejection(handshake(&relaxed.clients().hub, &pinned, "other.example")),
        ScCertificateRejection::NameMismatch
    );
    handshake(&relaxed.clients().hub, &pinned, "hub.example").unwrap();
}
