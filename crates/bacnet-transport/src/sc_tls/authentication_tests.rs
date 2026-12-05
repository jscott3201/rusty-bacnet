use bacnet_test_pki::{Ca, KeyAlg, Spec};
use rustls::pki_types::alg_id;

use super::super::authentication_test_support::{ML_DSA_ONLY, Site, node, verified};
use super::*;
use crate::log_capture::LogCapture;
use crate::sc::{ScAuthenticationPolicy as P, ScKeyExchangePolicy as Kx};
use crate::sc_hub::ScHubTlsConfig;
use crate::sc_tls::ScNodeTlsConfig;

const EVERY_KEY: [KeyAlg; 8] = [
    KeyAlg::P256,
    KeyAlg::P384,
    KeyAlg::Rsa2048,
    KeyAlg::Rsa3072,
    KeyAlg::Ed25519,
    KeyAlg::MlDsa44,
    KeyAlg::MlDsa65,
    KeyAlg::MlDsa87,
];

fn allowed(keys: KeyAlg) -> bool {
    matches!(keys, KeyAlg::MlDsa65 | KeyAlg::MlDsa87)
}

fn under(policy: Kx) -> KeyExchange {
    KeyExchange {
        policy,
        fips_fallback: false,
    }
}

/// The lists under `ml-dsa-required` are the library's own entries for
/// ML-DSA-65 and ML-DSA-87 and nothing else: no ML-DSA-44 (decision 3), no
/// classical algorithm.
#[test]
fn the_required_lists_are_the_librarys_ml_dsa_65_and_87_entries() {
    let default = key_exchange::base().signature_verification_algorithms;
    let required = verification(default, P::MlDsaRequired);
    assert_eq!(required.supported_schemes(), ML_DSA_ONLY);
    let ids = |list: WebPkiSupportedAlgorithms| -> Vec<_> {
        (list.all.iter())
            .map(|a| (a.signature_alg_id(), a.public_key_alg_id()))
            .collect()
    };
    assert_eq!(
        ids(required),
        [
            (alg_id::ML_DSA_65, alg_id::ML_DSA_65),
            (alg_id::ML_DSA_87, alg_id::ML_DSA_87)
        ]
    );
    // Each scheme verifies with the one algorithm of its own level.
    for (scheme, algorithms) in required.mapping {
        let expected = match *scheme {
            SignatureScheme::ML_DSA_65 => alg_id::ML_DSA_65,
            SignatureScheme::ML_DSA_87 => alg_id::ML_DSA_87,
            other => panic!("{other:?}"),
        };
        assert_eq!(algorithms.len(), 1);
        assert_eq!(algorithms[0].signature_alg_id(), expected);
        assert_eq!(algorithms[0].public_key_alg_id(), expected);
    }
    // The default list is the library's, untouched, and it verifies ML-DSA
    // at all three levels: a site's change-over relies on it.
    let any = verification(default, P::AnySupported);
    assert_eq!(any.supported_schemes(), default.supported_schemes());
    assert_eq!(any.all.len(), default.all.len());
    for scheme in [
        SignatureScheme::ML_DSA_44,
        SignatureScheme::ML_DSA_65,
        SignatureScheme::ML_DSA_87,
        SignatureScheme::ECDSA_NISTP256_SHA256,
    ] {
        assert!(any.supported_schemes().contains(&scheme), "{scheme:?}");
    }
}

