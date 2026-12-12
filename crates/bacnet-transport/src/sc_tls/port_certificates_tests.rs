//! The checks on a BACnet/SC port's written certificates (#2852, design
//! note §6.5, §6.7 and §6.9): each verdict, the rollover in both slot
//! layouts, and what the rebuilt configuration keeps and what it does not
//! share. Every certificate comes from the shared test PKI.

use std::sync::Arc;
use std::time::Duration;

use bacnet_test_pki::{Ca, Certified, KeyAlg, Leaf, Spec, Usage};
use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier};
use bacnet_types::sc_port::MAX_ERROR_DETAILS;
use rustls::pki_types::UnixTime;

use super::super::ScNodeTlsConfig;
use super::{
    ScPortCertificateFault as Fault, ScPortCertificateFile as File, ScPortCertificateUse as Use,
    ScPortCertificates,
};
use crate::sc::{
    ScAuthenticationPolicy, ScCertificateRejection as Rejection, ScHubKeyPins, ScHubNameCheck,
    ScKeyExchangePolicy, ScKeyPin, ScPeerChainLimit,
};
use crate::sc_tls::ScChainRefusal;

/// A node whose configuration trusts `ca` and runs on `leaf`.
fn running(ca: &Ca, leaf: &Leaf) -> ScNodeTlsConfig {
    ScNodeTlsConfig::from_der(vec![ca.der()], vec![leaf.der()], leaf.key().der())
        .expect("the builder's certificates load")
}

/// A site CA, a node certificate of it, and the node's configuration.
fn site() -> (Ca, Leaf, ScNodeTlsConfig) {
    let ca = Ca::new();
    let leaf = ca.leaf(Spec::names(["node"]));
    let tls = running(&ca, &leaf);
    (ca, leaf, tls)
}

