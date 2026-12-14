//! The checked TLS material both SC configurations are built from (#2600):
//! the PEM decoding, the file reads, and the DER checks every constructor
//! makes before rustls assembles a configuration.
//!
//! Inputs are checked in a fixed order: the CA bundle, then the chain, then
//! the key. From PEM, each CA certificate is checked as it is decoded, so the
//! first fault in the bundle is the one reported; the identity files are read
//! only after the whole bundle passed. The chain and key are both decoded
//! (an empty chain, no key or two keys are decoding faults) before either is
//! checked as DER.
//!
//! The key and leaf are checked by rustls's own [`CertifiedKey::from_der`],
//! and the configurations are built by rustls's own builders around the
//! key it returns; this module only maps rustls's verdict to
//! [`ScTlsConfigError`].
//!
//! Private-key bytes (#2621): the key file's text and every decoded key are
//! held in [`Zeroizing`] wrappers, so they are cleared on every exit,
//! error paths included. rustls's key loader clears the copy of the DER it
//! is handed. [`Material`] keeps the key rustls parsed, not its DER (#2871).
//! What this module cannot clear is listed on the constructors' rustdoc.
//!
//! On a rustls or aws-lc upgrade (last checked: rustls 0.23.47, aws-lc-sys
//! 0.47.0), recheck that `CertifiedKey::from_der` still refuses only with
//! the errors `identity_refused` (and the inspection's `classify_match`)
//! sort; that the providers' `load_private_key` still wraps the DER it is
//! handed in `Zeroizing`; that aws-lc's `OPENSSL_free` still clears memory
//! before freeing it; that the builders' `with_single_cert` and
//! `with_client_auth_cert` are still `CertifiedKey::from_der` plus
//! `SingleCertAndKey`, which the configurations here use directly; and that
//! the tests `key_verdicts_are_the_ones_rustls_reaches` and
//! `every_key_type_the_pinned_provider_loads_names_its_public_key` pass.

use std::{fs::File, io::Read, path::Path, sync::Arc};

use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::pem::{PemObject, SectionKind};
use rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
    SubjectPublicKeyInfoDer,
};
use rustls::sign::{CertifiedKey, SingleCertAndKey};
use rustls::{InconsistentKeys, RootCertStore};
use zeroize::Zeroizing;

use super::chain_limit::ChainLimited;
use super::config_error::{ScCertificateForm, ScKeyForm, ScPemFault, ScTlsConfigError, ScTlsInput};
use super::hub_identity::{HubIdentity, HubSettings};
use super::session::Local;
use crate::sc::{ScKeyExchangePolicy, ScPeerChainLimit};

/// A node's two client configurations (#2855): the hub dial's, and the
/// direct dial's. With default hub settings they are one `Arc`.
#[derive(Clone)]
pub(crate) struct ClientConfigs {
    pub(crate) hub: Arc<rustls::ClientConfig>,
    pub(crate) direct: Arc<rustls::ClientConfig>,
    /// The verifier stack the hub's configuration installs below its
    /// observation (#2852): what a port's hub-chain check asks, so the
    /// check and a hub dial cannot differ.
    pub(crate) hub_verifier: Arc<dyn ServerCertVerifier>,
}

/// The largest file the `from_pem_files` constructors read, in bytes:
/// 1 MiB, several times a public CA bundle of every root. Reading stops at
/// the limit, so a stream that never ends stops there and is refused. The
/// read can still block: opening a FIFO that no writer has opened waits for
/// one, and a writer that stops writing stalls the read.
pub const MAX_PEM_FILE_BYTES: usize = 1024 * 1024;

