//! Immutable local TLS policy for the built-in SC node driver.

use std::{fmt, path::Path, sync::Arc};

use rustls::pki_types::{CertificateDer, PrivateKeyDer};
#[cfg(test)]
use tokio_rustls::TlsAcceptor;
use tokio_rustls::TlsConnector;

use super::ScTlsConfigError;
use super::hub_identity::HubSettings;
use super::key_exchange::{self, KeyExchange};
use super::material::{ClientConfigs, Material};
use super::server_accept::{self, ServerAcceptor};
use crate::sc::{ScHubCheck, ScHubKeyPins, ScHubNameCheck, ScKeyExchangePolicy, ScPeerChainLimit};
use crate::sc_frame::BACNET_SC_HUB_SUBPROTOCOL;

/// Validated node credentials, explicit server trust, and TLS 1.3-only policy.
/// Available with `sc-tls`; required by the built-in [`super::TlsWebSocket`].
///
/// Only supplied CA certificates are trusted, with normal WebPKI server
/// certificate verification. The factory checks every certificate's syntax
/// and the matching operational key before any I/O, not local certificate
/// dates, issuer relationships, EKU, revocation, or BACnet identity
/// authorization. Peers perform certificate validation during TLS.
///
/// A dial also checks that the peer's certificate names the URL's host, a
/// check beyond Annex AB.7.4's defaults. Direct dials always make it. Hub
/// dials (primary and failover) make it unless
/// [`Self::with_hub_name_check`] turns it off, which logs a warning on each
/// hub connection; [`Self::with_hub_key_pins`] adds key pins that a hub's
/// certificate must also match (#2855). The accepting side checks no name.
///
/// This is a **local configuration contract**, not proof that a remote hub
/// requests or verifies the node's identity. Credentials are supplied when
/// requested and compatible; a trusted server without a CertificateRequest can
/// complete the handshake. Normal TLS resumption is preserved and may not
/// retransmit certificates, except on hub dials with the hub name check off
/// or key pins set, which resume nothing. Clones share the same
/// configurations, verifiers, credential resolver, and resumption cache,
/// including across reconnects.
///
/// Key exchange follows a [`ScKeyExchangePolicy`], by default
/// `PreferHybrid`: the hybrid post-quantum groups X25519MLKEM768 and
/// SecP256r1MLKEM768 are offered first, then x25519, secp256r1 and
/// secp384r1. Change it with [`Self::with_key_exchange_policy`]. The lists
/// are fixed here and do not follow the TLS library's feature flags.
///
/// A peer that presents more certificates than an [`ScPeerChainLimit`]
/// (default 4) is refused, in both roles: a hub or direct peer this node
/// dials, and a client of its direct listener. Change it with
/// [`Self::with_peer_chain_limit`].
///
/// This does not certify the full Annex AB profile. TLS 1.3-only is local policy;
/// the base Standard requires TLS 1.3 support. Other implementations of
/// [`crate::sc::WebSocketPort`] remain outside this built-in driver guarantee.
///
/// Build it from the site's PEM files ([`Self::from_pem_files`]), from PEM
/// already in memory ([`Self::from_pem`]), or from owned DER
/// ([`Self::from_der`]). Only `from_pem_files` touches the filesystem; none
/// uses the network:
///
/// ```
/// use bacnet_transport::sc_tls::{ScNodeTlsConfig, ScTlsConfigError};
/// use rustls::pki_types::{CertificateDer, PrivateKeyDer};
/// fn policy(ca: Vec<CertificateDer<'static>>, chain: Vec<CertificateDer<'static>>,
///           key: PrivateKeyDer<'static>) -> Result<ScNodeTlsConfig, ScTlsConfigError> {
///     ScNodeTlsConfig::from_der(ca, chain, key)
/// }
/// ```
///
/// Arbitrary configurations and connectors cannot be converted:
///
/// ```compile_fail,E0277
/// use bacnet_transport::sc_tls::ScNodeTlsConfig;
/// fn bypass(config: rustls::ClientConfig) -> ScNodeTlsConfig { config.into() }
/// ```
/// ```compile_fail,E0277
/// use bacnet_transport::sc_tls::ScNodeTlsConfig;
/// fn bypass(config: std::sync::Arc<rustls::ClientConfig>) -> ScNodeTlsConfig { config.into() }
/// ```
/// ```compile_fail,E0277
/// use bacnet_transport::sc_tls::ScNodeTlsConfig;
/// fn bypass(connector: tokio_rustls::TlsConnector) -> ScNodeTlsConfig { connector.into() }
/// ```
/// ```compile_fail,E0451
/// use bacnet_transport::sc_tls::ScNodeTlsConfig;
/// fn bypass(clients: std::sync::Arc<rustls::ClientConfig>) -> ScNodeTlsConfig {
///     ScNodeTlsConfig { clients }
/// }
/// ```
/// ```compile_fail,E0616
/// use bacnet_transport::sc_tls::ScNodeTlsConfig;
/// fn extract(config: ScNodeTlsConfig) -> std::sync::Arc<rustls::ClientConfig> {
///     config.clients.hub
/// }
/// ```
#[derive(Clone)]
pub struct ScNodeTlsConfig {
    /// The hub dial's client configuration and the direct dial's (#2855):
    /// one configuration with the default hub settings.
    clients: ClientConfigs,
    /// The direct listener's side: the server configurations and, under
    /// `PreferHybrid`, the choice between them, shared with the hub (#2887).
    server: ServerAcceptor,
    /// Trust and the parsed identity, to rebuild from under other settings.
    material: Material,
    settings: Settings,
}