/// Decisions 1 and 2, as a pure function: `ml-dsa-required` runs only with
/// `hybrid-required` in force, never on the FIPS module, and never with an
/// empty list; `any-supported` is never refused.
#[test]
fn the_pairing_the_fips_refusal_and_an_empty_list_are_each_typed() {
    for kx in Kx::ALL.iter().copied() {
        for fallback in [false, true] {
            for fips in [false, true] {
                for algorithms in [0, 1, 2] {
                    let key_exchange = KeyExchange {
                        policy: kx,
                        fips_fallback: fallback,
                    };
                    assert!(check_with(P::AnySupported, key_exchange, fips, algorithms).is_ok());
                    let verdict = check_with(P::MlDsaRequired, key_exchange, fips, algorithms);
                    let expected = if fips {
                        Some(Unavailable::FipsModule)
                    } else if kx != Kx::HybridRequired {
                        Some(Unavailable::KeyExchange { policy: kx })
                    } else if algorithms == 0 {
                        Some(Unavailable::NoAlgorithms)
                    } else {
                        None
                    };
                    match (verdict, expected) {
                        (Ok(()), None) => {}
                        (
                            Err(ScTlsConfigError::AuthenticationUnavailable { policy, reason }),
                            Some(expected),
                        ) => {
                            assert_eq!(policy, P::MlDsaRequired);
                            assert_eq!(reason, expected, "{kx} fips={fips}");
                        }
                        (verdict, expected) => {
                            panic!("{kx} fips={fips} {algorithms}: {verdict:?} / {expected:?}")
                        }
                    }
                }
            }
        }
    }
}

/// A key exchange that fell back to classical groups on the FIPS module is
/// `classical-only` in force: paired with ML-DSA it is refused, not run.
#[test]
fn a_fips_fall_back_to_classical_groups_is_refused_not_paired() {
    let fallen = KeyExchange {
        policy: Kx::ClassicalOnly,
        fips_fallback: true,
    };
    // Even were the module's FIPS signal not read.
    let error = check_with(P::MlDsaRequired, fallen, false, 2).unwrap_err();
    assert!(
        matches!(
            error,
            ScTlsConfigError::AuthenticationUnavailable {
                reason: Unavailable::KeyExchange {
                    policy: Kx::ClassicalOnly
                },
                ..
            }
        ),
        "{error:?}"
    );
    let text = error.to_string();
    assert!(text.contains("ml-dsa-required") && text.contains("classical-only"));
    assert!(text.contains("hybrid-required"), "{text}");
    assert_eq!(error.input(), None);
    let fips = check_with(P::MlDsaRequired, under(Kx::HybridRequired), true, 2).unwrap_err();
    assert!(fips.to_string().contains("FIPS module"), "{fips}");
}

/// This build is not on the FIPS module and has both algorithms.
#[test]
fn this_build_allows_the_policy_with_hybrid_required_alone() {
    assert!(check(P::MlDsaRequired, under(Kx::HybridRequired)).is_ok());
    for kx in [Kx::PreferHybrid, Kx::ClassicalOnly] {
        assert!(check(P::MlDsaRequired, under(kx)).is_err(), "{kx}");
        assert!(check(P::AnySupported, under(kx)).is_ok(), "{kx}");
    }
}

/// The key check is by the library's identifiers: of every key type the
/// test PKI makes, only ML-DSA-65 and ML-DSA-87 pass.
#[test]
fn only_ml_dsa_65_and_87_keys_pass_the_key_check() {
    for keys in EVERY_KEY {
        let ca = Ca::root(Spec::new().key(keys));
        let key = public_key(&ca.der()).expect("the library reads a CA certificate's key");
        assert_eq!(ml_dsa_key(&key), allowed(keys), "{keys:?}");
    }
}

