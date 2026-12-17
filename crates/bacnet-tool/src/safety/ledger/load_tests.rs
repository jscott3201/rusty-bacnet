//! The ledger read as hostile input (#2985): a file this release writes
//! loads back as it was; one it couldn't have written is refused whole,
//! says why, and is left as it is; and the writer never saves a file the
//! loader would refuse.

use std::path::Path;

use bacnet_types::primitives::PropertyValue;
use serde_json::{Value, json};

use super::super::{Effect, Gate, Occupancy, Tier};
use super::*;

fn encoded(values: &[PropertyValue]) -> Stored {
    let mut buf = bytes::BytesMut::new();
    for value in values {
        bacnet_encoding::primitives::encode_property_value(&mut buf, value).unwrap();
    }
    Stored {
        bytes: buf.to_vec(),
        text: format!("{values:?}"),
    }
}

fn real(value: f32) -> Stored {
    encoded(&[PropertyValue::Real(value)])
}

/// A write to device 100's AO:1 Present_Value at priority 8.
fn command(value: Stored, before: Option<Stored>) -> Planned {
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

/// A write with no priority to MSV:1's State_Text, at `index` or whole.
pub(super) fn state_text(index: Option<u32>, value: &[&str], before: Option<&[&str]>) -> Planned {
    let texts = |values: &[&str]| {
        let values: Vec<_> = values
            .iter()
            .map(|v| PropertyValue::CharacterString((*v).into()))
            .collect();
        encoded(&values)
    };
    let mut planned = command(texts(value), before.map(texts));
    planned.spec.object = ObjectIdentifier::new(ObjectType::MULTI_STATE_VALUE, 1).unwrap();
    planned.spec.property = PropertyIdentifier::STATE_TEXT;
    planned.spec.index = index;
    planned.spec.priority = None;
    (planned.priority, planned.commandable) = (None, false);
    planned
}

/// A ledger in `dir` holding one entry of each kind this release records,
/// saved: a command over an empty slot and one over another's, an agent's
/// whole array, a resize, one left without an answer and kept on exit.
fn every_kind(dir: &Path) -> Ledger {
    let mut ledger = Ledger::open(dir).unwrap();
    let (place, person) = (Place::default(), Origin::tui());
    let id = ledger.begin(&command(real(42.0), None), "r", "t", place, &person);
    ledger.finish(id, Some(true), &[]);
    let mut other = command(real(7.5), Some(real(30.0)));
    other.priority = Some(12);
    let id = ledger.begin(&other, "r", "t", place, &person);
    ledger.finish(id, None, &[]);
    let whole = state_text(None, &["X", "Y"], Some(&["S1", "S2"]));
    let id = ledger.begin(&whole, "r", "t", place, &Origin::mcp("agent"));
    ledger.finish(id, Some(true), &[]);
    let mut resize = state_text(Some(0), &[], None);
    resize.value = encoded(&[PropertyValue::Unsigned(4)]);
    let id = ledger.begin(&resize, "r", "t", place, &person);
    ledger.finish(id, Some(true), &[]);
    ledger.keep_all();
    ledger.save().unwrap();
    ledger
}

pub(super) fn file(dir: &Path) -> std::path::PathBuf {
    dir.join(FILE)
}

/// The ledger `every_kind` saves, as JSON to edit.
pub(super) fn saved() -> Value {
    let dir = tempfile::tempdir().unwrap();
    every_kind(dir.path());
    serde_json::from_slice(&std::fs::read(file(dir.path())).unwrap()).unwrap()
}

/// `bytes` as a ledger file, refused: why, after checking the file is
/// still there as it was.
pub(super) fn refused_bytes(bytes: &[u8]) -> Refusal {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(file(dir.path()), bytes).unwrap();
    let error = Ledger::open(dir.path()).expect_err("refused");
    assert_eq!(error.path(), file(dir.path()));
    assert!(
        error
            .to_string()
            .contains(&file(dir.path()).display().to_string())
    );
    assert_eq!(
        std::fs::read(file(dir.path())).unwrap(),
        bytes,
        "left as it is"
    );
    match error {
        OpenError::Refused { why, .. } => why,
        other => panic!("{other:?}"),
    }
}

pub(super) fn refused(file: &Value) -> Refusal {
    refused_bytes(file.to_string().as_bytes())
}

/// The fault `edit` makes in the first entry of a saved ledger.
pub(super) fn fault(edit: impl FnOnce(&mut Value)) -> Fault {
    let mut file = saved();
    edit(&mut file["entries"][0]);
    match refused(&file) {
        Refusal::Entry { fault, .. } => fault,
        other => panic!("{other:?}"),
    }
}

/// `entries` with each value's text as a load makes it, from its bytes.
pub(super) fn as_read(entries: &[Entry]) -> Vec<Entry> {
    let mut entries = entries.to_vec();
    entries.iter_mut().for_each(check::shown);
    entries
}

/// Every kind of entry this release records loads back as it was saved,
/// kept flags, states, origins and an entry kept without an address (as
/// one written before #2560 is) included, each value's text made from its
/// bytes. One command takes under 600 bytes of the file, as `MAX_FILE`'s
/// sizing says.
#[test]
fn a_ledger_this_release_writes_loads_back_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = every_kind(dir.path());
    assert_eq!(ledger.entries().len(), 4);
    let loaded = Ledger::open(dir.path()).unwrap();
    assert_eq!(loaded.entries(), as_read(ledger.entries()));
    assert_eq!(loaded.entries()[0].written.text, "42");

    let mut file = saved();
    file["entries"][0]
        .as_object_mut()
        .unwrap()
        .remove("address");
    let path = self::file(dir.path());
    std::fs::write(&path, file.to_string()).unwrap();
    let loaded = Ledger::open(dir.path()).unwrap();
    assert_eq!(loaded.entries()[0].address, None);
    loaded.save().unwrap();
    assert_eq!(
        Ledger::open(dir.path()).unwrap().entries(),
        loaded.entries()
    );

    let mut single = Ledger::open(dir.path()).unwrap();
    single.entries.truncate(1);
    single.save().unwrap();
    let bytes = std::fs::metadata(&path).unwrap().len();
    assert!(bytes < 600, "one command takes {bytes} bytes");
}