fn files<'a>(operational: &'a str, issuers: [&'a str; 2]) -> ScPortCertificates<'a> {
    ScPortCertificates {
        operational: operational.as_bytes(),
        issuers: issuers.map(str::as_bytes),
    }
}

/// Both questions, as an activation asks them: the configuration that
/// would run, or the first fault.
fn checked(
    tls: &ScNodeTlsConfig,
    certificates: &ScPortCertificates<'_>,
    direct_accept: bool,
) -> Result<ScNodeTlsConfig, Fault> {
    tls.with_port_certificates(certificates)?
        .verified(direct_accept, UnixTime::now())
}

fn fault(tls: &ScNodeTlsConfig, certificates: &ScPortCertificates<'_>) -> Fault {
    checked(tls, certificates, true).expect_err("the certificates are refused")
}

/// What Command_Validation_Result would report for `fault`.
fn reported(fault: Fault) -> (ErrorCode, Option<PropertyIdentifier>) {
    let refusal = fault.refusal();
    assert_eq!(refusal.error.0, ErrorClass::SECURITY);
    assert!(
        refusal.details.chars().count() <= MAX_ERROR_DETAILS && !refusal.details.is_empty(),
        "{:?}",
        refusal.details
    );
    assert_eq!(fault.to_string(), refusal.details);
    (refusal.error.1, refusal.property)
}

const OPERATIONAL: Option<PropertyIdentifier> =
    Some(PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE);
const ISSUERS: Option<PropertyIdentifier> = Some(PropertyIdentifier::ISSUER_CERTIFICATE_FILES);

fn refused_as(role: Use, rejection: Rejection) -> Fault {
    Fault::Refused {
        role,
        refusal: ScChainRefusal::Certificate(rejection),
    }
}

#[test]
fn the_running_certificates_written_back_pass_in_either_slot() {
    let (ca, leaf, tls) = site();
    let (ca, leaf) = (ca.pem(), leaf.pem());
    for issuers in [
        [ca.as_str(), ""],
        ["", ca.as_str()],
        [ca.as_str(), ca.as_str()],
    ] {
        checked(&tls, &files(&leaf, issuers), true).expect("the same certificates pass");
    }
}

#[test]
fn a_file_that_is_not_one_certificate_is_malformed() {
    let (ca, leaf, tls) = site();
    let (ca, leaf, key) = (ca.pem(), leaf.pem(), leaf.key().pem());
    let other = Ca::new().pem();
    let two = format!("{leaf}{leaf}");
    let with_key = format!("{leaf}{key}");
    let tail = format!("{leaf}QUJD\n-----END CERTIFICATE-----\n");
    // One block of base64 that is no certificate.
    let not_der = "-----BEGIN CERTIFICATE-----\nQUJDREVG\n-----END CERTIFICATE-----\n";
    // A block whose body is cut, so its base64 or its DER ends early.
    let cut = leaf.replacen("\n", "\nAAAA\n", 1);
    for operational in [
        "", " ", "not PEM", &two, &with_key, &key, &tail, not_der, &cut,
    ] {
        let found = fault(&tls, &files(operational, [&ca, ""]));
        assert_eq!(
            found,
            Fault::Malformed {
                file: File::Operational
            },
            "{operational:?}"
        );
        assert_eq!(
            reported(found),
            (ErrorCode::CERTIFICATE_MALFORMED, OPERATIONAL)
        );
    }
    let two_cas = format!("{ca}{other}");
    for (slot, issuers) in [
        (1, [two_cas.as_str(), ""]),
        (2, [ca.as_str(), two_cas.as_str()]),
        (1, [not_der, ca.as_str()]),
        (2, [ca.as_str(), " "]),
        (2, [ca.as_str(), key.as_str()]),
    ] {
        let found = fault(&tls, &files(&leaf, issuers));
        assert_eq!(
            found,
            Fault::Malformed {
                file: File::Issuer(slot)
            },
            "{issuers:?}"
        );
        assert_eq!(reported(found), (ErrorCode::CERTIFICATE_MALFORMED, ISSUERS));
    }
}

#[test]
fn a_certificate_for_another_key_is_an_unknown_key() {
    let (ca, _, tls) = site();
    // The site's own CA issued it, for a key the device does not hold.
    let other = ca.leaf(Spec::names(["node"]));
    let found = fault(&tls, &files(&other.pem(), [&ca.pem(), ""]));
    assert_eq!(found, Fault::KeyMismatch);
    assert_eq!(
        reported(found),
        (ErrorCode::UNKNOWN_CERTIFICATE_KEY, OPERATIONAL)
    );
    // A CA certificate in the operational File is one too.
    assert_eq!(
        fault(&tls, &files(&ca.pem(), [&ca.pem(), ""])),
        Fault::KeyMismatch
    );
}

#[test]
fn no_issuer_at_all_is_invalid() {
    let (_, leaf, tls) = site();
    let found = fault(&tls, &files(&leaf.pem(), ["", ""]));
    assert_eq!(found, Fault::NoIssuer);
    assert_eq!(reported(found), (ErrorCode::CERTIFICATE_INVALID, ISSUERS));
}

#[test]
fn a_certificate_no_issuer_verifies_is_invalid() {
    let (ca, leaf, tls) = site();
    let stranger = Ca::new();
    // The issuers left would not verify the device's own certificate.
    let found = fault(&tls, &files(&leaf.pem(), [&stranger.pem(), ""]));
    assert_eq!(found, refused_as(Use::Client, Rejection::UnknownIssuer));
    assert_eq!(
        reported(found),
        (ErrorCode::CERTIFICATE_INVALID, OPERATIONAL)
    );
    // A CA with the site CA's name and another key does not either.
    let impostor = ca.impostor();
    let found = fault(&tls, &files(&leaf.pem(), ["", &impostor.pem()]));
    assert_eq!(found, refused_as(Use::Client, Rejection::BadSignature));
    assert_eq!(
        reported(found),
        (ErrorCode::CERTIFICATE_INVALID, OPERATIONAL)
    );
    // A certificate for the device's key from a CA that is in no slot.
    let own = Ca::new().certify(leaf.key(), Spec::names(["node"]));
    let found = fault(&tls, &files(&own.pem(), [&ca.pem(), ""]));
    assert_eq!(found, refused_as(Use::Client, Rejection::UnknownIssuer));
}

/// A certificate for the device's key from the site CA, as `spec` says.
fn reissued(ca: &Ca, leaf: &Leaf, spec: Spec) -> Certified {
    ca.certify(leaf.key(), spec)
}

#[test]
fn a_certificate_without_the_client_authentication_usage_is_invalid() {
    let (ca, leaf, tls) = site();
    let server_only = reissued(&ca, &leaf, Spec::names(["node"]).usage(Usage::ServerAuth));
    // Whether or not the port accepts: the hub checks it as a client's.
    for direct_accept in [false, true] {
        let found = checked(
            &tls,
            &files(&server_only.pem(), [&ca.pem(), ""]),
            direct_accept,
        )
        .expect_err("no client authentication usage");
        assert_eq!(found, refused_as(Use::Client, Rejection::WrongPurpose));
        assert_eq!(
            reported(found),
            (ErrorCode::CERTIFICATE_INVALID, OPERATIONAL)
        );
        assert!(
            found.to_string().contains("client authentication"),
            "{found}"
        );
    }
}

#[test]
fn the_server_usage_is_asked_only_of_a_port_that_accepts() {
    let (ca, leaf, tls) = site();
    let client_only = reissued(&ca, &leaf, Spec::names(["node"]).usage(Usage::ClientAuth));
    let (certificate, issuer) = (client_only.pem(), ca.pem());
    let certificates = files(&certificate, [&issuer, ""]);
    checked(&tls, &certificates, false).expect("a port that only dials needs the client usage");
    let found = checked(&tls, &certificates, true).expect_err("an accepting port needs both");
    assert_eq!(found, refused_as(Use::Server, Rejection::WrongPurpose));
    assert_eq!(
        reported(found),
        (ErrorCode::CERTIFICATE_INVALID, OPERATIONAL)
    );
    assert!(
        found.to_string().contains("server authentication"),
        "{found}"
    );

    let both = Spec::names(["node"])
        .usage(Usage::ClientAuth)
        .usage(Usage::ServerAuth);
    let both = reissued(&ca, &leaf, both);
    checked(&tls, &files(&both.pem(), [&issuer, ""]), true).expect("both usages listed");
}

#[test]
fn a_certificate_outside_its_validity_period_is_expired() {
    let (ca, leaf, tls) = site();
    for (spec, past) in [
        (Spec::names(["node"]).expired(), true),
        (Spec::names(["node"]).not_yet_valid(), false),
    ] {
        let dated = reissued(&ca, &leaf, spec);
        let found = fault(&tls, &files(&dated.pem(), [&ca.pem(), ""]));
        assert!(found.is_outside_validity(), "{found:?}");
        let Fault::Refused {
            role: Use::Client,
            refusal: ScChainRefusal::Certificate(why),
        } = found
        else {
            panic!("{found:?}")
        };
        assert_eq!(matches!(why, Rejection::Expired { .. }), past, "{why:?}");
        assert_eq!(
            reported(found),
            (ErrorCode::CERTIFICATE_EXPIRED, OPERATIONAL)
        );
    }
}

/// The date is asked at the time given, so a check can be made for the
/// moment of activation; and no other fault counts as the date alone.
#[test]
fn the_verdict_is_for_the_time_given_and_only_the_date_is_the_date() {
    let (ca, leaf, tls) = site();
    let year = Duration::from_secs(365 * 24 * 3600);
    let short = reissued(
        &ca,
        &leaf,
        Spec::names(["node"]).valid_for((2020, 1, 1), year),
    );
    let next = tls
        .with_port_certificates(&files(&short.pem(), [&ca.pem(), ""]))
        .expect("an expired certificate still decodes and matches the key");
    let at =
        |year: u64| UnixTime::since_unix_epoch(Duration::from_secs((year - 1970) * 31_557_600));
    assert_eq!(next.verdict(true, at(2020) /* mid-year */), Ok(()));
    let late = next.verdict(true, at(2022)).unwrap_err();
    assert!(late.is_outside_validity());
    let early = next.verdict(true, at(2019)).unwrap_err();
    assert!(early.is_outside_validity());

    for other in [
        Fault::KeyMismatch,
        Fault::NoIssuer,
        Fault::Configuration,
        Fault::Malformed {
            file: File::Operational,
        },
        refused_as(Use::Client, Rejection::UnknownIssuer),
        refused_as(Use::Server, Rejection::WrongPurpose),
        Fault::Refused {
            role: Use::Client,
            refusal: ScChainRefusal::NoSignatureScheme,
        },
    ] {
        assert!(!other.is_outside_validity(), "{other:?}");
        assert_ne!(
            reported(other).0,
            ErrorCode::CERTIFICATE_EXPIRED,
            "{other:?}"
        );
    }
}

/// The rollover with a free slot (Clause 19.Y's order): the new issuer
/// joins the old, then the new certificate, then the old issuer goes.
/// Every step passes, and each wrong order is refused.
#[test]
fn a_rollover_through_the_free_slot_passes_step_by_step() {
    let (old_ca, old_leaf, tls) = site();
    let new_ca = Ca::new();
    let new_leaf = new_ca.certify(old_leaf.key(), Spec::names(["node"]));
    let (old_ca, new_ca) = (old_ca.pem(), new_ca.pem());
    let (old_leaf, new_leaf) = (old_leaf.pem(), new_leaf.pem());

    // Wrong orders first: the new certificate before its issuer, and the
    // old issuer removed while the old certificate still runs.
    let found = fault(&tls, &files(&new_leaf, [&old_ca, ""]));
    assert_eq!(found, refused_as(Use::Client, Rejection::UnknownIssuer));
    let found = fault(&tls, &files(&old_leaf, ["", &new_ca]));
    assert_eq!(found, refused_as(Use::Client, Rejection::UnknownIssuer));

    let step = checked(&tls, &files(&old_leaf, [&old_ca, &new_ca]), true).expect("the new issuer");
    let step = checked(&step, &files(&new_leaf, [&old_ca, &new_ca]), true).expect("the new leaf");
    let step = checked(&step, &files(&new_leaf, ["", &new_ca]), true).expect("the old issuer goes");
    // Each step starts from the one before it, and the last trusts only
    // the new CA: the old certificate is no longer its own.
    let found = fault(&step, &files(&old_leaf, ["", &new_ca]));
    assert_eq!(found, refused_as(Use::Client, Rejection::UnknownIssuer));
}

/// A CA that is not self-signed is trust enough on its own: the TLS
/// library takes whatever certificate a slot holds as an anchor. The
/// two-activation rollover of a site whose slots hold a root and its
/// issuing CA rests on it.
#[test]
fn an_issuing_ca_alone_is_trust_enough() {
    let root = Ca::new();
    let issuing = root.intermediate(Spec::new());
    let leaf = issuing.leaf(Spec::names(["node"]));
    // The builder is given the root as trust and the issuing CA with the
    // leaf, as a site with an intermediate does below claim 24.
    let tls = ScNodeTlsConfig::from_der(vec![root.der()], leaf.chain(), leaf.key().der())
        .expect("a chain with its intermediate loads");
    let leaf_pem = leaf.pem();

    // The root alone does not verify the leaf by itself: the File holds
    // one certificate, so no intermediate is presented.
    let found = fault(&tls, &files(&leaf_pem, [&root.pem(), ""]));
    assert_eq!(found, refused_as(Use::Client, Rejection::UnknownIssuer));
    // The issuing CA alone does, and so do both slots filled.
    checked(&tls, &files(&leaf_pem, [&issuing.pem(), ""]), true).expect("the issuing CA alone");
    checked(&tls, &files(&leaf_pem, [&root.pem(), &issuing.pem()]), true).expect("both");
}

/// The rollover of a site with both slots full, a root and its issuing CA,
/// in two activations: the root's slot takes the new issuing CA while the
/// old one still verifies the running certificate; then the new
/// certificate, after which the old issuing CA's slot is free.
#[test]
fn a_rollover_with_both_slots_full_takes_two_activations() {
    let root = Ca::new();
    let old_issuing = root.intermediate(Spec::new());
    let old_leaf = old_issuing.leaf(Spec::names(["node"]));
    let new_issuing = Ca::new().intermediate(Spec::new());
    let new_leaf = new_issuing.certify(old_leaf.key(), Spec::names(["node"]));
    let tls = ScNodeTlsConfig::from_der(
        vec![old_issuing.der()],
        vec![old_leaf.der()],
        old_leaf.key().der(),
    )
    .expect("the running configuration");
    let (root, old_issuing, new_issuing) = (root.pem(), old_issuing.pem(), new_issuing.pem());
    let (old_leaf, new_leaf) = (old_leaf.pem(), new_leaf.pem());

    let start = checked(&tls, &files(&old_leaf, [&root, &old_issuing]), true).expect("as it runs");
    // Replacing the issuing CA's slot instead would strand the certificate.
    let found = fault(&start, &files(&old_leaf, [&root, &new_issuing]));
    assert_eq!(found, refused_as(Use::Client, Rejection::UnknownIssuer));
    // First activation: the root's slot takes the new issuing CA.
    let first = checked(
        &start,
        &files(&old_leaf, [&new_issuing, &old_issuing]),
        true,
    )
    .expect("the root's slot takes the new issuing CA");
    // Second: the new certificate, and the old issuing CA's slot is free.
    let second = checked(
        &first,
        &files(&new_leaf, [&new_issuing, &old_issuing]),
        true,
    )
    .expect("the new certificate");
    checked(&second, &files(&new_leaf, [&new_issuing, ""]), true).expect("the old slot freed");
}

/// The rebuilt configuration keeps every setting of the one it came from,
/// in whatever order they were set: one that dropped the hub key pins or
/// the name check would fail open.
#[test]
fn every_setting_carries_over() {
    let (_, leaf, tls) = site();
    let pin = ScKeyPin::from_sha256([0xAB; 32]);
    let tls = tls
        .with_hub_key_pins(ScHubKeyPins::new([pin]).unwrap())
        .unwrap()
        .with_hub_name_check(ScHubNameCheck::Off)
        .unwrap()
        .with_peer_chain_limit(ScPeerChainLimit::new(2).unwrap())
        .unwrap()
        .with_key_exchange_policy(ScKeyExchangePolicy::HybridRequired)
        .unwrap();
    let new_ca = Ca::new();
    let new_leaf = new_ca.certify(leaf.key(), Spec::names(["node"]));
    let next = checked(&tls, &files(&new_leaf.pem(), [&new_ca.pem(), ""]), true).unwrap();
    assert_eq!(next.settings(), tls.settings());
    assert_eq!(next.hub_key_pins(), tls.hub_key_pins());
    assert_eq!(next.hub_name_check(), ScHubNameCheck::Off);
    assert_eq!(next.peer_chain_limit(), ScPeerChainLimit::new(2).unwrap());
    assert_eq!(
        next.key_exchange_policy(),
        ScKeyExchangePolicy::HybridRequired
    );
}

/// The rebuilt configuration holds the same key object, the new
/// certificate alone as its chain and only the new issuers as trust; the
/// running one is not changed; and no TLS configuration is shared, so no
/// session cache is.
#[test]
fn the_rebuilt_configuration_is_new_around_the_same_key() {
    let (_, leaf, tls) = site();
    let new_ca = Ca::new();
    let new_leaf = new_ca.certify(leaf.key(), Spec::names(["node"]));
    let next = checked(&tls, &files(&new_leaf.pem(), [&new_ca.pem(), ""]), true).unwrap();

    let (was, now) = (tls.material(), next.material());
    assert!(
        Arc::ptr_eq(&was.certified.key, &now.certified.key),
        "the held key, not a copy"
    );
    assert_eq!(now.certified.cert, [new_leaf.der()]);
    assert_eq!(was.certified.cert, [leaf.der()]);
    assert_eq!(now.roots.len(), 1);
    let subjects = |roots: &rustls::RootCertStore| -> Vec<Vec<u8>> {
        (roots.subjects().iter())
            .map(|subject| subject.as_ref().to_vec())
            .collect()
    };
    assert_ne!(subjects(&now.roots), subjects(&was.roots));

    for (old, new) in [
        (&tls.clients().hub, &next.clients().hub),
        (&tls.clients().direct, &next.clients().direct),
    ] {
        assert!(!Arc::ptr_eq(old, new), "a client configuration is shared");
    }
    assert!(!Arc::ptr_eq(tls.server().main(), next.server().main()));
    // The same certificates checked twice give two configurations too:
    // every check starts sessions afresh.
    let again = checked(&tls, &files(&new_leaf.pem(), [&new_ca.pem(), ""]), true).unwrap();
    assert!(!Arc::ptr_eq(&again.clients().hub, &next.clients().hub));
}

/// Under `ml-dsa-required` the policy takes part: a classical issuer or a
/// classical certificate is refused with the policy named, and an ML-DSA
/// site rolls over as any other.
#[test]
fn the_authentication_policy_takes_part() {
    let ml_dsa = |ca: &Ca| ca.pem();
    let ca = Ca::root(Spec::new().key(KeyAlg::MlDsa65));
    let leaf = ca.leaf(Spec::names(["node"]).key(KeyAlg::MlDsa65));
    let tls = running(&ca, &leaf)
        .with_key_exchange_policy(ScKeyExchangePolicy::HybridRequired)
        .unwrap()
        .with_authentication_policy(ScAuthenticationPolicy::MlDsaRequired)
        .unwrap();
    let policy = ScAuthenticationPolicy::MlDsaRequired;

    let new_ca = Ca::root(Spec::new().key(KeyAlg::MlDsa87));
    let new_leaf = new_ca.certify(leaf.key(), Spec::names(["node"]));
    let next = checked(
        &tls,
        &files(&new_leaf.pem(), [&ml_dsa(&ca), &ml_dsa(&new_ca)]),
        true,
    )
    .expect("an ML-DSA rollover");
    assert_eq!(next.authentication_policy(), policy);

    // A classical CA in the second slot, beside the ML-DSA one.
    let classical = Ca::new();
    let found = fault(&tls, &files(&leaf.pem(), [&ml_dsa(&ca), &classical.pem()]));
    assert_eq!(
        found,
        Fault::Policy {
            policy,
            file: Some(File::Issuer(2))
        }
    );
    assert_eq!(reported(found), (ErrorCode::CERTIFICATE_INVALID, ISSUERS));
    assert!(found.to_string().contains("ml-dsa-required"), "{found}");
    // The same CA alone in the second slot: the slot is still named.
    let found = fault(&tls, &files(&leaf.pem(), ["", &classical.pem()]));
    assert_eq!(
        found,
        Fault::Policy {
            policy,
            file: Some(File::Issuer(2))
        }
    );

    // A certificate a classical CA signed for the device's ML-DSA key.
    let signed_classically = classical.certify(leaf.key(), Spec::names(["node"]));
    let found = fault(&tls, &files(&signed_classically.pem(), [&ml_dsa(&ca), ""]));
    assert_eq!(
        found,
        Fault::Policy {
            policy,
            file: Some(File::Operational)
        }
    );
    assert_eq!(
        reported(found),
        (ErrorCode::CERTIFICATE_INVALID, OPERATIONAL)
    );
}

/// A fault says which File, never what was in it: no octet of a
/// certificate or of the key reaches its text.
#[test]
fn a_fault_carries_no_certificate_or_key_text() {
    let (ca, leaf, tls) = site();
    let with_key = format!("{}{}", leaf.pem(), leaf.key().pem());
    let found = fault(&tls, &files(&with_key, [&ca.pem(), ""]));
    let text = format!("{found} {found:?} {:?}", found.refusal());
    let key_line = leaf.key().pem().lines().nth(1).unwrap().to_owned();
    let certificate_line = leaf.pem().lines().nth(1).unwrap().to_owned();
    assert!(
        !text.contains(&key_line) && !text.contains(&certificate_line),
        "{text}"
    );
    assert!(!text.contains("PRIVATE"), "{text}");
}

fn year(year: u64) -> UnixTime {
    UnixTime::since_unix_epoch(Duration::from_secs((year - 1970) * 31_557_600))
}

/// A candidate gives up its configuration only through the verdict:
/// `verified` hands it out exactly when the verdict passes, in the roles
/// the port needs, and returns the verdict's own fault otherwise. (That a
/// candidate is not itself a configuration, and has no accessor to one, is
/// the type's: `with_port_certificates` documents it with a doctest that
/// must not compile.)
#[test]
fn a_configuration_comes_only_through_the_verdict() {
    let (ca, leaf, tls) = site();
    let other = Ca::new();
    let client_only = reissued(&ca, &leaf, Spec::names(["node"]).usage(Usage::ClientAuth));
    let short = reissued(
        &ca,
        &leaf,
        Spec::names(["node"]).valid_for((2020, 1, 1), Duration::from_secs(365 * 24 * 3600)),
    );
    let (ca, other) = (ca.pem(), other.pem());
    let now = UnixTime::now();
    // (operational, issuer, accepts, at): each a different verdict.
    let cases = [
        (leaf.pem(), &ca, true, now),
        (leaf.pem(), &other, false, now),
        (client_only.pem(), &ca, true, now),
        (client_only.pem(), &ca, false, now),
        (short.pem(), &ca, true, year(2020)),
        (short.pem(), &ca, true, now),
    ];
    let mut passed = 0;
    for (operational, issuer, accepts, at) in cases {
        let candidate = || {
            tls.with_port_certificates(&files(&operational, [issuer, ""]))
                .expect("one certificate each, for the held key")
        };
        let verdict = candidate().verdict(accepts, at);
        let verified = candidate().verified(accepts, at);
        assert_eq!(verified.as_ref().err(), verdict.as_ref().err());
        passed += usize::from(verified.is_ok());
    }
    assert_eq!(
        passed, 3,
        "the sound set, the client-only port, the year it was valid in"
    );
}

/// The start's way: a certificate whose only fault is its date comes up,
/// with the fault to log; every other fault refuses, as an activation
/// would, in either role the port needs.
#[test]
fn a_start_takes_a_date_fault_and_no_other() {
    let (ca, leaf, tls) = site();
    let other = Ca::new().pem();
    let now = UnixTime::now();
    let candidate = |operational: &str, issuer: &str| {
        tls.with_port_certificates(&files(operational, [issuer, ""]))
            .expect("one certificate each, for the held key")
    };

    // Sound: no fault to log.
    let (_, logged) = candidate(&leaf.pem(), &ca.pem())
        .verified_or_outside_validity(true, now)
        .expect("a sound set starts");
    assert_eq!(logged, None);

    // Expired, and not yet valid: starts, and says so. An activation
    // refuses the same candidate.
    for spec in [
        Spec::names(["node"]).expired(),
        Spec::names(["node"]).not_yet_valid(),
    ] {
        let dated = reissued(&ca, &leaf, spec).pem();
        let (_, logged) = candidate(&dated, &ca.pem())
            .verified_or_outside_validity(true, now)
            .expect("the date alone does not refuse a start");
        let logged = logged.expect("the date fault is handed back");
        assert!(logged.is_outside_validity(), "{logged:?}");
        assert_eq!(
            candidate(&dated, &ca.pem()).verified(true, now).err(),
            Some(logged)
        );
    }

    // Any other fault refuses the start with that fault.
    let unknown = candidate(&leaf.pem(), &other)
        .verified_or_outside_validity(false, now)
        .expect_err("no issuer verifies it");
    assert_eq!(unknown, refused_as(Use::Client, Rejection::UnknownIssuer));
    let client_only = reissued(&ca, &leaf, Spec::names(["node"]).usage(Usage::ClientAuth)).pem();
    let usage = candidate(&client_only, &ca.pem())
        .verified_or_outside_validity(true, now)
        .expect_err("a port that accepts needs the server usage");
    assert_eq!(usage, refused_as(Use::Server, Rejection::WrongPurpose));
    candidate(&client_only, &ca.pem())
        .verified_or_outside_validity(false, now)
        .expect("a port that does not accept is not asked");
}

/// The certificates are public, but kilobytes of PEM do not belong in a
/// log line: `Debug` gives lengths. A candidate's names nothing.
#[test]
fn debug_output_gives_lengths_not_certificates() {
    let (ca, leaf, tls) = site();
    let (ca, leaf) = (ca.pem(), leaf.pem());
    let written = files(&leaf, [&ca, ""]);
    let text = format!("{written:?} {written:#?}");
    let line = leaf.lines().nth(1).unwrap();
    assert!(!text.contains(line) && !text.contains("BEGIN"), "{text}");
    assert_eq!(
        format!("{written:?}"),
        format!(
            "ScPortCertificates {{ operational_octets: {}, issuer_octets: [{}, 0] }}",
            leaf.len(),
            ca.len()
        )
    );
    let candidate = tls.with_port_certificates(&written).unwrap();
    assert_eq!(
        format!("{candidate:?}"),
        "ScPortCertificateCandidate { .. }"
    );
}
