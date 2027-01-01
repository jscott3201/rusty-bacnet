//! The certificate signing request a BACnet/SC port serves (#2852, design
//! note §6.8).
//!
//! The port does not generate keys, so the request it serves is built from
//! the key the running configuration already holds. The certificate
//! library's own request builder writes it
//! ([`rcgen::CertificateParams::serialize_request`]), and the TLS library's
//! own signer signs it: the private key never leaves rustls.
//!
//! **One table.** The request builder asks a key for two things: the
//! algorithm to write into the request, and the public key's bits. Both
//! come from [`ROWS`], keyed on the identifier and parameters of the
//! key's SubjectPublicKeyInfo as rustls gives it. A row matches when the
//! TLS library's own constructor ([`public_key_to_spki`]) makes, from that
//! row's identifier and the key's bits, exactly the SubjectPublicKeyInfo
//! rustls gave; x509-parser only finds where the bits are. The row also
//! names the one signature scheme rustls is asked to sign with, so the
//! algorithm written into the request and the signature under it cannot
//! disagree: P-521 signs under SHA-512 only, where a lookup by key alone
//! would pick SHA-256. Before signing, the builder's own encoding of the
//! public key must equal rustls's byte for byte.
//!
//! A key no row covers, or whose signer offers no row's scheme, gives
//! [`ScSigningRequestError::Key`], naming the key's type.

use std::fmt::{self, Write};

use rcgen::{CertificateParams, DistinguishedName, DnType, PublicKeyData, SanType};
use rustls::SignatureScheme;
use rustls::pki_types::{AlgorithmIdentifier, alg_id};
use rustls::sign::{CertifiedKey, Signer, SigningKey, public_key_to_spki};
use x509_parser::prelude::{FromDer, X509Certificate};
use x509_parser::x509::SubjectPublicKeyInfo;

use super::ScNodeTlsConfig;
use super::subject_alt_name::subject_alt_names;
use crate::sc::ScPublicKeyAlgorithm;
use crate::sc_tls::ScSubjectAltName;

/// One kind of key a request is signed with: the identifier and parameters
/// of its SubjectPublicKeyInfo, the algorithm the request names, and the
/// one scheme rustls signs it with.
struct Row {
    key: AlgorithmIdentifier,
    request: &'static rcgen::SignatureAlgorithm,
    scheme: SignatureScheme,
}

/// Every key a request can be signed with. The only place the pairing of
/// key, request algorithm and signature scheme lives.
static ROWS: [Row; 8] = [
    Row {
        key: alg_id::ECDSA_P256,
        request: &rcgen::PKCS_ECDSA_P256_SHA256,
        scheme: SignatureScheme::ECDSA_NISTP256_SHA256,
    },
    Row {
        key: alg_id::ECDSA_P384,
        request: &rcgen::PKCS_ECDSA_P384_SHA384,
        scheme: SignatureScheme::ECDSA_NISTP384_SHA384,
    },
    Row {
        key: alg_id::ECDSA_P521,
        request: &rcgen::PKCS_ECDSA_P521_SHA512,
        scheme: SignatureScheme::ECDSA_NISTP521_SHA512,
    },
    Row {
        key: alg_id::ED25519,
        request: &rcgen::PKCS_ED25519,
        scheme: SignatureScheme::ED25519,
    },
    Row {
        key: alg_id::RSA_ENCRYPTION,
        request: &rcgen::PKCS_RSA_SHA256,
        scheme: SignatureScheme::RSA_PKCS1_SHA256,
    },
    Row {
        key: alg_id::ML_DSA_44,
        request: &rcgen::PKCS_ML_DSA_44,
        scheme: SignatureScheme::ML_DSA_44,
    },
    Row {
        key: alg_id::ML_DSA_65,
        request: &rcgen::PKCS_ML_DSA_65,
        scheme: SignatureScheme::ML_DSA_65,
    },
    Row {
        key: alg_id::ML_DSA_87,
        request: &rcgen::PKCS_ML_DSA_87,
        scheme: SignatureScheme::ML_DSA_87,
    },
];

/// Why a BACnet/SC port's certificate signing request could not be built.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScSigningRequestError {
    /// The private key is of a type no request is signed with here, or
    /// rustls's signer for it offers none of the schemes a request is
    /// signed with. A request can be signed with an ECDSA key on P-256,
    /// P-384 or P-521, Ed25519, RSA, or ML-DSA-44, -65 or -87.
    Key {
        /// The key's type, as its public half reads.
        key: ScPublicKeyAlgorithm,
    },
    /// The certificate library refused to build the request.
    Build {
        /// The library's reason.
        detail: String,
    },
}

impl fmt::Display for ScSigningRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Key { key } => write!(
                f,
                "the private key ({key}) cannot sign a certificate signing request; \
                 an ECDSA P-256, P-384 or P-521, Ed25519, RSA or ML-DSA key can"
            ),
            Self::Build { detail } => {
                write!(f, "the certificate signing request was not built: {detail}")
            }
        }
    }
}