/// Bytes that are not exactly one ML-DSA-65 or ML-DSA-87 key are not one:
/// cut short, with a byte after, with a flipped bit in the identifier, or
/// with parameters beside the identifier, which the algorithm does not
/// have.
#[test]
fn a_mutated_public_key_is_not_an_ml_dsa_key() {
    let ca = Ca::root(Spec::new().key(KeyAlg::MlDsa65));
    let key = public_key(&ca.der()).unwrap();
    let bytes = key.as_ref().to_vec();
    assert!(ml_dsa_key(&key));
    let is = |bytes: Vec<u8>| ml_dsa_key(&SubjectPublicKeyInfoDer::from(bytes));
    assert!(!is(bytes[..bytes.len() - 1].to_vec()), "cut short");
    assert!(!is(Vec::new()), "empty");
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(!is(longer), "a byte after");
    // The identifier sits in the first bytes; each bit of them matters.
    let id = alg_id::ML_DSA_65;
    let at = bytes
        .windows(id.as_ref().len())
        .position(|window| window == id.as_ref())
        .expect("the key carries the library's identifier");
    for offset in 0..id.as_ref().len() {
        for bit in 0..8 {
            let mut flipped = bytes.clone();
            flipped[at + offset] ^= 1 << bit;
            // ML-DSA-65 and ML-DSA-87 differ in one bit of the last byte.
            let other = SubjectPublicKeyInfoDer::from(flipped.clone());
            let now_87 = flipped[at..at + id.as_ref().len()] == *alg_id::ML_DSA_87.as_ref();
            assert_eq!(ml_dsa_key(&other), now_87, "byte {offset} bit {bit}");
        }
    }
    // The same key bits under an identifier with NULL parameters, built by
    // the library's own constructor.
    let (_, info) = SubjectPublicKeyInfo::from_der(&bytes).unwrap();
    let mut with_parameters = id.as_ref().to_vec();
    with_parameters.extend([0x05, 0x00]);
    let with_parameters: &'static [u8] = with_parameters.leak();
    let odd = rustls::sign::public_key_to_spki(
        &AlgorithmIdentifier::from_slice(with_parameters),
        &info.subject_public_key.data,
    );
    assert!(!ml_dsa_key(&odd), "parameters present");
}

fn refused_at_build(
    result: Result<ScNodeTlsConfig, ScTlsConfigError>,
) -> (ScTlsInput, usize, Mismatch) {
    match result.map(drop).unwrap_err() {
        ScTlsConfigError::AuthenticationPolicy {
            policy: P::MlDsaRequired,
            input,
            index,
            mismatch,
        } => (input, index, mismatch),
        other => panic!("{other:?}"),
    }
}

fn require(node: ScNodeTlsConfig) -> Result<ScNodeTlsConfig, ScTlsConfigError> {
    node.with_key_exchange_policy(Kx::HybridRequired)
        .unwrap()
        .with_authentication_policy(P::MlDsaRequired)
}

/// A site whose CA and identities are all of one key type takes the policy
/// only at ML-DSA-65 and ML-DSA-87: the CA bundle is checked first, so a
/// classical or ML-DSA-44 anchor is what is named.
#[test]
fn a_site_takes_the_policy_only_at_ml_dsa_65_and_87() {
    for keys in EVERY_KEY {
        let site = Site::new(keys);
        let result = require(site.node());
        if allowed(keys) {
            assert_eq!(
                result.unwrap().authentication_policy(),
                P::MlDsaRequired,
                "{keys:?}"
            );
        } else {
            assert_eq!(
                refused_at_build(result),
                (ScTlsInput::CaBundle, 0, Mismatch::PublicKey),
                "{keys:?}"
            );
        }
        let hub = site
            .hub()
            .with_key_exchange_policy(Kx::HybridRequired)
            .unwrap()
            .with_authentication_policy(P::MlDsaRequired);
        assert_eq!(hub.is_ok(), allowed(keys), "{keys:?}");
    }
}

