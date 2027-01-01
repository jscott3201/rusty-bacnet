//! The workspace's one test PKI (#2917): certificate authorities, the
//! intermediates they issue, and leaf certificates, built with rcgen.
//!
//! Tests build every certificate here, so a new certificate profile (a key
//! algorithm, a usage, a validity case) is taught in one place. Each
//! certificate follows a [`Spec`]: its key algorithm, subject alternative
//! names, common name, extended key usage and validity window. Certificates
//! and keys come out as PEM, as DER bytes, and as the types rustls takes,
//! [`CertificateDer`] and [`PrivateKeyDer`].
//!
//! A certificate without a [`Spec::common_name`] gets a subject of its own,
//! numbered from a counter in the process ("bacnet-test-pki CA 17",
//! "bacnet-test-pki leaf 18"). Two CAs therefore never share a name by
//! accident: a leaf of one offered to a peer trusting the other is refused
//! for an unknown issuer. [`Ca::impostor`] is the one way to get a CA with
//! another's name and a key of its own, whose leaves a peer refuses for
//! their signature. Names given with [`Spec::common_name`] are the caller's
//! to keep apart.
//!
//! A spec option that has no meaning for the certificate it builds, such as
//! [`Spec::marked_ca`] for a CA or [`Spec::excluding_dns`] for a leaf,
//! panics rather than being dropped.
//!
//! ```
//! use bacnet_test_pki::{Ca, KeyAlg, Spec, Usage};
//!
//! let root = Ca::root(Spec::new().key(KeyAlg::P384).common_name("site root"));
//! let issuing = root.intermediate(Spec::new().common_name("site issuing"));
//! let hub = issuing.leaf(Spec::names(["localhost", "127.0.0.1"]).usage(Usage::ServerAuth));
//! // What the hub presents: its own certificate, then the intermediate.
//! assert_eq!(hub.chain(), [hub.der(), issuing.der()]);
//! assert_eq!(hub.chain_pem(), format!("{}{}", hub.pem(), issuing.pem()));
//! assert!(hub.key().pem().starts_with("-----BEGIN PRIVATE KEY-----"));
//! let expired = root.leaf(Spec::names(["node"]).expired());
//! assert_eq!(expired.chain(), [expired.der()]);
//! ```
#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, GeneralSubtree, IsCa, Issuer, KeyPair, NameConstraints, RsaKeySize,
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

#[cfg(test)]
mod tests;

/// The number in the next default subject name.
static NEXT_NAME: AtomicU64 = AtomicU64::new(1);

/// Which kind of certificate a spec builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// A root or intermediate CA.
    Ca,
    /// A leaf, self-signed or issued.
    Leaf,
}

/// A calendar date as (year, month, day); a validity bound is midnight UTC
/// at its start.
pub type Ymd = (i32, u8, u8);

/// The algorithm of a key, which also sets how its holder signs the
/// certificates it issues.
///
/// Every match on it is exhaustive on purpose: a new algorithm is one
/// variant and one arm in the key generator here, and the tests that map
/// an algorithm to what they expect of it stop compiling until they say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyAlg {
    /// ECDSA on P-256, signing with SHA-256: the key of BACnet/SC's
    /// required profile, and the default.
    #[default]
    P256,
    /// ECDSA on P-384, signing with SHA-384.
    P384,
    /// ECDSA on P-521, signing with SHA-512.
    P521,
    /// RSA with a 2048-bit modulus, signing with PKCS #1 v1.5 and SHA-256.
    Rsa2048,
    /// RSA with a 3072-bit modulus, signing with PKCS #1 v1.5 and SHA-256.
    Rsa3072,
    /// Ed25519.
    Ed25519,
    /// ML-DSA-44 (FIPS 204), the smallest parameter set.
    MlDsa44,
    /// ML-DSA-65 (FIPS 204).
    MlDsa65,
    /// ML-DSA-87 (FIPS 204), the largest parameter set.
    MlDsa87,
}

