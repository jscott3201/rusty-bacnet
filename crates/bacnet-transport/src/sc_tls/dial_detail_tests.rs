//! A failed dial's text keeps nothing raw or unbounded from the peer
//! (#2909): the TLS library's text is escaped and cut, and a refused name
//! lists the first of the certificate's names under the same rules.

use super::*;
use rustls::pki_types::ServerName;

fn io(error: rustls::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

/// The library's refusal of a name, listing 30,000 names, each with a
/// terminal escape, as a hostile certificate can make it.
fn refused_name() -> io::Error {
    let presented = (0..30_000)
        .map(|n| format!("DnsName(\"\u{1b}[2J\u{202e}{n}.example\")"))
        .collect();
    io(rustls::Error::InvalidCertificate(
        CertificateError::NotValidForNameContext {
            expected: ServerName::try_from("hub.example").unwrap(),
            presented,
        },
    ))
}

const REFUSED: &str = "invalid peer certificate: certificate not valid for name \"hub.example\"";

/// A refused name keeps the name dialled and lists three of the names the
/// certificate carries, DNS names and IP addresses in certificate order,
/// each escaped and a DNS name cut at 64 characters, and counts the rest;
/// none of the library's own list stays. On a hub dial and a direct one.
#[test]
fn a_refused_name_lists_three_of_the_certificates_names() {
    let refused = refused_name();
    // The library's own text holds every name, unescaped.
    assert!(refused.to_string().len() > 500_000);
    let tls = classify(&refused);
    assert_eq!(
        tls,
        Some(ScTlsFailure::PeerCertificate(
            ScCertificateRejection::NameMismatch
        ))
    );
    let long = "a".repeat(100);
    let names = [
        ScSubjectAltName::Uri("urn:site:hub".into()),
        ScSubjectAltName::Dns("\u{1b}[2J\u{202e}evil\", \"x.example".into()),
        ScSubjectAltName::Email("ops@site.example".into()),
        ScSubjectAltName::Ip("10.0.0.7".parse().unwrap()),
        ScSubjectAltName::Dns(long),
        ScSubjectAltName::Dns("hub.other.example".into()),
        ScSubjectAltName::Ip("fd00::7".parse().unwrap()),
        ScSubjectAltName::Dns("\u{1b}".repeat(100_000)),
    ];
    let listed = format!(
        r#"it names "\u{{1b}}[2J\u{{202e}}evil\", \"x.example", 10.0.0.7, "{}"…, and 3 more"#,
        "a".repeat(NAME_CHARS)
    );
    assert_eq!(
        dial_detail(tls, &refused, Some(ScHubNameCheck::Required), Some(&names)),
        format!(
            "{REFUSED}; the hub's certificate does not name the host dialled (this node's hub \
             name check is required); {listed}"
        )
    );
    assert_eq!(
        dial_detail(tls, &refused, Some(ScHubNameCheck::Off), Some(&names)),
        format!("{REFUSED}; the hub's certificate does not name the host dialled; {listed}")
    );
    assert_eq!(
        dial_detail(tls, &refused, None, Some(&names)),
        format!("{REFUSED}; the peer's certificate does not name the host dialled; {listed}")
    );
}

/// A certificate with no DNS name or IP address says so; one whose names
/// weren't read lists none; three names exactly leave nothing to count.
#[test]
fn a_refused_name_with_few_or_unknown_names() {
    let refused = refused_name();
    let tls = classify(&refused);
    let unread = dial_detail(tls, &refused, None, None);
    assert_eq!(
        unread,
        format!("{REFUSED}; the peer's certificate does not name the host dialled")
    );
    let none = [ScSubjectAltName::Uri("urn:site:hub".into())];
    assert_eq!(
        dial_detail(tls, &refused, None, Some(&none)),
        format!("{unread}; it names no DNS name or IP address")
    );
    let three = ["a.example", "b.example", "c.example"].map(|n| ScSubjectAltName::Dns(n.into()));
    assert_eq!(
        dial_detail(tls, &refused, None, Some(&three)),
        format!(r#"{unread}; it names "a.example", "b.example", "c.example""#)
    );
}

/// However many and however long the names, the text stays printable
/// ASCII, but for the cut marks, and short.
#[test]
fn a_refused_names_text_is_bounded() {
    let refused = refused_name();
    let tls = classify(&refused);
    let hostile = "\u{1b}\u{10ffff}\u{202e}".repeat(100);
    let names = vec![ScSubjectAltName::Dns(hostile); 1_000];
    let detail = dial_detail(tls, &refused, Some(ScHubNameCheck::Required), Some(&names));
    assert!(detail.ends_with(", and 997 more"), "{detail}");
    assert!(detail.len() < 2_400, "{}", detail.len());
    assert!(
        detail
            .chars()
            .all(|ch| ch == '…' || matches!(ch, ' '..='~')),
        "{detail}"
    );
}

/// Any other refusal keeps the library's text, escaped and bounded.
#[test]
fn other_library_text_is_escaped_and_bounded() {
    let hostile = format!("\u{1b}]0;title\u{7}\u{202e}\n{}", "x".repeat(100_000));
    let refused = io(rustls::Error::General(hostile));
    let tls = classify(&refused);
    assert_eq!(tls, Some(ScTlsFailure::Other));
    let detail = dial_detail(tls, &refused, Some(ScHubNameCheck::Required), None);
    assert!(
        detail.starts_with(r"unexpected error: \u{1b}]0;title\u{7}\u{202e}\nxxx"),
        "{detail}"
    );
    assert!(detail.ends_with(" more characters)"), "{detail}");
    assert!(
        detail.chars().count() <= LIBRARY_CHARS + 40,
        "{}",
        detail.len()
    );
    assert!(
        detail
            .chars()
            .all(|ch| ch == '…' || matches!(ch, ' '..='~'))
    );
}