/// Each part is refused by its own name: a classical or ML-DSA-44 anchor
/// beside an ML-DSA one, a leaf whose key is outside the policy, a chain
/// member signed outside it, and an intermediate outside it.
#[test]
fn an_anchor_a_chain_member_and_a_leaf_outside_the_policy_are_each_named() {
    let site = Site::new(KeyAlg::MlDsa65);
    let ml = site.ca.der();
    for outside in [
        KeyAlg::P256,
        KeyAlg::Rsa3072,
        KeyAlg::Ed25519,
        KeyAlg::MlDsa44,
    ] {
        let other = Ca::root(Spec::new().key(outside));
        // The rollover bundle: both issuers trusted. Position is reported.
        for (trust, index) in [
            (vec![ml.clone(), other.der()], 1),
            (vec![other.der(), ml.clone()], 0),
        ] {
            assert_eq!(
                refused_at_build(require(node(&trust, &site.leaf()))),
                (ScTlsInput::CaBundle, index, Mismatch::PublicKey),
                "{outside:?}"
            );
        }
        // A leaf of the ML-DSA CA with a key outside the policy.
        let leaf = site.leaf_with(outside);
        assert_eq!(
            refused_at_build(require(node(std::slice::from_ref(&ml), &leaf))),
            (ScTlsInput::CertificateChain, 0, Mismatch::PublicKey),
            "{outside:?}"
        );
        // An ML-DSA leaf that the other CA signed: its key passes, the
        // signature on it does not.
        let signed_outside = other.leaf(Spec::names(["localhost"]).key(KeyAlg::MlDsa65));
        assert_eq!(
            refused_at_build(require(node(std::slice::from_ref(&ml), &signed_outside))),
            (ScTlsInput::CertificateChain, 0, Mismatch::Signature),
            "{outside:?}"
        );
        // An intermediate with a key outside the policy, under the ML-DSA
        // root: the leaf it signed is reported first, for its signature.
        let issuing = site.ca.intermediate(Spec::new().key(outside));
        let below = issuing.leaf(Spec::names(["localhost"]).key(KeyAlg::MlDsa65));
        assert_eq!(
            refused_at_build(require(node(std::slice::from_ref(&ml), &below))),
            (ScTlsInput::CertificateChain, 0, Mismatch::Signature),
            "{outside:?}"
        );
    }
    // ML-DSA-65 and ML-DSA-87 mix freely: an 87 root, a 65 intermediate and
    // an 87 leaf.
    let root = Ca::root(Spec::new().key(KeyAlg::MlDsa87));
    let issuing = root.intermediate(Spec::new().key(KeyAlg::MlDsa65));
    let leaf = issuing.leaf(Spec::names(["localhost"]).key(KeyAlg::MlDsa87));
    require(node(&[root.der()], &leaf)).unwrap();
}

/// The private key is asked through the library's signer. A key the
/// provider loads but that signs with neither scheme can only come with a
/// leaf that already failed, so the check is driven directly.
#[test]
fn a_key_that_signs_with_neither_scheme_is_refused_as_the_key() {
    let provider = key_exchange::base();
    let certified = |keys: KeyAlg| {
        let leaf = Site::new(KeyAlg::MlDsa65).leaf();
        let key = bacnet_test_pki::Key::generate(keys);
        let signer = provider.key_provider.load_private_key(key.der()).unwrap();
        // The pair is not checked here: only what the key signs with.
        CertifiedKey::new(leaf.chain(), signer)
    };
    for keys in EVERY_KEY {
        let verdict = check_material(P::MlDsaRequired, &[], &certified(keys));
        if allowed(keys) {
            verdict.unwrap();
        } else {
            let error = verdict.unwrap_err();
            assert!(
                matches!(
                    error,
                    ScTlsConfigError::AuthenticationPolicy {
                        input: ScTlsInput::PrivateKey,
                        mismatch: Mismatch::SigningKey,
                        ..
                    }
                ),
                "{keys:?}: {error:?}"
            );
            assert_eq!(error.input(), Some(ScTlsInput::PrivateKey));
            assert!(error.to_string().contains("private key"), "{error}");
        }
        check_material(P::AnySupported, &[], &certified(keys)).unwrap();
    }
}

/// An anchor whose key the library reads none of is refused, not skipped.
#[test]
fn an_anchor_with_no_readable_key_is_refused() {
    let leaf = Site::new(KeyAlg::MlDsa65).leaf();
    let signer = key_exchange::base()
        .key_provider
        .load_private_key(leaf.key().der())
        .unwrap();
    let certified = CertifiedKey::new(leaf.chain(), signer);
    let error = check_material(P::MlDsaRequired, &[None], &certified).unwrap_err();
    assert!(
        matches!(
            error,
            ScTlsConfigError::AuthenticationPolicy {
                input: ScTlsInput::CaBundle,
                index: 0,
                mismatch: Mismatch::PublicKey,
                ..
            }
        ),
        "{error:?}"
    );
}

