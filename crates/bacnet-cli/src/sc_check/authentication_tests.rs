//! `sc-check --sc-authentication`: the builder's answer becomes one
//! diagnostic, on the input and the index it names, and the TLS library's
//! verdict on the chain becomes the acceptance row beside it.

use bacnet_test_pki::{Ca, KeyAlg, Leaf, Spec, Usage};
use bacnet_transport::sc::ScAuthenticationPolicy as Policy;
use bacnet_transport::sc_tls::inspection::inspect_sc_pem_files;

use super::*;

/// One site's files in a directory of its own.
struct Files {
    dir: tempfile::TempDir,
}

impl Files {
    /// A CA of `ca`, and a node certificate of `leaf` under it with no
    /// extended key usage, so usable in both roles.
    fn new(ca: KeyAlg, leaf: KeyAlg) -> Self {
        let ca = Ca::root(Spec::new().key(ca));
        let leaf = ca.leaf(Spec::names(["node"]).key(leaf));
        Self::of(&ca, &leaf)
    }

    /// The certificate of `trusted` as the CA file, and `leaf` with its key.
    fn of(trusted: &Ca, leaf: &Leaf) -> Self {
        let files = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        files.write("ca.pem", trusted.pem());
        files.write("node.pem", leaf.chain_pem());
        files.write("node.key", leaf.key().pem());
        files
    }

    fn write(&self, name: &str, text: String) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    fn assess(&self, policy: Policy) -> Vec<Diagnostic> {
        assess_paths(
            policy,
            Some(&self.path("ca.pem")),
            &self.path("node.pem"),
            Some(&self.path("node.key")),
        )
    }
}

/// [`assess`] with the inventory of the same certificates.
fn assess_paths(
    policy: Policy,
    ca: Option<&std::path::Path>,
    cert: &std::path::Path,
    key: Option<&std::path::Path>,
) -> Vec<Diagnostic> {
    let report = inspect_sc_pem_files(cert, ca, None, None).unwrap();
    assess(policy, ca, cert, key, &report)
}

/// The codes of `found`, in order, without the area.
fn codes(found: &[Diagnostic]) -> Vec<&str> {
    found
        .iter()
        .map(|diagnostic| diagnostic.code.strip_prefix("authentication.").unwrap())
        .collect()
}

/// `der` as one PEM certificate.
fn pem(der: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::from("-----BEGIN CERTIFICATE-----\n");
    for group in der.chunks(3) {
        let bits = group
            .iter()
            .fold(0_u32, |bits, byte| (bits << 8) | u32::from(*byte))
            << (8 * (3 - group.len()));
        for place in 0..4 {
            if place <= group.len() {
                text.push(LETTERS[(bits >> (18 - 6 * place)) as usize & 63] as char);
            } else {
                text.push('=');
            }
        }
    }
    text.push_str("\n-----END CERTIFICATE-----\n");
    text
}

/// ML-DSA-65 and ML-DSA-87 files fit `ml-dsa-required`, the notice names
/// the key-exchange policy the mode runs with, and the chain is accepted.
#[test]
fn a_good_ml_dsa_set_fits_the_policy_and_is_accepted() {
    for alg in [KeyAlg::MlDsa65, KeyAlg::MlDsa87] {
        let found = Files::new(alg, alg).assess(Policy::MlDsaRequired);
        assert_eq!(codes(&found), ["fits_policy", "accepted"]);
        let (fits, accepted) = (&found[0], &found[1]);
        assert_eq!(fits.severity, "notice");
        assert_eq!((fits.role, fits.index), (None, None));
        assert!(
            fits.message
                .contains("the kinds the ml-dsa-required authentication policy takes"),
            "{}",
            fits.message
        );
        assert!(
            fits.message
                .contains("runs with --sc-key-exchange hybrid-required"),
            "{}",
            fits.message
        );
        assert_eq!(accepted.severity, "notice");
        assert_eq!((accepted.role, accepted.index), (Some("identity"), None));
        for words in [
            "signature algorithms of ml-dsa-required",
            "as a client certificate",
            "as a server certificate",
            "what the real peer trusts",
        ] {
            assert!(accepted.message.contains(words), "{}", accepted.message);
        }
    }
}

/// Every key here is ML-DSA-65, so the builder passes the files: only the
/// library's verifier tells the site's CA from another.
#[test]
fn a_leaf_of_another_ml_dsa_ca_is_not_accepted() {
    let site = Ca::root(Spec::new().key(KeyAlg::MlDsa65));
    let foreign = Ca::root(Spec::new().key(KeyAlg::MlDsa65));
    let leaf = foreign.leaf(Spec::names(["node"]).key(KeyAlg::MlDsa65));
    let found = Files::of(&site, &leaf).assess(Policy::MlDsaRequired);
    assert_eq!(codes(&found), ["fits_policy", "not_accepted"]);
    let refused = &found[1];
    assert_eq!(refused.severity, "error");
    assert_eq!((refused.role, refused.index), (Some("identity"), None));
    assert!(
        refused.message.contains("refuses the chain in --sc-cert")
            && refused.message.contains("no CA in --sc-ca issued it"),
        "{}",
        refused.message
    );
}

