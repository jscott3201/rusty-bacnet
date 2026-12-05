//! Required, immutable TLS policy for native hubs.

use std::{fmt, path::Path, sync::Arc};

use crate::sc::{ScAuthenticationPolicy, ScKeyExchangePolicy, ScPeerChainLimit};
use crate::sc_tls::ScTlsConfigError;
use crate::sc_tls::key_exchange::{self, KeyExchange};
use crate::sc_tls::material::Material;
use crate::sc_tls::server_accept::{ServerAcceptor, resolved_server_configs};
use crate::sc_tls::session::Local;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

/// Validated hub credentials with explicit trust, mandatory client authentication,
/// and TLS 1.3-only local policy. Available with the `sc-tls` feature.
///
/// Construct from the site's PEM files ([`Self::from_pem_files`]), from PEM in
/// memory ([`Self::from_pem`]), or from owned DER ([`Self::from_der`]); only
/// `from_pem_files` touches the filesystem, and none the network.
/// Only the supplied CA certificates become rustls trust anchors. The constructor
/// checks certificate syntax and the hub's matching certificate/key, not local
/// certificate dates, issuer relationships, revocation, or BACnet identity policy.
/// Peers verify operational certificates during TLS. This is not certification
/// of the complete Annex AB security profile (which requires TLS 1.3 *support*).
///
/// Key exchange follows a [`ScKeyExchangePolicy`], by default `PreferHybrid`:
/// the hub accepts the hybrid post-quantum groups X25519MLKEM768 and
/// SecP256r1MLKEM768 and the classical x25519, secp256r1 and secp384r1, and
/// settles on a hybrid with every client that offers one, wherever the
/// client lists it. Change it with [`Self::with_key_exchange_policy`].
///
/// Which certificate signatures the hub verifies follows an
/// [`ScAuthenticationPolicy`], by default `AnySupported`: every algorithm
/// the TLS library supports, ML-DSA included. `MlDsaRequired` is the opt-in
/// mode for a site whose every device has an ML-DSA certificate; set it
/// with [`Self::with_authentication_policy`], after `HybridRequired`.
///
/// A client that presents more certificates than an [`ScPeerChainLimit`]
/// (default 4) is refused before its chain is verified, and counted in
/// [`ScHubOutcomeCounts::peer_chain_refusals`](super::ScHubOutcomeCounts::peer_chain_refusals).
/// Change it with [`Self::with_peer_chain_limit`].
///
/// Clones share the same constrained configuration. There is no raw configuration
/// getter, mutable access, or unchecked conversion from caller-managed TLS.
/// All public [`super::ScHub`] startup methods require this policy. Node/client
/// TLS configuration remains caller-managed and is not constrained by this type.
///
/// An executable, in-memory example (applications normally load site credentials):
/// the fixed identity below is TEST-ONLY. Provision and durably reuse the hosting
/// device UUID before deployment; all startup APIs reject zero UUID/reserved VMAC.
///
/// ```
/// use bacnet_transport::sc_hub::{ScHub, ScHubHandshakeTimeouts, ScHubTlsConfig};
/// use rcgen::{CertificateParams, Issuer, KeyPair};
/// use rustls::pki_types::PrivatePkcs8KeyDer;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut ca_params = CertificateParams::new(Vec::<String>::new())?;
/// ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
/// let ca_key = KeyPair::generate()?;
/// let ca = ca_params.self_signed(&ca_key)?;
/// let issuer = Issuer::from_params(&ca_params, &ca_key);
/// let key = KeyPair::generate()?;
/// let cert = CertificateParams::new(vec!["localhost".into()])?.signed_by(&key, &issuer)?;
/// let tls = ScHubTlsConfig::from_der(
///     vec![ca.der().clone()], vec![cert.der().clone()],
///     PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
/// )?;
/// tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
///     let mut hub = ScHub::start_with_tls_config(
///         "127.0.0.1:0", tls, [0x12; 6], [0x34; 16], ScHubHandshakeTimeouts::default(),
///     ).await?;
///     assert!(hub.local_addr().is_some());
///     hub.stop().await;
///     Ok::<_, bacnet_types::error::Error>(())
/// })?;
/// # Ok(())
/// # }
/// ```
///
/// Raw acceptors cannot be converted into this type:
///
/// ```compile_fail,E0277
/// use bacnet_transport::sc_hub::ScHubTlsConfig;
/// fn convert(acceptor: tokio_rustls::TlsAcceptor) -> ScHubTlsConfig {
///     acceptor.into()
/// }
/// ```
///
/// Neither can an arbitrary rustls configuration:
///
/// ```compile_fail,E0277
/// use bacnet_transport::sc_hub::ScHubTlsConfig;
/// fn convert(config: rustls::ServerConfig) -> ScHubTlsConfig {
///     config.into()
/// }
/// ```
///
/// The inner policy cannot be constructed or extracted by a caller:
///
/// ```compile_fail,E0451
/// use bacnet_transport::sc_hub::ScHubTlsConfig;
/// fn bypass(inner: std::sync::Arc<rustls::ServerConfig>) -> ScHubTlsConfig {
///     ScHubTlsConfig { inner }
/// }
/// ```
///
/// ```compile_fail,E0616
/// use bacnet_transport::sc_hub::ScHubTlsConfig;
/// fn extract(config: ScHubTlsConfig) -> std::sync::Arc<rustls::ServerConfig> {
///     config.inner
/// }
/// ```
#[derive(Clone)]
pub struct ScHubTlsConfig {
    inner: Arc<rustls::ServerConfig>,
    /// Under `PreferHybrid` only: the configuration for clients that offer
    /// a hybrid group. It lists the hybrid groups alone and shares `inner`'s
    /// session store.
    hybrid_only: Option<Arc<rustls::ServerConfig>>,
    /// Trust and the parsed identity, to rebuild from under another policy.
    material: Material,
    /// The settings both configurations above were built from.
    local: Local,
    certificate_bindings: Option<super::ScHubCertificateBindings>,
    broadcast_rate: super::ScHubBroadcastRatePolicy,
    control_rate: crate::sc::ScControlRateLimit,
    admission_limits: super::ScHubAdmissionLimits,
    admission_policy: Option<super::ScHubAdmissionPolicy>,
    graceful_timeouts: super::ScHubGracefulTimeouts,
    probe_policy: super::ScHubProbePolicy,
    relay_send_budget: std::time::Duration,
}