/// Material every check passed: explicit trust, and this end's leaf-first
/// chain with the leaf's own key as rustls parsed them. No DER or PEM copy
/// of the key is kept: a configuration is rebuilt (for another key-exchange
/// policy, #2871) from the parsed key.
#[derive(Clone)]
pub(crate) struct Material {
    /// The CA bundle as trust anchors; nonempty.
    pub(crate) roots: Arc<RootCertStore>,
    /// Each CA certificate's public key, in bundle order, as the TLS
    /// library reads it (`None` where it reads none): what the
    /// authentication policy's start-up check looks at (#2872).
    pub(crate) anchor_keys: Arc<[Option<SubjectPublicKeyInfoDer<'static>>]>,
    /// Each CA certificate as it was given, in bundle order: what a
    /// BACnet/SC port names as its issuers (#2852).
    pub(crate) anchors: Arc<[CertificateDer<'static>]>,
    /// This end's chain, leaf first and nonempty, with the key the TLS
    /// library loaded for it. aws-lc clears the key when the last
    /// configuration holding it drops.
    pub(crate) certified: Arc<CertifiedKey>,
}

impl Material {
    /// Owned DER, as `from_der` takes it.
    pub(crate) fn from_der(
        ca_certs: Vec<CertificateDer<'static>>,
        cert_chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    ) -> Result<Self, ScTlsConfigError> {
        let key = Zeroizing::new(key);
        let mut trusted = Trust::empty();
        for (index, cert) in ca_certs.into_iter().enumerate() {
            trusted.add(index, cert)?;
        }
        Self::identity(nonempty(trusted)?, cert_chain, key)
    }

    /// PEM text, as `from_pem` takes it.
    pub(crate) fn from_pem(
        ca_bundle: &[u8],
        cert_chain: &[u8],
        private_key: &[u8],
    ) -> Result<Self, ScTlsConfigError> {
        let trusted = trust_pem(ca_bundle)?;
        let chain = certificates(cert_chain)?;
        Self::identity(trusted, chain, single_key(private_key)?)
    }

    /// PEM files, as `from_pem_files` takes them: each read whole, once.
    pub(crate) fn from_pem_files(
        ca_bundle: &Path,
        cert_chain: &Path,
        private_key: &Path,
    ) -> Result<Self, ScTlsConfigError> {
        let trusted = trust_pem(&read(ca_bundle, ScTlsInput::CaBundle)?)?;
        let chain = certificates(&read(cert_chain, ScTlsInput::CertificateChain)?)?;
        // The key file's text is cleared when this statement ends.
        let key = single_key(&read(private_key, ScTlsInput::PrivateKey)?)?;
        Self::identity(trusted, chain, key)
    }

    /// Check the chain's DER and that the key loads and is the leaf's.
    fn identity(
        trusted: Trust,
        chain: Vec<CertificateDer<'static>>,
        key: Zeroizing<PrivateKeyDer<'static>>,
    ) -> Result<Self, ScTlsConfigError> {
        if chain.is_empty() {
            return Err(ScTlsConfigError::NoCertificate {
                input: ScTlsInput::CertificateChain,
            });
        }
        for (index, cert) in chain.iter().enumerate() {
            rustls::server::ParsedCertificate::try_from(cert).map_err(|source| {
                ScTlsConfigError::UnusableCertificate {
                    input: ScTlsInput::CertificateChain,
                    index,
                    source,
                }
            })?;
        }
        // The same check, by the same function, that rustls's own builders
        // (`with_client_auth_cert`, `with_single_cert`) make; run here so
        // that its refusal comes out typed. Only the key loader of the
        // provider is used. The key's DER is cleared when this returns.
        let certified =
            CertifiedKey::from_der(chain, key.clone_key(), &super::key_exchange::base())
                .map_err(identity_refused)?;
        Ok(Self {
            roots: Arc::new(trusted.roots),
            anchor_keys: trusted.keys.into(),
            anchors: trusted.anchors.into(),
            certified: Arc::new(certified),
        })
    }
}

impl Material {
    /// This identity's key under other certificates (#2852): `issuers` as
    /// the only trust, and `leaf`, alone, as the chain. The key is the one
    /// already parsed and held; it is not read again, copied or exported.
    ///
    /// Every check is the TLS library's: each issuer is taken as a trust
    /// anchor by its own store, the leaf is parsed by its own parser, and
    /// the leaf's public key is compared with the held key's by
    /// [`CertifiedKey::keys_match`] (rustls 0.23.47, `crypto/signer.rs`).
    /// Unlike [`CertifiedKey::from_der`], a key that cannot name its
    /// public half counts as a mismatch: a certificate nobody could tie to
    /// the device's key is not installed.
    pub(crate) fn recertified(
        &self,
        issuers: Vec<CertificateDer<'static>>,
        leaf: CertificateDer<'static>,
    ) -> Result<Self, ScTlsConfigError> {
        let mut trusted = Trust::empty();
        for (index, cert) in issuers.into_iter().enumerate() {
            trusted.add(index, cert)?;
        }
        let trusted = nonempty(trusted)?;
        let unusable = |source| ScTlsConfigError::UnusableCertificate {
            input: ScTlsInput::CertificateChain,
            index: 0,
            source,
        };
        rustls::server::ParsedCertificate::try_from(&leaf).map_err(unusable)?;
        let certified = CertifiedKey::new(vec![leaf], Arc::clone(&self.certified.key));
        certified.keys_match().map_err(|source| match source {
            rustls::Error::InconsistentKeys(_) => ScTlsConfigError::KeyMismatch,
            source => unusable(source),
        })?;
        Ok(Self {
            roots: Arc::new(trusted.roots),
            anchor_keys: trusted.keys.into(),
            anchors: trusted.anchors.into(),
            certified: Arc::new(certified),
        })
    }

    /// The identity as rustls's own single-certificate resolver, which is
    /// what its `with_single_cert` and `with_client_auth_cert` wrap the key
    /// in; built here from the key already parsed, so no DER is needed.
    fn identity_resolver(&self) -> Arc<SingleCertAndKey> {
        Arc::new(SingleCertAndKey::from(Arc::clone(&self.certified)))
    }

    /// The two TLS 1.3 client configurations for `local`: the hub dial's
    /// and the direct dial's (#2855). With the default `hub` settings both
    /// are one configuration. Otherwise the hub's has the hub identity
    /// wrapper and keeps no session cache, and the direct one is as with
    /// the defaults: the hub settings never reach a direct dial.
    pub(crate) fn client_configs(
        &self,
        local: Local,
        hub: &HubSettings,
    ) -> Result<ClientConfigs, ScTlsConfigError> {
        let (direct, verifier) = self.client_config(local, None)?;
        let direct = Arc::new(direct);
        if !hub.relaxed_or_pinned() {
            return Ok(ClientConfigs {
                hub: Arc::clone(&direct),
                direct,
                hub_verifier: verifier,
            });
        }
        let (mut relaxed, hub_verifier) = self.client_config(local, Some(hub))?;
        // Every hub connection runs the chain and pin checks, and its
        // report says what this connection's certificate showed.
        relaxed.resumption = rustls::client::Resumption::disabled();
        Ok(ClientConfigs {
            hub: Arc::new(relaxed),
            direct,
            hub_verifier,
        })
    }

    /// The TLS library's own server certificate verifier over this trust,
    /// with the signature algorithms of `provider`: the one every client
    /// configuration installs under its wrappers, and the one the chain
    /// acceptance check asks (#2872), so the two cannot differ.
    pub(crate) fn library_server_verifier(
        &self,
        provider: &Arc<rustls::crypto::CryptoProvider>,
    ) -> Result<Arc<rustls::client::WebPkiServerVerifier>, ScTlsConfigError> {
        // Same WebPKI policy as with_root_certificates, including its no-CRL
        // defaults.
        rustls::client::WebPkiServerVerifier::builder_with_provider(
            Arc::clone(&self.roots),
            Arc::clone(provider),
        )
        .allow_unknown_revocation_status()
        .build()
        .map_err(verifier_refused)
    }

    /// The TLS library's own client certificate verifier over this trust,
    /// with the signature algorithms of `provider`: the one every server
    /// configuration installs under the chain count, and the one the chain
    /// acceptance check asks (#2872).
    pub(crate) fn library_client_verifier(
        &self,
        provider: &Arc<rustls::crypto::CryptoProvider>,
    ) -> Result<Arc<dyn rustls::server::danger::ClientCertVerifier>, ScTlsConfigError> {
        rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::clone(&self.roots),
            Arc::clone(provider),
        )
        .build()
        .map_err(verifier_refused)
    }

    /// The verifier stack a client configuration installs, below the
    /// observation: the chain count, then the hub identity wrapper when
    /// `hub` is given, then the TLS library's own verifier.
    pub(crate) fn server_verifier(
        &self,
        provider: &Arc<rustls::crypto::CryptoProvider>,
        chain_limit: ScPeerChainLimit,
        hub: Option<&HubSettings>,
    ) -> Result<Arc<dyn ServerCertVerifier>, ScTlsConfigError> {
        let verifier: Arc<dyn ServerCertVerifier> = self.library_server_verifier(provider)?;
        let checked: Arc<dyn ServerCertVerifier> = match hub {
            Some(settings) => Arc::new(HubIdentity::new(settings.clone(), verifier)),
            None => verifier,
        };
        Ok(Arc::new(ChainLimited::new(chain_limit, checked)))
    }

    /// One TLS 1.3 client configuration for `local`: only the supplied CA
    /// certificates are trusted, with normal WebPKI server certificate and
    /// name verification and no revocation lists, and a server that
    /// presents more certificates than the peer chain limit is refused
    /// (#2891). With `hub`, the hub identity wrapper applies those settings.
    /// The verifier stack it installs below the observation comes back
    /// beside it.
    fn client_config(
        &self,
        local: Local,
        hub: Option<&HubSettings>,
    ) -> Result<(rustls::ClientConfig, Arc<dyn ServerCertVerifier>), ScTlsConfigError> {
        let chain_limit = local.peer_chain_limit;
        let provider = Arc::new(super::key_exchange::provider(
            local.key_exchange.policy,
            local.authentication,
        ));
        // The stable wrappers observe the presented chain, then count it,
        // without deciding trust.
        let counted = self.server_verifier(&provider, chain_limit, hub)?;
        let observed =
            super::attempt_capture::ObservingVerifier::new(Arc::clone(&counted), chain_limit);
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(refused)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(observed))
            .with_client_cert_resolver(self.identity_resolver());
        Ok((config, counted))
    }

