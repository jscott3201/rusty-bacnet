//! The hub identity wrapper over the TLS library's own verifier (#2855),
//! in the stack a hub configuration installs (chain count, wrapper,
//! library verifier): a leaf that misses the name and also fails a chain
//! check gets that fault with the check off, pinned to its own key or not,
//! because the library matches the name last. And the library versions this
//! order was read from are the ones locked.

use bacnet_test_pki::{Ca, Spec, Usage};
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, Error, OtherError};

use super::*;
use crate::sc::{ScHubKeyPins, ScHubNameCheck, ScKeyExchangePolicy, ScPeerChainLimit};
use crate::sc_tls::chain_limit;
use crate::sc_tls::material::Material;

/// A leaf `ca` issues from `spec`, and its pin.
fn leaf(ca: &Ca, spec: Spec) -> (CertificateDer<'static>, ScKeyPin) {
    let der = ca.leaf(spec).der();
    let pin = spki_pin(&der).unwrap();
    (der, pin)
}

/// The verifier stack of a configuration trusting `ca`, with `hub`
/// settings or (`None`) as a direct dial's.
fn stack(ca: &Ca, hub: Option<&HubSettings>) -> Arc<dyn ServerCertVerifier> {
    let node = ca.leaf(Spec::names(["node"]));
    let material = Material::from_der(vec![ca.der()], node.chain(), node.key().der()).unwrap();
    let provider = Arc::new(super::super::key_exchange::provider(
        ScKeyExchangePolicy::default(),
        crate::sc::ScAuthenticationPolicy::default(),
    ));
    material
        .server_verifier(&provider, ScPeerChainLimit::DEFAULT, hub)
        .unwrap()
}

/// Verifies `chain` for `host` at `now`. A test that compares two refusals
/// passes one moment to both: an expiry or not-yet-valid error carries the
/// time it was checked at, so two clock reads a second apart differ.
fn verify(
    verifier: &Arc<dyn ServerCertVerifier>,
    chain: &[CertificateDer<'static>],
    host: &str,
    now: UnixTime,
) -> Result<(), Error> {
    verifier
        .verify_server_cert(
            &chain[0],
            &chain[1..],
            &ServerName::try_from(host.to_owned()).unwrap(),
            &[],
            now,
        )
        .map(drop)
}

fn is_name_verdict(error: &Error) -> bool {
    matches!(
        error,
        Error::InvalidCertificate(
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }
        )
    )
}

fn off(pins: ScHubKeyPins) -> HubSettings {
    HubSettings {
        name_check: ScHubNameCheck::Off,
        pins,
    }
}

/// The certificate error the library's verdict carries, or a panic.
fn certificate_error(error: &Error) -> &CertificateError {
    match error {
        Error::InvalidCertificate(problem) => problem,
        other => panic!("not a certificate error: {other:?}"),
    }
}

/// The webpki error a verdict carries when the TLS library has no variant
/// of its own for it.
fn webpki_error(problem: &CertificateError) -> Option<&webpki::Error> {
    match problem {
        CertificateError::Other(OtherError(other)) => other.downcast_ref::<webpki::Error>(),
        _ => None,
    }
}

/// Each fault on a leaf for `hub.example`, dialled as `other.example`: the
/// stack with the check off, pinned to the leaf's own key or not, refuses
/// with the very error the library's verifier alone gives, which is the
/// fault's own and not the name.
#[test]
fn a_chain_fault_comes_before_the_name_with_the_check_off() {
    type Kind = fn(&CertificateError) -> bool;
    let site = Ca::new();
    // Another CA, with a subject of its own.
    let stranger = Ca::new();
    // The site CA's name, another key: the signature does not verify.
    let impostor = site.impostor();
    let name = || Spec::names(["hub.example"]);
    let faults: Vec<(&str, Vec<CertificateDer<'static>>, ScKeyPin, Kind)> = vec![
        {
            let (der, pin) = leaf(&stranger, name());
            ("unknown issuer", vec![der], pin, |e| {
                matches!(e, CertificateError::UnknownIssuer)
            })
        },
        {
            let (der, pin) = leaf(&site, name().expired());
            ("expired", vec![der], pin, |e| {
                matches!(
                    e,
                    CertificateError::Expired | CertificateError::ExpiredContext { .. }
                )
            })
        },
        {
            let (der, pin) = leaf(&site, name().not_yet_valid());
            ("not yet valid", vec![der], pin, |e| {
                matches!(
                    e,
                    CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. }
                )
            })
        },
        {
            let (der, pin) = leaf(&impostor, name());
            ("bad signature", vec![der], pin, |e| {
                matches!(e, CertificateError::BadSignature)
            })
        },
        {
            let (der, pin) = leaf(&site, name().usage(Usage::ClientAuth));
            ("client-only EKU", vec![der], pin, |e| {
                matches!(
                    e,
                    CertificateError::InvalidPurpose
                        | CertificateError::InvalidPurposeContext { .. }
                )
            })
        },
        {
            let (der, pin) = leaf(&site, name().marked_ca());
            ("CA as leaf", vec![der], pin, |e| {
                matches!(webpki_error(e), Some(webpki::Error::CaUsedAsEndEntity))
            })
        },
        {
            let (der, pin) = leaf(&site, name());
            let mut chain = vec![der];
            chain.extend((0..4).map(|_| Ca::new().der()));
            ("over the count", chain, pin, |e| {
                chain_limit::of_certificate_error(e).is_some()
            })
        },
    ];
    let plain = stack(&site, None);
    let now = UnixTime::now();
    for (fault, chain, own, kind) in faults {
        let expected = verify(&plain, &chain, "other.example", now).expect_err(fault);
        assert!(!is_name_verdict(&expected), "{fault}: {expected:?}");
        // The fault's own error, not some other refusal of the chain.
        assert!(kind(certificate_error(&expected)), "{fault}: {expected:?}");
        // With the right name the fault is the same: it is not the name.
        let named = verify(&plain, &chain, "hub.example", now).expect_err(fault);
        assert_eq!(format!("{named:?}"), format!("{expected:?}"), "{fault}");
        for pins in [ScHubKeyPins::default(), ScHubKeyPins::new([own]).unwrap()] {
            let relaxed = stack(&site, Some(&off(pins.clone())));
            for host in ["other.example", "hub.example"] {
                let refused = verify(&relaxed, &chain, host, now).expect_err(fault);
                assert_eq!(
                    format!("{refused:?}"),
                    format!("{expected:?}"),
                    "{fault} ({} pins, {host})",
                    pins.len()
                );
            }
        }
    }
}

