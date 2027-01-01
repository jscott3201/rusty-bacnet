//! The parts of `sc-cert` (#2852) that need no device: a step is recorded
//! before it is sent, or not sent; the refusals before anything is read;
//! the hub warning; and the certificate checks before anything is sent.

use std::sync::atomic::{AtomicBool, Ordering};

use bacnet_tool::safety::audit::Context;
use bacnet_tool::safety::ledger::Origin;
use clap::Parser;

use super::*;

/// `sc-cert` with `args` after it, as parsed. On the thread `main` parses
/// on: in a debug build clap's derived parser builds every command's
/// arguments in one frame, about 1.5 MiB of stack for any command line,
/// more than the 1 MiB test threads of CI's stack guard (#953).
pub(crate) fn step(args: &[&str]) -> ScCertStep {
    let line: Vec<String> = ["bacnet", "sc-cert"]
        .into_iter()
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect();
    let cli = crate::parse_on_large_stack(move || Cli::try_parse_from(line));
    match cli.unwrap().command {
        Some(Command::ScCert { step }) => step,
        other => panic!("{other:?}"),
    }
}

fn caller(dangerous: bool) -> OneShot {
    OneShot {
        command: COMMAND,
        dangerous,
        person: false,
        certs: Box::default(),
    }
}

fn desk(dir: Option<&Path>) -> Desk {
    let context = Context {
        profile: Some("lab".into()),
        transport: "BIP",
        local: "10.0.0.2:47808".into(),
    };
    Desk::open(dir, context, Origin::cli("ops"))
}

/// With no audit log the step never runs; with one, its `sending` record
/// is on disk before it runs.
#[tokio::test]
async fn a_step_is_recorded_before_it_is_sent_or_not_sent() {
    let ran = AtomicBool::new(false);
    let send = || async { ran.store(true, Ordering::SeqCst) };
    let caller = caller(false);
    let unlogged = recorded_first(&desk(None), &caller, json!({}), send).await;
    assert!(unlogged.unwrap_err().contains("no audit log is open"));
    assert!(!ran.load(Ordering::SeqCst), "not sent");

    let dir = tempfile::tempdir().unwrap();
    let logged = desk(Some(dir.path()));
    let log = dir.path().join("audit.jsonl");
    let send = || async {
        let audit = std::fs::read_to_string(&log).unwrap();
        let record: Value = serde_json::from_str(audit.trim()).unwrap();
        (&record["event"], &record["step"]) == (&json!("sending"), &json!("validate"))
    };
    let fields = json!({ "step": "validate" });
    assert!(
        recorded_first(&logged, &caller, fields, send)
            .await
            .unwrap()
    );
}

/// Before anything is read: a port no Network Port can have, stdin not a
/// terminal (for a person only, naming why), and an activation on a
/// profile without dangerous operations.
#[test]
fn a_step_is_refused_before_anything_is_read() {
    let validate = step(&["validate", "--profile", "lab", "100", "2"]);
    let activate = step(&["activate", "--profile", "lab", "100", "2"]);
    let unnumbered = step(&["validate", "--profile", "lab", "100", "4194304"]);
    let blocked = refusal(&unnumbered, &caller(true), true).unwrap();
    assert_eq!(blocked.reason, Reason::Blocked);
    assert!(
        blocked
            .message
            .contains("no Network Port has instance 4194304")
    );

    for step in [&validate, &activate] {
        let piped = refusal(step, &caller(true), false).unwrap();
        assert_eq!(piped.reason, Reason::PersonOnly);
        assert_eq!(piped.tier, Some(Tier::T3));
        assert!(
            piped.message.contains("is for a person only: "),
            "{}",
            piped.message
        );
        assert!(piped.message.contains("--accept-tier doesn't cover it"));
    }
    let port_command = refusal(&validate, &caller(true), false).unwrap().message;
    assert!(
        port_command.contains("can restart or disconnect the port"),
        "{port_command}"
    );

    let undangerous = refusal(&activate, &caller(false), true).unwrap();
    assert_eq!(undangerous.reason, Reason::Blocked);
    assert!(undangerous.message.contains("dangerous = true"));
    assert!(refusal(&validate, &caller(false), true).is_none());
    assert!(refusal(&activate, &caller(true), true).is_none());
}

/// A profile on a hub warns of every step, an activation's warning names
/// the cut; a device on another network may be behind one; a local device
/// on B/IP has no warning.
#[test]
fn a_way_through_a_hub_is_warned_of() {
    let stage = step(&["validate", "--profile", "lab", "100", "2"]);
    let activate = step(&["activate", "--profile", "lab", "100", "2"]);
    let hub = hub_warning("SC", true, &activate).unwrap();
    assert!(hub.contains("through a BACnet/SC hub"), "{hub}");
    assert!(hub.contains("can't be undone"), "{hub}");
    let staged = hub_warning("SC", true, &stage).unwrap();
    assert!(staged.contains("takes effect at an activation"), "{staged}");
    let routed = hub_warning("BIP", false, &activate).unwrap();
    assert!(
        routed.contains("may go through a BACnet/SC hub"),
        "{routed}"
    );
    assert_eq!(hub_warning("BIP", true, &activate), None);
    assert_eq!(hub_warning("MSTP", true, &stage), None);
}