/// A leaf of the site's CA with one bit of its signature changed, and a
/// leaf that names the site's CA but was signed with another key.
#[test]
fn a_leaf_whose_signature_does_not_verify_is_not_accepted() {
    let site = Ca::root(Spec::new().key(KeyAlg::MlDsa65));
    let leaf = site.leaf(Spec::names(["node"]).key(KeyAlg::MlDsa65));
    let damaged = Files::of(&site, &leaf);
    let mut der = leaf.der().to_vec();
    *der.last_mut().unwrap() ^= 1;
    damaged.write("node.pem", pem(&der));

    let forged = site
        .impostor()
        .leaf(Spec::names(["node"]).key(KeyAlg::MlDsa65));
    for files in [damaged, Files::of(&site, &forged)] {
        let found = files.assess(Policy::MlDsaRequired);
        assert_eq!(codes(&found), ["fits_policy", "not_accepted"]);
        assert_eq!(found[1].severity, "error");
        assert!(
            found[1]
                .message
                .contains("a signature in it does not verify"),
            "{}",
            found[1].message
        );
    }
}

/// A classical set under `ml-dsa-required` is outside the policy and not
/// accepted; under the default policy the same files fit and are accepted.
#[test]
fn a_classical_set_is_accepted_under_the_default_policy_alone() {
    let files = Files::new(KeyAlg::P256, KeyAlg::P256);
    let found = files.assess(Policy::MlDsaRequired);
    assert_eq!(codes(&found), ["outside_policy", "not_accepted"]);
    assert_eq!(found[1].severity, "error");
    assert!(
        found[1]
            .message
            .contains("signed with an algorithm ml-dsa-required does not verify"),
        "{}",
        found[1].message
    );

    let found = files.assess(Policy::AnySupported);
    assert_eq!(codes(&found), ["fits_policy", "accepted"]);
    assert!(
        !found[0].message.contains("--sc-key-exchange"),
        "{}",
        found[0].message
    );
    assert!(
        found[1]
            .message
            .contains("signature algorithms of any-supported"),
        "{}",
        found[1].message
    );
}

/// A classical leaf of an ML-DSA CA: its chain verifies, and its key still
/// signs no handshake the policy takes.
#[test]
fn a_classical_leaf_of_an_ml_dsa_ca_is_not_accepted() {
    let found = Files::new(KeyAlg::MlDsa65, KeyAlg::P256).assess(Policy::MlDsaRequired);
    assert_eq!(codes(&found), ["outside_policy", "not_accepted"]);
    assert!(
        found[1]
            .message
            .contains("signs the handshake with no scheme ml-dsa-required takes"),
        "{}",
        found[1].message
    );
}

/// A leaf for one role is accepted in that role, under a code of its own
/// that says the other role is refused and why.
#[test]
fn an_extended_key_usage_names_the_role_accepted() {
    let site = Ca::root(Spec::new().key(KeyAlg::MlDsa65));
    for (usage, code, other) in [
        (
            Usage::ClientAuth,
            "accepted_as_client",
            "not accepted as a server",
        ),
        (
            Usage::ServerAuth,
            "accepted_as_server",
            "not accepted as a client",
        ),
    ] {
        let leaf = site.leaf(Spec::names(["node"]).usage(usage).key(KeyAlg::MlDsa65));
        let found = Files::of(&site, &leaf).assess(Policy::MlDsaRequired);
        assert_eq!(codes(&found), ["fits_policy", code]);
        assert_eq!(found[1].severity, "notice");
        assert!(
            found[1].message.contains(other)
                && found[1]
                    .message
                    .contains("extended key usage does not allow that role"),
            "{}",
            found[1].message
        );
    }
}

/// A CA file that holds the site's ML-DSA CA and still its earlier
/// classical one: the chain verifies, and no node or hub starts with the
/// files. The acceptance row sorts before the error, so it says so itself.
#[test]
fn an_accepted_chain_in_files_outside_the_policy_says_so() {
    let site = Ca::root(Spec::new().key(KeyAlg::MlDsa65));
    let earlier = Ca::root(Spec::new().key(KeyAlg::P256));
    let leaf = site.leaf(Spec::names(["node"]).key(KeyAlg::MlDsa65));
    let files = Files::of(&site, &leaf);
    files.write("ca.pem", site.pem() + &earlier.pem());
    let found = files.assess(Policy::MlDsaRequired);
    assert_eq!(codes(&found), ["outside_policy", "accepted"]);
    assert_eq!(
        (found[0].role, found[0].index),
        (Some("peer_trust"), Some(1))
    );
    let accepted = &found[1];
    assert!(
        accepted.message.starts_with(
            "These files are outside ml-dsa-required (authentication.outside_policy), so no \
             node or hub starts with them under it; the chain by itself does verify. "
        ),
        "{}",
        accepted.message
    );
    assert!(path_assessed(&found));

    // The same chain in files that fit carries no such opening, and neither
    // does a set under the default policy.
    let fits = Files::of(&site, &leaf).assess(Policy::MlDsaRequired);
    assert_eq!(codes(&fits), ["fits_policy", "accepted"]);
    assert!(
        fits[1].message.starts_with("The TLS library, with"),
        "{}",
        fits[1].message
    );

    // One role alone is qualified the same way.
    let client = site.leaf(
        Spec::names(["node"])
            .usage(Usage::ClientAuth)
            .key(KeyAlg::MlDsa65),
    );
    let files = Files::of(&site, &client);
    files.write("ca.pem", site.pem() + &earlier.pem());
    let found = files.assess(Policy::MlDsaRequired);
    assert_eq!(codes(&found), ["outside_policy", "accepted_as_client"]);
    assert!(
        found[1].message.starts_with("These files are outside"),
        "{}",
        found[1].message
    );
}

