//! The pre-dial lint (#968): `bacnet sc-check`'s inspection and severities,
//! applied to this node's own SC credentials before a hub dial. It must never
//! refuse a dial that TLS would allow, so it weighs a few findings lower than
//! sc-check's audit severities.
//!
//! - Hard failures block the dial, in the TUI and in one-shot commands alike,
//!   before any socket: an identity leaf that is expired, has an invalid
//!   interval, cannot be read, or starts more than [`SKEW_ALLOWANCE`] seconds
//!   after the inspection time; a key that does not match the leaf or cannot be
//!   used; and an input that cannot be read or decoded.
//! - Warnings (expiry within 30 days, a leaf no bundle CA issued directly, a
//!   chain longer than a peer's default limit of 4 certificates, a key file
//!   others can read, an unreadable CA or chain entry, a leaf that starts
//!   within the skew allowance, inputs past the inspection limits, and
//!   interpretation limits) can be overridden: the TUI asks for an explicit
//!   confirmation, one-shots log them and go on.
//! - Notices record what was not assessed, and sc-check's warning on a leaf
//!   off the required profile's P-256 and SHA-256: a site picks its key type
//!   on purpose, so a dial neither logs that nor asks to confirm it (#2873).

use super::{Diagnostic, projection};
use bacnet_transport::sc_tls::inspection::{
    ScInputErrorKind, ScInspectionError, ScPemInspection, inspect_sc_pem_files,
};
use std::path::Path;

/// How far in the future (seconds) the leaf's not-before may lie and still
/// only warn: a few minutes is more likely this computer's clock than the
/// certificate.
pub(crate) const SKEW_ALLOWANCE: i64 = 300;

/// How much a finding weighs before a dial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Weight {
    /// Blocks the dial.
    Hard,
    /// Allowed once confirmed (TUI) or logged (one-shots).
    Warning,
    /// Recorded only.
    Notice,
}

/// One finding, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Finding {
    /// Its weight.
    pub(crate) weight: Weight,
    /// sc-check's diagnostic code, such as `key.mismatch`.
    pub(crate) code: String,
    /// What it applies to and what to do.
    pub(crate) text: String,
}

/// The inspection and its findings.
#[derive(Debug, Clone)]
pub(crate) struct Lint {
    /// The transport's offline report, for the TUI's credentials view;
    /// `None` when the inputs exceed the inspection limits.
    #[cfg_attr(not(feature = "tui"), allow(dead_code))]
    pub(crate) report: Option<ScPemInspection>,
    /// sc-check's diagnostics, in its order, weighed for a dial.
    pub(crate) findings: Vec<Finding>,
}

fn subject(diagnostic: &Diagnostic) -> String {
    let index = diagnostic
        .index
        .map_or(String::new(), |i| format!(" [{i}]"));
    match diagnostic.role {
        Some("identity") => format!("Operational certificate{index}"),
        Some("peer_trust") => format!("CA bundle{index}"),
        Some("private_key") => "Key file".into(),
        _ => "Credentials".into(),
    }
}

/// Seconds until the leaf's not-before, when it is still ahead.
fn starts_in(report: &ScPemInspection) -> Option<i64> {
    let leaf = report.certificates.first()?.metadata.as_ref()?;
    let ahead = i128::from(leaf.not_before_unix()) - i128::from(report.inspected_at_unix);
    i64::try_from(ahead).ok().filter(|s| *s > 0)
}

/// A finding with sc-check's severity, reweighed for a dial.
fn weigh(report: &ScPemInspection, diagnostic: Diagnostic) -> Finding {
    let leaf = diagnostic.role == Some("identity") && diagnostic.index == Some(0);
    let mut text = format!("{}: {}", subject(&diagnostic), diagnostic.message);
    let weight = match (diagnostic.severity, diagnostic.code.as_str()) {
        // The hub checks only the leaf; the TLS configuration decides about
        // the rest of the chain and the CA file when it loads them.
        ("error", "certificate.malformed") if !leaf => Weight::Warning,
        ("error", "validity.not_yet_valid") if leaf => match starts_in(report) {
            Some(secs) if secs <= SKEW_ALLOWANCE => {
                text = format!(
                    "{}: valid in {secs} s; check this computer's clock.",
                    subject(&diagnostic)
                );
                Weight::Warning
            }
            _ => Weight::Hard,
        },
        ("error", _) => Weight::Hard,
        // A site's chosen key type, not a fault: sc-check warns, a dial notes it.
        ("warning", "algorithm.beyond_required_profile") => Weight::Notice,
        ("warning", _) => Weight::Warning,
        _ => Weight::Notice,
    };
    Finding {
        weight,
        text,
        code: diagnostic.code,
    }
}