    /// The TLS 1.3 server configuration for `local` with the key-exchange
    /// groups of `groups` (the policy of `local`, or the hybrids alone for
    /// the configuration a `PreferHybrid` server hands a client that names
    /// one): the same explicit CA trust as the mandatory client verifier,
    /// and the same identity; a client that presents more certificates than
    /// the peer chain limit is refused before that verifier runs (#2891).
    /// Everything but the groups comes from `local`.
    pub(crate) fn server_config(
        &self,
        groups: ScKeyExchangePolicy,
        local: Local,
    ) -> Result<rustls::ServerConfig, ScTlsConfigError> {
        let chain_limit = local.peer_chain_limit;
        let provider = Arc::new(super::key_exchange::provider(groups, local.authentication));
        let verifier = self.library_client_verifier(&provider)?;
        Ok(rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(refused)?
            .with_client_cert_verifier(Arc::new(ChainLimited::new(chain_limit, verifier)))
            .with_cert_resolver(self.identity_resolver()))
    }
}

/// [`CertifiedKey::from_der`]'s refusal of the leaf and key as ours: a
/// key that is not the leaf's is [`ScTlsConfigError::KeyMismatch`]; a
/// verdict on the certificate, or on the pair other than a mismatch, is
/// rustls's own ([`ScTlsConfigError::Tls`]; the chain was checked first, so
/// none is expected); anything else is the key provider's refusal to load
/// the key ([`ScTlsConfigError::UnusableKey`]).
fn identity_refused(source: rustls::Error) -> ScTlsConfigError {
    use rustls::Error as E;
    match source {
        E::InconsistentKeys(InconsistentKeys::KeyMismatch) => ScTlsConfigError::KeyMismatch,
        E::InconsistentKeys(_) | E::InvalidCertificate(_) | E::NoCertificatesPresented => {
            ScTlsConfigError::Tls { source }
        }
        source => ScTlsConfigError::UnusableKey { source },
    }
}

