//! The one table of TLS algorithm names for BACnet/SC (#2871): cipher
//! suites and signature schemes by their IANA code points and names, and
//! certificate algorithms by their object identifiers. Key-exchange groups
//! are named on [`super::ScKeyExchangeGroup`]. Every surface prints from
//! here, so a name is spelled one way.
//!
//! Sources: the IANA "TLS Cipher Suites" and "TLS SignatureScheme"
//! registries; RFC 5480 and RFC 8410 for the key identifiers; RFC 9881 for
//! ML-DSA in certificates.

use super::tls_session::ScSignatureScheme as Scheme;
use super::tls_session::{ScCipherSuite as Suite, ScSignatureAlgorithm as Signed};

/// Cipher suites: value, code point, IANA name.
pub(super) const CIPHER_SUITES: &[(Suite, u16, &str)] = &[
    (Suite::Aes256GcmSha384, 0x1302, "TLS_AES_256_GCM_SHA384"),
    (Suite::Aes128GcmSha256, 0x1301, "TLS_AES_128_GCM_SHA256"),
    (
        Suite::Chacha20Poly1305Sha256,
        0x1303,
        "TLS_CHACHA20_POLY1305_SHA256",
    ),
];

/// Signature schemes: value, code point, IANA name.
pub(super) const SIGNATURE_SCHEMES: &[(Scheme, u16, &str)] = &[
    (
        Scheme::EcdsaSecp256r1Sha256,
        0x0403,
        "ecdsa_secp256r1_sha256",
    ),
    (
        Scheme::EcdsaSecp384r1Sha384,
        0x0503,
        "ecdsa_secp384r1_sha384",
    ),
    (
        Scheme::EcdsaSecp521r1Sha512,
        0x0603,
        "ecdsa_secp521r1_sha512",
    ),
    (Scheme::Ed25519, 0x0807, "ed25519"),
    (Scheme::Ed448, 0x0808, "ed448"),
    (Scheme::RsaPssRsaeSha256, 0x0804, "rsa_pss_rsae_sha256"),
    (Scheme::RsaPssRsaeSha384, 0x0805, "rsa_pss_rsae_sha384"),
    (Scheme::RsaPssRsaeSha512, 0x0806, "rsa_pss_rsae_sha512"),
    (Scheme::RsaPkcs1Sha256, 0x0401, "rsa_pkcs1_sha256"),
    (Scheme::RsaPkcs1Sha384, 0x0501, "rsa_pkcs1_sha384"),
    (Scheme::RsaPkcs1Sha512, 0x0601, "rsa_pkcs1_sha512"),
    (Scheme::MlDsa44, 0x0904, "mldsa44"),
    (Scheme::MlDsa65, 0x0905, "mldsa65"),
    (Scheme::MlDsa87, 0x0906, "mldsa87"),
];

/// Certificate signature algorithms: value, object identifier, usual name.
pub(super) const CERTIFICATE_SIGNATURES: &[(Signed, &str, &str)] = &[
    (
        Signed::EcdsaSha256,
        "1.2.840.10045.4.3.2",
        "ecdsa-with-SHA256",
    ),
    (
        Signed::EcdsaSha384,
        "1.2.840.10045.4.3.3",
        "ecdsa-with-SHA384",
    ),
    (
        Signed::EcdsaSha512,
        "1.2.840.10045.4.3.4",
        "ecdsa-with-SHA512",
    ),
    (
        Signed::RsaPkcs1Sha1,
        "1.2.840.113549.1.1.5",
        "sha1WithRSAEncryption",
    ),
    (
        Signed::RsaPkcs1Sha256,
        "1.2.840.113549.1.1.11",
        "sha256WithRSAEncryption",
    ),
    (
        Signed::RsaPkcs1Sha384,
        "1.2.840.113549.1.1.12",
        "sha384WithRSAEncryption",
    ),
    (
        Signed::RsaPkcs1Sha512,
        "1.2.840.113549.1.1.13",
        "sha512WithRSAEncryption",
    ),
    (Signed::RsaPss, OID_RSA_PSS, "RSASSA-PSS"),
    (Signed::Ed25519, OID_ED25519, "Ed25519"),
    (Signed::Ed448, OID_ED448, "Ed448"),
    (Signed::MlDsa44, OID_ML_DSA_44, "ML-DSA-44"),
    (Signed::MlDsa65, OID_ML_DSA_65, "ML-DSA-65"),
    (Signed::MlDsa87, OID_ML_DSA_87, "ML-DSA-87"),
];

pub(super) const OID_EC_PUBLIC_KEY: &str = "1.2.840.10045.2.1";
pub(super) const OID_CURVE_P256: &str = "1.2.840.10045.3.1.7";
pub(super) const OID_CURVE_P384: &str = "1.3.132.0.34";
pub(super) const OID_CURVE_P521: &str = "1.3.132.0.35";
pub(super) const OID_RSA: &str = "1.2.840.113549.1.1.1";
pub(super) const OID_RSA_PSS: &str = "1.2.840.113549.1.1.10";
pub(super) const OID_ED25519: &str = "1.3.101.112";
pub(super) const OID_ED448: &str = "1.3.101.113";
pub(super) const OID_ML_DSA_44: &str = "2.16.840.1.101.3.4.3.17";
pub(super) const OID_ML_DSA_65: &str = "2.16.840.1.101.3.4.3.18";
pub(super) const OID_ML_DSA_87: &str = "2.16.840.1.101.3.4.3.19";