impl KeyAlg {
    fn generate(self) -> KeyPair {
        match self {
            Self::P256 => KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256),
            Self::P384 => KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384),
            Self::P521 => KeyPair::generate_for(&rcgen::PKCS_ECDSA_P521_SHA512),
            Self::Rsa2048 => KeyPair::generate_rsa_for(&rcgen::PKCS_RSA_SHA256, RsaKeySize::_2048),
            Self::Rsa3072 => KeyPair::generate_rsa_for(&rcgen::PKCS_RSA_SHA256, RsaKeySize::_3072),
            Self::Ed25519 => KeyPair::generate_for(&rcgen::PKCS_ED25519),
            Self::MlDsa44 => KeyPair::generate_for(&rcgen::PKCS_ML_DSA_44),
            Self::MlDsa65 => KeyPair::generate_for(&rcgen::PKCS_ML_DSA_65),
            Self::MlDsa87 => KeyPair::generate_for(&rcgen::PKCS_ML_DSA_87),
        }
        .expect("the certificate library generates keys of every listed algorithm")
    }
}

/// An extended key usage a certificate names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Usage {
    /// TLS server authentication.
    ServerAuth,
    /// TLS client authentication.
    ClientAuth,
}

impl Usage {
    fn purpose(self) -> ExtendedKeyUsagePurpose {
        match self {
            Self::ServerAuth => ExtendedKeyUsagePurpose::ServerAuth,
            Self::ClientAuth => ExtendedKeyUsagePurpose::ClientAuth,
        }
    }
}

/// A validity window.
#[derive(Clone, Copy, Debug)]
enum Validity {
    Between(Ymd, Ymd),
    For(Ymd, Duration),
}

/// What one certificate holds besides its issuer, built up from
/// [`Spec::new`] or [`Spec::names`].
///
/// The default is a P-256 key, no subject alternative names, a numbered
/// subject name of its own (see the crate documentation), no extended key
/// usage extension (any purpose), and rcgen's validity window, 1975 to 4096.
#[derive(Clone, Debug, Default)]
pub struct Spec {
    key: KeyAlg,
    names: Vec<String>,
    common_name: Option<String>,
    usages: Vec<Usage>,
    validity: Option<Validity>,
    marked_ca: bool,
    excluded_dns: Vec<String>,
}

impl Spec {
    /// The default spec.
    pub fn new() -> Self {
        Self::default()
    }

