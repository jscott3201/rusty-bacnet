use super::*;
use crate::sc::{ScCertificateRejection, ScHubNameCheck, ScTlsFailure};
use crate::sc_tls::tls_failure::{classify, dial_detail};
use rustls::CertificateError;
use rustls::pki_types::ServerName;

fn io(error: rustls::Error) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, error)
}

/// A refused name, from a certificate with 30,000 names, each with a
/// terminal escape: the dial's text keeps the name dialled and none of the
/// presented ones, on a hub dial and a direct one.
#[test]
fn a_refused_name_leaves_the_presented_names_out() {
    let presented = (0..30_000)
        .map(|n| format!("DnsName(\"\u{1b}[2J\u{202e}{n}.example\")"))
        .collect();
    let refused = io(rustls::Error::InvalidCertificate(
        CertificateError::NotValidForNameContext {
            expected: ServerName::try_from("hub.example").unwrap(),
            presented,
        },
    ));
    // The library's own text holds every name, unescaped.
    assert!(refused.to_string().len() > 500_000);
    let tls = classify(&refused);
    assert_eq!(
        tls,
        Some(ScTlsFailure::PeerCertificate(
            ScCertificateRejection::NameMismatch
        ))
    );
    assert_eq!(
        dial_detail(tls, &refused, Some(ScHubNameCheck::Required)),
        "invalid peer certificate: certificate not valid for name \"hub.example\"; the hub's \
         certificate does not name the host dialled (this node's hub name check is required)"
    );
    assert_eq!(
        dial_detail(tls, &refused, None),
        "invalid peer certificate: certificate not valid for name \"hub.example\"; the peer's \
         certificate does not name the host dialled"
    );
}

/// Any other refusal keeps the library's text, escaped and bounded.
#[test]
fn other_library_text_is_escaped_and_bounded() {
    let hostile = format!("\u{1b}]0;title\u{7}\u{202e}{}", "x".repeat(100_000));
    let refused = io(rustls::Error::General(hostile));
    let tls = classify(&refused);
    assert_eq!(tls, Some(ScTlsFailure::Other));
    let detail = dial_detail(tls, &refused, Some(ScHubNameCheck::Required));
    assert!(
        detail.starts_with(r"unexpected error: \u{1b}]0;title\u{7}\u{202e}xxx"),
        "{detail}"
    );
    assert!(detail.ends_with(" more characters)"), "{detail}");
    assert!(detail.chars().count() <= MAX_CHARS + 40, "{}", detail.len());
    assert!(
        detail
            .chars()
            .all(|ch| ch == '…' || matches!(ch, ' '..='~'))
    );
}

/// Printable ASCII passes as it is; every other character, a control, a
/// hidden format character or a letter from another script, is written
/// as its code point.
#[test]
fn only_printable_ascii_passes_as_it_is() {
    assert_eq!(
        bounded(r#"certificate not valid for name "hub.example""#),
        r#"certificate not valid for name "hub.example""#
    );
    assert_eq!(
        bounded("a\u{1b}[2Jb\u{202e}c\u{200b}d\ne\u{430}f\u{7f}"),
        r"a\u{1b}[2Jb\u{202e}c\u{200b}d\u{a}e\u{430}f\u{7f}"
    );
}

/// A long text is cut at the bound, escapes counted, and says how much of
/// it was left out.
#[test]
fn a_long_text_is_cut_and_counted() {
    let short = "a".repeat(MAX_CHARS);
    assert_eq!(bounded(&short), short);

    let long = "a".repeat(MAX_CHARS + 100);
    assert_eq!(
        bounded(&long),
        format!("{}… (100 more characters)", "a".repeat(MAX_CHARS))
    );

    // An escape is never cut in half: six characters each, so 85 fit in
    // the bound and the 86th starts what is left out.
    let escapes = "\u{1b}".repeat(200);
    let cut = bounded(&escapes);
    assert_eq!(
        cut,
        format!("{}… (115 more characters)", r"\u{1b}".repeat(85))
    );
    assert!(!cut.contains('\u{1b}'));
}
