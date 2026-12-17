//! The ledger's merging, folding, settling and slot checks.

use bacnet_types::primitives::PropertyValue;

use super::super::{Effect, Gate, Occupancy, Tier};
use super::*;

pub(super) fn stored(value: f32) -> Stored {
    let mut buf = bytes::BytesMut::new();
    bacnet_encoding::primitives::encode_property_value(&mut buf, &PropertyValue::Real(value))
        .unwrap();
    Stored {
        bytes: buf.to_vec(),
        text: value.to_string(),
    }
}

pub(super) fn planned(value: Stored, before: Option<Stored>) -> Planned {
    Planned {
        spec: WriteSpec {
            address: DeviceAddress::local(&[10, 0, 0, 100, 0xBA, 0xC0]).unwrap(),
            device: 100,
            object: ObjectIdentifier::new(ObjectType::ANALOG_OUTPUT, 1).unwrap(),
            property: PropertyIdentifier::PRESENT_VALUE,
            index: None,
            value: None,
            priority: Some(8),
        },
        priority: Some(8),
        value,
        commandable: true,
        before,
        occupancy: Occupancy::Empty,
        effect: Effect::NotPresentValue,
        out_of_service: None,
        notes: Vec::new(),
        gate: Gate::Allowed(Tier::T2),
        why: None,
        person_only: None,
    }
}

#[test]
fn writes_merge_keep_the_first_pre_image_and_close_on_relinquish() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(dir.path()).unwrap();
    let backup = ledger.entries().to_vec();
    let id = ledger.begin(
        &planned(stored(42.0), None),
        "run-a",
        "t",
        Place::default(),
        &Origin::tui(),
    );
    ledger.finish(id, Some(true), &backup);
    let backup = ledger.entries().to_vec();
    let again = ledger.begin(
        &planned(stored(43.0), Some(stored(42.0))),
        "run-a",
        "t",
        Place::default(),
        &Origin::tui(),
    );
    assert_eq!(again, id, "merged");
    ledger.finish(again, Some(true), &backup);
    assert_eq!(ledger.entries()[0].before, None, "the first pre-image");
    assert_eq!(ledger.entries()[0].undo(), Some(Stored::null()));
    ledger.save().unwrap();
    let reloaded = Ledger::open(dir.path()).unwrap();
    assert_eq!(reloaded.entries(), ledger.entries());
    // A refused write leaves the entry as it was.
    let backup = ledger.entries().to_vec();
    let id = ledger.begin(
        &planned(stored(44.0), None),
        "run-a",
        "t",
        Place::default(),
        &Origin::tui(),
    );
    ledger.finish(id, Some(false), &backup);
    assert_eq!(ledger.entries(), backup.as_slice());
    // Relinquishing the slot puts back its pre-image (NULL).
    let id = ledger.begin(
        &planned(Stored::null(), Some(stored(43.0))),
        "run-a",
        "t",
        Place::default(),
        &Origin::tui(),
    );
    ledger.finish(id, Some(true), &backup);
    assert!(ledger.entries().is_empty());
}

pub(super) fn texts(values: &[&str]) -> Stored {
    let mut buf = bytes::BytesMut::new();
    for value in values {
        let value = PropertyValue::CharacterString((*value).into());
        bacnet_encoding::primitives::encode_property_value(&mut buf, &value).unwrap();
    }
    Stored {
        bytes: buf.to_vec(),
        text: values.join(", "),
    }
}

/// A non-commandable write to MSV:1's State_Text, at `index` or whole.
pub(super) fn state_text(index: Option<u32>, value: &[&str], before: Option<&[&str]>) -> Planned {
    let mut planned = planned(texts(value), before.map(texts));
    planned.spec.object = ObjectIdentifier::new(ObjectType::MULTI_STATE_VALUE, 1).unwrap();
    planned.spec.property = PropertyIdentifier::STATE_TEXT;
    planned.spec.index = index;
    planned.spec.priority = None;
    (planned.priority, planned.commandable) = (None, false);
    planned
}