impl Lint {
    /// Inspect the files at `at_unix`, or at the clock's time when `None`.
    /// An input that can't be read or decoded is an `Err`, which callers
    /// treat as a hard failure. Inputs past the inspection limits (which TLS
    /// may still accept) give a lint with one warning and no report.
    pub(crate) fn run(
        cert: &Path,
        ca: Option<&Path>,
        key: Option<&Path>,
        at_unix: Option<i64>,
    ) -> Result<Self, String> {
        let report = match inspect_sc_pem_files(cert, ca, key, at_unix) {
            Ok(report) => report,
            Err(ScInspectionError::Input {
                kind:
                    kind @ (ScInputErrorKind::InputTooLarge
                    | ScInputErrorKind::TooManyCertificates
                    | ScInputErrorKind::CertificateTooLarge),
                ..
            }) => {
                return Ok(Self {
                    report: None,
                    findings: vec![Finding {
                        weight: Weight::Warning,
                        code: format!("credentials.{}", kind.as_str()),
                        text: format!(
                            "Credentials: not assessed; the files exceed the inspection \
                             limits ({}). TLS still checks them.",
                            kind.as_str()
                        ),
                    }],
                });
            }
            Err(error) => {
                let error = projection::input_error(error);
                let mut text =
                    format!("SC credential check could not complete: {}", error.category);
                if let Some(role) = error.role {
                    text.push_str(&format!(" {role}"));
                }
                if let Some(kind) = error.kind {
                    text.push_str(&format!(" ({kind})"));
                }
                return Err(format!("{text}: {}", error.message));
            }
        };
        let findings = projection::diagnostics(&report)
            .into_iter()
            .map(|diagnostic| weigh(&report, diagnostic))
            .collect();
        Ok(Self {
            report: Some(report),
            findings,
        })
    }

    /// The findings of `weight`.
    pub(crate) fn of(&self, weight: Weight) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(move |f| f.weight == weight)
    }

    /// Why the dial is refused, when a hard failure blocks it.
    pub(crate) fn refusal(&self) -> Option<String> {
        let hard: Vec<&str> = self.of(Weight::Hard).map(|f| f.text.as_str()).collect();
        (!hard.is_empty()).then(|| {
            format!(
                "SC credential check refused the dial before connecting: {}",
                hard.join(" ")
            )
        })
    }
}