/// A file larger than the cap is refused from its size, never read: one a
/// byte over, and one whose size says a terabyte (sparse, so it costs no
/// disk).
#[test]
fn a_file_over_the_cap_is_refused_unread() {
    let mut sizes = vec![MAX_FILE + 1];
    if cfg!(unix) {
        sizes.push(1 << 40);
    }
    for size in sizes {
        let dir = tempfile::tempdir().unwrap();
        let open = std::fs::File::create(file(dir.path())).unwrap();
        open.set_len(size).unwrap();
        drop(open);
        let error = Ledger::open(dir.path()).expect_err("refused");
        assert_eq!(
            error.refusal(),
            Some(&Refusal::TooLarge { bytes: size }),
            "{error}"
        );
        let left = std::fs::metadata(file(dir.path())).unwrap().len();
        assert_eq!(left, size, "left as it is");
    }
    // At the cap exactly it is read, and refused as what it holds.
    let mut at_cap = vec![b' '; MAX_FILE as usize];
    at_cap[0] = b'{';
    assert!(matches!(refused_bytes(&at_cap), Refusal::Malformed { .. }));
}

/// What isn't a regular file is refused without being read: a directory,
/// and a pipe, which opens at once instead of waiting for a writer.
#[cfg(unix)]
#[test]
fn what_is_not_a_regular_file_is_refused_unread() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(file(dir.path())).unwrap();
    let error = Ledger::open(dir.path()).expect_err("refused");
    assert_eq!(error.refusal(), Some(&Refusal::NotAFile), "{error}");

    let dir = tempfile::tempdir().unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(file(dir.path()))
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "mkfifo: {made}");
    let error = Ledger::open(dir.path()).expect_err("refused");
    assert_eq!(error.refusal(), Some(&Refusal::NotAFile), "{error}");
}