/// Every setting a configuration is built from. Each setter builds from a
/// copy of these with one value changed, so it carries every other one
/// whatever the order of the calls: a rebuild that dropped the hub key pins
/// would fail open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub(super) key_exchange: KeyExchange,
    pub(super) peer_chain_limit: ScPeerChainLimit,
    pub(super) hub: HubSettings,
}

/// The client side of one dial: its configuration's connector, and the hub
/// settings that configuration applies (`None` for a direct dial).
pub(super) struct Dial {
    pub(super) connector: TlsConnector,
    pub(super) hub: Option<HubSettings>,
}

impl ScNodeTlsConfig {
    /// Build the policy from owned DER: the site CA certificates to trust,
    /// this node's leaf-first chain, and the leaf's private key. Both lists
    /// must be nonempty and every certificate usable, and the key must load
    /// and belong to the leaf; [`ScTlsConfigError`] names the input that
    /// fails and why. No ambient trust, filesystem access, or networking is
    /// used. [`Self::from_pem`] and [`Self::from_pem_files`] take PEM.
    ///
    /// An owned `key` is cleared when this returns, on every path (a
    /// `PrivateKeyDer` that borrows static bytes cannot be). See
    /// [`Self::from_pem_files`], "Key memory".
    pub fn from_der(
        ca_certs: Vec<CertificateDer<'static>>,
        cert_chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    ) -> Result<Self, ScTlsConfigError> {
        Self::build(Material::from_der(ca_certs, cert_chain, key)?)
    }

    /// Build the policy from PEM text: a CA bundle, this node's chain (leaf
    /// first), and exactly one unencrypted PKCS#8, SEC1 or PKCS#1 private
    /// key, in PEM that is well formed throughout. Then checked as
    /// [`Self::from_der`] checks.
    ///
    /// Text outside the PEM sections is ignored and CRLF line ends are
    /// taken. The CA bundle and chain take `CERTIFICATE` sections and skip
    /// every other kind: a key beside them is skipped, and so is an
    /// `X509 CRL`, so a bundle's revocation lists are not applied (no
    /// revocation checking is done). An input whose only certificates are
    /// OpenSSL `TRUSTED CERTIFICATE` or PKCS#7 sections is refused as
    /// [`ScTlsConfigError::UnsupportedCertificate`]. The key input skips
    /// certificates and EC parameters, so a key may share a file with them.
    ///
    /// The decoded key is cleared on return, but `private_key` is your
    /// buffer: clear it yourself. See [`Self::from_pem_files`], "Key memory".
    pub fn from_pem(
        ca_bundle: &[u8],
        cert_chain: &[u8],
        private_key: &[u8],
    ) -> Result<Self, ScTlsConfigError> {
        Self::build(Material::from_pem(ca_bundle, cert_chain, private_key)?)
    }

