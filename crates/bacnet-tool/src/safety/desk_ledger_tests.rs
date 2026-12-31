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

/// A ledger file of `count` entries, each at its own analog output, the
/// last one's id and sequence number as given.
fn held(count: u64, last: (u64, u64)) -> serde_json::Value {
    let entries: Vec<serde_json::Value> = (1..=count)
        .map(|id| {
            let mut entry = commanded(12);
            entry["instance"] = json!(1_000 + id);
            (entry["id"], entry["seq"]) = if id == count {
                (json!(last.0), json!(last.1))
            } else {
                (json!(id), json!(1))
            };
            entry
        })
        .collect();
    json!({ "version": VERSION, "entries": entries })
}

/// The desk of `writer` over `file`, in `dir`.
fn over(dir: &std::path::Path, file: &serde_json::Value, writer: Origin) -> Desk {
    std::fs::write(dir.join(FILE), file.to_string()).unwrap();
    let desk = Desk::open(Some(dir), context(), writer);
    assert_eq!(desk.missing(), None);
    desk
}

/// Whatever the save would refuse is refused when the write is planned,
/// before anyone could be asked, saying why (#3332): nothing is sent but
/// the reads, and the ledger is left as it was.
#[tokio::test(start_paused = true)]
async fn what_the_ledger_could_not_record_is_refused_when_planned() {
    type Edit = fn(&mut WriteSpec);
    let most = MAX_ENTRIES as u64;
    let id = (1_u64 << 53) - 1;
    let same: Edit = |_| {};
    // Nine values of 1 MiB, each twice its size in hex: within what loads,
    // past what a save that records may leave.
    let mut large = held(9, (9, 1));
    let mut value = bytes::BytesMut::new();
    let megabyte = PropertyValue::OctetString(vec![0x55; 1 << 20]);
    encode_property_value(&mut value, &megabyte).unwrap();
    let hex: String = value.iter().map(|byte| format!("{byte:02X}")).collect();
    for entry in large["entries"].as_array_mut().unwrap() {
        entry["written"]["bytes"] = json!(hex);
    }
    let special = "can't be written";
    let tui = Origin::tui;
    let cases: [(&str, serde_json::Value, Origin, Edit); 10] = [
        (special, held(1, (1, 1)), tui(), |s| {
            s.property = PropertyIdentifier::ALL;
        }),
        (special, held(1, (1, 1)), tui(), |s| {
            s.property = PropertyIdentifier::REQUIRED;
        }),
        (special, held(1, (1, 1)), tui(), |s| {
            s.property = PropertyIdentifier::OPTIONAL;
        }),
        ("array index is 4294967295", held(1, (1, 1)), tui(), |s| {
            (s.property, s.index) = (PropertyIdentifier::STATE_TEXT, Some(u32::MAX));
        }),
        ("instance is past 4194303", held(1, (1, 1)), tui(), |s| {
            s.device = 4_194_304;
        }),
        ("at most 10000", held(most, (most, 1)), tui(), same),
        ("its id is 0 or past", held(1, (id, 1)), tui(), same),
        ("sequence number is past", held(1, (1, id)), tui(), same),
        ("more than 16777216", large, tui(), same),
        ("breaks the rule", held(1, (1, 1)), Origin::cli(""), same),
    ];
    for (says, file, writer, edit) in cases {
        let dir = tempfile::tempdir().unwrap();
        let lab = lab().await;
        let desk = over(dir.path(), &file, writer);
        let before = std::fs::read(dir.path().join(FILE)).unwrap();
        let held = desk.entries();
        let mut spec = spec(at(&A));
        edit(&mut spec);
        if spec.property != PropertyIdentifier::PRESENT_VALUE {
            (spec.value, spec.priority) = (Some("\"x\"".into()), None);
        }
        let planned = desk
            .prepare(&lab.client, &lab.rate, &Armed, &[spec], false, false)
            .await;
        let Err(Unplanned::Unrecordable { preview, why }) = planned else {
            panic!("{says}: {planned:?}");
        };
        assert!(why.contains(says), "{says}: {why}");
        assert_eq!(preview.items.len(), 1);
        assert!(no_write(&lab), "{says}");
        assert_eq!(desk.entries(), held, "{says}");
        assert_eq!(std::fs::read(dir.path().join(FILE)).unwrap(), before);
    }
}

/// One write of a batch that the ledger couldn't record refuses them all,
/// as the save does.
#[tokio::test(start_paused = true)]
async fn a_batch_with_one_write_it_cannot_record_is_refused_whole() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab().await;
    let desk = over(dir.path(), &held(1, (1, 1)), Origin::tui());
    let good = spec(at(&A));
    let bad = WriteSpec {
        property: PropertyIdentifier::ALL,
        value: Some("\"x\"".into()),
        priority: None,
        ..good.clone()
    };
    let planned = desk
        .prepare(&lab.client, &lab.rate, &Armed, &[good, bad], true, false)
        .await;
    let Err(Unplanned::Unrecordable { preview, why }) = planned else {
        panic!("{planned:?}");
    };
    assert_eq!(preview.items.len(), 2);
    assert!(why.contains("can't be written"), "{why}");
    assert!(no_write(&lab));
}