impl std::error::Error for ScSigningRequestError {}

impl ScNodeTlsConfig {
    /// A certificate signing request for this configuration's key, as one
    /// PEM block (`CERTIFICATE REQUEST`): what a BACnet/SC port serves in
    /// its signing request File (#2852).
    ///
    /// The subject's common name is `device_uuid` in its 8-4-4-4-12 form,
    /// unique to the device, and the request asks for the operational
    /// certificate's DNS, URI, email and IP subject alternative names, so a
    /// CA can issue the same names again. A name that is not ASCII, which
    /// those forms cannot carry, is left out.
    ///
    /// The certificate library builds the request and the TLS library's
    /// signer signs it, with the one scheme the key's type is paired with;
    /// the key is never read out. Refused, naming the key's type, for a key
    /// no request can be signed with.
    pub fn signing_request(&self, device_uuid: [u8; 16]) -> Result<String, ScSigningRequestError> {
        build(&self.material().certified, device_uuid)
    }
}

/// The request for `certified`'s key, with the subject alternative names of
/// its leaf.
pub(super) fn build(
    certified: &CertifiedKey,
    device_uuid: [u8; 16],
) -> Result<String, ScSigningRequestError> {
    let key = RequestKey::new(certified.key.as_ref())?;
    let mut params = CertificateParams::default();
    let mut subject = DistinguishedName::new();
    subject.push(DnType::CommonName, uuid_text(&device_uuid));
    params.distinguished_name = subject;
    params.subject_alt_names = (certified.end_entity_cert().ok())
        .and_then(|leaf| X509Certificate::from_der(leaf.as_ref()).ok())
        .map(|(_, leaf)| subject_alt_names(&leaf))
        .unwrap_or_default()
        .into_iter()
        .filter_map(requested_name)
        .collect();
    let request = params
        .serialize_request(&key)
        .and_then(|request| request.pem())
        .map_err(|error| ScSigningRequestError::Build {
            detail: error.to_string(),
        })?;
    Ok(request)
}

/// `name` as the request asks for it; `None` for one its form cannot carry.
fn requested_name(name: ScSubjectAltName) -> Option<SanType> {
    Some(match name {
        ScSubjectAltName::Dns(dns) => SanType::DnsName(dns.try_into().ok()?),
        ScSubjectAltName::Uri(uri) => SanType::URI(uri.try_into().ok()?),
        ScSubjectAltName::Email(email) => SanType::Rfc822Name(email.try_into().ok()?),
        ScSubjectAltName::Ip(ip) => SanType::IpAddress(ip),
    })
}

/// `uuid` in its 8-4-4-4-12 hex form.
fn uuid_text(uuid: &[u8; 16]) -> String {
    let mut text = String::with_capacity(36);
    for (index, octet) in uuid.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        let _ = write!(text, "{octet:02x}");
    }
    text
}

/// rustls's signer for a key, as the request builder asks for one.
struct RequestKey {
    /// The public key's bits, from the SubjectPublicKeyInfo rustls gave.
    bits: Vec<u8>,
    row: &'static Row,
    signer: Box<dyn Signer>,
}

impl RequestKey {
    /// The signer for `key`, through the row its public half matches.
    fn new(key: &dyn SigningKey) -> Result<Self, ScSigningRequestError> {
        let spki = key.public_key();
        let refused = || ScSigningRequestError::Key {
            key: spki.as_ref().map_or(ScPublicKeyAlgorithm::Unknown, |spki| {
                match SubjectPublicKeyInfo::from_der(spki.as_ref()) {
                    Ok(([], info)) => super::session::of_public_key(&info),
                    _ => ScPublicKeyAlgorithm::Unknown,
                }
            }),
        };
        let Some(spki) = spki.as_ref() else {
            return Err(refused());
        };
        let Ok(([], info)) = SubjectPublicKeyInfo::from_der(spki.as_ref()) else {
            return Err(refused());
        };
        let bits = info.subject_public_key.data.to_vec();
        let row = (ROWS.iter())
            .find(|row| public_key_to_spki(&row.key, &bits).as_ref() == spki.as_ref())
            .ok_or_else(refused)?;
        let signer = (key.choose_scheme(&[row.scheme]))
            .filter(|signer| signer.scheme() == row.scheme)
            .ok_or_else(refused)?;
        let key = Self { bits, row, signer };
        // What the request will carry is what rustls gave, byte for byte.
        if key.subject_public_key_info() != spki.as_ref() {
            return Err(refused());
        }
        Ok(key)
    }
}

impl PublicKeyData for RequestKey {
    fn der_bytes(&self) -> &[u8] {
        &self.bits
    }

    fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
        self.row.request
    }
}

impl rcgen::SigningKey for RequestKey {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
        self.signer
            .sign(message)
            .map_err(|_| rcgen::Error::RemoteKeyError)
    }
}

#[cfg(test)]
#[path = "signing_request_tests.rs"]
mod tests;