/// The reviewer's sequence on [S1, S2, S3]: `[2]` = A, then the whole
/// array, then `[2]` = B. One entry is left, and it holds the original;
/// once `[2]` = B is applied, it says the array now reads [X, B, Z]
/// (#2968). A resize doesn't fold.
#[test]
fn element_and_whole_writes_to_one_array_revert_to_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(dir.path()).unwrap();
    let t1 = ledger.begin(
        &state_text(Some(2), &["A"], Some(&["S2"])),
        "r",
        "t",
        Place::default(),
        &Origin::tui(),
    );
    ledger.finish(t1, Some(true), &[]);
    let whole = state_text(None, &["X", "Y", "Z"], Some(&["S1", "A", "S3"]));
    let t2 = ledger.begin(&whole, "r", "t", Place::default(), &Origin::tui());
    ledger.finish(t2, Some(true), &[]);
    let element = state_text(Some(2), &["B"], Some(&["Y"]));
    let t3 = ledger.begin(&element, "r", "t", Place::default(), &Origin::tui());
    assert_eq!(t3, COVERED, "the whole entry covers it");
    ledger.finish(t3, Some(true), &[]);
    let [entry] = ledger.entries() else {
        panic!("{:?}", ledger.entries());
    };
    assert_eq!(entry.index, None);
    assert_eq!(
        entry.undo().unwrap().bytes,
        texts(&["S1", "S2", "S3"]).bytes
    );
    assert_eq!(entry.written.bytes, texts(&["X", "Y", "Z"]).bytes);
    ledger.covered(&element, Place::default(), &Origin::tui());
    let written = &ledger.entries()[0].written;
    assert_eq!(written.bytes, texts(&["X", "B", "Z"]).bytes);
    let resize = state_text(Some(0), &["B"], None);
    ledger.covered(&resize, Place::default(), &Origin::tui());
    let entry = &ledger.entries()[0];
    assert_eq!(entry.written.bytes, texts(&["X", "B", "Z"]).bytes);
    assert_eq!(
        entry.undo().unwrap().bytes,
        texts(&["S1", "S2", "S3"]).bytes
    );
}

/// Another writer's element write over an agent's whole entry is its
/// own entry, and isn't folded into the agent's (#2968): the agent's
/// entry still says it wrote [X, Y, Z], so its revert reads the array
/// changed. The agent's whole write after a person's element write
/// doesn't take the person's entry in either; one writer's own element
/// write is covered and folded, and closes the entry once the array is
/// back as it was.
#[test]
fn element_and_whole_writes_fold_only_within_one_writer() {
    let dir = tempfile::tempdir().unwrap();
    let (agent, person) = (Origin::mcp("agent"), Origin::tui());
    let mut ledger = Ledger::open(dir.path()).unwrap();
    let whole = state_text(None, &["X", "Y", "Z"], Some(&["S1", "S2", "S3"]));
    let w = ledger.begin(&whole, "r", "t", Place::default(), &agent);
    ledger.finish(w, Some(true), &[]);
    let element = state_text(Some(2), &["B"], Some(&["Y"]));
    let e = ledger.begin(&element, "r", "t", Place::default(), &person);
    assert_ne!(e, COVERED, "a person's element write is recorded");
    ledger.finish(e, Some(true), &[]);
    ledger.covered(&element, Place::default(), &person);
    let [theirs, ours] = ledger.entries() else {
        panic!("{:?}", ledger.entries());
    };
    assert_eq!((theirs.id, &theirs.origin), (w, &agent));
    assert_eq!(theirs.written.bytes, texts(&["X", "Y", "Z"]).bytes);
    assert_eq!((ours.id, ours.index), (e, Some(2)));
    assert_eq!(ours.origin, person);

    // The other way: a person's element entry, then an agent's whole.
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(dir.path()).unwrap();
    let element = state_text(Some(2), &["A"], Some(&["S2"]));
    let e = ledger.begin(&element, "r", "t", Place::default(), &person);
    ledger.finish(e, Some(true), &[]);
    let whole = state_text(None, &["X", "Y", "Z"], Some(&["S1", "A", "S3"]));
    let w = ledger.begin(&whole, "r", "t", Place::default(), &agent);
    ledger.finish(w, Some(true), &[]);
    let [kept, agents] = ledger.entries() else {
        panic!("{:?}", ledger.entries());
    };
    assert_eq!((kept.id, kept.index), (e, Some(2)), "the person's stays");
    let before = &agents.before.as_ref().unwrap().bytes;
    assert_eq!(before, &texts(&["S1", "A", "S3"]).bytes, "not folded");

    // One writer's own: covered, folded, and closed once undone.
    let middle = state_text(Some(2), &["A"], Some(&["Y"]));
    let head = state_text(Some(1), &["S1"], Some(&["X"]));
    let tail = state_text(Some(3), &["S3"], Some(&["Z"]));
    for planned in [middle, head, tail] {
        let id = ledger.begin(&planned, "r", "t", Place::default(), &agent);
        assert_eq!(id, COVERED);
        ledger.finish(id, Some(true), &[]);
        ledger.covered(&planned, Place::default(), &agent);
    }
    let left: Vec<u64> = ledger.entries().iter().map(|e| e.id).collect();
    assert_eq!(left, [e], "the agent's entry closed: [S1, A, S3] again");
}