impl ScHubTlsConfig {
    /// Build the constrained policy before a hub can bind, from owned DER:
    /// the site CA certificates to trust, the hub's leaf-first chain, and
    /// the leaf's private key. Both lists must be nonempty and every
    /// certificate usable, and the key must load and belong to the leaf;
    /// [`ScTlsConfigError`] names the input that fails and why. No
    /// ambient/system trust is loaded. [`Self::from_pem`] and
    /// [`Self::from_pem_files`] take PEM. An owned `key` is cleared when
    /// this returns, on every path (a `PrivateKeyDer` that borrows static
    /// bytes cannot be).
    pub fn from_der(
        ca_certs: Vec<CertificateDer<'static>>,
        cert_chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    ) -> Result<Self, ScTlsConfigError> {
        Self::build(Material::from_der(ca_certs, cert_chain, key)?)
    }

    /// Build the policy from PEM text: a CA bundle, the hub's chain (leaf
    /// first), and exactly one unencrypted PKCS#8, SEC1 or PKCS#1 private
    /// key, decoded as [`ScNodeTlsConfig::from_pem`] decodes them, then
    /// checked as [`Self::from_der`] checks. Keys and `X509 CRL` sections in
    /// the CA bundle or chain are skipped, so no revocation list applies.
    /// The decoded key is cleared on return, but `private_key` is your
    /// buffer: clear it yourself.
    ///
    /// [`ScNodeTlsConfig::from_pem`]: crate::sc_tls::ScNodeTlsConfig::from_pem
    pub fn from_pem(
        ca_bundle: &[u8],
        cert_chain: &[u8],
        private_key: &[u8],
    ) -> Result<Self, ScTlsConfigError> {
        Self::build(Material::from_pem(ca_bundle, cert_chain, private_key)?)
    }