/// The pre-dial warnings of a node's hub check (#2855): `hub_name_check.off`
/// when the check is off, and `hub_key_pins.none` when it is off with no
/// pin, saying what that allows. None at the default. They are warnings,
/// never refusals: off is a setting the operator chose, and AB.7.4 itself
/// does not check the name. The TUI asks for them to be confirmed;
/// one-shots log them.
pub(crate) fn hub_check(
    name_check: bacnet_transport::sc::ScHubNameCheck,
    pins: &bacnet_transport::sc::ScHubKeyPins,
) -> Vec<Finding> {
    if name_check != bacnet_transport::sc::ScHubNameCheck::Off {
        return Vec::new();
    }
    let mut findings = vec![Finding {
        weight: Weight::Warning,
        code: "hub_name_check.off".into(),
        text: "Hub name check off: the hub's certificate need not name the host in the hub \
               URL; every other check still applies."
            .into(),
    }];
    if pins.is_empty() {
        findings.push(Finding {
            weight: Weight::Warning,
            code: "hub_key_pins.none".into(),
            text: "No key pin: with the hub name check off, any holder of a certificate from \
                   a trusted CA who can take the hub's address could pose as the hub."
                .into(),
        });
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_704_067_200; // 2024-01-01T00:00:00Z

    /// A self-signed certificate valid from NOW for `days`, and its key.
    fn files(dir: &Path, days: u64) -> (std::path::PathBuf, std::path::PathBuf) {
        let pair = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(vec!["node".into()]).unwrap();
        params.not_before = rcgen::date_time_ymd(2024, 1, 1);
        params.not_after = params.not_before + std::time::Duration::from_secs(days * 86_400);
        let cert = dir.join("node.pem");
        let key = dir.join("node.key");
        std::fs::write(&cert, params.self_signed(&pair).unwrap().pem()).unwrap();
        std::fs::write(&key, pair.serialize_pem()).unwrap();
        (cert, key)
    }

    fn codes(lint: &Lint, weight: Weight) -> Vec<&str> {
        lint.of(weight).map(|f| f.code.as_str()).collect()
    }

    #[test]
    fn thresholds_weigh_as_alarm_warning_and_ok_and_dates_block() {
        let dir = tempfile::tempdir().unwrap();
        for (days, expected) in [
            (5, Some("expiry.alarm")),
            (25, Some("expiry.warning")),
            (400, None),
        ] {
            let (cert, key) = files(dir.path(), days);
            let lint = Lint::run(&cert, Some(&cert), Some(&key), Some(NOW)).unwrap();
            let warnings = codes(&lint, Weight::Warning);
            let expiry: Vec<_> = warnings
                .iter()
                .filter(|c| c.starts_with("expiry."))
                .collect();
            assert_eq!(expiry.first().map(|c| **c), expected, "{days} days");
            assert!(lint.refusal().is_none(), "{days} days: {:?}", lint.findings);
        }
        let (cert, key) = files(dir.path(), 400);
        for (at, code) in [
            (NOW - SKEW_ALLOWANCE - 1, "validity.not_yet_valid"),
            (NOW + 401 * 86_400, "validity.expired"),
        ] {
            let lint = Lint::run(&cert, Some(&cert), Some(&key), Some(at)).unwrap();
            assert_eq!(codes(&lint, Weight::Hard), [code]);
            assert!(
                lint.refusal()
                    .unwrap()
                    .contains("Operational certificate [0]")
            );
        }
    }

    #[test]
    fn a_mismatched_key_is_hard_and_unreadable_input_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let (cert, _) = files(dir.path(), 400);
        let other = dir.path().join("other.key");
        std::fs::write(&other, rcgen::KeyPair::generate().unwrap().serialize_pem()).unwrap();
        let lint = Lint::run(&cert, Some(&cert), Some(&other), Some(NOW)).unwrap();
        assert_eq!(codes(&lint, Weight::Hard), ["key.mismatch"]);
        assert!(lint.refusal().unwrap().contains("Key file:"));
        let empty = dir.path().join("empty.pem");
        std::fs::write(&empty, "").unwrap();
        let error = Lint::run(&empty, None, None, Some(NOW)).unwrap_err();
        assert!(error.contains("empty_certificates"), "{error}");
    }

    #[test]
    fn a_leaf_starting_within_the_skew_allowance_only_warns() {
        let dir = tempfile::tempdir().unwrap();
        let (cert, key) = files(dir.path(), 400);
        for ahead in [1, 120, SKEW_ALLOWANCE] {
            let lint = Lint::run(&cert, Some(&cert), Some(&key), Some(NOW - ahead)).unwrap();
            assert!(lint.refusal().is_none(), "{ahead}: {:?}", lint.findings);
            let skew = lint
                .of(Weight::Warning)
                .find(|f| f.code == "validity.not_yet_valid")
                .expect("a skew warning");
            assert!(
                skew.text.contains(&format!("valid in {ahead} s")),
                "{skew:?}"
            );
        }
    }

    /// A self-signed CA certificate, as PEM.
    fn ca_pem(name: &str) -> String {
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, name);
        let key = rcgen::KeyPair::generate().unwrap();
        params.self_signed(&key).unwrap().pem()
    }

    #[test]
    fn an_unreadable_ca_entry_beside_a_good_one_only_warns() {
        let dir = tempfile::tempdir().unwrap();
        let (cert, key) = files(dir.path(), 400);
        let bundle = dir.path().join("bundle.pem");
        let malformed = "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n";
        let good = std::fs::read_to_string(&cert).unwrap();
        std::fs::write(&bundle, format!("{good}{malformed}")).unwrap();
        let lint = Lint::run(&cert, Some(&bundle), Some(&key), Some(NOW)).unwrap();
        assert!(lint.refusal().is_none(), "{:?}", lint.findings);
        assert!(codes(&lint, Weight::Warning).contains(&"certificate.malformed"));
        // The leaf itself unreadable stays hard.
        let lint = Lint::run(&bundle, Some(&cert), None, Some(NOW)).unwrap();
        assert!(lint.refusal().is_none(), "the chain entry only warns");
        let leaf_bad = dir.path().join("leaf-bad.pem");
        std::fs::write(&leaf_bad, format!("{malformed}{good}")).unwrap();
        let lint = Lint::run(&leaf_bad, Some(&cert), None, Some(NOW)).unwrap();
        assert_eq!(codes(&lint, Weight::Hard), ["certificate.malformed"]);
    }

    /// This node's chain past a peer's default limit of 4 (#2891) warns:
    /// the hub would refuse it with certificate_unknown, naming no count.
    /// Four certificates do not, and neither refuses the dial.
    #[test]
    fn a_chain_past_the_default_peer_limit_warns() {
        let dir = tempfile::tempdir().unwrap();
        let (cert, key) = files(dir.path(), 400);
        let leaf = std::fs::read_to_string(&cert).unwrap();
        for (cas, warned) in [(3, false), (4, true)] {
            let chain = dir.path().join(format!("chain-{cas}.pem"));
            let extra: String = (0..cas).map(|i| ca_pem(&format!("CA {i}"))).collect();
            std::fs::write(&chain, format!("{leaf}{extra}")).unwrap();
            let lint = Lint::run(&chain, Some(&cert), Some(&key), Some(NOW)).unwrap();
            assert!(lint.refusal().is_none(), "{cas}: {:?}", lint.findings);
            let finding = lint
                .of(Weight::Warning)
                .find(|f| f.code == "chain.over_default_limit");
            assert_eq!(finding.is_some(), warned, "{cas}: {:?}", lint.findings);
            if let Some(finding) = finding {
                assert!(
                    finding.text.starts_with("Operational certificate: ")
                        && finding.text.contains("holds 5 certificates")
                        && finding.text.contains("more than 4"),
                    "{finding:?}"
                );
            }
        }
    }

    /// A CA with `ca_key` and a leaf with `leaf_key` that it issued, valid
    /// from NOW for 400 days, as files: the CA, the leaf and its key.
    fn site(
        dir: &Path,
        name: &str,
        ca_key: rcgen::KeyPair,
        leaf_key: rcgen::KeyPair,
    ) -> [std::path::PathBuf; 3] {
        let mut ca = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca.distinguished_name
            .push(rcgen::DnType::CommonName, format!("{name} CA"));
        let ca_pem = ca.self_signed(&ca_key).unwrap().pem();
        let mut leaf = rcgen::CertificateParams::new(vec!["node".into()]).unwrap();
        leaf.not_before = rcgen::date_time_ymd(2024, 1, 1);
        leaf.not_after = leaf.not_before + std::time::Duration::from_secs(400 * 86_400);
        let issuer = rcgen::Issuer::from_params(&ca, &ca_key);
        let leaf_pem = leaf.signed_by(&leaf_key, &issuer).unwrap().pem();
        let paths = [
            dir.join(format!("{name}-ca.pem")),
            dir.join(format!("{name}.pem")),
            dir.join(format!("{name}.key")),
        ];
        for (path, text) in paths
            .iter()
            .zip([ca_pem, leaf_pem, leaf_key.serialize_pem()])
        {
            std::fs::write(path, text).unwrap();
        }
        paths
    }

    /// A leaf off the required profile's one signature (#2873) is a warning
    /// in sc-check and a notice before a dial, and the finding names each
    /// part that is off it: the leaf's key, the signature on it, and the key
    /// of the CA file's CA that signed it. A P-256 site has no such finding,
    /// and none of these refuses a dial.
    #[test]
    fn a_leaf_beyond_the_required_profile_is_a_notice_before_a_dial() {
        use rcgen::{KeyPair, PKCS_ECDSA_P384_SHA384, PKCS_RSA_SHA256, RsaKeySize};
        let dir = tempfile::tempdir().unwrap();
        let p384 = || KeyPair::generate_for(&PKCS_ECDSA_P384_SHA384).unwrap();
        let rsa = || KeyPair::generate_rsa_for(&PKCS_RSA_SHA256, RsaKeySize::_3072).unwrap();
        let p256 = || KeyPair::generate().unwrap();
        const CODE: &str = "algorithm.beyond_required_profile";
        let leaf_key = "the leaf's key is";
        let signed = "its CA signed it with";
        let ca_key = "the --sc-ca CA that signed it has a key of";
        let cases = [
            ("p256", p256(), p256(), None),
            (
                "p384",
                p384(),
                p384(),
                Some(vec![
                    "the leaf's key is ECDSA P-384",
                    "its CA signed it with ecdsa-with-SHA384",
                    "the --sc-ca CA that signed it has a key of ECDSA P-384",
                ]),
            ),
            (
                "rsa",
                rsa(),
                rsa(),
                Some(vec![
                    "the leaf's key is RSA 3072",
                    "its CA signed it with sha256WithRSAEncryption",
                    "the --sc-ca CA that signed it has a key of RSA 3072",
                ]),
            ),
            // A P-256 leaf of a P-384 CA: only the CA's part is off.
            (
                "mixed",
                p384(),
                p256(),
                Some(vec![
                    "its CA signed it with ecdsa-with-SHA384",
                    "the --sc-ca CA that signed it has a key of ECDSA P-384",
                ]),
            ),
        ];
        for (name, ca, leaf, parts) in cases {
            let [ca, cert, key] = site(dir.path(), name, ca, leaf);
            let lint = Lint::run(&cert, Some(&ca), Some(&key), Some(NOW)).unwrap();
            assert!(lint.refusal().is_none(), "{name}: {:?}", lint.findings);
            let found: Vec<&Finding> = lint.findings.iter().filter(|f| f.code == CODE).collect();
            // sc-check's own diagnostic, which the lint reweighs.
            let audit: Vec<&str> = projection::diagnostics(lint.report.as_ref().unwrap())
                .into_iter()
                .filter(|d| d.code == CODE)
                .map(|d| d.severity)
                .collect();
            let Some(parts) = parts else {
                assert!(found.is_empty() && audit.is_empty(), "{name}: {found:?}");
                continue;
            };
            assert_eq!(audit, ["warning"], "{name}");
            let [finding] = found[..] else {
                panic!("{name}: {found:?}")
            };
            assert_eq!(finding.weight, Weight::Notice, "{name}");
            let text = &finding.text;
            assert!(
                text.starts_with("Operational certificate [0]: ")
                    && text.contains("whose one signature is ecdsa_secp256r1_sha256")
                    && text.contains("peer that implements only that profile cannot"),
                "{name}: {text}"
            );
            for part in [leaf_key, signed, ca_key] {
                let expected = parts.iter().find(|p| p.starts_with(part));
                match expected {
                    Some(expected) => assert!(text.contains(expected), "{name}: {text}"),
                    None => assert!(!text.contains(part), "{name}: {text}"),
                }
            }
            // Without a CA file the leaf's own parts are still found.
            if name == "p384" {
                let lint = Lint::run(&cert, None, Some(&key), Some(NOW)).unwrap();
                let text = &lint
                    .of(Weight::Notice)
                    .find(|f| f.code == CODE)
                    .expect("a notice without a CA file")
                    .text;
                assert!(text.contains(leaf_key) && text.contains(signed), "{text}");
                assert!(!text.contains(ca_key), "{text}");
            }
        }
    }

    #[test]
    fn inputs_past_the_inspection_limits_warn_instead_of_refusing() {
        let dir = tempfile::tempdir().unwrap();
        let (cert, key) = files(dir.path(), 400);
        let bundle = dir.path().join("big-bundle.pem");
        let cas: String = (0..64).map(|i| ca_pem(&format!("CA {i}"))).collect();
        std::fs::write(&bundle, cas).unwrap();
        let lint = Lint::run(&cert, Some(&bundle), Some(&key), Some(NOW)).unwrap();
        assert!(lint.report.is_none());
        assert!(lint.refusal().is_none());
        assert_eq!(
            codes(&lint, Weight::Warning),
            ["credentials.too_many_certificates"]
        );
    }

    /// The hub check warns only when off (#2855), and says what no pin
    /// allows only when there is none; never a refusal.
    #[test]
    fn a_hub_name_check_turned_off_warns() {
        use bacnet_transport::sc::{ScHubKeyPins, ScHubNameCheck, ScKeyPin};
        let none = ScHubKeyPins::default();
        let one = ScHubKeyPins::new([ScKeyPin::from_sha256([7; 32])]).unwrap();
        let codes = |check, pins: &ScHubKeyPins| -> Vec<String> {
            let findings = super::hub_check(check, pins);
            assert!(findings.iter().all(|f| f.weight == Weight::Warning));
            findings.into_iter().map(|f| f.code).collect()
        };
        assert!(codes(ScHubNameCheck::Required, &none).is_empty());
        assert!(codes(ScHubNameCheck::Required, &one).is_empty());
        assert_eq!(codes(ScHubNameCheck::Off, &one), ["hub_name_check.off"]);
        assert_eq!(
            codes(ScHubNameCheck::Off, &none),
            ["hub_name_check.off", "hub_key_pins.none"]
        );
        let texts: Vec<String> = super::hub_check(ScHubNameCheck::Off, &none)
            .into_iter()
            .map(|f| f.text)
            .collect();
        assert!(texts[0].starts_with("Hub name check off:"), "{texts:?}");
        assert!(texts[1].starts_with("No key pin:"), "{texts:?}");
        assert!(texts[1].contains("could pose as the hub"), "{texts:?}");
    }
}
