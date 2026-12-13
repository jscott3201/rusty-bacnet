//! The PEM framing rule of a BACnet/SC port's certificates (#2852): one
//! block of the label asked for, and nothing else.

use alloc::format;
use alloc::string::String;
use alloc::vec;

use super::{MAX_CERTIFICATE_PEM_OCTETS, is_one_pem_block};

const CERTIFICATE: &str = "CERTIFICATE";

fn block(label: &str, body: &str) -> String {
    format!("-----BEGIN {label}-----\n{body}\n-----END {label}-----\n")
}

#[test]
fn one_block_of_the_label_passes() {
    for pem in [
        block(CERTIFICATE, "QUJD\nREVG"),
        // No final line end, CRLF line ends, blank lines around the
        // block, spaces around a line, and padding at the very end.
        block(CERTIFICATE, "QUJD").trim_end().into(),
        block(CERTIFICATE, "QUJD\nRA==").replace('\n', "\r\n"),
        format!("\n\n{}\n\n", block(CERTIFICATE, "QUJD\nREVG")),
        format!("  {}", block(CERTIFICATE, "QUJD+/==")),
        block(CERTIFICATE, "QUJD \nREU="),
    ] {
        assert!(is_one_pem_block(pem.as_bytes(), CERTIFICATE), "{pem:?}");
    }
    let request = block("CERTIFICATE REQUEST", "QUJD");
    assert!(is_one_pem_block(request.as_bytes(), "CERTIFICATE REQUEST"));
}

#[test]
fn anything_but_one_block_of_the_label_fails() {
    let one = block(CERTIFICATE, "QUJD");
    let key = block("PRIVATE KEY", "QUJD");
    for pem in [
        String::new(),
        "\n\n".into(),
        "QUJD".into(),
        // Two certificates; a key before, after or instead of one.
        format!("{one}{one}"),
        format!("{one}{key}"),
        format!("{key}{one}"),
        key.clone(),
        // Another label, a label only in part, and a request.
        block("TRUSTED CERTIFICATE", "QUJD"),
        block("CERTIFICATE REQUEST", "QUJD"),
        "-----BEGIN CERTIFICATE-----\nQUJD\n-----END CERTIFICATE REQUEST-----\n".into(),
        "-----BEGIN CERTIFICATE----\nQUJD\n-----END CERTIFICATE-----\n".into(),
        "-----BEGINCERTIFICATE-----\nQUJD\n-----ENDCERTIFICATE-----\n".into(),
        // No body, a body that is not base64, text around the block.
        "-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n".into(),
        block(CERTIFICATE, "QUJD QUJD"),
        // A blank line inside the body; padding anywhere but the end of
        // the last line, more than two of it, or nothing but padding.
        block(CERTIFICATE, "QUJD\n\nREVG"),
        block(CERTIFICATE, "QUJD\n \nREVG"),
        block(CERTIFICATE, "QUI=\nREVG"),
        block(CERTIFICATE, "QU=D"),
        block(CERTIFICATE, "=QUJ"),
        block(CERTIFICATE, "Q==="),
        block(CERTIFICATE, "QUJD\n=="),
        block(CERTIFICATE, "Proc-Type: 4,ENCRYPTED\nQUJD"),
        format!("subject=node\n{one}"),
        format!("{one}trailing"),
        // A block cut short at either end.
        "-----BEGIN CERTIFICATE-----\nQUJD\n".into(),
        "QUJD\n-----END CERTIFICATE-----\n".into(),
    ] {
        assert!(!is_one_pem_block(pem.as_bytes(), CERTIFICATE), "{pem:?}");
    }
    // Text that is not ASCII, in the body or outside the block.
    assert!(!is_one_pem_block(
        block(CERTIFICATE, "QUJDé").as_bytes(),
        CERTIFICATE
    ));
    assert!(!is_one_pem_block(
        &[one.as_bytes(), &[0xFF]].concat(),
        CERTIFICATE
    ));
    assert!(!is_one_pem_block(
        &[one.as_bytes(), &[0]].concat(),
        CERTIFICATE
    ));
}