/// What isn't the ledger's JSON is refused, saying what kind of fault and
/// where: not UTF-8, cut short, followed by anything, a field of the wrong
/// type, no format, a number too large for its field, an address that
/// doesn't parse, hex that isn't, and a key no release writes (in the
/// file, an entry or a value).
#[test]
fn a_file_that_is_not_the_ledgers_json_is_refused() {
    let text = saved().to_string();
    let half = &text.as_bytes()[..text.len() / 2];
    let trailing = format!("{text} {{}}");
    assert_eq!(refused_bytes(&[0xFF, 0xFE, b'{']), Refusal::NotText);
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("cut short", half.to_vec(), "cut short"),
        ("followed by more", trailing.into_bytes(), "not JSON"),
        ("empty", Vec::new(), "cut short"),
    ];
    for (case, bytes, says) in cases {
        match refused_bytes(&bytes) {
            Refusal::Malformed { what, line, .. } => {
                assert_eq!((what, line), (says, 1), "{case}");
            }
            other => panic!("{case}: {other:?}"),
        }
    }
    type Edit = fn(&mut Value);
    let edits: [(&str, Edit); 10] = [
        ("entries not a list", |f| f["entries"] = json!(5)),
        ("no format", |f| {
            f.as_object_mut().unwrap().remove("version");
        }),
        ("a priority past a byte", |f| {
            f["entries"][0]["priority"] = json!(256);
        }),
        ("an index past 32 bits", |f| {
            f["entries"][0]["index"] = json!(1u64 << 32);
        }),
        ("an instance, not an address", |f| {
            f["entries"][0]["address"] = json!("1234");
        }),
        ("odd hex", |f| {
            f["entries"][0]["written"]["bytes"] = json!("444")
        }),
        ("not hex", |f| {
            f["entries"][0]["written"]["bytes"] = json!("zz")
        }),
        ("a key in the file", |f| f["note"] = json!(1)),
        ("a key in an entry", |f| {
            f["entries"][0]["note"] = json!([[]])
        }),
        ("a key in a value", |f| {
            f["entries"][0]["written"]["note"] = json!(1)
        }),
    ];
    for (case, edit) in edits {
        let mut file = saved();
        edit(&mut file);
        match refused(&file) {
            Refusal::Malformed { what, column, .. } => {
                assert!(what.contains("field") && column > 0, "{case}: {what}");
            }
            other => panic!("{case}: {other:?}"),
        }
    }
}

/// Another format is refused for its format, read before anything else:
/// a later release's entries needn't parse as this one's.
#[test]
fn another_format_is_refused_for_its_format() {
    for version in [0, VERSION + 1, u32::MAX] {
        let file = json!({ "version": version, "entries": "a later shape" });
        assert_eq!(refused(&file), Refusal::Version(version));
    }
}