/// A CA whose name constraints exclude the hub's name: the leaf is refused
/// for the constraint with the check off, pinned or not, whether the URL
/// dials that name or another.
#[test]
fn a_name_constraint_still_refuses_with_the_check_off() {
    let constrained = Ca::root(Spec::new().excluding_dns("excluded.example"));
    let (der, own) = leaf(&constrained, Spec::names(["hub.excluded.example"]));
    let chain = [der];
    let plain = stack(&constrained, None);
    let now = UnixTime::now();
    let expected = verify(&plain, &chain, "hub.excluded.example", now).unwrap_err();
    assert!(!is_name_verdict(&expected), "{expected:?}");
    assert!(
        matches!(
            webpki_error(certificate_error(&expected)),
            Some(webpki::Error::NameConstraintViolation)
        ),
        "{expected:?}"
    );
    for pins in [ScHubKeyPins::default(), ScHubKeyPins::new([own]).unwrap()] {
        let relaxed = stack(&constrained, Some(&off(pins)));
        for host in ["hub.excluded.example", "other.example"] {
            let refused = verify(&relaxed, &chain, host, now).unwrap_err();
            assert_eq!(format!("{refused:?}"), format!("{expected:?}"), "{host}");
        }
    }
    // The same CA accepts a name outside the excluded subtree, so the
    // refusal above is the constraint.
    let (der, _) = leaf(&constrained, Spec::names(["hub.example"]));
    verify(&plain, &[der], "hub.example", UnixTime::now()).unwrap();
}

/// A sound leaf in the real stack, through all four settings: the check
/// decides the name, the pins decide the key, and neither touches the other.
#[test]
fn a_sound_leaf_meets_the_settings_as_designed() {
    let site = Ca::new();
    let (der, own) = leaf(&site, Spec::names(["hub.example"]));
    let (_, other) = leaf(&site, Spec::names(["hub.example"]));
    let chain = [der];
    for (check, pins, host, accepted) in [
        (ScHubNameCheck::Required, vec![], "hub.example", true),
        (ScHubNameCheck::Required, vec![], "other.example", false),
        (ScHubNameCheck::Off, vec![], "other.example", true),
        (ScHubNameCheck::Required, vec![own], "hub.example", true),
        (ScHubNameCheck::Required, vec![other], "hub.example", false),
        (ScHubNameCheck::Off, vec![own], "other.example", true),
        (ScHubNameCheck::Off, vec![other], "other.example", false),
    ] {
        let settings = HubSettings {
            name_check: check,
            pins: ScHubKeyPins::new(pins.clone()).unwrap(),
        };
        let result = verify(
            &stack(&site, Some(&settings)),
            &chain,
            host,
            UnixTime::now(),
        );
        assert_eq!(
            result.is_ok(),
            accepted,
            "{check} {pins:?} {host}: {result:?}"
        );
    }
}

/// The versions the check order above was read from (#2855). An upgrade of
/// either library fails here until the checklist in `hub_identity`'s module
/// documentation is worked through again: the name still matched last,
/// webpki's `CertNotValidForName` still built only by its DNS and IP name
/// matching, rustls's `pki_error` still mapping only that error to the two
/// name variants, and these tests passing. Then update the versions here.
#[test]
fn the_reviewed_tls_library_versions_are_the_ones_locked() {
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock"))
        .expect("the workspace's Cargo.lock");
    let versions = |name: &str| -> Vec<String> {
        let header = format!("name = \"{name}\"");
        let mut lines = lock.lines();
        let mut found = Vec::new();
        while let Some(line) = lines.next() {
            if line == header {
                let version = lines.next().unwrap_or_default();
                found.push(
                    version
                        .trim_start_matches("version = ")
                        .trim_matches('"')
                        .to_owned(),
                );
            }
        }
        found
    };
    assert_eq!(versions("rustls"), ["0.23.47"]);
    assert_eq!(versions("rustls-webpki"), ["0.103.17"]);
}
