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
/// refused, as checking is, and so is running a stored set from the start;
/// it names no certificate it runs.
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
    let refused = Fixed.restore(&changes).map(drop);
    assert_eq!(refused, Err(ScPortRefusal::not_changeable()));
    let unnamed = Fixed.certificates().unwrap_err();
    assert_eq!(unnamed.details, "the link names no certificates it runs");
    let unmade = Fixed.signing_request().unwrap_err();
    assert_eq!(
        unmade.property,
        Some(crate::enums::PropertyIdentifier::CERTIFICATE_SIGNING_REQUEST_FILE)
    );
}

/// Each timer row counts whole seconds: a link's timer with a part of one
/// is refused alone, naming its row, and whole ones pass.
#[test]
fn a_timer_with_a_part_of_a_second_is_refused_by_name() {
    use super::ScPortSettings;
    use crate::enums::PropertyIdentifier as P;
    use core::time::Duration;

    assert_eq!(ScPortSettings::default().check_whole_seconds(), Ok(()));
    type Set = fn(&mut ScPortSettings, Duration);
    let timers: [(Set, P); 5] = [
        (|s, t| s.minimum_reconnect = t, P::SC_MINIMUM_RECONNECT_TIME),
        (|s, t| s.maximum_reconnect = t, P::SC_MAXIMUM_RECONNECT_TIME),
        (|s, t| s.connect_wait = t, P::SC_CONNECT_WAIT_TIMEOUT),
        (|s, t| s.disconnect_wait = t, P::SC_DISCONNECT_WAIT_TIMEOUT),
        (|s, t| s.heartbeat = t, P::SC_HEARTBEAT_TIMEOUT),
    ];
    for (set, row) in timers {
        let mut settings = ScPortSettings::default();
        set(&mut settings, Duration::from_millis(5_500));
        let refused = settings.check_whole_seconds().unwrap_err();
        assert_eq!(refused.property, Some(row));
        assert!(refused.details.contains("5.5s"), "{}", refused.details);
        set(&mut settings, Duration::from_secs(5));
        assert_eq!(settings.check_whole_seconds(), Ok(()), "{row}");
    }
}

/// A link that implements only `prepare` checks through it: `check`
/// answers as `prepare` does, and drops what it built.
#[test]
fn a_check_asks_the_preparation_by_default() {
    use super::{
        ScPortChanges, ScPortReconnect, ScPortRefusal, ScPortSettings, ScPortStatus, ScPortSwap,
    };
    use crate::enums::{ErrorClass, ErrorCode, ScHubConnectorState};
    use alloc::boxed::Box;
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct Built(Arc<AtomicUsize>);
    impl ScPortSwap for Built {
        fn swap(self: Box<Self>) -> Result<ScPortReconnect, ScPortRefusal> {
            Ok(ScPortReconnect::none())
        }
    }
    impl Drop for Built {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    #[derive(Default)]
    struct Prepares {
        refuse: AtomicBool,
        dropped: Arc<AtomicUsize>,
    }
    impl ScPortStatus for Prepares {
        fn hub_connector_state(&self) -> ScHubConnectorState {
            ScHubConnectorState::CONNECTED_TO_PRIMARY
        }
        fn vmac(&self) -> Option<[u8; 6]> {
            None
        }
        fn settings(&self) -> Option<ScPortSettings> {
            None
        }
        fn prepare(&self, _: &ScPortChanges) -> Result<Box<dyn ScPortSwap>, ScPortRefusal> {
            if self.refuse.load(Ordering::SeqCst) {
                let error = (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE);
                return Err(ScPortRefusal::new(error, "expired"));
            }
            Ok(Box::new(Built(Arc::clone(&self.dropped))))
        }
    }
    let (link, changes) = (Prepares::default(), ScPortChanges::default());
    assert_eq!(link.check(&changes), Ok(()));
    assert_eq!(link.dropped.load(Ordering::SeqCst), 1, "kept what it built");
    link.refuse.store(true, Ordering::SeqCst);
    let prepared = link.prepare(&changes).map(drop);
    assert_eq!(link.check(&changes), prepared);
    assert!(prepared.is_err());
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
