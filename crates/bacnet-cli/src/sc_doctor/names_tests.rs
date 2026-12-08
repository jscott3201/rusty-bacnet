//! The names shown beside the doctor's name-mismatch hint (#2909): DNS
//! names and IP addresses only, at most eight and a count of the rest, each
//! DNS name cut and escaped, since a refused hub's certificate is hostile
//! input.

use super::*;
use crate::sc_doctor::fault::{CertSummary, Fault, ScFailure};
use bacnet_transport::sc::{ScCertificateRejection, ScTlsFailure};

fn summary(names: Option<CertNames>) -> CertSummary {
    CertSummary {
        subject: "CN=hub".into(),
        issuer: "CN=site CA".into(),
        not_after_unix: 0,
        not_after: String::new(),
        signature_algorithm: String::new(),
        names,
    }
}

fn failure(rejection: ScCertificateRejection, presented: Vec<CertSummary>) -> ScFailure {
    ScFailure {
        fault: Fault::Tls(ScTlsFailure::PeerCertificate(rejection)),
        code: None,
        detail: String::new(),
        presented,
    }
}

/// No names, or an empty list, says so rather than showing nothing.
#[test]
fn a_certificate_without_names_says_so() {
    let none = CertNames::default().to_string();
    assert_eq!(none, "none: the certificate has no DNS name or IP address");
}

/// The names show only for a name mismatch, and only when the hub's first
/// certificate could be read.
#[test]
fn the_names_go_with_the_name_mismatch_alone() {
    let names = CertNames {
        names: vec![CertName::dns("hub.elsewhere.example")],
        more: 0,
    };
    let mismatch = failure(
        ScCertificateRejection::NameMismatch,
        vec![summary(Some(names.clone())), summary(None)],
    );
    assert_eq!(mismatch.mismatched_names(), Some(&names));
    let unread = failure(ScCertificateRejection::NameMismatch, vec![summary(None)]);
    assert_eq!(unread.mismatched_names(), None);
    let nothing = failure(ScCertificateRejection::NameMismatch, Vec::new());
    assert_eq!(nothing.mismatched_names(), None);
    for other in [
        ScCertificateRejection::UnknownIssuer,
        ScCertificateRejection::Expired { by: None },
        ScCertificateRejection::WrongPurpose,
    ] {
        let refused = failure(other, vec![summary(Some(names.clone()))]);
        assert_eq!(refused.mismatched_names(), None, "{:?}", refused.fault);
    }
}

#[cfg(feature = "sc-tls")]
mod from_a_certificate {
    use super::super::*;
    use bacnet_transport::sc_tls::ScSubjectAltName as San;

    fn dns(name: &str) -> San {
        San::Dns(name.into())
    }

    fn raw(names: &CertNames) -> Vec<String> {
        names.names.iter().map(CertName::raw).collect()
    }

    /// DNS names and IP addresses, in certificate order; the name check
    /// reads no URI or email name, so those are left out. A DNS name is
    /// quoted, an address is not; the JSON's form is the name alone.
    #[test]
    fn dns_names_and_addresses_show_in_order() {
        let names = CertNames::of(&[
            San::Uri("urn:site:hub".into()),
            dns("hub.elsewhere.example"),
            San::Email("ops@elsewhere.example".into()),
            San::Ip("10.9.8.7".parse().unwrap()),
            San::Ip("fd00::7".parse().unwrap()),
            dns("*.elsewhere.example"),
        ]);
        assert_eq!(names.more, 0);
        assert_eq!(
            names.to_string(),
            "\"hub.elsewhere.example\", 10.9.8.7, fd00::7, \"*.elsewhere.example\""
        );
        assert_eq!(
            raw(&names),
            [
                "hub.elsewhere.example",
                "10.9.8.7",
                "fd00::7",
                "*.elsewhere.example"
            ]
        );
        let none = CertNames::of(&[San::Uri("urn:site:hub".into())]);
        assert_eq!(none, CertNames::default());
    }

    /// Past eight, the rest are counted, not shown; URI names are not
    /// counted.
    #[test]
    fn past_eight_the_rest_are_counted() {
        let mut sans = Vec::new();
        for i in 0..20 {
            sans.push(dns(&format!("n{i}.elsewhere.example")));
            sans.push(San::Uri(format!("urn:site:{i}")));
        }
        let names = CertNames::of(&sans);
        assert_eq!(names.names.len(), MAX_NAMES);
        assert_eq!(names.names[0].to_string(), "\"n0.elsewhere.example\"");
        assert_eq!(names.names[7].to_string(), "\"n7.elsewhere.example\"");
        assert_eq!(names.more, 12);
        let text = names.to_string();
        assert!(
            text.ends_with("\"n7.elsewhere.example\", and 12 more"),
            "{text}"
        );
        // Exactly eight: nothing more to count.
        let eight = CertNames::of(&sans[..16]);
        assert_eq!((eight.names.len(), eight.more), (8, 0));
        assert!(!eight.to_string().contains("more"));
    }