/// A refused whole write gives back the element entries it folded; an
/// element whose old value is unknown leaves the original unknown.
#[test]
fn a_refused_whole_write_unfolds_and_an_unknown_element_stays_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(dir.path()).unwrap();
    let t1 = ledger.begin(
        &state_text(Some(2), &["A"], Some(&["S2"])),
        "r",
        "t",
        Place::default(),
        &Origin::tui(),
    );
    ledger.finish(t1, Some(true), &[]);
    let backup = ledger.entries().to_vec();
    let whole = state_text(None, &["X", "Y", "Z"], Some(&["S1", "A", "S3"]));
    let t2 = ledger.begin(&whole, "r", "t", Place::default(), &Origin::tui());
    assert_eq!(ledger.entries().len(), 1, "folded");
    ledger.finish(t2, Some(false), &backup);
    assert_eq!(ledger.entries(), backup.as_slice());

    let resize = state_text(Some(0), &["4"], None);
    let t0 = ledger.begin(&resize, "r", "t", Place::default(), &Origin::tui());
    ledger.finish(t0, Some(true), &[]);
    let t2 = ledger.begin(&whole, "r", "t", Place::default(), &Origin::tui());
    ledger.finish(t2, Some(true), &[]);
    let [entry] = ledger.entries() else {
        panic!("{:?}", ledger.entries());
    };
    assert_eq!(entry.undo(), None, "a resize was among them");
}

#[test]
fn an_unanswered_write_stays_as_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(dir.path()).unwrap();
    let id = ledger.begin(
        &planned(stored(42.0), None),
        "run-a",
        "t",
        Place::default(),
        &Origin::tui(),
    );
    assert_eq!(ledger.entries()[0].state, State::Sending);
    ledger.finish(id, None, &[]);
    assert_eq!(ledger.entries()[0].state, State::Unknown);
}

#[test]
fn a_slot_is_ours_only_while_it_holds_what_we_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(dir.path()).unwrap();
    let ours = planned(stored(42.0), None);
    let id = ledger.begin(&ours, "run-a", "t", Place::default(), &Origin::tui());
    ledger.finish(id, Some(true), &[]);
    assert!(ledger.owns(
        &ours.spec,
        Some(8),
        &stored(42.0).bytes,
        Place::default(),
        &Origin::tui()
    ));
    assert!(
        !ledger.owns(
            &ours.spec,
            Some(8),
            &stored(50.0).bytes,
            Place::default(),
            &Origin::tui()
        ),
        "someone overwrote it"
    );
    assert!(!ledger.owns(
        &ours.spec,
        Some(9),
        &stored(42.0).bytes,
        Place::default(),
        &Origin::tui()
    ));
}

#[test]
fn revert_order_follows_the_latest_write_and_abandoned_sends_settle() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(dir.path()).unwrap();
    let first = ledger.begin(
        &planned(stored(1.0), None),
        "run-a",
        "t",
        Place::default(),
        &Origin::tui(),
    );
    let mut other = planned(stored(2.0), None);
    other.priority = Some(9);
    let second = ledger.begin(&other, "run-a", "t", Place::default(), &Origin::tui());
    // Writing the first target again makes it the newest.
    ledger.begin(
        &planned(stored(3.0), None),
        "run-a",
        "t",
        Place::default(),
        &Origin::tui(),
    );
    let order: Vec<u64> = ledger.newest_first().iter().map(|e| e.id).collect();
    assert_eq!(order, [first, second]);
    // Whoever holds the lock settles every send left without a writer,
    // its own run's included (#2068).
    let settled = ledger.settle_abandoned();
    assert_eq!(settled.len(), 2);
    assert!(ledger.entries().iter().all(|e| e.state == State::Unknown));
}
