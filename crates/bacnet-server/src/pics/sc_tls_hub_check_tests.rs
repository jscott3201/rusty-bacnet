//! A node's hub check in the PICS (#2855): read back from the node
//! configuration, two rows (the host-name check, and a count of key pins
//! that never shows a pin), a sentence when the check is off, and none of
//! it for a declaration without a check, as a hub's own is.

use bacnet_transport::sc::{
    ScHubCheck, ScHubKeyPins, ScHubNameCheck, ScKeyExchangePolicy as Policy, ScKeyPin,
    ScTlsAlgorithms,
};

use super::{declared, pics, pics_of, with_key};
use crate::pics::PicsScTls;
use crate::pics::sc_tls::hub_note;

const ON: &str = "on (an addition to Annex AB.7.4)";

/// A set of `count` distinct pins.
fn pin_set(count: u8) -> ScHubKeyPins {
    ScHubKeyPins::new((0..count).map(|n| ScKeyPin::from_sha256([n; 32]))).unwrap()
}

fn node(check: ScHubNameCheck, pins: u8) -> ScTlsAlgorithms {
    with_key(&rcgen::PKCS_ECDSA_P256_SHA256).with_hub_check(ScHubCheck::new(check, &pin_set(pins)))
}

#[test]
fn the_node_configuration_reads_back_its_hub_check() {
    use bacnet_transport::sc_tls::ScNodeTlsConfig;
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let leaf = rcgen::CertificateParams::new(vec!["node".into()])
        .unwrap()
        .signed_by(&leaf_key, &rcgen::Issuer::from_params(&ca_params, &ca_key))
        .unwrap();
    let built = ScNodeTlsConfig::from_der(
        vec![ca.der().clone()],
        vec![leaf.der().clone()],
        tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into(),
    )
    .unwrap();
    assert_eq!(
        built.algorithms().hub_check(),
        Some(ScHubCheck::new(ScHubNameCheck::Required, &pin_set(0)))
    );
    let pins = ScHubKeyPins::new([ScKeyPin::from_sha256([0xab; 32])]).unwrap();
    let relaxed = built
        .with_hub_name_check(ScHubNameCheck::Off)
        .unwrap()
        .with_hub_key_pins(pins.clone())
        .unwrap();
    assert_eq!(
        relaxed.algorithms().hub_check(),
        Some(ScHubCheck::new(ScHubNameCheck::Off, &pins))
    );
}

#[test]
fn the_check_and_a_count_of_pins_are_declared() {
    for (check, pins, row, sentence) in [
        (ScHubNameCheck::Required, 0, ON, None),
        (ScHubNameCheck::Required, 1, ON, None),
        (
            ScHubNameCheck::Off,
            0,
            "off",
            Some(
                "The hub host-name check is off and no hub key is pinned: a hub certificate \
                 from a trusted CA is accepted whatever host it names.",
            ),
        ),
        (
            ScHubNameCheck::Off,
            3,
            "off",
            Some(
                "The hub host-name check is off: a hub certificate from a trusted CA is \
                 accepted whatever host it names, when its key matches one of the hub key \
                 pins.",
            ),
        ),
    ] {
        let tls = node(check, pins);
        let pics = pics(tls.clone());
        let text = pics.generate_text();
        let markdown = pics.generate_markdown();
        assert_eq!(declared(&text, "Hub host-name check"), row);
        assert_eq!(declared(&text, "Hub key pins"), pins.to_string());
        assert!(markdown.contains(&format!("| Hub host-name check | {row} |\n")));
        assert!(markdown.contains(&format!("| Hub key pins | {pins} |\n")));
        assert_eq!(hub_note(&tls), sentence);
        if let Some(sentence) = sentence {
            assert!(text.contains(sentence) && markdown.contains(sentence));
        }
    }
}

#[test]
fn no_check_declared_prints_no_rows() {
    let hub = ScTlsAlgorithms::for_policy(Policy::PreferHybrid);
    let text = pics_of(PicsScTls {
        hub: Some(hub.clone()),
        ..PicsScTls::default()
    })
    .generate_text();
    assert!(
        !text.contains("Hub host-name check") && !text.contains("Hub key pins"),
        "{text}"
    );
    assert_eq!(hub_note(&hub), None);
}

#[test]
fn a_running_servers_different_check_is_named() {
    let mut given = PicsScTls {
        node: Some(node(ScHubNameCheck::Required, 0)),
        ..PicsScTls::default()
    };
    let refused = given
        .declare_running_node(&node(ScHubNameCheck::Off, 2))
        .unwrap_err();
    assert_eq!(
        refused.differences(),
        [
            "the hub check (declared name check required, no key pins, running name check off, 2 \
          key pins)"
        ]
    );
    let mut undeclared = PicsScTls {
        node: Some(ScTlsAlgorithms::for_policy(Policy::PreferHybrid)),
        ..PicsScTls::default()
    };
    let running = ScTlsAlgorithms::for_policy(Policy::PreferHybrid)
        .with_hub_check(ScHubCheck::new(ScHubNameCheck::Required, &pin_set(1)));
    let refused = undeclared.declare_running_node(&running).unwrap_err();
    assert_eq!(
        refused.differences(),
        ["the hub check (declared none, running name check required, 1 key pin)"]
    );
}
