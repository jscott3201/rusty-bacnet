//! The desk on a disk that can't be written (#2969), against the scripted
//! device: a write or a revert whose `sending` record fails isn't sent, and
//! the ledger and its file aren't touched; nor is a write the ledger can't
//! record after it, whose result says what the file holds; an outcome
//! record that fails changes nothing already sent, and the result says it
//! is missing; and a record torn partway spoils only itself. Records and
//! saves fail through their own test seams, so on every platform; a record
//! that waits too long for the audit log's lock fails for real.

use serde_json::Value;

use super::*;
use crate::safety::audit;
use crate::safety::audit::testing::{fail_records, wait_for_the_lock, write_records};
use crate::safety::file::testing::{fail_directory_syncs, fail_publishes};
use crate::safety::ledger::State;

/// The ledger's file in `dir`, byte for byte.
fn file(dir: &Path) -> Vec<u8> {
    std::fs::read(dir.join(crate::safety::ledger::FILE)).unwrap()
}

/// The audit log's records in `dir`: each event and its outcome's result.
fn events(dir: &Path) -> Vec<(String, Value)> {
    let text = std::fs::read_to_string(dir.join(audit::FILE)).unwrap();
    text.lines()
        .map(|line| {
            let record: Value = serde_json::from_str(line).unwrap();
            let event = record["event"].as_str().unwrap().to_string();
            (event, record["outcome"]["result"].clone())
        })
        .collect()
}

/// The writes that went out, WritePropertyMultiple included.
fn written(lab: &Lab) -> usize {
    use ConfirmedServiceChoice as Service;
    requests(&lab.sent)
        .iter()
        .filter(|(service, _)| {
            [Service::WRITE_PROPERTY, Service::WRITE_PROPERTY_MULTIPLE].contains(service)
        })
        .count()
}

/// `specs` planned as they stand at A now.
async fn planned(desk: &Desk, lab: &Lab, specs: &[WriteSpec]) -> Preview {
    let batch = specs.len() > 1;
    desk.prepare(&lab.client, &lab.rate, &Armed, specs, batch, false)
        .await
        .unwrap()
}

/// A lab with device 7 known at A, and a desk holding one applied write of
/// 5 at priority 12 there; the send log cleared.
async fn wrote_one(dir: &Path) -> (Lab, Desk) {
    let lab = lab().await;
    lab.client.add_device(DEVICE, &A).await.unwrap();
    let mut desk = Desk::open(Some(dir), context(), Origin::default());
    let preview = planned(&desk, &lab, &[spec(at(&A))]).await;
    let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
    assert_eq!((&done[0].outcome, &done[0].audit), (&Outcome::Ack, &None));
    lab.sent.clear();
    (lab, desk)
}

/// A write that would join an entry already in the ledger, and one that
/// would make a new entry: with no `sending` record, neither is sent, the
/// result says why, and the ledger and its file are the ones before, with
/// no save tried: on a full disk it would fail too. Once the log takes
/// records again, the same write goes.
#[tokio::test(start_paused = true)]
async fn a_write_the_audit_log_cannot_record_first_is_not_sent() {
    for priority in [12, 13] {
        let dir = tempfile::tempdir().unwrap();
        let (lab, mut desk) = wrote_one(dir.path()).await;
        let (entries, bytes) = (desk.entries(), file(dir.path()));
        let next = WriteSpec {
            value: Some("6".into()),
            priority: Some(priority),
            ..spec(at(&A))
        };
        let preview = planned(&desk, &lab, &[next]).await;

        fail_records(|event| event == "sending");
        fail_publishes(Some(Box::new(|| panic!("the ledger was saved"))));
        let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
        write_records();
        fail_publishes(None);
        let Outcome::NotSent(why) = &done[0].outcome else {
            panic!("{done:?}");
        };
        assert!(
            why.contains("could not be recorded first") && why.contains("audit log"),
            "{why}"
        );
        assert_eq!((done[0].entry, &done[0].audit), (None, &None));
        assert_eq!(written(&lab), 0, "@{priority}");
        assert_eq!(desk.entries(), entries, "@{priority}");
        assert_eq!(file(dir.path()), bytes, "@{priority}");
        let last = events(dir.path()).pop().unwrap();
        assert_eq!(last, ("write".into(), "not-sent".into()));

        let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
        assert_eq!(done[0].outcome, Outcome::Ack, "@{priority}");
        assert_eq!(written(&lab), 1, "@{priority}");
    }
}