/// rustls's refusal of an assembled configuration.
fn refused(source: rustls::Error) -> ScTlsConfigError {
    ScTlsConfigError::Tls { source }
}

/// A verifier builder's refusal. With a nonempty bundle and no revocation
/// lists neither of its causes can arise; mapped rather than unwrapped.
fn verifier_refused(error: rustls::client::VerifierBuilderError) -> ScTlsConfigError {
    use rustls::client::VerifierBuilderError as E;
    match error {
        E::NoRootAnchors => ScTlsConfigError::NoCertificate {
            input: ScTlsInput::CaBundle,
        },
        E::InvalidCrl(crl) => refused(crl.into()),
        other => refused(rustls::Error::General(other.to_string())),
    }
}

/// Read `source` up to `limit` bytes and one byte more, into a buffer that
/// is cleared when it drops, and never into one that is freed holding the
/// text. The buffer starts at `hint + 1` bytes (the file's length, 0 when
/// unknown, as for a FIFO or a growing file); when it fills it is replaced
/// by a larger [`Zeroizing`] one the text is copied into, and the old one
/// clears itself. A result longer than `limit` means the input was too long.
pub(crate) fn read_limited(
    mut source: impl Read,
    hint: usize,
    limit: usize,
) -> std::io::Result<Zeroizing<Vec<u8>>> {
    let max = limit.saturating_add(1);
    let mut cap = hint.saturating_add(1).clamp(1, max);
    let mut buf = Zeroizing::new(vec![0u8; cap]);
    let mut len = 0;
    loop {
        if len == cap {
            if cap == max {
                break;
            }
            cap = cap.saturating_mul(2).clamp(1, max);
            let mut grown = Zeroizing::new(vec![0u8; cap]);
            grown[..len].copy_from_slice(&buf[..len]);
            buf = grown;
        }
        match source.read(&mut buf[len..cap]) {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    buf.truncate(len);
    Ok(buf)
}

/// The file at `path`, read up to [`MAX_PEM_FILE_BYTES`] and one byte more
/// (see [`read_limited`]); the text is cleared when the result drops.
fn read(path: &Path, input: ScTlsInput) -> Result<Zeroizing<Vec<u8>>, ScTlsConfigError> {
    let failed = |source| ScTlsConfigError::Read {
        input,
        path: path.to_path_buf(),
        source,
    };
    let file = File::open(path).map_err(failed)?;
    let hint = file
        .metadata()
        .map_or(0, |meta| meta.len().min(MAX_PEM_FILE_BYTES as u64) as usize);
    let bytes = read_limited(file, hint, MAX_PEM_FILE_BYTES).map_err(failed)?;
    if bytes.len() > MAX_PEM_FILE_BYTES {
        return Err(ScTlsConfigError::TooLarge {
            input,
            path: path.to_path_buf(),
            limit: MAX_PEM_FILE_BYTES,
        });
    }
    Ok(bytes)
}

fn malformed(input: ScTlsInput, error: &rustls::pki_types::pem::Error) -> ScTlsConfigError {
    ScTlsConfigError::MalformedPem {
        input,
        fault: ScPemFault::of(error),
    }
}

/// The CA bundle as it is taken in: the trust anchors, and each CA
/// certificate's public key in the same order.
struct Trust {
    roots: RootCertStore,
    keys: Vec<Option<SubjectPublicKeyInfoDer<'static>>>,
    anchors: Vec<CertificateDer<'static>>,
}

impl Trust {
    fn empty() -> Self {
        Self {
            roots: RootCertStore::empty(),
            keys: Vec::new(),
            anchors: Vec::new(),
        }
    }

    /// Add CA certificate `index` as a trust anchor.
    fn add(&mut self, index: usize, cert: CertificateDer<'static>) -> Result<(), ScTlsConfigError> {
        let key = super::authentication::public_key(&cert);
        self.roots
            .add(cert.clone())
            .map_err(|source| ScTlsConfigError::UnusableCertificate {
                input: ScTlsInput::CaBundle,
                index,
                source,
            })?;
        self.keys.push(key);
        self.anchors.push(cert);
        Ok(())
    }
}

fn nonempty(trusted: Trust) -> Result<Trust, ScTlsConfigError> {
    if trusted.roots.is_empty() {
        return Err(ScTlsConfigError::NoCertificate {
            input: ScTlsInput::CaBundle,
        });
    }
    Ok(trusted)
}

/// Why `input`'s PEM held no certificate: only certificates in a container
/// this stack doesn't read, or none at all.
fn no_certificate(pem: &[u8], input: ScTlsInput) -> ScTlsConfigError {
    let form = labels(pem).find_map(|label| match label {
        b"TRUSTED CERTIFICATE" => Some(ScCertificateForm::Trusted),
        b"PKCS7" | b"CMS" => Some(ScCertificateForm::Pkcs7),
        _ => None,
    });
    match form {
        Some(form) => ScTlsConfigError::UnsupportedCertificate { input, form },
        None => ScTlsConfigError::NoCertificate { input },
    }
}

/// The bundle's certificates as trust anchors, each checked as it is
/// decoded: a later block is not decoded before an earlier one passed.
fn trust_pem(pem: &[u8]) -> Result<Trust, ScTlsConfigError> {
    let mut trusted = Trust::empty();
    for (index, cert) in CertificateDer::pem_slice_iter(pem).enumerate() {
        let cert = cert.map_err(|error| malformed(ScTlsInput::CaBundle, &error))?;
        trusted.add(index, cert)?;
    }
    if trusted.roots.is_empty() {
        return Err(no_certificate(pem, ScTlsInput::CaBundle));
    }
    Ok(trusted)
}

/// The chain's certificates, in order and at least one; sections of other
/// kinds are skipped.
fn certificates(pem: &[u8]) -> Result<Vec<CertificateDer<'static>>, ScTlsConfigError> {
    let chain: Vec<_> = CertificateDer::pem_slice_iter(pem)
        .collect::<Result<_, _>>()
        .map_err(|error| malformed(ScTlsInput::CertificateChain, &error))?;
    if chain.is_empty() {
        return Err(no_certificate(pem, ScTlsInput::CertificateChain));
    }
    Ok(chain)
}

/// The one private key in `pem`, the rule both the TLS configurations and
/// the offline inspection apply. Every section is decoded, so a second key
/// or a malformed section anywhere is refused; certificates and parameters
/// beside the key are skipped.
///
/// Every decoded key (the first, extra ones, and those an error discards)
/// is cleared when it drops.
pub(crate) fn single_key(
    pem: &[u8],
) -> Result<Zeroizing<PrivateKeyDer<'static>>, ScTlsConfigError> {
    let mut first: Option<Zeroizing<PrivateKeyDer<'static>>> = None;
    let mut readable = 0usize;
    for section in <(SectionKind, Vec<u8>)>::pem_slice_iter(pem) {
        let (kind, der) = section.map_err(|error| {
            // OpenSSL's older encrypted keys keep the SEC1 or PKCS#1 label
            // and put RFC 1421 headers before the body, which then isn't
            // base64. Beside another key it is still a second key.
            let fault = ScPemFault::of(&error);
            if fault == ScPemFault::Base64 && legacy_encrypted(pem) {
                let count = labels(pem)
                    .filter(|label| label.ends_with(b"PRIVATE KEY"))
                    .count();
                return match count {
                    0 | 1 => ScTlsConfigError::UnsupportedKey {
                        form: ScKeyForm::Encrypted,
                    },
                    count => ScTlsConfigError::MultiplePrivateKeys { count },
                };
            }
            ScTlsConfigError::MalformedPem {
                input: ScTlsInput::PrivateKey,
                fault,
            }
        })?;
        // Cleared at the end of this turn unless moved into a key below.
        let mut der = Zeroizing::new(der);
        let key = match kind {
            SectionKind::PrivateKey => {
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(std::mem::take(&mut *der)))
            }
            SectionKind::EcPrivateKey => {
                PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(std::mem::take(&mut *der)))
            }
            SectionKind::RsaPrivateKey => {
                PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(std::mem::take(&mut *der)))
            }
            _ => continue,
        };
        readable += 1;
        first.get_or_insert(Zeroizing::new(key));
    }
    let mut unreadable = unreadable_keys(pem);
    let unreadable_first = unreadable.next();
    let count = readable + usize::from(unreadable_first.is_some()) + unreadable.count();
    match (count, first, unreadable_first) {
        (0, ..) => Err(ScTlsConfigError::NoPrivateKey),
        (1, Some(key), _) => Ok(key),
        (1, None, Some(form)) => Err(ScTlsConfigError::UnsupportedKey { form }),
        (count, ..) => Err(ScTlsConfigError::MultiplePrivateKeys { count }),
    }
}