    /// The default spec with subject alternative names `names`: each one an
    /// IP address when it parses as one, else a DNS name.
    pub fn names<I, S>(names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            names: names.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    /// With a key of `alg`.
    pub fn key(mut self, alg: KeyAlg) -> Self {
        self.key = alg;
        self
    }

    /// With `name` as the subject's common name, in place of a numbered one.
    pub fn common_name(mut self, name: impl Into<String>) -> Self {
        self.common_name = Some(name.into());
        self
    }

    /// With `usage` among its extended key usages.
    pub fn usage(mut self, usage: Usage) -> Self {
        self.usages.push(usage);
        self
    }

    /// Valid from the start of `from` to the start of `to`.
    pub fn valid(mut self, from: Ymd, to: Ymd) -> Self {
        self.validity = Some(Validity::Between(from, to));
        self
    }

    /// Valid for `length` from the start of `from`.
    pub fn valid_for(mut self, from: Ymd, length: Duration) -> Self {
        self.validity = Some(Validity::For(from, length));
        self
    }

    /// Valid only during the year 2000, so expired.
    pub fn expired(self) -> Self {
        self.valid((2000, 1, 1), (2001, 1, 1))
    }

    /// Valid only from 4090, so not valid yet.
    pub fn not_yet_valid(self) -> Self {
        self.valid((4090, 1, 1), (4091, 1, 1))
    }

    /// For a leaf: basic constraints marking it a CA, which a verifier
    /// refuses in an end entity. A CA built from this spec panics.
    pub fn marked_ca(mut self) -> Self {
        self.marked_ca = true;
        self
    }

    /// For a CA: a name constraint excluding the DNS subtree `name`. A leaf
    /// built from this spec panics.
    pub fn excluding_dns(mut self, name: impl Into<String>) -> Self {
        self.excluded_dns.push(name.into());
        self
    }

    /// The parameters of a certificate in `role`: a CA's have basic
    /// constraints marking it a CA, and a leaf's only when the spec asks.
    /// Panics on an option that has no meaning in `role`.
    fn params(&self, role: Role) -> CertificateParams {
        match role {
            Role::Ca => assert!(
                !self.marked_ca,
                "Spec::marked_ca is for a leaf: a CA's certificate is marked a CA already"
            ),
            Role::Leaf => assert!(
                self.excluded_dns.is_empty(),
                "Spec::excluding_dns is for a CA: a leaf issues no certificate a name \
                 constraint could bind"
            ),
        }
        let mut params = CertificateParams::new(self.names.clone())
            .expect("subject alternative names the certificate library takes");
        let name = self.common_name.clone().unwrap_or_else(|| {
            let kind = match role {
                Role::Ca => "CA",
                Role::Leaf => "leaf",
            };
            let number = NEXT_NAME.fetch_add(1, Ordering::Relaxed);
            format!("bacnet-test-pki {kind} {number}")
        });
        params.distinguished_name = DistinguishedName::new();
        params.distinguished_name.push(DnType::CommonName, name);
        params.extended_key_usages = self.usages.iter().map(|u| u.purpose()).collect();
        let at = |(year, month, day): Ymd| rcgen::date_time_ymd(year, month, day);
        match self.validity {
            Some(Validity::Between(from, to)) => {
                params.not_before = at(from);
                params.not_after = at(to);
            }
            Some(Validity::For(from, length)) => {
                params.not_before = at(from);
                params.not_after = params.not_before + length;
            }
            None => {}
        }
        if role == Role::Ca || self.marked_ca {
            params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        }
        if !self.excluded_dns.is_empty() {
            params.name_constraints = Some(NameConstraints {
                permitted_subtrees: Vec::new(),
                excluded_subtrees: self
                    .excluded_dns
                    .iter()
                    .map(|name| GeneralSubtree::DnsName(name.clone()))
                    .collect(),
            });
        }
        params
    }
}

/// A private key, and the public key a certificate for it carries.
pub struct Key {
    pair: KeyPair,
    alg: KeyAlg,
}

impl Key {
    /// A new key of `alg`.
    pub fn generate(alg: KeyAlg) -> Self {
        Self {
            pair: alg.generate(),
            alg,
        }
    }

    /// The key's algorithm.
    pub fn alg(&self) -> KeyAlg {
        self.alg
    }

    /// The key as a PKCS #8 PEM block (`PRIVATE KEY`).
    pub fn pem(&self) -> String {
        unix_lines(self.pair.serialize_pem())
    }

    /// The key's PKCS #8 DER.
    pub fn pkcs8(&self) -> &[u8] {
        self.pair.serialized_der()
    }

    /// The key as rustls takes it, in PKCS #8.
    pub fn der(&self) -> PrivateKeyDer<'static> {
        PrivatePkcs8KeyDer::from(self.pair.serialize_der()).into()
    }
}

/// A certificate authority: a root, or an intermediate another CA issued.
/// Its certificate has basic constraints marking it a CA, without a path
/// length limit.
pub struct Ca {
    params: CertificateParams,
    key: Key,
    cert: Certificate,
    /// What a leaf of this CA presents after its own certificate: this CA's
    /// certificate and the intermediates above it, the root left out.
    above: Vec<Certificate>,
}

impl Default for Ca {
    fn default() -> Self {
        Self::new()
    }
}

impl Ca {
    /// A root CA with a P-256 key and a numbered subject name of its own.
    pub fn new() -> Self {
        Self::root(Spec::new())
    }

    /// A self-signed root CA as `spec` describes.
    pub fn root(spec: Spec) -> Self {
        let params = spec.params(Role::Ca);
        let key = Key::generate(spec.key);
        let cert = params.self_signed(&key.pair).expect("a self-signed CA");
        Self {
            params,
            key,
            cert,
            above: Vec::new(),
        }
    }

    /// An intermediate CA this CA issues, as `spec` describes.
    pub fn intermediate(&self, spec: Spec) -> Self {
        let params = spec.params(Role::Ca);
        let key = Key::generate(spec.key);
        let cert = params
            .signed_by(&key.pair, &self.issuer())
            .expect("an intermediate CA");
        let mut above = vec![cert.clone()];
        above.extend(self.above.iter().cloned());
        Self {
            params,
            key,
            cert,
            above,
        }
    }

