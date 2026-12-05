//! `sc-check --sc-authentication`: each answer of the transport's builder
//! becomes one diagnostic, on the input and the index it names.

use bacnet_test_pki::{Ca, KeyAlg, Spec, Usage};
use bacnet_transport::sc::ScAuthenticationPolicy as Policy;

use super::*;

/// One site's files in a directory of its own.
struct Files {
    dir: tempfile::TempDir,
}

impl Files {
    /// A CA of `ca`, and a node certificate of `leaf` under it.
    fn new(ca: KeyAlg, leaf: KeyAlg) -> Self {
        let files = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let ca = Ca::root(Spec::new().key(ca));
        let leaf = ca.leaf(Spec::names(["node"]).usage(Usage::ClientAuth).key(leaf));
        files.write("ca.pem", ca.pem());
        files.write("node.pem", leaf.pem());
        files.write("node.key", leaf.key().pem());
        files
    }

    fn write(&self, name: &str, text: String) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    fn assess(&self, policy: Policy) -> Diagnostic {
        assess(
            policy,
            Some(&self.path("ca.pem")),
            &self.path("node.pem"),
            Some(&self.path("node.key")),
        )
    }
}

/// ML-DSA-65 and ML-DSA-87 files fit `ml-dsa-required`, and the notice
/// names the key-exchange policy the mode runs with.
#[test]
fn ml_dsa_files_fit_the_policy() {
    for alg in [KeyAlg::MlDsa65, KeyAlg::MlDsa87] {
        let found = Files::new(alg, alg).assess(Policy::MlDsaRequired);
        assert_eq!(
            found.code, "authentication.fits_policy",
            "{}",
            found.message
        );
        assert_eq!(found.severity, "notice");
        assert_eq!((found.role, found.index), (None, None));
        assert!(
            found
                .message
                .contains("fit the ml-dsa-required authentication policy"),
            "{}",
            found.message
        );
        assert!(
            found
                .message
                .contains("runs with --sc-key-exchange hybrid-required"),
            "{}",
            found.message
        );
    }
}

/// A file outside the policy is an error on the input the builder names:
/// the CA first, then the chain, in the order a start-up would refuse them.
#[test]
fn a_file_outside_the_policy_is_an_error_on_its_input() {
    for (ca, leaf, role, index) in [
        // A classical site: its CA is the first thing outside.
        (KeyAlg::P256, KeyAlg::P256, "peer_trust", Some(0)),
        // ML-DSA-44 is outside the policy as a classical key is.
        (KeyAlg::MlDsa44, KeyAlg::MlDsa44, "peer_trust", Some(0)),
        // An ML-DSA CA that issued a classical leaf.
        (KeyAlg::MlDsa65, KeyAlg::P256, "identity", Some(0)),
    ] {
        let found = Files::new(ca, leaf).assess(Policy::MlDsaRequired);
        assert_eq!(
            found.code, "authentication.outside_policy",
            "{ca:?} {leaf:?}"
        );
        assert_eq!(found.severity, "error");
        assert_eq!(
            (found.role, found.index),
            (Some(role), index),
            "{ca:?} {leaf:?}"
        );
        assert!(
            found
                .message
                .contains("outside the ml-dsa-required authentication policy"),
            "{}",
            found.message
        );
        assert!(
            found.message.contains("refuses to start"),
            "{}",
            found.message
        );
    }
}

/// The same classical files pass the default policy: the check is the
/// policy's, not a rule about ML-DSA.
#[test]
fn classical_files_fit_the_default_policy() {
    let found = Files::new(KeyAlg::P256, KeyAlg::P256).assess(Policy::AnySupported);
    assert_eq!(
        found.code, "authentication.fits_policy",
        "{}",
        found.message
    );
    assert!(
        !found.message.contains("--sc-key-exchange"),
        "{}",
        found.message
    );
}

/// Without the CA file or the key the policy is not checked, and that is an
/// error: a pass would cover files the check never saw.
#[test]
fn a_missing_ca_or_key_is_not_a_pass() {
    let files = Files::new(KeyAlg::MlDsa65, KeyAlg::MlDsa65);
    let (ca, cert, key) = (
        files.path("ca.pem"),
        files.path("node.pem"),
        files.path("node.key"),
    );
    for (ca, key) in [(None, Some(key.as_path())), (Some(ca.as_path()), None)] {
        let found = assess(Policy::MlDsaRequired, ca, &cert, key);
        assert_eq!(found.code, "authentication.not_assessed");
        assert_eq!(found.severity, "error");
        assert!(
            found.message.contains("--sc-ca and --sc-key"),
            "{}",
            found.message
        );
    }
}

/// Files the builder cannot load at all are not a pass either.
#[test]
fn files_that_do_not_load_are_not_a_pass() {
    let files = Files::new(KeyAlg::MlDsa65, KeyAlg::MlDsa65);
    files.write("node.key", "not a key\n".into());
    let found = files.assess(Policy::MlDsaRequired);
    assert_eq!(
        found.code, "authentication.not_assessed",
        "{}",
        found.message
    );
    assert_eq!(found.severity, "error");
    assert!(found.message.contains("do not load"), "{}", found.message);
}
