//! The hub identity wrapper over the TLS library's own verifier (#2855),
//! in the stack a hub configuration installs (chain count, wrapper,
//! library verifier): a leaf that misses the name and also fails a chain
//! check gets that fault with the check off, pinned to its own key or not,
//! because the library matches the name last. And the library versions this
//! order was read from are the ones locked.

use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, GeneralSubtree, IsCa, Issuer,
    KeyPair, NameConstraints,
};
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{CertificateError, Error};

use super::*;
use crate::sc::{ScHubKeyPins, ScHubNameCheck, ScKeyExchangePolicy, ScPeerChainLimit};
use crate::sc_tls::material::Material;

struct Ca {
    params: CertificateParams,
    key: KeyPair,
    der: CertificateDer<'static>,
}

impl Ca {
    fn new(constraints: Option<NameConstraints>) -> Self {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.name_constraints = constraints;
        let key = KeyPair::generate().unwrap();
        let der = params.self_signed(&key).unwrap().der().clone();
        Self { params, key, der }
    }

    fn issuer(&self) -> Issuer<'_, &KeyPair> {
        Issuer::from_params(&self.params, &self.key)
    }
}

/// A leaf for `names`, changed by `edit`, signed by `issuer`, and its pin.
fn leaf(
    names: &[&str],
    issuer: &Issuer<'_, &KeyPair>,
    edit: impl FnOnce(&mut CertificateParams),
) -> (CertificateDer<'static>, ScKeyPin) {
    let mut params = CertificateParams::new(
        names
            .iter()
            .map(|name| name.to_string())
            .collect::<Vec<_>>(),
    )
    .unwrap();
    edit(&mut params);
    let key = KeyPair::generate().unwrap();
    let der = params.signed_by(&key, issuer).unwrap().der().clone();
    let pin = spki_pin(&der).unwrap();
    (der, pin)
}

/// The verifier stack of a configuration trusting `ca`, with `hub`
/// settings or (`None`) as a direct dial's.
fn stack(ca: &Ca, hub: Option<&HubSettings>) -> Arc<dyn ServerCertVerifier> {
    let key = KeyPair::generate().unwrap();
    let node = CertificateParams::new(vec!["node".to_string()])
        .unwrap()
        .signed_by(&key, &ca.issuer())
        .unwrap();
    let material = Material::from_der(
        vec![ca.der.clone()],
        vec![node.der().clone()],
        PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
    )
    .unwrap();
    let provider = Arc::new(super::super::key_exchange::provider(
        ScKeyExchangePolicy::default(),
    ));
    material
        .server_verifier(&provider, ScPeerChainLimit::DEFAULT, hub)
        .unwrap()
}

fn verify(
    verifier: &Arc<dyn ServerCertVerifier>,
    chain: &[CertificateDer<'static>],
    host: &str,
) -> Result<(), Error> {
    verifier
        .verify_server_cert(
            &chain[0],
            &chain[1..],
            &ServerName::try_from(host.to_owned()).unwrap(),
            &[],
            UnixTime::now(),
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

/// Each fault on a leaf for `hub.example`, dialled as `other.example`: the
/// stack with the check off, pinned to the leaf's own key or not, refuses
/// with the very error the library's verifier alone gives, which is the
/// fault and not the name.
#[test]
fn a_chain_fault_comes_before_the_name_with_the_check_off() {
    let site = Ca::new(None);
    let stranger = Ca::new(None);
    // The site CA's name, another key: the signature does not verify.
    let impostor_key = KeyPair::generate().unwrap();
    let impostor = Issuer::from_params(&site.params, &impostor_key);
    let at = |year| rcgen::date_time_ymd(year, 1, 1);
    let name = ["hub.example"];
    let faults: Vec<(&str, Vec<CertificateDer<'static>>, ScKeyPin)> = vec![
        {
            let (der, pin) = leaf(&name, &stranger.issuer(), |_| {});
            ("unknown issuer", vec![der], pin)
        },
        {
            let (der, pin) = leaf(&name, &site.issuer(), |p| {
                (p.not_before, p.not_after) = (at(2000), at(2001));
            });
            ("expired", vec![der], pin)
        },
        {
            let (der, pin) = leaf(&name, &site.issuer(), |p| {
                (p.not_before, p.not_after) = (at(2090), at(2091));
            });
            ("not yet valid", vec![der], pin)
        },
        {
            let (der, pin) = leaf(&name, &impostor, |_| {});
            ("bad signature", vec![der], pin)
        },
        {
            let (der, pin) = leaf(&name, &site.issuer(), |p| {
                p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
            });
            ("client-only EKU", vec![der], pin)
        },
        {
            let (der, pin) = leaf(&name, &site.issuer(), |p| {
                p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            });
            ("CA as leaf", vec![der], pin)
        },
        {
            let (der, pin) = leaf(&name, &site.issuer(), |_| {});
            let mut chain = vec![der];
            chain.extend((0..4).map(|_| Ca::new(None).der));
            ("over the count", chain, pin)
        },
    ];
    let plain = stack(&site, None);
    for (fault, chain, own) in faults {
        let expected = verify(&plain, &chain, "other.example").expect_err(fault);
        assert!(!is_name_verdict(&expected), "{fault}: {expected:?}");
        // With the right name the fault is the same: it is not the name.
        let named = verify(&plain, &chain, "hub.example").expect_err(fault);
        assert_eq!(format!("{named:?}"), format!("{expected:?}"), "{fault}");
        for pins in [ScHubKeyPins::default(), ScHubKeyPins::new([own]).unwrap()] {
            let relaxed = stack(&site, Some(&off(pins.clone())));
            for host in ["other.example", "hub.example"] {
                let refused = verify(&relaxed, &chain, host).expect_err(fault);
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
    let constrained = Ca::new(Some(NameConstraints {
        permitted_subtrees: Vec::new(),
        excluded_subtrees: vec![GeneralSubtree::DnsName("excluded.example".into())],
    }));
    let (der, own) = leaf(&["hub.excluded.example"], &constrained.issuer(), |_| {});
    let chain = [der];
    let plain = stack(&constrained, None);
    let expected = verify(&plain, &chain, "hub.excluded.example").unwrap_err();
    assert!(!is_name_verdict(&expected), "{expected:?}");
    for pins in [ScHubKeyPins::default(), ScHubKeyPins::new([own]).unwrap()] {
        let relaxed = stack(&constrained, Some(&off(pins)));
        for host in ["hub.excluded.example", "other.example"] {
            let refused = verify(&relaxed, &chain, host).unwrap_err();
            assert_eq!(format!("{refused:?}"), format!("{expected:?}"), "{host}");
        }
    }
    // The same CA accepts a name outside the excluded subtree, so the
    // refusal above is the constraint.
    let (der, _) = leaf(&["hub.example"], &constrained.issuer(), |_| {});
    verify(&plain, &[der], "hub.example").unwrap();
}

/// A sound leaf in the real stack, through all four settings: the check
/// decides the name, the pins decide the key, and neither touches the other.
#[test]
fn a_sound_leaf_meets_the_settings_as_designed() {
    let site = Ca::new(None);
    let (der, own) = leaf(&["hub.example"], &site.issuer(), |_| {});
    let (_, other) = leaf(&["hub.example"], &site.issuer(), |_| {});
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
        let result = verify(&stack(&site, Some(&settings)), &chain, host);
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
