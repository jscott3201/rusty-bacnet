//! The desk and a ledger file it can't trust (#2985), against the scripted
//! device: a refused file is left as it is and nothing is reverted from
//! it; a write the ledger couldn't load again, or one past the ledger's
//! cap, is not sent.

use bacnet_types::enums::ConfirmedServiceChoice;
use serde_json::json;

use super::*;
use crate::safety::ledger::{FILE, MAX_ENTRIES, Refusal, VERSION};

/// AO:1 of device 7 at A commanded at priority 12, as an earlier write left
/// it, with `priority` in its place.
fn commanded(priority: u8) -> serde_json::Value {
    json!({
        "id": 1, "run": "earlier", "at": "2026-12-06T00:00:00.000Z",
        "device": DEVICE, "address": at(&A).to_string(),
        "object_type": ObjectType::ANALOG_OUTPUT.to_raw(), "instance": 1,
        "property": PropertyIdentifier::PRESENT_VALUE.to_raw(),
        "priority": priority, "commandable": true, "before": null,
        "written": { "bytes": "4440A00000", "text": "5" },
        "state": "applied", "seq": 1,
    })
}

/// No WriteProperty went out.
fn no_write(lab: &Lab) -> bool {
    requests(&lab.sent)
        .iter()
        .all(|(service, _)| *service != ConfirmedServiceChoice::WRITE_PROPERTY)
}

/// A refused ledger (an entry at priority 17) leaves the desk without a
/// ledger: it says why, naming the file; it refuses every write and lets
/// the lock go; revert all sends nothing; keeping flags nothing; and the
/// file is left byte for byte.
#[tokio::test(start_paused = true)]
async fn a_refused_ledger_is_left_as_it_is_and_nothing_is_reverted_from_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE);
    let text = json!({ "version": VERSION, "entries": [commanded(17)] }).to_string();
    std::fs::write(&path, &text).unwrap();
    let lab = lab().await;
    lab.client.add_device(DEVICE, &A).await.unwrap();
    let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
    let missing = desk.missing().unwrap().to_string();
    assert!(missing.contains(&path.display().to_string()), "{missing}");
    assert!(missing.contains("priority is outside 1 to 16"), "{missing}");
    let refusal = desk.ledger_error().and_then(|e| e.refusal()).cloned();
    assert!(
        matches!(refusal, Some(Refusal::Entry { id: 1, .. })),
        "{refusal:?}"
    );
    let second = Desk::open(Some(dir.path()), context(), Origin::mcp("agent"));
    assert_eq!(
        second.missing(),
        Some(missing.as_str()),
        "the lock was let go"
    );
    drop(second);

    let done = desk.revert(&lab.client, &lab.rate, &Armed, |_| true).await;
    assert!(done.is_empty(), "{done:?}");
    assert!(lab.sent.unicasts().is_empty(), "nothing sent");
    let preview = Preview {
        address: at(&A),
        device: DEVICE,
        items: Vec::new(),
        batch: false,
        reverts: false,
        gate: Gate::Allowed(Tier::T1),
        why: None,
    };
    assert_eq!(
        desk.write_refusal(&Armed, &preview, false),
        Some(missing.clone())
    );
    assert!(!desk.keep_all());
    desk.settle_abandoned(&Armed).await;
    drop(desk);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        text,
        "left as it is"
    );
}

/// A write whose entry the ledger couldn't load again (its value doesn't
/// decode, or it names `all`) is refused before it is sent, saying why,
/// and the ledger keeps nothing of it.
#[tokio::test(start_paused = true)]
async fn a_write_the_ledger_could_not_load_again_is_not_sent() {
    type Spoil = fn(&mut Planned);
    let spoils: [(&str, Spoil); 2] = [
        ("doesn't decode", |item| item.value.bytes = vec![0x3F]),
        ("can't be written", |item| {
            item.spec.property = PropertyIdentifier::ALL;
        }),
    ];
    for (says, spoil) in spoils {
        let dir = tempfile::tempdir().unwrap();
        let lab = lab().await;
        lab.client.add_device(DEVICE, &A).await.unwrap();
        let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
        let specs = [spec(at(&A))];
        let mut preview = desk
            .prepare(&lab.client, &lab.rate, &Armed, &specs, false, false)
            .await
            .unwrap();
        spoil(&mut preview.items[0]);
        let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
        let Outcome::NotSent(why) = &done[0].outcome else {
            panic!("{done:?}");
        };
        assert!(
            why.contains("can't be recorded") && why.contains(says),
            "{why}"
        );
        assert!(no_write(&lab), "{says}");
        assert!(desk.entries().is_empty(), "{says}");
        assert!(Ledger::open(dir.path()).unwrap().entries().is_empty());
    }
}

/// A ledger holding as many changes as it keeps records no new one: the
/// write is refused before it is sent, and the ledger stays as it was.
#[tokio::test(start_paused = true)]
async fn a_full_ledger_records_no_new_write() {
    let dir = tempfile::tempdir().unwrap();
    let entries: Vec<serde_json::Value> = (1..=MAX_ENTRIES as u64)
        .map(|id| {
            let mut entry = commanded(12);
            entry["id"] = json!(id);
            entry["instance"] = json!(1_000 + id);
            entry
        })
        .collect();
    let file = json!({ "version": VERSION, "entries": entries });
    std::fs::write(dir.path().join(FILE), file.to_string()).unwrap();
    let lab = lab().await;
    lab.client.add_device(DEVICE, &A).await.unwrap();
    let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
    let held = desk.entries();
    let specs = [spec(at(&A))];
    let preview = desk
        .prepare(&lab.client, &lab.rate, &Armed, &specs, false, false)
        .await
        .unwrap();
    let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
    let Outcome::NotSent(why) = &done[0].outcome else {
        panic!("{done:?}");
    };
    assert!(why.contains("at most 10000"), "{why}");
    assert!(no_write(&lab));
    assert_eq!(desk.entries(), held);
    assert_eq!(Ledger::open(dir.path()).unwrap().entries(), held.as_slice());
}