/// A refusal leaves nothing behind: the error is returned, and the
/// configuration it was asked of is gone, so no caller holds one that runs
/// under a weaker policy than it asked for.
#[test]
fn the_refusals_text_names_the_policy_the_input_and_the_remedy() {
    let site = Site::new(KeyAlg::P256);
    let unpaired = site
        .node()
        .with_authentication_policy(P::MlDsaRequired)
        .map(drop)
        .unwrap_err();
    let text = unpaired.to_string();
    assert!(
        text.contains("ml-dsa-required")
            && text.contains("prefer-hybrid")
            && text.contains("set hybrid-required first"),
        "{text}"
    );
    let classical = require(site.node()).map(drop).unwrap_err();
    assert_eq!(classical.input(), Some(ScTlsInput::CaBundle));
    let text = classical.to_string();
    assert!(
        text.contains("certificate 0 of the CA bundle")
            && text.contains("ml-dsa-required")
            && text.contains("ML-DSA-65 or ML-DSA-87"),
        "{text}"
    );
    let _: fn(ScHubTlsConfig, P) -> Result<ScHubTlsConfig, ScTlsConfigError> =
        ScHubTlsConfig::with_authentication_policy;
}

/// Each of the library's refusals has its name, on the side it can arise
/// on, and only under the policy that makes it: the default names one, a
/// ClientHello with no scheme this end's key signs with.
#[test]
#[allow(deprecated)]
fn the_librarys_refusals_are_named_by_policy_and_side() {
    use rustls::Error as E;
    use rustls::pki_types::AlgorithmIdentifier as Id;
    let id = Id::from_slice(&[]);
    let unsupported = CertificateError::UnsupportedSignatureAlgorithmContext {
        signature_algorithm_id: Vec::new(),
        supported_algorithms: vec![id],
    };
    let for_key = CertificateError::UnsupportedSignatureAlgorithmForPublicKeyContext {
        signature_algorithm_id: Vec::new(),
        public_key_algorithm_id: Vec::new(),
    };
    let policy = P::MlDsaRequired;
    let certificate = |fault| Some(Failure::PeerCertificate { policy, fault });
    let both = [ScTlsSide::Dialled, ScTlsSide::Accepted];
    let cases: Vec<(E, Option<Failure>, &[ScTlsSide])> = vec![
        (
            E::InvalidCertificate(CertificateError::UnknownIssuer),
            certificate(Fault::UnknownIssuer),
            &both,
        ),
        (
            E::InvalidCertificate(unsupported),
            certificate(Fault::SignatureAlgorithm),
            &both,
        ),
        (
            E::InvalidCertificate(CertificateError::UnsupportedSignatureAlgorithm),
            certificate(Fault::SignatureAlgorithm),
            &both,
        ),
        (
            E::InvalidCertificate(for_key),
            certificate(Fault::IssuerKeyAlgorithm),
            &both,
        ),
        (
            E::PeerMisbehaved(PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme),
            Some(Failure::HandshakeSignature { policy }),
            &both,
        ),
        (
            E::NoCertificatesPresented,
            Some(Failure::NoClientCertificate { policy }),
            &[ScTlsSide::Accepted],
        ),
    ];
    for (error, expected, sides) in &cases {
        for side in both {
            let named = refusal(error, policy, side);
            let expected = expected.filter(|_| sides.contains(&side));
            assert_eq!(named, expected, "{error:?} {side:?}");
            // The default policy makes none of these refusals.
            assert_eq!(refusal(error, P::AnySupported, side), None, "{error:?}");
        }
    }
    // Other refusals are not this policy's.
    for error in [
        E::InvalidCertificate(CertificateError::Expired),
        E::InvalidCertificate(CertificateError::BadSignature),
        E::PeerIncompatible(PeerIncompatible::NoKxGroupsInCommon),
        E::DecryptError,
    ] {
        for side in both {
            assert_eq!(refusal(&error, policy, side), None, "{error:?}");
        }
    }
    // No scheme in common: named under either policy, where this end accepts.
    let none = E::PeerIncompatible(PeerIncompatible::NoSignatureSchemesInCommon);
    for policy in P::ALL.iter().copied() {
        assert_eq!(
            refusal(&none, policy, ScTlsSide::Accepted),
            Some(Failure::NoCommonScheme { policy })
        );
        assert_eq!(refusal(&none, policy, ScTlsSide::Dialled), None);
    }
    // Through the I/O error a handshake returns; anything else is no refusal.
    let io = io::Error::new(io::ErrorKind::InvalidData, none);
    assert!(refusal_of(&io, P::AnySupported, ScTlsSide::Accepted).is_some());
    let reset = io::Error::from(io::ErrorKind::ConnectionReset);
    assert_eq!(refusal_of(&reset, policy, ScTlsSide::Accepted), None);
}