    /// Read three PEM files and build the policy as [`Self::from_pem`]
    /// does. The CA bundle is read and checked before the identity files
    /// are read; each file is read once, here, up to
    /// [`MAX_PEM_FILE_BYTES`](crate::sc_tls::MAX_PEM_FILE_BYTES).
    ///
    /// # Key memory
    ///
    /// As [`ScNodeTlsConfig::from_pem_files`]: the key file's text and
    /// every decoded key are cleared on return, and the configuration keeps
    /// no copy of the key's PEM or DER. The PEM decoder's transient
    /// buffers are not cleared.
    ///
    /// [`ScNodeTlsConfig::from_pem_files`]: crate::sc_tls::ScNodeTlsConfig::from_pem_files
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
        let local = Local {
            key_exchange: key_exchange::resolve(ScKeyExchangePolicy::default())?,
            authentication: ScAuthenticationPolicy::default(),
            peer_chain_limit: ScPeerChainLimit::default(),
        };
        let (inner, hybrid_only) = resolved_server_configs(&material, local)?;
        Ok(Self {
            inner,
            hybrid_only,
            material,
            local,
            certificate_bindings: None,
            broadcast_rate: super::ScHubBroadcastRatePolicy::default(),
            control_rate: crate::sc::ScControlRateLimit::default(),
            admission_limits: super::ScHubAdmissionLimits::default(),
            admission_policy: None,
            graceful_timeouts: super::ScHubGracefulTimeouts::default(),
            probe_policy: super::ScHubProbePolicy::default(),
            relay_send_budget: std::time::Duration::from_secs(5),
        })
    }

    /// Set which key-exchange groups this hub accepts (#2871). The default
    /// is [`ScKeyExchangePolicy::PreferHybrid`].
    ///
    /// Unlike the other `with_` methods, this one changes the TLS policy. It
    /// changes nothing else: certificate bindings, the admission policy and
    /// limits, the broadcast, probe and graceful settings and the relay
    /// budget stay as they are, whether they were set before or are set
    /// after. The TLS configurations are rebuilt from the trust and identity
    /// already checked, with a new session store. Asking again for the
    /// policy already asked for changes and rebuilds nothing.
    ///
    /// The errors are [`ScTlsConfigError::KeyExchangeUnavailable`] (see
    /// [`ScKeyExchangePolicy`] on the FIPS module) and, on a hub under
    /// [`ScAuthenticationPolicy::MlDsaRequired`], which needs
    /// `HybridRequired`, [`ScTlsConfigError::AuthenticationUnavailable`] for
    /// any other policy: set the authentication policy back first.
    ///
    /// ```
    /// use bacnet_transport::sc::ScKeyExchangePolicy;
    /// use bacnet_transport::sc_hub::ScHubTlsConfig;
    /// use bacnet_transport::sc_tls::ScTlsConfigError;
    /// fn classical(tls: ScHubTlsConfig) -> Result<ScHubTlsConfig, ScTlsConfigError> {
    ///     tls.with_key_exchange_policy(ScKeyExchangePolicy::ClassicalOnly)
    /// }
    /// ```
    pub fn with_key_exchange_policy(
        self,
        policy: ScKeyExchangePolicy,
    ) -> Result<Self, ScTlsConfigError> {
        if policy == self.local.key_exchange.requested() {
            return Ok(self);
        }
        let local = Local {
            key_exchange: key_exchange::resolve(policy)?,
            ..self.local
        };
        self.rebuilt(local)
    }

    /// Set which certificate signatures this hub verifies, and so which
    /// clients it accepts (#2872). The default is
    /// [`ScAuthenticationPolicy::AnySupported`].
    ///
    /// [`ScAuthenticationPolicy::MlDsaRequired`] is for a site whose every
    /// device has an ML-DSA-65 or ML-DSA-87 certificate: a client with any
    /// other is refused, and counted in
    /// [`ScHubOutcomeCounts::authentication_refusals`](super::ScHubOutcomeCounts::authentication_refusals).
    /// It is outside the required TLS profile, so no other vendor's device
    /// is known to connect to such a hub, and the hub logs a warning when it
    /// starts. See [`ScAuthenticationPolicy`] for what it needs; each need
    /// is checked here, and the error says which one failed:
    ///
    /// - [`ScTlsConfigError::AuthenticationUnavailable`]: the key-exchange
    ///   policy is not `HybridRequired` (call
    ///   [`Self::with_key_exchange_policy`] first), or the TLS library runs
    ///   its FIPS module;
    /// - [`ScTlsConfigError::AuthenticationPolicy`]: a trusted CA
    ///   certificate, a certificate of the hub's chain or its key is not
    ///   ML-DSA-65 or ML-DSA-87.
    ///
    /// As [`Self::with_key_exchange_policy`] does, this changes the TLS
    /// policy and no other setting, and rebuilds the TLS configurations from
    /// the trust and identity already checked, with a new session store: no
    /// session made under one policy is resumed under another. Asking again
    /// for the policy already set changes and rebuilds nothing.
    ///
    /// ```
    /// use bacnet_transport::sc::{ScAuthenticationPolicy, ScKeyExchangePolicy};
    /// use bacnet_transport::sc_hub::ScHubTlsConfig;
    /// use bacnet_transport::sc_tls::ScTlsConfigError;
    /// fn ml_dsa_site(tls: ScHubTlsConfig) -> Result<ScHubTlsConfig, ScTlsConfigError> {
    ///     tls.with_key_exchange_policy(ScKeyExchangePolicy::HybridRequired)?
    ///         .with_authentication_policy(ScAuthenticationPolicy::MlDsaRequired)
    /// }
    /// ```
    pub fn with_authentication_policy(
        self,
        policy: ScAuthenticationPolicy,
    ) -> Result<Self, ScTlsConfigError> {
        if policy == self.local.authentication {
            return Ok(self);
        }
        let local = Local {
            authentication: policy,
            ..self.local
        };
        self.rebuilt(local)
    }

    /// The TLS configurations rebuilt for `local`, whose key-exchange policy
    /// is already resolved, after the authentication policy's checks: the
    /// one way a setting of this type reaches rustls. Only the TLS fields
    /// change: every other setting is the caller's.
    fn rebuilt(mut self, local: Local) -> Result<Self, ScTlsConfigError> {
        crate::sc_tls::authentication::check(local.authentication, local.key_exchange)?;
        crate::sc_tls::authentication::check_material(
            local.authentication,
            &self.material.anchor_keys,
            &self.material.certified,
        )?;
        (self.inner, self.hybrid_only) = resolved_server_configs(&self.material, local)?;
        self.local = local;
        Ok(self)
    }

    /// Set how many certificates a client may present (#2891). The default
    /// is [`ScPeerChainLimit::DEFAULT`], 4; see [`ScPeerChainLimit`] for
    /// what is counted and what is not. A refused client is counted in
    /// [`ScHubOutcomeCounts::peer_chain_refusals`](super::ScHubOutcomeCounts::peer_chain_refusals).
    ///
    /// As [`Self::with_key_exchange_policy`] does, this rebuilds the TLS
    /// configurations from what was already checked, with a new session
    /// store, and changes no other setting; asking again for the limit
    /// already set rebuilds nothing. It keeps the key-exchange policy as
    /// resolved, without running the FIPS guard again: a fall-back stays
    /// one and is logged once. Its only errors are those of building the
    /// same configurations, which succeeded once already.
    ///
    /// ```
    /// use bacnet_transport::sc::ScPeerChainLimit;
    /// use bacnet_transport::sc_hub::ScHubTlsConfig;
    /// fn strict(tls: ScHubTlsConfig) -> Result<ScHubTlsConfig, Box<dyn std::error::Error>> {
    ///     Ok(tls.with_peer_chain_limit(ScPeerChainLimit::new(3)?)?)
    /// }
    /// ```
    pub fn with_peer_chain_limit(self, limit: ScPeerChainLimit) -> Result<Self, ScTlsConfigError> {
        if limit == self.local.peer_chain_limit {
            return Ok(self);
        }
        let local = Local {
            peer_chain_limit: limit,
            ..self.local
        };
        self.rebuilt(local)
    }

    /// How many certificates a client may present (#2891).
    pub fn peer_chain_limit(&self) -> ScPeerChainLimit {
        self.local.peer_chain_limit
    }

    /// The key-exchange policy in force. It is the policy asked for, except
    /// where [`Self::key_exchange_fips_fallback`] says otherwise.
    pub fn key_exchange_policy(&self) -> ScKeyExchangePolicy {
        self.local.key_exchange.policy
    }

    /// The authentication policy in force (#2872).
    pub fn authentication_policy(&self) -> ScAuthenticationPolicy {
        self.local.authentication
    }

    /// Whether `PreferHybrid` was lowered to `ClassicalOnly` because the TLS
    /// library's FIPS module cannot run ML-KEM on this CPU; see
    /// [`ScKeyExchangePolicy`]. A warning was logged when it happened.
    pub fn key_exchange_fips_fallback(&self) -> bool {
        self.local.key_exchange.fips_fallback
    }

    /// What this configuration can negotiate, read back from the provider
    /// the TLS library holds for it and from its own key (#2871): the
    /// source of a PICS's TLS lines, so they cannot differ from what the
    /// handshakes do.
    pub fn algorithms(&self) -> crate::sc::ScTlsAlgorithms {
        crate::sc_tls::algorithms::read(
            self.local.key_exchange.policy,
            self.local.authentication,
            self.inner.crypto_provider(),
            Some(&self.material.certified),
        )
    }

    /// Tests of the check after the handshake: record `policy` as the one in
    /// force while the TLS library keeps the lists this was built with, the
    /// only way to make the library settle on a group the policy forbids.
    #[cfg(test)]
    pub(crate) fn recorded_as(mut self, policy: ScKeyExchangePolicy) -> Self {
        self.local.key_exchange.policy = policy;
        self
    }

    pub(super) fn key_exchange(&self) -> KeyExchange {
        self.local.key_exchange
    }

    /// Enable mapped-only certificate-to-claim admission, including offline
    /// reservations. An absent map retains CA-valid admission. Existing admin
    /// policy remains conjunctive and can further deny a matched leaf.
    pub fn with_certificate_bindings(mut self, bindings: super::ScHubCertificateBindings) -> Self {
        self.certificate_bindings = Some(bindings);
        self
    }

    /// Immutable configured installation policy, if enabled.
    pub fn certificate_bindings(&self) -> Option<&super::ScHubCertificateBindings> {
        self.certificate_bindings.as_ref()
    }

    /// Tune the always-on hub broadcast relay budgets without changing TLS policy.
    ///
    /// The sender budget is per client certificate (#2900), as the
    /// control-message limit is: reconnects and parallel connections under
    /// one certificate share one sender budget, and so do clients that share
    /// a certificate. The hub keeps a bucket for each client it admits
    /// ([`ScHubAdmissionLimits::max_clients`](super::ScHubAdmissionLimits::max_clients)),
    /// and room for at least 256; buckets that have refilled make way for
    /// new certificates, and only while buckets of certificates no longer
    /// connected fill the rest do new certificates share one budget. Every
    /// startup validates these bounds before binding. Zero or
    /// overflowing bounds are configuration errors, not a way to disable
    /// limiting. Each hub started from a clone gets independent buckets and
    /// drop counters. See [`super::ScHubBroadcastRatePolicy`] for defaults,
    /// units and tuning guidance.
    pub fn with_broadcast_rate_policy(mut self, policy: super::ScHubBroadcastRatePolicy) -> Self {
        self.broadcast_rate = policy;
        self
    }

    /// The broadcast policy that will be validated at startup.
    pub fn broadcast_rate_policy(&self) -> super::ScHubBroadcastRatePolicy {
        self.broadcast_rate
    }

    /// Set the per-certificate limit on relayed network-layer messages (#2034):
    /// the BACnet/SC transports' [`ScControlRateLimit`](crate::sc::ScControlRateLimit),
    /// on by default with its default, a burst of 256 then 32 a second.
    ///
    /// The budget is per client certificate, as on the direct listener:
    /// reconnects and parallel connections under one certificate share it,
    /// and so do clients that share a certificate. The hub keeps a budget
    /// for each client it admits, and room for at least 256, as for the
    /// broadcast budget ([`Self::with_broadcast_rate_policy`]). The relay
    /// charges each
    /// network-layer message once, unicast or broadcast, before the
    /// broadcast budget and before any fan-out; one over its certificate's
    /// budget is dropped silently and counted in
    /// [`ScHubOutcomeCounts::control_rate_drops`](super::ScHubOutcomeCounts::control_rate_drops),
    /// and spends no broadcast budget. APDUs are never charged. Every
    /// startup validates the limit before binding, with the transports'
    /// rules: a burst of 1 to 4,096 and a rate of at least 1; there is no
    /// setting that turns it off.
    pub fn with_control_rate_limit(mut self, limit: crate::sc::ScControlRateLimit) -> Self {
        self.control_rate = limit;
        self
    }

    /// The per-certificate network-layer message limit that will be validated at
    /// startup.
    pub fn control_rate_limit(&self) -> crate::sc::ScControlRateLimit {
        self.control_rate
    }

    /// Tune hub admission bounds without changing TLS policy.
    ///
    /// Every startup validates these bounds before binding. Zero or
    /// overflowing bounds are configuration errors, not a way to disable
    /// limiting. Each hub started from a clone gets independent admission
    /// and deny counters. See [`super::ScHubAdmissionLimits`] for defaults
    /// (256 established clients + 256 handshakes, preserving the previous
    /// 512-connection total) and the split between the two caps.
    pub fn with_admission_limits(mut self, limits: super::ScHubAdmissionLimits) -> Self {
        self.admission_limits = limits;
        self
    }

    /// The admission bounds that will be validated at startup.
    pub fn admission_limits(&self) -> super::ScHubAdmissionLimits {
        self.admission_limits
    }

    /// Install an admin admission policy without changing TLS policy.
    ///
    /// The policy sees the bounded [`super::ScHubAdmissionInput`] (claimed
    /// VMAC/UUID/limits inside the TLS channel plus the verified-client
    /// boolean and RB-07 peer context, plus the current redacted registration
    /// kind) and returns
    /// [`super::ScHubAdmissionDecision::Allow`] or
    /// [`super::ScHubAdmissionDecision::Deny`]. It runs synchronously under
    /// the registry lock before the registration commit, so it must not
    /// block, perform I/O, or await; a panicking policy fails closed to
    /// Deny. A deny answers with the existing `RESOURCES`/`OTHER` NAK
    /// family, closes without map mutation, leaves any incumbent untouched,
    /// and bumps the hub's saturating deny counter. Absent policy means
    /// allow-all; configured limits still apply either way. Clones share
    /// the policy but never the deny counters. Device UUID shape and
    /// equality are registry keys, not certificate authentication: no
    /// certificate subject or fingerprint is exposed to the callback. Optional
    /// certificate bindings independently constrain these claims.
    ///
    /// Refusing replacement is an explicit local security policy before
    /// protocol acceptance; the default retains Annex AB known-UUID replacement.
    /// No incumbent identity fields are exposed by the classification.
    ///
    /// ```
    /// use bacnet_transport::sc_hub::{ScHubAdmissionDecision as Decision,
    ///     ScHubRegistrationKind as Kind, ScHubTlsConfig};
    /// fn preserve_incumbents(tls: ScHubTlsConfig) -> ScHubTlsConfig {
    ///     tls.with_admission_policy(|input| match input.registration {
    ///         Kind::SameUuidSameVmac | Kind::SameUuidMovedVmac => Decision::Deny,
    ///         _ => Decision::Allow,
    ///     })
    /// }
    /// ```
    pub fn with_admission_policy(
        mut self,
        policy: impl Fn(&super::ScHubAdmissionInput) -> super::ScHubAdmissionDecision
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.admission_policy = Some(Arc::new(policy));
        self
    }

    pub(super) fn admission_policy(&self) -> Option<super::ScHubAdmissionPolicy> {
        self.admission_policy.clone()
    }

    /// Tune graceful-shutdown bounds without changing TLS policy.
    ///
    /// Every startup validates these bounds before binding (per-peer
    /// Disconnect-Ack, per-peer AB.7.5.5 close, and overall drain; overall
    /// must cover ack + close). Each hub started from a clone uses the same
    /// bound values. See [`super::ScHubGracefulTimeouts`] for defaults
    /// (5s ack + 5s close within 15s overall) and
    /// [`super::ScHub::shutdown_gracefully`] for the exchange order.
    pub fn with_graceful_timeouts(mut self, timeouts: super::ScHubGracefulTimeouts) -> Self {
        self.graceful_timeouts = timeouts;
        self
    }

    /// The graceful bounds that will be validated at startup.
    pub fn graceful_timeouts(&self) -> super::ScHubGracefulTimeouts {
        self.graceful_timeouts
    }

    /// Configure optional Hub-originated probes, independently of node keepalive.
    ///
    /// ```
    /// use std::time::Duration;
    /// use bacnet_transport::sc_hub::{ScHubProbePolicy, ScHubTlsConfig};
    /// fn configure(tls: ScHubTlsConfig) -> Result<ScHubTlsConfig, bacnet_types::error::Error> {
    ///     let probe = ScHubProbePolicy::new(Duration::from_secs(2),
    ///         Duration::from_secs(10), Duration::from_secs(3), Duration::from_secs(1))?;
    ///     tls.with_probe_policy(probe).with_relay_send_budget(Duration::from_millis(750))
    /// }
    /// ```
    pub fn with_probe_policy(mut self, policy: super::ScHubProbePolicy) -> Self {
        self.probe_policy = policy;
        self
    }

    /// The configured scan-driven Hub probe policy.
    pub fn probe_policy(&self) -> super::ScHubProbePolicy {
        self.probe_policy
    }

    pub(super) fn into_acceptor(self) -> ServerAcceptor {
        ServerAcceptor::new(self.inner, self.hybrid_only, self.local)
    }
}