/// A file that isn't one certificate of the slot's kind is refused, and so
/// are one larger than a certificate File takes and anything but a regular
/// file; a fitting one comes back with its SHA-256.
#[cfg(feature = "sc-tls")]
#[test]
fn only_a_certificate_of_the_slot_s_kind_is_staged() {
    use bacnet_test_pki::{Ca, Spec};
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::new();
    let leaf = ca.leaf(Spec::names(["device"]));
    let file = |name: &str, text: &[u8]| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let leaf_pem = file("leaf.pem", leaf.pem().as_bytes());
    let ca_pem = file("ca.pem", ca.pem().as_bytes());
    let key = file("key.pem", leaf.key().pem().as_bytes());
    let large = file("large.pem", &vec![b'A'; 70_000]);
    let (ops, issuer) = (CertificateSlot::Operational, CertificateSlot::FirstIssuer);
    let (pem, sha256) = certificate(ops, &leaf_pem).unwrap();
    assert_eq!(pem, leaf.pem().as_bytes());
    assert_eq!(
        sha256,
        bacnet_ops::sc_port::check_certificate(ops, &pem).unwrap()
    );
    assert!(certificate(issuer, &ca_pem).is_ok());
    for (slot, path) in [(issuer, &leaf_pem), (ops, &ca_pem), (ops, &key)] {
        let why = certificate(slot, path).unwrap_err();
        assert!(why.starts_with(&path.display().to_string()), "{why}");
    }
    let why = certificate(ops, &large).unwrap_err();
    assert!(why.contains("more than 65536 octets"), "{why}");
    assert!(certificate(ops, &dir.path().join("none.pem")).is_err());
    let why = certificate(ops, dir.path()).unwrap_err();
    assert!(why.ends_with("is not a regular file"), "{why}");
}

/// A FIFO given as the certificate is refused at once: the file is opened
/// without waiting for a writer, and the open file is what is checked.
#[cfg(all(unix, feature = "sc-tls"))]
#[test]
fn a_fifo_given_as_the_certificate_is_refused_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("device.pem");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success());
    let (tx, rx) = std::sync::mpsc::channel();
    let path = fifo.clone();
    // On a thread of its own, so an open that waits fails the test rather
    // than hanging it.
    std::thread::spawn(move || {
        let _ = tx.send(certificate(CertificateSlot::Operational, &path));
    });
    let read = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("refused at once, not blocked opening the FIFO");
    let why = read.unwrap_err();
    assert!(why.ends_with("is not a regular file"), "{why}");
}

/// What a step came to, printed: a File a stage stopped in is empty or may
/// be, a verdict that couldn't be read and a failed one are errors, as is
/// a refusal; a passed verdict and a stage that went through are not.
#[test]
fn a_step_that_left_something_unknown_fails() {
    let done = |step, outcome, said| Done {
        device: 100,
        step,
        outcome,
        said,
        audit: None,
    };
    let printed = |done: Done| print(&done, OutputFormat::Json).map_err(|e| e.to_string());
    let timeout = Outcome::Timeout;
    let refused = Outcome::Denied;
    let empty = printed(done("stage", refused, json!({ "file_state": "empty" })));
    assert!(empty.unwrap_err().contains("is empty now"));
    let unknown = printed(done("stage", timeout, json!({ "file_state": "unknown" })));
    let unknown = unknown.unwrap_err();
    assert!(unknown.contains("the File may be empty"), "{unknown}");
    assert!(unknown.contains("no answer"), "{unknown}");
    let unread = json!({ "verdict_unread": "no answer" });
    let unread = printed(done("validate", Outcome::Ack, unread)).unwrap_err();
    assert!(
        unread.contains("verdict could not be read: no answer"),
        "{unread}"
    );
    let failed = json!({ "verdict": "failed", "passed": false });
    assert!(printed(done("validate", Outcome::Ack, failed)).is_err());
    let passed = json!({ "verdict": "passed", "passed": true });
    assert!(printed(done("validate", Outcome::Ack, passed)).is_ok());
    assert!(printed(done("stage", Outcome::Ack, json!({ "octets": 900 }))).is_ok());
}

/// A high-level error as the audit log's outcome: the device's policy, its
/// other refusals, and a request held back here, which wasn't sent (#3231).
#[test]
fn an_error_is_recorded_as_its_outcome() {
    use bacnet_types::error::Error as LowLevel;
    let remote = |class, code| OpsError::from(LowLevel::protocol(class, code));
    let denied = remote(ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED);
    assert_eq!(outcome(&denied), Outcome::Denied);
    let refused = remote(ErrorClass::PROPERTY, ErrorCode::WRITE_ACCESS_DENIED);
    let other = RemoteError::Error {
        class: ErrorClass::PROPERTY,
        code: ErrorCode::WRITE_ACCESS_DENIED,
    };
    assert_eq!(outcome(&refused), Outcome::Refused(other));
    let held = OpsError::Together(bacnet_types::error::TogetherError::TimeOver);
    assert_eq!(outcome(&held), Outcome::NotSent(held.to_string()));
}