/// The check behind the library's: under `ml-dsa-required` a finished
/// handshake must show a leaf with an ML-DSA-65 or ML-DSA-87 key. No chain,
/// an empty one and an unreadable leaf are all outside the policy.
#[test]
fn the_check_after_the_handshake_takes_only_an_ml_dsa_65_or_87_leaf() {
    let outside = Err(Failure::OutsidePolicy {
        policy: P::MlDsaRequired,
    });
    assert_eq!(enforce(P::MlDsaRequired, None), outside);
    assert_eq!(enforce(P::MlDsaRequired, Some(&[])), outside);
    let garbage = [CertificateDer::from(vec![0x30, 0x00])];
    assert_eq!(enforce(P::MlDsaRequired, Some(&garbage)), outside);
    assert_eq!(enforce(P::AnySupported, None), Ok(()));
    for keys in EVERY_KEY {
        // The leaf decides, whatever comes after it.
        let leaf = Site::new(KeyAlg::MlDsa65).leaf_with(keys);
        let classical = Ca::new().der();
        let chain = [leaf.der(), classical];
        let verdict = enforce(P::MlDsaRequired, Some(&chain));
        assert_eq!(verdict.is_ok(), allowed(keys), "{keys:?}");
        assert_eq!(enforce(P::AnySupported, Some(&chain)), Ok(()));
    }
}

fn warnings(log: &LogCapture) -> Vec<String> {
    log.warnings()
        .into_iter()
        .filter_map(|event| event.fields.get("message").cloned())
        .collect()
}

#[test]
fn only_the_opt_in_policy_warns_at_start_and_says_what_it_refuses() {
    let (log, _guard) = LogCapture::start();
    warn_at_start("hub", P::AnySupported);
    assert!(warnings(&log).is_empty());
    warn_at_start("hub", P::MlDsaRequired);
    let warned = warnings(&log);
    assert_eq!(warned.len(), 1, "{warned:?}");
    for part in [
        "BACnet/SC hub",
        "ml-dsa-required",
        "outside the required TLS profile",
        "are refused",
    ] {
        assert!(warned[0].contains(part), "{part}: {warned:?}");
    }
}

/// Every provider this stack builds under `ml-dsa-required` has the cut
/// lists, whatever the key-exchange policy it is asked with: the lists do
/// not depend on the pairing check having run.
#[test]
fn every_provider_under_the_policy_lists_only_ml_dsa_65_and_87() {
    for kx in Kx::ALL.iter().copied() {
        let provider = key_exchange::provider(kx, P::MlDsaRequired);
        assert_eq!(verified(&provider), (ML_DSA_ONLY.to_vec(), 2), "{kx}");
        let default = key_exchange::provider(kx, P::AnySupported);
        assert_eq!(verified(&default), verified(&key_exchange::base()), "{kx}");
    }
}