/// A write whose `sending` record finds another front end holding the
/// audit log's lock past the wait is refused as any write that can't be
/// recorded first: not sent, the ledger and its file as they were, the
/// refusal naming the lock file. Once the lock is let go the same write
/// goes (RB-3115).
#[tokio::test(start_paused = true)]
async fn a_write_whose_record_finds_the_audit_lock_held_is_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (lab, mut desk) = wrote_one(dir.path()).await;
    let (entries, bytes) = (desk.entries(), file(dir.path()));
    let next = WriteSpec {
        value: Some("6".into()),
        ..spec(at(&A))
    };
    let preview = planned(&desk, &lab, &[next]).await;
    let held = crate::safety::lock::open(&dir.path().join(audit::LOCK)).unwrap();
    std::fs::File::lock(&held).unwrap();
    wait_for_the_lock(std::time::Duration::from_millis(20));

    let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
    let Outcome::NotSent(why) = &done[0].outcome else {
        panic!("{done:?}");
    };
    assert!(why.contains("could not be recorded first"), "{why}");
    assert!(why.contains(audit::LOCK), "{why}");
    assert_eq!(done[0].entry, None);
    assert_eq!(written(&lab), 0);
    assert_eq!(desk.entries(), entries);
    assert_eq!(file(dir.path()), bytes);

    std::fs::File::unlock(&held).unwrap();
    let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
    assert_eq!(done[0].outcome, Outcome::Ack);
    assert_eq!(written(&lab), 1);
}

/// A preview of two writes whose second can't be recorded sends neither,
/// though the first was: both are reported, and recorded, as not sent.
#[tokio::test(start_paused = true)]
async fn a_batch_with_one_write_unrecorded_sends_none() {
    let dir = tempfile::tempdir().unwrap();
    let (lab, mut desk) = wrote_one(dir.path()).await;
    let (entries, bytes) = (desk.entries(), file(dir.path()));
    let before = events(dir.path()).len();
    let out_of_service = WriteSpec {
        property: PropertyIdentifier::OUT_OF_SERVICE,
        value: Some("true".into()),
        priority: None,
        ..spec(at(&A))
    };
    let preview = planned(&desk, &lab, &[spec(at(&A)), out_of_service]).await;

    let mut sending = 0;
    fail_records(move |event| {
        sending += usize::from(event == "sending");
        event == "sending" && sending == 2
    });
    let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
    write_records();
    assert_eq!(done.len(), 2);
    for sent in &done {
        assert!(matches!(sent.outcome, Outcome::NotSent(_)), "{done:?}");
    }
    assert_eq!(written(&lab), 0);
    assert_eq!(desk.entries(), entries);
    assert_eq!(file(dir.path()), bytes);
    let (write, not_sent) = ("write".to_string(), Value::from("not-sent"));
    assert_eq!(
        events(dir.path())[before..],
        [
            ("sending".into(), Value::Null),
            (write.clone(), not_sent.clone()),
            (write, not_sent)
        ]
    );
}