impl fmt::Debug for ScHubTlsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScHubTlsConfig").finish_non_exhaustive()
    }
}

impl ScHubTlsConfig {
    /// Validate the transit relay budget before TLS file I/O or bind.
    /// Positive whole milliseconds must be at most `i64::MAX` (elapsed-tick
    /// headroom) and fit the platform monotonic clock.
    pub fn validate_relay_send_budget(
        budget: std::time::Duration,
    ) -> Result<(), bacnet_types::error::Error> {
        super::timing::validate_milliseconds("relay send budget", budget)
    }

    /// Set one acquisition-plus-send budget for every transit relay attempt.
    /// Defaults to five seconds. Timeout does not retire, retry or fabricate a
    /// Result; it cannot retract already buffered WebSocket bytes. Applies to
    /// NPDU/opaque unicast, each concurrent broadcast recipient, and forwarded
    /// BVLC-Result. Probe, control, cleanup and graceful-shutdown policies remain
    /// separate. Existing outcome counters remain limited to eligible unicast.
    pub fn with_relay_send_budget(
        mut self,
        budget: std::time::Duration,
    ) -> Result<Self, bacnet_types::error::Error> {
        Self::validate_relay_send_budget(budget)?;
        self.relay_send_budget = budget;
        Ok(self)
    }

    /// Configured transit relay acquisition-plus-send budget.
    pub fn relay_send_budget(&self) -> std::time::Duration {
        self.relay_send_budget
    }
}

#[cfg(test)]
#[path = "tls_config_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tls_authentication_tests.rs"]
mod authentication_tests;