/// A ledger 0.16 wrote (format 1, #2988): with entries, refused for its
/// format however well formed they are, since one may hold two writers'
/// changes under the later writer's name, and the reason says to revert
/// them with that release; with none, it loads as an empty ledger, and is
/// saved back in this release's format. Its two keys are all it may hold.
#[test]
fn a_ledger_from_0_16_loads_only_when_empty() {
    let mut old = saved();
    old["version"] = json!(1);
    let refusal = refused(&old);
    assert_eq!(refusal, Refusal::Version(1));
    let why = refusal.to_string();
    assert!(why.contains("0.16") && why.contains("two writers"), "{why}");
    old["entries"] = json!(["not even an entry"]);
    assert_eq!(refused(&old), Refusal::Version(1), "entries unread");

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(file(dir.path()), r#"{"version": 1, "entries": []}"#).unwrap();
    let ledger = Ledger::open(dir.path()).unwrap();
    assert!(ledger.entries().is_empty());
    ledger.save().unwrap();
    let text = std::fs::read_to_string(file(dir.path())).unwrap();
    let again: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(again["version"], json!(VERSION));

    let extra = json!({ "version": 1, "entries": [], "note": 1 });
    assert!(matches!(refused(&extra), Refusal::Malformed { .. }));
}

/// More entries than the cap are refused; the cap itself loads.
#[test]
fn more_entries_than_the_cap_are_refused() {
    let entry = saved()["entries"][0].clone();
    let many = |count: usize| {
        let entries: Vec<Value> = (1..=count as u64)
            .map(|id| {
                let mut entry = entry.clone();
                entry["id"] = json!(id);
                entry["instance"] = json!(id);
                entry
            })
            .collect();
        json!({ "version": VERSION, "entries": entries })
    };
    assert_eq!(
        refused(&many(MAX_ENTRIES + 1)),
        Refusal::TooMany(MAX_ENTRIES + 1)
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(file(dir.path()), many(MAX_ENTRIES).to_string()).unwrap();
    assert_eq!(
        Ledger::open(dir.path()).unwrap().entries().len(),
        MAX_ENTRIES
    );
}

/// Two entries with one id are refused: a revert or a settle by id would
/// take both.
#[test]
fn an_id_used_twice_is_refused() {
    let mut file = saved();
    file["entries"][2]["id"] = file["entries"][0]["id"].clone();
    assert_eq!(refused(&file), Refusal::Duplicate(1));
}

/// Each entry no write could have left is refused, naming the entry and
/// what is wrong with it.
#[test]
fn an_entry_no_write_could_have_left_is_refused() {
    type Edit = fn(&mut Value);
    let max_id = json!((1u64 << 53) - 1);
    let cases: [(&str, Edit, Fault); 18] = [
        ("id 0", |e| e["id"] = json!(0), Fault::Id),
        (
            "id past 2^53 - 1",
            |e| e["id"] = json!(1u64 << 53),
            Fault::Id,
        ),
        ("id u64::MAX", |e| e["id"] = json!(u64::MAX), Fault::Id),
        (
            "seq past 2^53 - 1",
            |e| e["seq"] = json!(1u64 << 53),
            Fault::Sequence,
        ),
        (
            "device past 22 bits",
            |e| e["device"] = json!(1 << 22),
            Fault::Device,
        ),
        (
            "object type past 10 bits",
            |e| e["object_type"] = json!(1024),
            Fault::Object,
        ),
        (
            "instance past 22 bits",
            |e| e["instance"] = json!(1 << 22),
            Fault::Object,
        ),
        (
            "property all",
            |e| e["property"] = json!(8),
            Fault::Property,
        ),
        (
            "property required",
            |e| e["property"] = json!(105),
            Fault::Property,
        ),
        (
            "property optional",
            |e| e["property"] = json!(80),
            Fault::Property,
        ),
        ("priority 0", |e| e["priority"] = json!(0), Fault::Priority),
        (
            "priority 17",
            |e| e["priority"] = json!(17),
            Fault::Priority,
        ),
        (
            "a slot write without a priority",
            |e| e["priority"] = Value::Null,
            Fault::Slot,
        ),
        (
            "a priority without a slot",
            |e| e["commandable"] = json!(false),
            Fault::Slot,
        ),
        (
            "a slot on another property",
            |e| e["property"] = json!(28),
            Fault::SlotTarget,
        ),
        (
            "a slot on an element",
            |e| e["index"] = json!(3),
            Fault::SlotTarget,
        ),
        (
            "a resize with an old value",
            |e| {
                e["commandable"] = json!(false);
                e["priority"] = Value::Null;
                e["index"] = json!(0);
                e["before"] = json!({ "bytes": "2103", "text": "3" });
            },
            Fault::Resize,
        ),
        (
            "a closing tag alone written",
            |e| e["written"]["bytes"] = json!("3F"),
            Fault::Written(String::new()),
        ),
    ];
    for (what, edit, expected) in cases {
        let got = fault(edit);
        match (&got, &expected) {
            (Fault::Written(error), Fault::Written(_)) => assert!(!error.is_empty(), "{what}"),
            _ => assert_eq!(got, expected, "{what}"),
        }
    }
    // The old value too: one cut short.
    let got = fault(|e| e["before"] = json!({ "bytes": "4442", "text": "?" }));
    assert!(matches!(got, Fault::Before(_)), "{got:?}");
    // The largest id and sequence number load.
    let mut file = saved();
    file["entries"][0]["id"] = max_id.clone();
    file["entries"][0]["seq"] = max_id;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(self::file(dir.path()), file.to_string()).unwrap();
    assert!(Ledger::open(dir.path()).is_ok());
}

/// The writer saves only what the loader takes: an entry the loader would
/// refuse, more entries than the cap, or a file past the cap is not
/// saved, and the file stays as it was. A write is recorded only into a
/// file within half the cap, while a save after it may use the rest.
#[test]
fn the_writer_never_saves_what_the_loader_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = every_kind(dir.path());
    let path = file(dir.path());
    let before = std::fs::read(&path).unwrap();

    ledger.entries[0].priority = Some(17);
    let error = ledger.save().unwrap_err();
    assert!(error.contains("priority is outside 1 to 16"), "{error}");
    assert!(error.contains("analog-output"), "names the target: {error}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    ledger.entries[0].priority = Some(8);

    let template = ledger.entries[0].clone();
    let mut full = ledger.entries.clone();
    for n in 0..=(MAX_ENTRIES - full.len()) as u64 {
        let mut entry = template.clone();
        (entry.id, entry.instance) = (1_000 + n, 1_000 + n as u32);
        full.push(entry);
    }
    let held = std::mem::replace(&mut ledger.entries, full);
    let error = ledger.save().unwrap_err();
    assert!(error.contains("at most 10000"), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    ledger.entries = held;

    // Old values of 1 MiB each: nine of them pass half the cap (each is
    // twice its size in hex), and stay within the cap.
    let big = Stored {
        text: "1 MiB".into(),
        ..encoded(&[PropertyValue::OctetString(vec![0x55; 1 << 20])])
    };
    for entry in &mut ledger.entries[..2] {
        entry.before = Some(big.clone());
    }
    let template = ledger.entries[0].clone();
    for n in 0..7 {
        let mut entry = template.clone();
        (entry.id, entry.instance) = (100 + n, 100 + n as u32);
        ledger.entries.push(entry);
    }
    let error = ledger.save_recorded().unwrap_err();
    assert!(error.contains("revert some changes first"), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    ledger.save().unwrap();
    let saved = std::fs::metadata(&path).unwrap().len();
    assert!(saved > check::RECORD_LIMIT && saved <= MAX_FILE, "{saved}");
    let loaded = Ledger::open(dir.path()).unwrap();
    assert!(
        loaded.entries() == as_read(ledger.entries()),
        "loads as saved"
    );
}

/// Ledgers cut, spliced and scribbled on by a fixed sequence of edits
/// never panic the loader: each loads as entries the checks pass, or is
/// refused as malformed, of another format or for an entry.
#[test]
fn edited_ledgers_load_or_are_refused_without_a_panic() {
    let text = serde_json::to_string_pretty(&saved()).unwrap().into_bytes();
    // xorshift64: the same edits on every run.
    let mut state = 0x2985_u64;
    let mut next = move |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % below as u64) as usize
    };
    // Loaded, refused by the parser, refused for an entry or an id.
    let (mut loaded, mut malformed, mut checked) = (0, 0, 0);
    for _ in 0..20_000 {
        let mut bytes = text.clone();
        for _ in 0..=next(3) {
            let at = next(bytes.len());
            match next(5) {
                0 => bytes[at] ^= 1 << next(8),
                1 => bytes[at] = b"0123456789abcdefABCDEF-\"{}[],:"[next(30)],
                2 => {
                    let end = (at + next(16)).min(bytes.len());
                    bytes.drain(at..end);
                }
                3 => {
                    let end = (at + next(16)).min(bytes.len());
                    let copy = bytes[at..end].to_vec();
                    bytes.splice(at..at, copy);
                }
                _ => bytes.truncate(at),
            }
            if bytes.is_empty() {
                break;
            }
        }
        let text = String::from_utf8_lossy(&bytes);
        match check::parse(&text) {
            Ok(entries) => {
                assert_eq!(check::entries(&entries), Ok(()));
                loaded += 1;
            }
            Err(Refusal::Malformed { .. } | Refusal::Version(_)) => malformed += 1,
            Err(Refusal::Entry { .. } | Refusal::Duplicate(_)) => checked += 1,
            Err(other) => panic!("{other:?}"),
        }
    }
    let edits = (loaded, malformed, checked);
    assert!(loaded > 0 && malformed > 0 && checked > 0, "{edits:?}");
}