/// The private key sections the PEM parser skips, by the label of their
/// `BEGIN` line.
fn unreadable_keys(pem: &[u8]) -> impl Iterator<Item = ScKeyForm> + '_ {
    labels(pem).filter_map(|label| match label {
        b"PRIVATE KEY" | b"EC PRIVATE KEY" | b"RSA PRIVATE KEY" => None,
        b"ENCRYPTED PRIVATE KEY" => Some(ScKeyForm::Encrypted),
        b"OPENSSH PRIVATE KEY" => Some(ScKeyForm::OpenSsh),
        _ if label.ends_with(b"PRIVATE KEY") => Some(ScKeyForm::Other),
        _ => None,
    })
}

/// Whether a SEC1 or PKCS#1 key section starts with a `Proc-Type` header
/// that marks it encrypted (RFC 1421): the header must be the first
/// non-empty line after that section's `BEGIN` line, so the same text in
/// leading prose or in another kind of section doesn't count.
fn legacy_encrypted(pem: &[u8]) -> bool {
    let mut lines = lines(pem).filter(|line| !line.is_empty()).peekable();
    while let Some(line) = lines.next() {
        let key_begin = label(line)
            .is_some_and(|label| matches!(label, b"EC PRIVATE KEY" | b"RSA PRIVATE KEY"));
        if key_begin
            && lines.peek().is_some_and(|next| {
                next.strip_prefix(b"Proc-Type:")
                    .is_some_and(|value| value.windows(9).any(|w| w == b"ENCRYPTED"))
            })
        {
            return true;
        }
    }
    false
}

/// The labels of the `BEGIN` lines, as the PEM parser reads them. These
/// scans read `BEGIN` and header lines only, never a section's body, and
/// keep nothing of what they read.
fn labels(pem: &[u8]) -> impl Iterator<Item = &[u8]> {
    lines(pem).filter_map(label)
}

/// The label of a `BEGIN` line, if `line` is one.
fn label(line: &[u8]) -> Option<&[u8]> {
    line.strip_prefix(b"-----BEGIN ")?
        .trim_ascii_end()
        .strip_suffix(b"-----")
}

fn lines(pem: &[u8]) -> impl Iterator<Item = &[u8]> {
    pem.split(|byte| matches!(byte, b'\n' | b'\r'))
}
