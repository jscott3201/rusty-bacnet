//! Immutable local TLS policy for the built-in SC node driver.

use std::{fmt, path::Path, sync::Arc};

use rustls::pki_types::{CertificateDer, PrivateKeyDer};
#[cfg(test)]
use tokio_rustls::TlsAcceptor;
use tokio_rustls::TlsConnector;

use super::ScTlsConfigError;
use super::key_exchange::{self, KeyExchange};
use super::material::Material;
use super::server_accept::{self, ServerAcceptor};
use crate::sc::{ScKeyExchangePolicy, ScPeerChainLimit};

/// Validated node credentials, explicit server trust, and TLS 1.3-only policy.
/// Available with `sc-tls`; required by the built-in [`super::TlsWebSocket`].
///
/// Only supplied CA certificates are trusted, with normal WebPKI server
/// certificate and name verification. The factory checks every certificate's
/// syntax and the matching operational key before any I/O, not local certificate
/// dates, issuer relationships, EKU, revocation, or BACnet identity authorization.
/// Peers perform certificate validation during TLS.
///
/// This is a **local configuration contract**, not proof that a remote hub
/// requests or verifies the node's identity. Credentials are supplied when
/// requested and compatible; a trusted server without a CertificateRequest can
/// complete the handshake. Normal TLS resumption is preserved and may not
/// retransmit certificates. Clones share the same configuration, verifier,
/// credential resolver, and resumption cache, including across reconnects.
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
/// fn bypass(inner: std::sync::Arc<rustls::ClientConfig>) -> ScNodeTlsConfig {
///     ScNodeTlsConfig { inner }
/// }
/// ```
/// ```compile_fail,E0616
/// use bacnet_transport::sc_tls::ScNodeTlsConfig;
/// fn extract(config: ScNodeTlsConfig) -> std::sync::Arc<rustls::ClientConfig> { config.inner }
/// ```
#[derive(Clone)]
pub struct ScNodeTlsConfig {
    inner: Arc<rustls::ClientConfig>,
    /// The direct listener's side: the server configurations and, under
    /// `PreferHybrid`, the choice between them, shared with the hub (#2887).
    server: ServerAcceptor,
    /// Trust and the parsed identity, to rebuild from under another policy.
    material: Material,
    key_exchange: KeyExchange,
    peer_chain_limit: ScPeerChainLimit,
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
        Self::assemble(
            material,
            ScKeyExchangePolicy::default(),
            ScPeerChainLimit::default(),
        )
    }

    /// Build the two rustls configurations, and nothing else, for `policy`
    /// and `peer_chain_limit`. The client role dials hubs and direct peers.
    /// The server role is for the opt-in direct listener: the same explicit
    /// CA trust becomes the mandatory client verifier and the same chain and
    /// key the server identity, so a peer without a trusted operational
    /// certificate fails the TLS handshake before any BACnet exchange.
    fn assemble(
        material: Material,
        policy: ScKeyExchangePolicy,
        peer_chain_limit: ScPeerChainLimit,
    ) -> Result<Self, ScTlsConfigError> {
        let key_exchange = key_exchange::resolve(policy)?;
        Self::assemble_resolved(material, key_exchange, peer_chain_limit)
    }

    /// [`Self::assemble`] for a policy already resolved: the FIPS guard is
    /// not run, nor a fall-back logged, again.
    fn assemble_resolved(
        material: Material,
        key_exchange: KeyExchange,
        peer_chain_limit: ScPeerChainLimit,
    ) -> Result<Self, ScTlsConfigError> {
        let (main, hybrid_only) =
            server_accept::resolved_server_configs(&material, key_exchange, peer_chain_limit)?;
        Ok(Self {
            inner: Arc::new(material.client_config(key_exchange.policy, peer_chain_limit)?),
            server: ServerAcceptor::new(main, hybrid_only, key_exchange),
            material,
            key_exchange,
            peer_chain_limit,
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
        if policy == self.key_exchange.requested() {
            return Ok(self);
        }
        Self::assemble(self.material, policy, self.peer_chain_limit)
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
        if limit == self.peer_chain_limit {
            return Ok(self);
        }
        Self::assemble_resolved(self.material, self.key_exchange, limit)
    }

    /// How many certificates a peer may present (#2891).
    pub fn peer_chain_limit(&self) -> ScPeerChainLimit {
        self.peer_chain_limit
    }

    /// The key-exchange policy in force. It is the policy asked for, except
    /// where [`Self::key_exchange_fips_fallback`] says otherwise.
    pub fn key_exchange_policy(&self) -> ScKeyExchangePolicy {
        self.key_exchange.policy
    }

    /// Whether `PreferHybrid` was lowered to `ClassicalOnly` because the TLS
    /// library's FIPS module cannot run ML-KEM on this CPU; see
    /// [`ScKeyExchangePolicy`]. A warning was logged when it happened.
    pub fn key_exchange_fips_fallback(&self) -> bool {
        self.key_exchange.fips_fallback
    }

    /// What this configuration can negotiate, read back from the provider
    /// the TLS library holds for it and from its own key (#2871): the
    /// source of a PICS's TLS lines, so they cannot differ from what the
    /// handshakes do.
    pub fn algorithms(&self) -> crate::sc::ScTlsAlgorithms {
        crate::sc_tls::algorithms::read(
            self.key_exchange.policy,
            self.inner.crypto_provider(),
            Some(&self.material.certified),
        )
    }

    /// Tests of the check after the handshake: record `policy` as the one in
    /// force while the TLS library keeps the lists this was built with, the
    /// only way to make the library settle on a group the policy forbids.
    #[cfg(test)]
    pub(crate) fn recorded_as(mut self, policy: ScKeyExchangePolicy) -> Self {
        self.key_exchange.policy = policy;
        self
    }

    pub(crate) fn key_exchange(&self) -> KeyExchange {
        self.key_exchange
    }

    pub(super) fn into_connector(self) -> TlsConnector {
        TlsConnector::from(self.inner)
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