    /// Read three PEM files and build the policy as [`Self::from_pem`]
    /// does. The CA bundle is read and checked before the identity files
    /// are read. Each file is read once, here, up to
    /// [`MAX_PEM_FILE_BYTES`](super::MAX_PEM_FILE_BYTES); a later change to
    /// them takes a new configuration.
    ///
    /// # Key memory
    ///
    /// The key file's text and every key decoded from it are cleared when
    /// this returns, error paths included; rustls's key loader clears each
    /// copy it is handed. The configuration keeps no copy of the key's PEM
    /// or DER: it holds the parsed private key inside the TLS library,
    /// whose memory aws-lc clears when the configuration drops. Not
    /// cleared: the PEM decoder's transient buffers, which hold the key's
    /// base64 text while it decodes. A key given as PEM bytes or DER is
    /// also held by the caller, who must clear their own copy (`zeroize`);
    /// this call clears an owned DER key it takes.
    ///
    /// ```no_run
    /// use bacnet_transport::sc_tls::{ScNodeTlsConfig, ScTlsConfigError};
    /// fn policy() -> Result<ScNodeTlsConfig, ScTlsConfigError> {
    ///     ScNodeTlsConfig::from_pem_files("site-ca.pem", "node.pem", "node.key")
    /// }
    /// ```
    pub fn from_pem_files(
        ca_bundle: impl AsRef<Path>,
        cert_chain: impl AsRef<Path>,
        private_key: impl AsRef<Path>,
    ) -> Result<Self, ScTlsConfigError> {
        Self::build(Material::from_pem_files(
            ca_bundle.as_ref(),
            cert_chain.as_ref(),
            private_key.as_ref(),
        )?)
    }

    fn build(material: Material) -> Result<Self, ScTlsConfigError> {
        let settings = Settings {
            key_exchange: key_exchange::resolve(ScKeyExchangePolicy::default())?,
            peer_chain_limit: ScPeerChainLimit::default(),
            hub: HubSettings::default(),
        };
        Self::assemble(material, settings)
    }

    /// Build the rustls configurations, and nothing else, from `settings`,
    /// whose key-exchange policy is already resolved: the FIPS guard is not
    /// run, nor a fall-back logged, again. The client role dials hubs and
    /// direct peers, in two configurations when the hub settings are not
    /// the defaults (#2855). The server role is for the opt-in direct
    /// listener: the same explicit CA trust becomes the mandatory client
    /// verifier and the same chain and key the server identity, so a peer
    /// without a trusted operational certificate fails the TLS handshake
    /// before any BACnet exchange.
    fn assemble(material: Material, settings: Settings) -> Result<Self, ScTlsConfigError> {
        let (main, hybrid_only) = server_accept::resolved_server_configs(
            &material,
            settings.key_exchange,
            settings.peer_chain_limit,
        )?;
        Ok(Self {
            clients: material.client_configs(
                settings.key_exchange.policy,
                settings.peer_chain_limit,
                &settings.hub,
            )?,
            server: ServerAcceptor::new(
                main,
                hybrid_only,
                settings.key_exchange,
                settings.peer_chain_limit,
            ),
            material,
            settings,
        })
    }

    /// Set which key-exchange groups this node offers when it dials and
    /// accepts on its direct listener (#2871). The default is
    /// [`ScKeyExchangePolicy::PreferHybrid`].
    ///
    /// The TLS configurations are rebuilt from the trust and identity
    /// already checked; nothing is read again. The rebuilt configuration
    /// starts a new session cache, so the first connection after it is a
    /// full handshake, and a session made under one policy is never resumed
    /// under another. Asking again for the policy already asked for
    /// changes and rebuilds nothing.
    ///
    /// The one error is [`ScTlsConfigError::KeyExchangeUnavailable`]: see
    /// [`ScKeyExchangePolicy`] on the FIPS module.
    ///
    /// ```
    /// use bacnet_transport::sc::ScKeyExchangePolicy;
    /// use bacnet_transport::sc_tls::{ScNodeTlsConfig, ScTlsConfigError};
    /// fn hybrid_only(tls: ScNodeTlsConfig) -> Result<ScNodeTlsConfig, ScTlsConfigError> {
    ///     tls.with_key_exchange_policy(ScKeyExchangePolicy::HybridRequired)
    /// }
    /// ```
    pub fn with_key_exchange_policy(
        self,
        policy: ScKeyExchangePolicy,
    ) -> Result<Self, ScTlsConfigError> {
        if policy == self.settings.key_exchange.requested() {
            return Ok(self);
        }
        let settings = Settings {
            key_exchange: key_exchange::resolve(policy)?,
            ..self.settings
        };
        Self::assemble(self.material, settings)
    }