/// A write already sent whose outcome can't be recorded stands: it is
/// acknowledged and in the ledger, and its result says the audit log
/// doesn't hold it, and why.
#[tokio::test(start_paused = true)]
async fn a_sent_write_says_its_outcome_is_not_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let (lab, mut desk) = wrote_one(dir.path()).await;
    let next = WriteSpec {
        priority: Some(13),
        ..spec(at(&A))
    };
    let preview = planned(&desk, &lab, &[next]).await;
    fail_records(|event| event != "sending");
    let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
    write_records();
    assert_eq!(done[0].outcome, Outcome::Ack);
    assert_eq!(written(&lab), 1);
    assert_eq!(desk.entries().len(), 2, "its entry is kept");
    assert_eq!(done[0].entry, Some(desk.entries()[1].id));
    let why = done[0].audit.as_deref().unwrap();
    assert!(why.contains("cannot write the audit log"), "{why}");
    let line = done[0].describe();
    assert!(
        line.starts_with("acknowledged; not recorded in the audit log: ") && line.ends_with(why),
        "{line}"
    );
    let last = events(dir.path()).pop().unwrap();
    assert_eq!(last, ("sending".into(), Value::Null));
}

/// A revert is a write (#2968): it is recorded as `sending` once its target
/// was read and before it goes. Not recorded, it isn't sent, and the entry,
/// the slot and the file stay; its outcome unrecorded, it stands and says so.
#[tokio::test(start_paused = true)]
async fn a_revert_goes_only_once_it_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let (lab, mut desk) = wrote_one(dir.path()).await;
    let (entries, bytes) = (desk.entries(), file(dir.path()));
    let slots = slots_at(&lab.slots, &A);

    fail_records(|event| event == "sending");
    let done = desk.revert(&lab.client, &lab.rate, &Armed, |_| true).await;
    write_records();
    assert!(
        matches!(&done[0].outcome, Outcome::NotSent(why)
            if why.contains("could not be recorded first") && why.contains("the entry stays")),
        "{done:?}"
    );
    assert_eq!(written(&lab), 0);
    assert_eq!(slots_at(&lab.slots, &A), slots);
    assert_eq!(desk.entries(), entries);
    assert_eq!(file(dir.path()), bytes);

    let before = events(dir.path()).len();
    fail_records(|event| event == "revert");
    let done = desk.revert(&lab.client, &lab.rate, &Armed, |_| true).await;
    write_records();
    assert_eq!(done[0].outcome, Outcome::Ack);
    assert!(done[0].audit.is_some(), "{done:?}");
    assert_eq!(written(&lab), 1);
    assert!(desk.entries().is_empty());
    assert_eq!(
        events(dir.path())[before..],
        [("sending".into(), Value::Null)]
    );
}

/// The slot holds 5 from this ledger's entry; a write of 6 over it can't be
/// recorded as the disk fills up, with room for one save at most, so one
/// that had to be taken back couldn't be. The entry is still the applied 5,
/// in the file too, and a later run reverts it: the slot is empty again.
#[tokio::test(start_paused = true)]
async fn a_write_refused_on_a_full_disk_leaves_the_entry_it_joins_revertible() {
    let dir = tempfile::tempdir().unwrap();
    let (lab, mut desk) = wrote_one(dir.path()).await;
    let next = WriteSpec {
        value: Some("6".into()),
        ..spec(at(&A))
    };
    let preview = planned(&desk, &lab, &[next]).await;
    fail_records(|_| true);
    let mut saves = 0;
    fail_publishes(Some(Box::new(move || {
        saves += 1;
        saves > 1
    })));
    let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
    write_records();
    fail_publishes(None);
    assert!(matches!(done[0].outcome, Outcome::NotSent(_)), "{done:?}");
    drop(desk);

    let mut later = Desk::open(Some(dir.path()), context(), Origin::default());
    let [entry] = &later.entries()[..] else {
        panic!("{:?}", later.entries());
    };
    assert_eq!((entry.state, &*entry.written.text), (State::Applied, "5"));
    let done = later.revert(&lab.client, &lab.rate, &Armed, |_| true).await;
    assert_eq!(done[0].outcome, Outcome::Ack, "{done:?}");
    assert!(later.entries().is_empty());
}