    /// A name past 64 characters is cut there, with `…` after the closing
    /// quote; the JSON's form is the 64 characters, with the cut flagged
    /// beside them. One of 64 is whole. A cut never splits a character.
    #[test]
    fn a_long_name_is_cut_at_64_characters() {
        let at = "a".repeat(MAX_NAME_CHARS);
        assert_eq!(CertName::dns(&at).to_string(), format!("\"{at}\""));
        assert_eq!(CertName::dns(&at).raw(), at);
        assert!(!CertName::dns(&at).is_cut());
        let past = CertName::dns(&format!("{at}b.example"));
        assert_eq!(past.to_string(), format!("\"{at}\"…"));
        assert_eq!(past.raw(), at);
        assert!(past.is_cut());
        let wide = CertName::dns(&"é".repeat(100));
        assert_eq!(
            wide.to_string(),
            format!("\"{}\"…", r"\u{e9}".repeat(MAX_NAME_CHARS))
        );
        assert_eq!(wide.raw(), "é".repeat(MAX_NAME_CHARS));
        assert!(wide.is_cut());
        assert!(!CertName::Ip("10.9.8.7".parse().unwrap()).is_cut());
        let long = CertNames::of(&[dns(&"x".repeat(100_000))]);
        assert_eq!(
            long.names[0].to_string().chars().count(),
            MAX_NAME_CHARS + 3
        );
    }

    /// Control and invisible characters show as `\u{..}` (a line feed as
    /// `\n`), so a name can't clear the screen, move the cursor, start a
    /// line or reorder what follows; a quote in a name is escaped, so it
    /// can't pass for two names. However the name is made, what shows is
    /// bounded.
    #[test]
    fn control_characters_show_escaped() {
        let cases = [
            ("esc\u{1b}[2J.example", "\"esc\\u{1b}[2J.example\""),
            ("a\nb.example", "\"a\\nb.example\""),
            ("a\u{202e}b.example", "\"a\\u{202e}b.example\""),
            ("bell\u{7}.example", "\"bell\\u{7}.example\""),
            ("del\u{7f}.example", "\"del\\u{7f}.example\""),
            ("x\", \"y", "\"x\\\", \\\"y\""),
            ("back\\slash", "\"back\\\\slash\""),
        ];
        for (name, shown) in cases {
            let names = CertNames::of(&[dns(name)]);
            assert_eq!(names.to_string(), shown, "{name:?}");
            assert_eq!(raw(&names), [name]);
        }
        // The worst case: every character escaped at its longest.
        let hostile = "\u{1b}\u{10ffff}\u{202e}".repeat(10_000);
        let names = CertNames::of(&vec![dns(&hostile); 50]);
        assert_eq!((names.names.len(), names.more), (8, 42));
        for name in &names.names {
            let shown = name.to_string();
            assert!(
                shown.len() <= 2 + MAX_NAME_CHARS * 10 + '…'.len_utf8(),
                "{shown}"
            );
        }
        let text = names.to_string();
        assert!(text.chars().all(|ch| ch == '…' || matches!(ch, ' '..='~')));
    }

    /// A name in look-alike letters from another script shows each of them
    /// as its code point, so it can't pass for the ASCII name it imitates:
    /// a certificate's DNS names are ASCII, and the name check matches no
    /// other. The JSON keeps the letters, for its writer to escape.
    #[test]
    fn a_look_alike_name_shows_its_code_points() {
        // A Cyrillic "а" (U+0430) and "е" (U+0435) in a Latin name.
        let imitation = "hub.sit\u{435}.\u{430}xample";
        let names = CertNames::of(&[dns(imitation), dns("hub.site.example")]);
        assert_eq!(
            names.to_string(),
            "\"hub.sit\\u{435}.\\u{430}xample\", \"hub.site.example\""
        );
        assert_eq!(raw(&names), [imitation, "hub.site.example"]);
        // Accented Latin letters are outside ASCII too.
        assert_eq!(
            CertName::dns("caf\u{e9}.example").to_string(),
            "\"caf\\u{e9}.example\""
        );
    }
}