    /// Set how many certificates a peer may present (#2891): a hub or
    /// direct peer this node dials, and a client of its direct listener.
    /// The default is [`ScPeerChainLimit::DEFAULT`], 4; see
    /// [`ScPeerChainLimit`] for what is counted and what is not.
    ///
    /// As [`Self::with_key_exchange_policy`] does, this rebuilds the TLS
    /// configurations from what was already checked, with a new session
    /// cache, and asking again for the limit already set rebuilds nothing.
    /// It keeps the key-exchange policy as resolved, without running the
    /// FIPS guard again: a fall-back stays one and is logged once. Its only
    /// errors are those of building the same configurations, which
    /// succeeded once already.
    ///
    /// ```
    /// use bacnet_transport::sc::ScPeerChainLimit;
    /// use bacnet_transport::sc_tls::ScNodeTlsConfig;
    /// fn strict(tls: ScNodeTlsConfig) -> Result<ScNodeTlsConfig, Box<dyn std::error::Error>> {
    ///     Ok(tls.with_peer_chain_limit(ScPeerChainLimit::new(3)?)?)
    /// }
    /// ```
    pub fn with_peer_chain_limit(self, limit: ScPeerChainLimit) -> Result<Self, ScTlsConfigError> {
        if limit == self.settings.peer_chain_limit {
            return Ok(self);
        }
        let settings = Settings {
            peer_chain_limit: limit,
            ..self.settings
        };
        Self::assemble(self.material, settings)
    }

    /// Set whether hub dials check that the hub's certificate names the
    /// URL's host (#2855). The default is [`ScHubNameCheck::Required`]; see
    /// [`ScHubNameCheck`] for what [`Off`](ScHubNameCheck::Off) allows.
    ///
    /// It applies to the primary and failover hub dials, never to a direct
    /// dial. With it off, every other check still runs, each hub connection
    /// logs a warning, and hub dials resume no TLS session, so each one runs
    /// every check. As [`Self::with_peer_chain_limit`] does, this rebuilds
    /// the TLS configurations from what was already checked, with a new
    /// session cache, keeps every other setting, and rebuilds nothing when
    /// the value is already set.
    ///
    /// The relaxation was reviewed for rustls 0.23.47 and rustls-webpki
    /// 0.103.17. Its soundness rests on three things there: rustls's
    /// `WebPkiServerVerifier::verify_server_cert` checks the name only after
    /// the chain has passed every check; webpki builds `CertNotValidForName`
    /// only in its name matching; and rustls's `pki_error` maps only that
    /// error to its two name-mismatch verdicts. Taking those verdicts
    /// therefore skips no other check. This crate asks for rustls 0.23.47 or
    /// any later 0.23 release and names no rustls-webpki version (rustls
    /// brings it in), so a build of your own may resolve newer versions than
    /// were reviewed.
    ///
    /// ```
    /// use bacnet_transport::sc::ScHubNameCheck;
    /// use bacnet_transport::sc_tls::{ScNodeTlsConfig, ScTlsConfigError};
    /// fn unnamed_hub(tls: ScNodeTlsConfig) -> Result<ScNodeTlsConfig, ScTlsConfigError> {
    ///     tls.with_hub_name_check(ScHubNameCheck::Off)
    /// }
    /// ```
    pub fn with_hub_name_check(self, check: ScHubNameCheck) -> Result<Self, ScTlsConfigError> {
        if check == self.settings.hub.name_check {
            return Ok(self);
        }
        let hub = HubSettings {
            name_check: check,
            ..self.settings.hub.clone()
        };
        let settings = Settings {
            hub,
            ..self.settings
        };
        Self::assemble(self.material, settings)
    }

    /// Set the key pins a hub's certificate must also match (#2855): see
    /// [`ScHubKeyPins`]. The default is none. Pins apply to the primary and
    /// failover hub dials, with the name check on or off, in addition to
    /// every chain check; never to a direct dial. With pins set, hub dials
    /// resume no TLS session. It rebuilds as [`Self::with_hub_name_check`]
    /// does.
    ///
    /// ```
    /// use bacnet_transport::sc::{ScHubKeyPins, ScKeyPin};
    /// use bacnet_transport::sc_tls::ScNodeTlsConfig;
    /// fn pinned(tls: ScNodeTlsConfig, pin: &str)
    ///     -> Result<ScNodeTlsConfig, Box<dyn std::error::Error>> {
    ///     let pins = ScHubKeyPins::new([pin.parse::<ScKeyPin>()?])?;
    ///     Ok(tls.with_hub_key_pins(pins)?)
    /// }
    /// ```
    pub fn with_hub_key_pins(self, pins: ScHubKeyPins) -> Result<Self, ScTlsConfigError> {
        if pins == self.settings.hub.pins {
            return Ok(self);
        }
        let hub = HubSettings {
            pins,
            ..self.settings.hub.clone()
        };
        let settings = Settings {
            hub,
            ..self.settings
        };
        Self::assemble(self.material, settings)
    }

