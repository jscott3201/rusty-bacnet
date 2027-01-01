//! The signing request: for every key type, the request carries rustls's
//! own public key byte for byte, names the algorithm the key is paired
//! with, and its signature verifies with the TLS library's verifier; the
//! signer is asked for that one scheme; and a key no request is signed
//! with is refused, naming its type.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};

use bacnet_test_pki::{Ca, KeyAlg, Spec};
use rustls::SignatureAlgorithm;
use rustls::SignatureScheme;
use rustls::pki_types::{AlgorithmIdentifier, SubjectPublicKeyInfoDer, alg_id};
use rustls::sign::{CertifiedKey, Signer, SigningKey, public_key_to_spki};
use x509_parser::extensions::{GeneralName, ParsedExtension};
use x509_parser::pem::parse_x509_pem;
use x509_parser::prelude::{FromDer, X509CertificationRequest};

use super::*;
use crate::sc::ScSignatureAlgorithm;

const UUID: [u8; 16] = [
    0x1f, 0x2e, 0x3d, 0x4c, 0x5b, 0x6a, 0x79, 0x88, 0x97, 0xa6, 0xb5, 0xc4, 0xd3, 0xe2, 0xf1, 0x00,
];
const UUID_TEXT: &str = "1f2e3d4c-5b6a-7988-97a6-b5c4d3e2f100";

const EVERY_KEY: [KeyAlg; 9] = [
    KeyAlg::P256,
    KeyAlg::P384,
    KeyAlg::P521,
    KeyAlg::Rsa2048,
    KeyAlg::Rsa3072,
    KeyAlg::Ed25519,
    KeyAlg::MlDsa44,
    KeyAlg::MlDsa65,
    KeyAlg::MlDsa87,
];

/// What a request for a key of `keys` should be: the key's identifier, the
/// signature's identifier and its name, and the scheme rustls signs it
/// with. Written apart from the module's table, from the library's
/// constants.
fn expected(
    keys: KeyAlg,
) -> (
    AlgorithmIdentifier,
    AlgorithmIdentifier,
    ScSignatureAlgorithm,
    SignatureScheme,
) {
    use ScSignatureAlgorithm as Named;
    use SignatureScheme as S;
    match keys {
        KeyAlg::P256 => (
            alg_id::ECDSA_P256,
            alg_id::ECDSA_SHA256,
            Named::EcdsaSha256,
            S::ECDSA_NISTP256_SHA256,
        ),
        KeyAlg::P384 => (
            alg_id::ECDSA_P384,
            alg_id::ECDSA_SHA384,
            Named::EcdsaSha384,
            S::ECDSA_NISTP384_SHA384,
        ),
        KeyAlg::P521 => (
            alg_id::ECDSA_P521,
            alg_id::ECDSA_SHA512,
            Named::EcdsaSha512,
            S::ECDSA_NISTP521_SHA512,
        ),
        KeyAlg::Rsa2048 | KeyAlg::Rsa3072 => (
            alg_id::RSA_ENCRYPTION,
            alg_id::RSA_PKCS1_SHA256,
            Named::RsaPkcs1Sha256,
            S::RSA_PKCS1_SHA256,
        ),
        KeyAlg::Ed25519 => (alg_id::ED25519, alg_id::ED25519, Named::Ed25519, S::ED25519),
        KeyAlg::MlDsa44 => (
            alg_id::ML_DSA_44,
            alg_id::ML_DSA_44,
            Named::MlDsa44,
            S::ML_DSA_44,
        ),
        KeyAlg::MlDsa65 => (
            alg_id::ML_DSA_65,
            alg_id::ML_DSA_65,
            Named::MlDsa65,
            S::ML_DSA_65,
        ),
        KeyAlg::MlDsa87 => (
            alg_id::ML_DSA_87,
            alg_id::ML_DSA_87,
            Named::MlDsa87,
            S::ML_DSA_87,
        ),
    }
}

/// A site of `keys`: its CA, and a configuration whose leaf names a DNS
/// name and an IP address.
fn site(keys: KeyAlg) -> (Ca, bacnet_test_pki::Leaf, ScNodeTlsConfig) {
    let ca = Ca::root(Spec::new().key(keys));
    let leaf = ca.leaf(Spec::names(["node.example", "192.0.2.7"]).key(keys));
    let config = ScNodeTlsConfig::from_der(vec![ca.der()], leaf.chain(), leaf.key().der())
        .unwrap_or_else(|error| panic!("{keys:?}: {error}"));
    (ca, leaf, config)
}

/// rustls's own key for `leaf`, loaded apart from the configuration.
fn rustls_key(leaf: &bacnet_test_pki::Leaf) -> Arc<dyn SigningKey> {
    super::super::key_exchange::base()
        .key_provider
        .load_private_key(leaf.key().der())
        .expect("the provider loads every test key")
}