/// The path counts as assessed only when the library gave a verdict on it.
#[test]
fn only_a_verdict_assesses_the_path() {
    let good = Files::new(KeyAlg::MlDsa65, KeyAlg::MlDsa65);
    assert!(path_assessed(&good.assess(Policy::MlDsaRequired)));
    // Refused is a verdict too.
    let classical = Files::new(KeyAlg::P256, KeyAlg::P256);
    let refused = classical.assess(Policy::MlDsaRequired);
    assert_eq!(codes(&refused), ["outside_policy", "not_accepted"]);
    assert!(path_assessed(&refused));
    // No key, so nothing was verified.
    let unchecked = assess_paths(
        Policy::MlDsaRequired,
        Some(&good.path("ca.pem")),
        &good.path("node.pem"),
        None,
    );
    assert_eq!(codes(&unchecked), ["not_assessed"]);
    assert!(!path_assessed(&unchecked));
    assert!(!path_assessed(&[]));
}

/// A file outside the policy is an error on the input the builder names,
/// with the algorithm the inventory read there: the CA first, then the
/// chain, in the order a start-up would refuse them.
#[test]
fn a_file_outside_the_policy_is_an_error_on_its_input() {
    for (ca, leaf, role, index, is) in [
        // A classical site: its CA is the first thing outside.
        (
            KeyAlg::P256,
            KeyAlg::P256,
            "peer_trust",
            Some(0),
            "it is ECDSA P-256",
        ),
        (
            KeyAlg::Rsa3072,
            KeyAlg::P256,
            "peer_trust",
            Some(0),
            "it is RSA 3072",
        ),
        // ML-DSA-44 is outside the policy as a classical key is.
        (
            KeyAlg::MlDsa44,
            KeyAlg::MlDsa44,
            "peer_trust",
            Some(0),
            "it is ML-DSA-44",
        ),
        // An ML-DSA CA that issued a classical leaf.
        (
            KeyAlg::MlDsa65,
            KeyAlg::P384,
            "identity",
            Some(0),
            "it is ECDSA P-384",
        ),
    ] {
        let found = Files::new(ca, leaf).assess(Policy::MlDsaRequired);
        let found = &found[0];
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
        for words in [
            "outside the ml-dsa-required authentication policy",
            "refuses to start",
            is,
        ] {
            assert!(found.message.contains(words), "{}", found.message);
        }
    }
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
        let found = assess_paths(Policy::MlDsaRequired, ca, &cert, key);
        assert_eq!(codes(&found), ["not_assessed"]);
        assert_eq!(found[0].severity, "error");
        assert!(
            found[0].message.contains("--sc-ca and --sc-key"),
            "{}",
            found[0].message
        );
    }
}

/// Files the builder cannot load at all are not a pass either.
#[test]
fn files_that_do_not_load_are_not_a_pass() {
    let files = Files::new(KeyAlg::MlDsa65, KeyAlg::MlDsa65);
    files.write("node.key", "not a key\n".into());
    let found = files.assess(Policy::MlDsaRequired);
    assert_eq!(codes(&found), ["not_assessed"]);
    assert_eq!(found[0].severity, "error");
    assert!(
        found[0].message.contains("do not load"),
        "{}",
        found[0].message
    );
}

/// The chain is verified at the inventory's time, so `--at-unix` moves
/// both together.
#[test]
fn the_chain_is_verified_at_the_time_of_the_inventory() {
    let site = Ca::root(Spec::new().key(KeyAlg::MlDsa65));
    let leaf = site.leaf(
        Spec::names(["node"])
            .key(KeyAlg::MlDsa65)
            .valid((2020, 1, 1), (2040, 1, 1)),
    );
    let files = Files::of(&site, &leaf);
    let (ca, cert, key) = (
        files.path("ca.pem"),
        files.path("node.pem"),
        files.path("node.key"),
    );
    // 2050-01-01.
    let report = inspect_sc_pem_files(&cert, Some(&ca), None, Some(2_524_608_000)).unwrap();
    let found = assess(Policy::MlDsaRequired, Some(&ca), &cert, Some(&key), &report);
    assert_eq!(codes(&found), ["fits_policy", "not_accepted"]);
    assert!(
        found[1].message.contains("past its not-after date"),
        "{}",
        found[1].message
    );
}