    /// How many certificates a peer may present (#2891).
    pub fn peer_chain_limit(&self) -> ScPeerChainLimit {
        self.settings.peer_chain_limit
    }

    /// Whether hub dials check the hub's host name (#2855).
    pub fn hub_name_check(&self) -> ScHubNameCheck {
        self.settings.hub.name_check
    }

    /// The key pins of hub dials (#2855).
    pub fn hub_key_pins(&self) -> &ScHubKeyPins {
        &self.settings.hub.pins
    }

    /// The key-exchange policy in force. It is the policy asked for, except
    /// where [`Self::key_exchange_fips_fallback`] says otherwise.
    pub fn key_exchange_policy(&self) -> ScKeyExchangePolicy {
        self.settings.key_exchange.policy
    }

    /// Whether `PreferHybrid` was lowered to `ClassicalOnly` because the TLS
    /// library's FIPS module cannot run ML-KEM on this CPU; see
    /// [`ScKeyExchangePolicy`]. A warning was logged when it happened.
    pub fn key_exchange_fips_fallback(&self) -> bool {
        self.settings.key_exchange.fips_fallback
    }

    /// What this configuration can negotiate, read back from the provider
    /// the TLS library holds for it and from its own key (#2871), and how
    /// its hub dials check the hub (#2855): the source of a PICS's TLS
    /// lines, so they cannot differ from what the handshakes do.
    pub fn algorithms(&self) -> crate::sc::ScTlsAlgorithms {
        let hub = &self.settings.hub;
        crate::sc_tls::algorithms::read(
            self.settings.key_exchange.policy,
            self.clients.direct.crypto_provider(),
            Some(&self.material.certified),
        )
        .with_hub_check(ScHubCheck::new(hub.name_check, &hub.pins))
    }

    /// Tests of the check after the handshake: record `policy` as the one in
    /// force while the TLS library keeps the lists this was built with, the
    /// only way to make the library settle on a group the policy forbids.
    #[cfg(test)]
    pub(crate) fn recorded_as(mut self, policy: ScKeyExchangePolicy) -> Self {
        self.settings.key_exchange.policy = policy;
        self
    }

    pub(crate) fn key_exchange(&self) -> KeyExchange {
        self.settings.key_exchange
    }

    /// The settings a session made with this configuration records (#2902).
    pub(super) fn local(&self) -> super::session::Local {
        super::session::Local {
            key_exchange: self.settings.key_exchange,
            peer_chain_limit: self.settings.peer_chain_limit,
        }
    }

    /// The client side of a dial offering `subprotocol`: the hub
    /// configuration for the hub subprotocol, the direct one for any other
    /// (#2855). The one place a dial's configuration is chosen, so the hub
    /// settings cannot reach a direct dial.
    pub(super) fn dial(&self, subprotocol: &str) -> Dial {
        if subprotocol == BACNET_SC_HUB_SUBPROTOCOL {
            Dial {
                connector: TlsConnector::from(Arc::clone(&self.clients.hub)),
                hub: Some(self.settings.hub.clone()),
            }
        } else {
            Dial {
                connector: TlsConnector::from(Arc::clone(&self.clients.direct)),
                hub: None,
            }
        }
    }

    /// Both client configurations, for tests that read what was built.
    #[cfg(test)]
    pub(super) fn clients(&self) -> &ClientConfigs {
        &self.clients
    }

    /// Every setting, for tests that compare configurations.
    #[cfg(test)]
    pub(super) fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The opt-in direct listener's TLS accept (server role, same policy).
    ///
    /// Clones share the constrained server configurations with mandatory
    /// operational-client verification; no raw acceptor is exposed.
    pub(super) fn server(&self) -> &ServerAcceptor {
        &self.server
    }

    /// A plain acceptor on the main server configuration, for tests that
    /// run their own accept.
    #[cfg(test)]
    pub(super) fn acceptor(&self) -> TlsAcceptor {
        TlsAcceptor::from(Arc::clone(self.server.main()))
    }
}

impl fmt::Debug for ScNodeTlsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScNodeTlsConfig").finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "tls_config_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tls_config_order_tests.rs"]
mod order_tests;