/// The DER of a request's one PEM block.
fn request_der(pem: &str) -> Vec<u8> {
    let (rest, block) = parse_x509_pem(pem.as_bytes()).expect("one PEM block");
    assert!(rest.iter().all(u8::is_ascii_whitespace), "one block only");
    assert_eq!(block.label, "CERTIFICATE REQUEST");
    block.contents
}

/// The contents of the request's signatureAlgorithm, which follows its
/// request info (`info`, a slice of `der`): the bytes the library's
/// `alg_id` constants hold, an RSA identifier's NULL parameters included.
fn signature_algorithm<'a>(der: &'a [u8], info: &[u8]) -> &'a [u8] {
    use x509_parser::x509::AlgorithmIdentifier;
    let start = (info.as_ptr() as usize - der.as_ptr() as usize) + info.len();
    let field = &der[start..];
    let (rest, _) = AlgorithmIdentifier::from_der(field).expect("an algorithm identifier");
    let whole = &field[..field.len() - rest.len()];
    // A short identifier: one tag octet, one length octet, then contents.
    assert_eq!(whole[0], 0x30);
    assert_eq!(usize::from(whole[1]), whole.len() - 2);
    &whole[2..]
}

/// Whether the TLS library's verifier for a key of `key_id` signing with
/// `signature_id` accepts `signature` over `message` by `bits`.
fn library_verifies(
    key_id: AlgorithmIdentifier,
    signature_id: AlgorithmIdentifier,
    bits: &[u8],
    message: &[u8],
    signature: &[u8],
) -> bool {
    let provider = super::super::key_exchange::base();
    let verifier = (provider.signature_verification_algorithms.all.iter())
        .find(|algorithm| {
            algorithm.public_key_alg_id() == key_id && algorithm.signature_alg_id() == signature_id
        })
        .expect("the provider verifies every key type a request is signed with");
    verifier.verify_signature(bits, message, signature).is_ok()
}

#[test]
fn every_key_type_gives_a_request_with_rustls_s_key_that_verifies() {
    for keys in EVERY_KEY {
        let (_ca, leaf, config) = site(keys);
        let (key_id, signature_id, named, _) = expected(keys);
        let pem = config
            .signing_request(UUID)
            .unwrap_or_else(|e| panic!("{keys:?}: {e}"));
        let der = request_der(&pem);
        let (rest, request) = X509CertificationRequest::from_der(&der).unwrap();
        assert!(rest.is_empty(), "{keys:?}");
        let info = &request.certification_request_info;

        // The public key is rustls's, byte for byte.
        let public = rustls_key(&leaf)
            .public_key()
            .expect("every test key has one")
            .into_owned();
        assert_eq!(info.subject_pki.raw, public.as_ref(), "{keys:?}");
        let bits = info.subject_pki.subject_public_key.data.as_ref();
        assert_eq!(
            public_key_to_spki(&key_id, bits).as_ref(),
            public.as_ref(),
            "{keys:?}: the key's identifier"
        );

        // It names the algorithm the key signs with, and the library's
        // verifier for that pairing accepts the signature, and only over
        // what was signed.
        let oid = request.signature_algorithm.algorithm.to_id_string();
        assert_eq!(ScSignatureAlgorithm::from_oid(&oid), named, "{keys:?}");
        assert_eq!(
            signature_algorithm(&der, info.raw),
            signature_id.as_ref(),
            "{keys:?}: the signature's identifier, parameters included"
        );
        let signature = request.signature_value.data.as_ref();
        assert!(
            library_verifies(key_id, signature_id, bits, info.raw, signature),
            "{keys:?}: the signature does not verify"
        );
        let mut altered = info.raw.to_vec();
        *altered.last_mut().unwrap() ^= 1;
        assert!(
            !library_verifies(key_id, signature_id, bits, &altered, signature),
            "{keys:?}: an altered request verifies"
        );

        // The subject is the device's UUID; the leaf's names are asked for.
        let names: Vec<_> = info.subject.iter_common_name().collect();
        assert_eq!(names.len(), 1, "{keys:?}");
        assert_eq!(names[0].as_str().unwrap(), UUID_TEXT, "{keys:?}");
        let requested: Vec<_> = (request.requested_extensions().into_iter().flatten())
            .filter_map(|extension| match extension {
                ParsedExtension::SubjectAlternativeName(names) => Some(names),
                _ => None,
            })
            .collect();
        assert_eq!(requested.len(), 1, "{keys:?}");
        assert_eq!(
            requested[0].general_names,
            [
                GeneralName::DNSName("node.example"),
                GeneralName::IPAddress(&Ipv4Addr::new(192, 0, 2, 7).octets()),
            ],
            "{keys:?}"
        );
    }
}

/// A key that delegates to rustls's and records the schemes offered.
#[derive(Debug)]
struct Recording {
    inner: Arc<dyn SigningKey>,
    offered: Mutex<Vec<Vec<SignatureScheme>>>,
}

impl SigningKey for Recording {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        self.offered.lock().unwrap().push(offered.to_vec());
        self.inner.choose_scheme(offered)
    }

    fn public_key(&self) -> Option<SubjectPublicKeyInfoDer<'_>> {
        self.inner.public_key()
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        self.inner.algorithm()
    }
}