    /// A CA with this CA's subject and another key of the same algorithm.
    /// Its leaves name this CA as their issuer and present the same
    /// intermediates, but this CA's key does not verify their signatures.
    pub fn impostor(&self) -> Self {
        let key = Key::generate(self.key.alg);
        let cert = self
            .params
            .self_signed(&key.pair)
            .expect("a self-signed CA");
        Self {
            params: self.params.clone(),
            key,
            cert,
            above: self.above.clone(),
        }
    }

    /// A leaf certificate this CA issues, as `spec` describes, with a new
    /// key.
    pub fn leaf(&self, spec: Spec) -> Leaf {
        let key = Key::generate(spec.key);
        let cert = spec
            .params(Role::Leaf)
            .signed_by(&key.pair, &self.issuer())
            .expect("a leaf certificate");
        Leaf {
            cert,
            key,
            above: self.above.clone(),
        }
    }

    /// A certificate this CA issues for `key`, a key that exists already,
    /// as `spec` describes (its key algorithm is not used): what a CA
    /// answers a device's signing request with, when the device keeps its
    /// key and gets a new certificate or a new issuer.
    pub fn certify(&self, key: &Key, spec: Spec) -> Certified {
        let cert = spec
            .params(Role::Leaf)
            .signed_by(&key.pair, &self.issuer())
            .expect("a certificate for an existing key");
        Certified { cert }
    }

    /// This CA's certificate.
    pub fn der(&self) -> CertificateDer<'static> {
        self.cert.der().clone()
    }

    /// This CA's certificate as PEM.
    pub fn pem(&self) -> String {
        unix_lines(self.cert.pem())
    }

    fn issuer(&self) -> Issuer<'_, &KeyPair> {
        Issuer::from_params(&self.params, &self.key.pair)
    }
}

/// `pem` with `\n` line ends on every platform. rcgen ends lines with `\r\n`
/// on Windows, and a test that compares PEM text would see other octets
/// there; one that wants `\r\n` asks for it.
fn unix_lines(pem: String) -> String {
    pem.replace("\r\n", "\n")
}

/// A leaf certificate issued for a key held elsewhere ([`Ca::certify`]).
pub struct Certified {
    cert: Certificate,
}

impl Certified {
    /// The certificate.
    pub fn der(&self) -> CertificateDer<'static> {
        self.cert.der().clone()
    }

    /// The certificate as PEM.
    pub fn pem(&self) -> String {
        unix_lines(self.cert.pem())
    }
}

/// A leaf (end-entity) certificate, its key, and the intermediates its
/// issuer sits under.
pub struct Leaf {
    cert: Certificate,
    key: Key,
    above: Vec<Certificate>,
}

impl Leaf {
    /// A self-signed leaf as `spec` describes, with a new key: a
    /// certificate no CA issued.
    pub fn self_signed(spec: Spec) -> Self {
        let key = Key::generate(spec.key);
        let cert = spec
            .params(Role::Leaf)
            .self_signed(&key.pair)
            .expect("a self-signed leaf");
        Self {
            cert,
            key,
            above: Vec::new(),
        }
    }

    /// The certificate.
    pub fn der(&self) -> CertificateDer<'static> {
        self.cert.der().clone()
    }

    /// The certificate as PEM.
    pub fn pem(&self) -> String {
        unix_lines(self.cert.pem())
    }

    /// The chain a peer presents: this certificate, then the intermediates
    /// between it and the root, nearest first.
    pub fn chain(&self) -> Vec<CertificateDer<'static>> {
        std::iter::once(&self.cert)
            .chain(&self.above)
            .map(|cert| cert.der().clone())
            .collect()
    }

    /// [`Self::chain`] as concatenated PEM blocks.
    pub fn chain_pem(&self) -> String {
        std::iter::once(&self.cert)
            .chain(&self.above)
            .map(|cert| unix_lines(cert.pem()))
            .collect()
    }

    /// The certificate's key.
    pub fn key(&self) -> &Key {
        &self.key
    }
}