/// A stream write does not shorten a File, so a shorter certificate
/// written over a longer one leaves the longer one's tail behind it. Every
/// such tail fails, at whatever octet the shorter one ends.
#[test]
fn the_tail_of_a_longer_block_behind_a_shorter_one_fails() {
    let longer = block(
        CERTIFICATE,
        &"QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo=\n".repeat(4),
    );
    let shorter = block(CERTIFICATE, "QUJD");
    assert!(shorter.len() < longer.len());
    let mut written = longer.clone().into_bytes();
    written[..shorter.len()].copy_from_slice(shorter.as_bytes());
    assert!(!is_one_pem_block(&written, CERTIFICATE));

    // Whatever the shorter block's length, down to one octet less than
    // the longer one: only the whole block, or the block without its last
    // line end, passes.
    for kept in 0..=longer.len() {
        let mut written = longer.clone().into_bytes();
        let shorter = block(CERTIFICATE, &"A".repeat(4 * (kept / 4 + 1)));
        let end = shorter.len().min(written.len());
        written[..end].copy_from_slice(&shorter.as_bytes()[..end]);
        let whole = shorter.len() >= longer.len() - 1 && shorter.len() <= longer.len();
        if shorter.len() < longer.len() - 1 {
            assert!(!is_one_pem_block(&written, CERTIFICATE), "{kept}");
        } else if whole {
            assert!(is_one_pem_block(&written, CERTIFICATE), "{kept}");
        }
    }
}

#[test]
fn the_size_cap_is_exact() {
    let frame = block(CERTIFICATE, "").len();
    let mut body = vec![b'A'; MAX_CERTIFICATE_PEM_OCTETS - frame];
    let pem = block(CERTIFICATE, core::str::from_utf8(&body).unwrap());
    assert_eq!(pem.len(), MAX_CERTIFICATE_PEM_OCTETS);
    assert!(is_one_pem_block(pem.as_bytes(), CERTIFICATE));
    body.push(b'A');
    let pem = block(CERTIFICATE, core::str::from_utf8(&body).unwrap());
    assert!(!is_one_pem_block(pem.as_bytes(), CERTIFICATE));
}

/// Waiting certificates count as waiting, and neither they nor the
/// changes that carry them print a File's text.
#[test]
fn waiting_certificates_wait_and_print_their_lengths() {
    use super::{ScPortCertificatePems, ScPortChanges};
    let mut changes = ScPortChanges::default();
    assert!(changes.is_empty());
    let pem = block(CERTIFICATE, "c2VjcmV0");
    changes.certificates = Some(ScPortCertificatePems {
        operational: pem.clone().into_bytes(),
        issuers: [pem.clone().into_bytes(), vec![]],
    });
    assert!(!changes.is_empty());
    let shown = format!("{changes:?}");
    assert!(
        !shown.contains("BEGIN") && !shown.contains("c2VjcmV0"),
        "{shown}"
    );
    let lengths = format!(
        "operational_octets: {0}, issuer_octets: [{0}, 0]",
        pem.len()
    );
    assert!(shown.contains(&lengths), "{shown}");
}

/// A link that does not say how it changes takes no change: preparing is
/// refused, as checking is.
#[test]
fn a_link_prepares_nothing_by_default() {
    use super::{ScPortChanges, ScPortRefusal, ScPortSettings, ScPortStatus};
    use crate::enums::ScHubConnectorState;

    struct Fixed;
    impl ScPortStatus for Fixed {
        fn hub_connector_state(&self) -> ScHubConnectorState {
            ScHubConnectorState::CONNECTED_TO_PRIMARY
        }
        fn vmac(&self) -> Option<[u8; 6]> {
            None
        }
        fn settings(&self) -> Option<ScPortSettings> {
            None
        }
    }
    let changes = ScPortChanges::default();
    assert!(!Fixed.can_change());
    assert_eq!(Fixed.check(&changes), Err(ScPortRefusal::not_changeable()));
    let refused = Fixed.prepare(&changes).map(drop);
    assert_eq!(refused, Err(ScPortRefusal::not_changeable()));
}

/// An activation's reconnect runs its work once when run, and none when
/// dropped; its `Debug` output says only whether there is work.
#[test]
fn a_reconnect_runs_its_work_once_when_run() {
    use super::ScPortReconnect;
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicUsize, Ordering};

    let runs = Arc::new(AtomicUsize::new(0));
    let counted = || {
        let runs = Arc::clone(&runs);
        ScPortReconnect::new(move || {
            runs.fetch_add(1, Ordering::SeqCst);
        })
    };
    counted().run();
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    drop(counted());
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    ScPortReconnect::none().run();
    assert_eq!(format!("{:?}", counted()), "ScPortReconnect(true)");
    assert_eq!(
        format!("{:?}", ScPortReconnect::none()),
        "ScPortReconnect(false)"
    );
}