#[test]
fn the_signer_is_asked_for_the_one_scheme_of_the_key_s_row() {
    for keys in EVERY_KEY {
        let (_ca, leaf, _config) = site(keys);
        let key = Arc::new(Recording {
            inner: rustls_key(&leaf),
            offered: Mutex::new(Vec::new()),
        });
        let certified = CertifiedKey::new(leaf.chain(), key.clone());
        build(&certified, UUID).unwrap_or_else(|e| panic!("{keys:?}: {e}"));
        let (.., scheme) = expected(keys);
        assert_eq!(*key.offered.lock().unwrap(), [vec![scheme]], "{keys:?}");
    }
}

/// A key whose public half is `public` and whose signer is `inner`'s, for
/// the schemes `inner` signs with.
#[derive(Debug)]
struct Posing {
    public: Option<SubjectPublicKeyInfoDer<'static>>,
    inner: Option<Arc<dyn SigningKey>>,
}

impl SigningKey for Posing {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        self.inner.as_ref()?.choose_scheme(offered)
    }

    fn public_key(&self) -> Option<SubjectPublicKeyInfoDer<'_>> {
        self.public.clone()
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::ECDSA
    }
}

fn refused(
    public: Option<SubjectPublicKeyInfoDer<'static>>,
    inner: Option<Arc<dyn SigningKey>>,
) -> ScSigningRequestError {
    let (_ca, leaf, _config) = site(KeyAlg::P256);
    let certified = CertifiedKey::new(leaf.chain(), Arc::new(Posing { public, inner }));
    build(&certified, UUID).expect_err("refused")
}

#[test]
fn a_key_no_row_covers_is_refused_naming_its_type() {
    // secp256k1: a curve rustls can name and no request here is signed on.
    let mut bits = vec![0x04];
    bits.extend([0x11; 64]);
    let error = refused(Some(public_key_to_spki(&alg_id::ECDSA_P256K1, &bits)), None);
    let ScSigningRequestError::Key { key } = &error else {
        panic!("{error:?}");
    };
    assert_eq!(key.to_string(), "OID 1.3.132.0.10");
    assert!(error.to_string().contains("(OID 1.3.132.0.10)"), "{error}");

    // A key with no public half to read.
    assert_eq!(
        refused(None, None),
        ScSigningRequestError::Key {
            key: ScPublicKeyAlgorithm::Unknown
        }
    );
}

#[test]
fn a_key_whose_signer_offers_none_of_its_row_s_scheme_is_refused() {
    let (_ca, p256, _) = site(KeyAlg::P256);
    let (_ca, p384, _) = site(KeyAlg::P384);
    let public = rustls_key(&p256).public_key().map(|key| key.into_owned());
    // No signer at all.
    assert_eq!(
        refused(public.clone(), None),
        ScSigningRequestError::Key {
            key: ScPublicKeyAlgorithm::EcP256
        }
    );
    // A signer of another scheme, under a P-256 public key: what the
    // request would name and what would sign it would disagree.
    assert_eq!(
        refused(public, Some(Arc::new(Lenient(rustls_key(&p384))))),
        ScSigningRequestError::Key {
            key: ScPublicKeyAlgorithm::EcP256
        }
    );
}

/// A signer that answers any offer with the scheme its key signs with.
#[derive(Debug)]
struct Lenient(Arc<dyn SigningKey>);

impl SigningKey for Lenient {
    fn choose_scheme(&self, _: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        self.0
            .choose_scheme(&[SignatureScheme::ECDSA_NISTP384_SHA384])
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        self.0.algorithm()
    }
}

#[test]
fn a_name_the_request_cannot_carry_is_left_out() {
    assert!(requested_name(ScSubjectAltName::Dns("nœud.example".into())).is_none());
    assert!(matches!(
        requested_name(ScSubjectAltName::Ip(IpAddr::V4(Ipv4Addr::LOCALHOST))),
        Some(SanType::IpAddress(_))
    ));
}

#[test]
fn the_port_builds_its_request_from_the_configuration_in_effect() {
    let (_ca, leaf, config) = site(KeyAlg::Ed25519);
    let port = super::super::ScPortTls::new(config);
    let der = request_der(&port.signing_request(UUID).unwrap());
    let (_, request) = X509CertificationRequest::from_der(&der).unwrap();
    let public = rustls_key(&leaf).public_key().unwrap().into_owned();
    assert_eq!(
        request.certification_request_info.subject_pki.raw,
        public.as_ref()
    );
}

#[test]
fn a_refusal_names_the_key_and_what_signs() {
    let error = ScSigningRequestError::Key {
        key: ScPublicKeyAlgorithm::Ed448,
    };
    assert_eq!(
        error.to_string(),
        "the private key (Ed448) cannot sign a certificate signing request; \
         an ECDSA P-256, P-384 or P-521, Ed25519, RSA or ML-DSA key can"
    );
}
