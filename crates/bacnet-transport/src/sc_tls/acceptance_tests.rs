//! The chain acceptance verdicts (#2872): each is the TLS library's own
//! answer, so a chain the start-up check passes by its key kinds is still
//! refused when its signatures do not lead to a trusted CA.

use bacnet_test_pki::{Ca, KeyAlg, Leaf, Spec, Usage};
use rustls::pki_types::{CertificateDer, UnixTime};

use super::super::ScNodeTlsConfig;
use super::{ScChainAcceptance, ScChainRefusal};
use crate::sc::{ScAuthenticationPolicy as Policy, ScCertificateRejection as Rejection};

/// A root CA with keys of `alg`.
fn root(alg: KeyAlg) -> Ca {
    Ca::root(Spec::new().key(alg))
}

/// A leaf of `ca` with keys of `alg` and no extended key usage, so usable
/// in both roles.
fn leaf(ca: &Ca, alg: KeyAlg) -> Leaf {
    ca.leaf(Spec::names(["node"]).key(alg))
}

/// The verdicts under `policy` on `chain`, with the key of `leaf`, by an
/// end that trusts `trusted`.
fn verdicts(
    trusted: &Ca,
    chain: Vec<CertificateDer<'static>>,
    leaf: &Leaf,
    policy: Policy,
) -> ScChainAcceptance {
    ScNodeTlsConfig::from_der(vec![trusted.der()], chain, leaf.key().der())
        .expect("the files load under the default policy")
        .own_chain_acceptance(policy, UnixTime::now())
        .expect("the library builds its verifiers")
}

fn refused(found: ScChainAcceptance, by: Rejection) {
    let by = Err(ScChainRefusal::Certificate(by));
    assert_eq!((found.as_client, found.as_server), (by, by));
}

#[test]
fn a_chain_of_the_trusted_ml_dsa_ca_is_accepted_in_both_roles() {
    for alg in [KeyAlg::MlDsa65, KeyAlg::MlDsa87] {
        let ca = root(alg);
        let node = leaf(&ca, alg);
        for policy in Policy::ALL {
            let found = verdicts(&ca, node.chain(), &node, *policy);
            assert_eq!((found.as_client, found.as_server), (Ok(()), Ok(())));
        }
    }
}

/// An intermediate is verified with the leaf: the chain leads to the root
/// through it.
#[test]
fn a_chain_through_an_intermediate_is_accepted() {
    let ca = root(KeyAlg::MlDsa65);
    let issuing = ca.intermediate(Spec::new().key(KeyAlg::MlDsa65));
    let node = leaf(&issuing, KeyAlg::MlDsa65);
    assert_eq!(node.chain().len(), 2);
    let found = verdicts(&ca, node.chain(), &node, Policy::MlDsaRequired);
    assert_eq!((found.as_client, found.as_server), (Ok(()), Ok(())));
}

/// Every key here is ML-DSA-65, so the start-up check of the policy passes
/// these files; only verifying the signatures tells them apart.
#[test]
fn a_chain_of_another_ml_dsa_ca_is_refused() {
    let (site, foreign) = (root(KeyAlg::MlDsa65), root(KeyAlg::MlDsa65));
    let node = leaf(&foreign, KeyAlg::MlDsa65);
    for policy in Policy::ALL {
        refused(
            verdicts(&site, node.chain(), &node, *policy),
            Rejection::UnknownIssuer,
        );
    }
}

/// A leaf that names the trusted CA but was signed with another key, and a
/// leaf of the trusted CA with one bit of its signature changed.
#[test]
fn a_signature_that_does_not_verify_is_refused() {
    let site = root(KeyAlg::MlDsa65);
    let forged = leaf(&site.impostor(), KeyAlg::MlDsa65);
    refused(
        verdicts(&site, forged.chain(), &forged, Policy::MlDsaRequired),
        Rejection::BadSignature,
    );

    let node = leaf(&site, KeyAlg::MlDsa65);
    let mut damaged = node.der().to_vec();
    // The signature is the last element of a certificate.
    *damaged.last_mut().unwrap() ^= 1;
    refused(
        verdicts(
            &site,
            vec![CertificateDer::from(damaged)],
            &node,
            Policy::MlDsaRequired,
        ),
        Rejection::BadSignature,
    );
}