/// A batch whose whole-array write drops the ledger's newest entry, and
/// which adds another, is planned and sent: planning it numbers the new
/// entry as the save does.
#[tokio::test(start_paused = true)]
async fn a_batch_that_drops_the_newest_entry_is_planned_and_sent() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab().await;
    lab.client.add_device(DEVICE, &A).await.unwrap();
    // The person's: the whole array, two others, then the array's element
    // 2, kept apart by an agent's element 1 (entry 4) since reverted.
    let text = |id: u64, instance: u32, index: Option<u32>| {
        let mut entry = commanded(12);
        (entry["id"], entry["seq"]) = (json!(id), json!(id));
        entry["instance"] = json!(instance);
        entry["property"] = json!(PropertyIdentifier::STATE_TEXT.to_raw());
        (entry["priority"], entry["commandable"]) = (json!(null), json!(false));
        entry["index"] = json!(index);
        entry["written"] = json!({ "bytes": "720041", "text": "\"A\"" });
        entry
    };
    let entries = [
        text(1, 1, None),
        text(2, 2, None),
        text(3, 3, None),
        text(5, 1, Some(2)),
    ];
    let file = json!({ "version": VERSION, "entries": entries });
    let mut desk = over(dir.path(), &file, Origin::tui());
    let whole = WriteSpec {
        property: PropertyIdentifier::STATE_TEXT,
        value: Some("\"x\"".into()),
        priority: None,
        ..spec(at(&A))
    };
    let batch = [whole, spec(at(&A))];
    let preview = desk
        .prepare(&lab.client, &lab.rate, &Armed, &batch, true, false)
        .await
        .unwrap_or_else(|why| panic!("{why}"));
    let done = desk
        .execute(&lab.client, &lab.rate, &Armed, &preview, false)
        .await;
    let outcomes: Vec<&Outcome> = done.iter().map(|sent| &sent.outcome).collect();
    assert_eq!(outcomes, [&Outcome::Ack, &Outcome::Ack]);
    let ids: Vec<u64> = desk.entries().iter().map(|e| e.id).collect();
    assert_eq!(ids.len(), 4, "{ids:?}");
    assert!(!ids.contains(&5), "the element's entry is gone: {ids:?}");
}

/// A change that is blocked, or for a person only, gets that refusal even
/// when the ledger couldn't record it either: the plan comes back for the
/// front end to refuse.
#[tokio::test(start_paused = true)]
async fn a_blocked_or_person_only_change_keeps_its_own_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab().await;
    let most = MAX_ENTRIES as u64;
    let desk = over(dir.path(), &held(most, (most, 1)), Origin::tui());
    let blocked = WriteSpec {
        priority: Some(6),
        ..spec(at(&A))
    };
    let preview = desk
        .prepare(&lab.client, &lab.rate, &Armed, &[blocked], false, false)
        .await
        .unwrap();
    assert!(matches!(preview.gate, Gate::Blocked(_)), "{preview:?}");
    let person_only = WriteSpec {
        object: ObjectIdentifier::new(ObjectType::NETWORK_PORT, 1).unwrap(),
        property: PropertyIdentifier::COMMAND,
        value: Some("7".into()),
        priority: None,
        ..spec(at(&A))
    };
    let preview = desk
        .prepare(&lab.client, &lab.rate, &Armed, &[person_only], false, false)
        .await
        .unwrap();
    assert!(preview.person_only().is_some(), "{preview:?}");
}

/// A ledger that filled up while the person read the preview refuses the
/// write at the save, for that reason and not as a target that changed:
/// nothing is sent, and the ledger stays as it was.
#[tokio::test(start_paused = true)]
async fn a_ledger_full_since_the_preview_refuses_at_the_save() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab().await;
    lab.client.add_device(DEVICE, &A).await.unwrap();
    let most = MAX_ENTRIES as u64;
    let mut desk = over(dir.path(), &held(most - 1, (most - 1, 1)), Origin::tui());
    let specs = [spec(at(&A))];
    let preview = desk
        .prepare(&lab.client, &lab.rate, &Armed, &specs, false, false)
        .await
        .unwrap();
    let mut other = preview.items[0].clone();
    other.spec.object = ObjectIdentifier::new(ObjectType::ANALOG_OUTPUT, 2).unwrap();
    let ledger = desk.ledger.as_mut().unwrap();
    ledger.begin(&other, "r", "t", Default::default(), &Origin::tui());
    ledger.save().unwrap();
    let held = desk.entries();
    assert_eq!(held.len(), MAX_ENTRIES);
    let done = desk
        .execute(&lab.client, &lab.rate, &Armed, &preview, false)
        .await;
    let Outcome::NotSent(why) = &done[0].outcome else {
        panic!("{done:?}");
    };
    assert!(why.contains("at most 10000"), "{why}");
    assert!(no_write(&lab));
    assert_eq!(desk.entries(), held);
    assert_eq!(Ledger::open(dir.path()).unwrap().entries(), held.as_slice());
}