/// A ledger that can't be saved once the `sending` record is written: the
/// write isn't sent, the log has it as `not-sent`, the desk's ledger is the
/// one before, and the result says what the file holds. Where nothing of
/// the save was written, or the old ledger went back over it, that is what
/// it held; where the save failed with the new file in place and putting
/// the old one back failed, it is the write, as `sending`, which the next
/// run settles as unknown.
#[tokio::test(start_paused = true)]
async fn a_write_the_ledger_cannot_record_is_not_sent_and_says_what_its_file_holds() {
    let as_it_was = "; its file is as it was";
    let listed = "; its file could not be put back and still lists this as sending, though it \
                  never went";
    // (which publishes, counted from 1, fail with nothing written, whether
    // the syncs after the others fail, what the result says)
    let cases = [
        (1..=9, false, as_it_was),
        (0..=0, true, as_it_was),
        (2..=2, true, listed),
    ];
    for (unwritten, syncs_fail, says) in cases {
        let dir = tempfile::tempdir().unwrap();
        let (lab, mut desk) = wrote_one(dir.path()).await;
        let (entries, bytes) = (desk.entries(), file(dir.path()));
        let before = events(dir.path()).len();
        let next = WriteSpec {
            value: Some("6".into()),
            ..spec(at(&A))
        };
        let preview = planned(&desk, &lab, &[next]).await;
        let mut nth = 0;
        fail_publishes(Some(Box::new(move || {
            nth += 1;
            unwritten.contains(&nth)
        })));
        fail_directory_syncs(syncs_fail);
        let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
        fail_publishes(None);
        fail_directory_syncs(false);

        let Outcome::NotSent(why) = &done[0].outcome else {
            panic!("{done:?}");
        };
        assert!(
            why.starts_with("the ledger could not be saved: ") && why.ends_with(says),
            "{why}"
        );
        assert_eq!(written(&lab), 0, "{says}");
        assert_eq!(desk.entries(), entries, "{says}");
        assert_eq!(
            events(dir.path())[before..],
            [
                ("sending".into(), Value::Null),
                ("write".into(), "not-sent".into())
            ],
        );
        drop(desk);
        if says == as_it_was {
            assert_eq!(file(dir.path()), bytes);
        }
        let mut later = Desk::open(Some(dir.path()), context(), Origin::default());
        later.settle_abandoned(&Armed).await;
        let state = later.entries()[0].state;
        let held = if says == listed {
            State::Unknown
        } else {
            State::Applied
        };
        assert_eq!(state, held, "{says}");
    }
}

/// A record a full disk cut short leaves part of a line with no end. The
/// next write's `sending` record starts on a line of its own, so it can be
/// read, as every record after it; only the torn one can't. The part is
/// left, and a log that ends as it should gets no blank line.
#[tokio::test(start_paused = true)]
async fn a_torn_record_does_not_swallow_the_next() {
    use std::io::Write as _;
    let dir = tempfile::tempdir().unwrap();
    let (lab, mut desk) = wrote_one(dir.path()).await;
    let log = dir.path().join(audit::FILE);
    let before = std::fs::read_to_string(&log).unwrap();
    let torn = r#"{"time":"2026-12-16T00:00:00.000Z","user":"op","ev"#;
    let mut other = std::fs::File::options().append(true).open(&log).unwrap();
    // Torn twice, the second time by another front end while this desk has
    // the log open: how the file ends is looked at for each record.
    for part in 0..2 {
        other.write_all(torn.as_bytes()).unwrap();
        let preview = planned(&desk, &lab, &[spec(at(&A))]).await;
        let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
        assert_eq!((&done[0].outcome, &done[0].audit), (&Outcome::Ack, &None));
        let text = std::fs::read_to_string(&log).unwrap();
        let added: Vec<_> = text.strip_prefix(&before).unwrap().lines().collect();
        let [fragment, sending, outcome] = added[part * 3..] else {
            panic!("{added:?}");
        };
        assert_eq!(fragment, torn);
        let [sending, outcome] =
            [sending, outcome].map(|line| serde_json::from_str::<Value>(line).unwrap());
        assert_eq!(sending["event"], "sending");
        assert_eq!(outcome["outcome"]["result"], "ack");
    }
}