/// The policy's algorithms are the verifier's: a sound classical chain is
/// accepted under the default policy and refused under `ml-dsa-required`,
/// whatever the kind of its leaf key.
#[test]
fn a_classical_signature_is_refused_under_ml_dsa_required() {
    let site = root(KeyAlg::P256);
    for alg in [KeyAlg::P256, KeyAlg::MlDsa65] {
        let node = leaf(&site, alg);
        let found = verdicts(&site, node.chain(), &node, Policy::AnySupported);
        assert_eq!((found.as_client, found.as_server), (Ok(()), Ok(())));
        refused(
            verdicts(&site, node.chain(), &node, Policy::MlDsaRequired),
            Rejection::UnsupportedSignatureAlgorithm,
        );
    }
}

/// A classical leaf of an ML-DSA CA: every signature of the chain verifies
/// under `ml-dsa-required`, and the leaf's key still cannot sign a
/// handshake the policy's verifier takes.
#[test]
fn a_classical_leaf_key_has_no_scheme_under_ml_dsa_required() {
    let site = root(KeyAlg::MlDsa65);
    let node = leaf(&site, KeyAlg::P256);
    let found = verdicts(&site, node.chain(), &node, Policy::AnySupported);
    assert_eq!((found.as_client, found.as_server), (Ok(()), Ok(())));
    let none = Err(ScChainRefusal::NoSignatureScheme);
    let found = verdicts(&site, node.chain(), &node, Policy::MlDsaRequired);
    assert_eq!((found.as_client, found.as_server), (none, none));
}

/// The roles differ in the extended key usage alone.
#[test]
fn an_extended_key_usage_limits_the_chain_to_its_role() {
    let site = root(KeyAlg::MlDsa65);
    let spec = || Spec::names(["node"]).key(KeyAlg::MlDsa65);
    let client = site.leaf(spec().usage(Usage::ClientAuth));
    let found = verdicts(&site, client.chain(), &client, Policy::MlDsaRequired);
    assert_eq!(
        (found.as_client, found.as_server),
        (
            Ok(()),
            Err(ScChainRefusal::Certificate(Rejection::WrongPurpose))
        )
    );
    let server = site.leaf(spec().usage(Usage::ServerAuth));
    let found = verdicts(&site, server.chain(), &server, Policy::MlDsaRequired);
    assert_eq!(
        (found.as_client, found.as_server),
        (
            Err(ScChainRefusal::Certificate(Rejection::WrongPurpose)),
            Ok(())
        )
    );
}

/// The server verdict is asked with a name no certificate carries, and a
/// name mismatch counts as passing. That is sound only while the library
/// matches the name after everything else: a chain refused for another
/// reason must come back with that reason, in the server role too, though
/// its name does not match either.
#[test]
fn a_refused_chain_is_not_reported_as_a_name_mismatch() {
    let site = root(KeyAlg::MlDsa65);
    let foreign = leaf(&root(KeyAlg::MlDsa65), KeyAlg::MlDsa65);
    let expired = site.leaf(Spec::names(["node"]).key(KeyAlg::MlDsa65).expired());
    let unnamed = site.leaf(Spec::new().key(KeyAlg::MlDsa65));
    let server = |leaf: &Leaf| verdicts(&site, leaf.chain(), leaf, Policy::MlDsaRequired).as_server;
    assert_eq!(
        server(&foreign),
        Err(ScChainRefusal::Certificate(Rejection::UnknownIssuer))
    );
    assert!(matches!(
        server(&expired),
        Err(ScChainRefusal::Certificate(Rejection::Expired { .. }))
    ));
    // With no name at all the chain still passes: the name is not assessed.
    assert_eq!(server(&unnamed), Ok(()));
}

/// The time is the caller's: a chain in date now was not in date in 1970.
#[test]
fn the_verdict_is_for_the_time_asked_about() {
    let site = root(KeyAlg::MlDsa65);
    let node = site.leaf(
        Spec::names(["node"])
            .key(KeyAlg::MlDsa65)
            .valid((2020, 1, 1), (2040, 1, 1)),
    );
    let found = ScNodeTlsConfig::from_der(vec![site.der()], node.chain(), node.key().der())
        .unwrap()
        .own_chain_acceptance(
            Policy::MlDsaRequired,
            UnixTime::since_unix_epoch(std::time::Duration::from_secs(1)),
        )
        .unwrap();
    assert!(matches!(
        found.as_client,
        Err(ScChainRefusal::Certificate(Rejection::NotYetValid { .. }))
    ));
}
