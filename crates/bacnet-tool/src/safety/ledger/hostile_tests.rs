//! More of the ledger read as hostile input (#2985): values shown from
//! their bytes, never from the file's text; refusals short whatever the
//! file holds; an older release's undecodable old value loaded as unknown
//! rather than refusing the file; the read bounded however the file
//! grows; links, unreadable paths and the ranges' edges.

use std::io::Read as _;

use serde_json::{Value, json};

use super::load_tests::{fault, file, refused, saved, state_text};
use super::*;
use crate::safety::text::MAX_TEXT;

/// `file` written as the ledger in a new directory, and the directory.
fn written(file: &Value) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(self::file(dir.path()), file.to_string()).unwrap();
    dir
}

/// Values show as their bytes read, whatever text the file gives them: a
/// slot write of 7.5 over 30 that the file says wrote 99 over 1 shows 7.5
/// over 30, and so do the file's other spellings of a value.
#[test]
fn a_value_shows_as_its_bytes_whatever_the_file_says() {
    let mut file = saved();
    file["entries"][1]["written"]["text"] = json!("99");
    file["entries"][1]["before"]["text"] = json!("1 \u{202e}evil");
    let dir = written(&file);
    let ledger = Ledger::open(dir.path()).unwrap();
    let entry = &ledger.entries()[1];
    assert_eq!(entry.written.text, "7.5");
    assert_eq!(entry.undo().unwrap().text, "30");

    // Every digit, as the write's preview shows it: 72.12346, not 72.1235.
    let mut file = saved();
    file["entries"][1]["written"]["bytes"] = json!("4442903f36");
    let dir = written(&file);
    let ledger = Ledger::open(dir.path()).unwrap();
    assert_eq!(ledger.entries()[1].written.text, "72.12346");
}

/// One opening tag around 9,998 Doubles of 5e-324, each of whose exact
/// digits run to 326 characters, as hex.
fn doubles() -> String {
    format!("3E{}3F", "55080000000000000001".repeat(9_998))
}

/// A value the formatter would write as megabytes of text is shown from
/// its first octets, cut and marked; and a ledger of them, loaded and
/// saved, keeps its size from one load and save to the next, so its text
/// never grows the file.
#[test]
fn a_huge_value_is_shown_cut_and_its_text_never_grows_the_file() {
    let mut file = saved();
    for entry in file["entries"].as_array_mut().unwrap() {
        entry["written"] = json!({ "bytes": doubles(), "text": "x" });
    }
    // The agent's whole State_Text, with no slot, had them before too.
    file["entries"][2]["before"] = json!({ "bytes": doubles(), "text": "x" });
    let dir = written(&file);
    let first = std::fs::metadata(self::file(dir.path())).unwrap().len();
    let ledger = Ledger::open(dir.path()).unwrap();
    let undo = &ledger.entries()[2].undo().unwrap().text;
    let mark = "(first 511 of 99982 octets) [3] (0.000";
    assert!(undo.starts_with(mark), "{undo:.40}");
    for entry in ledger.entries() {
        let text = &entry.written.text;
        assert!(text.chars().count() <= MAX_TEXT && text.ends_with('…'));
        assert!(text.starts_with(mark), "{text:.40}");
    }
    ledger.save().unwrap();
    let saved = std::fs::read(self::file(dir.path())).unwrap();
    let grown = saved.len() as u64 - first;
    assert!(grown < 4 * 4 * MAX_TEXT as u64, "grew {grown} octets");
    let ledger = Ledger::open(dir.path()).unwrap();
    ledger.save().unwrap();
    assert_eq!(std::fs::read(self::file(dir.path())).unwrap(), saved);
}

/// A later release's file, with a key this one doesn't know in the file,
/// an entry and a value, is refused for its format, not as malformed.
#[test]
fn a_newer_file_is_refused_for_its_format() {
    let mut file = saved();
    file["version"] = json!(VERSION + 1);
    file["note"] = json!(1);
    file["entries"][0]["note"] = json!(1);
    file["entries"][0]["written"]["note"] = json!(1);
    assert_eq!(refused(&file), Refusal::Version(VERSION + 1));
}

/// A refusal says what kind of fault and where, never what the file holds
/// there: an address of a mebibyte gives a refusal of a line.
#[test]
fn a_refusal_carries_none_of_the_file() {
    let huge = "x".repeat(1 << 20);
    for edit in ["address", "run"] {
        let mut file = saved();
        file["entries"][0][edit] = if edit == "address" {
            json!(huge)
        } else {
            json!([huge])
        };
        let dir = written(&file);
        let error = Ledger::open(dir.path()).expect_err("refused");
        let text = error.to_string();
        assert!(text.len() < 400 && !text.contains("xxxx"), "{edit}: {text}");
    }
    // The encoder's word on a value is cut short too.
    let got = fault(|e| e["written"]["bytes"] = json!("3F"));
    let Fault::Written(why) = got else {
        panic!("{got:?}");
    };
    assert!(why.chars().count() <= 160, "{why}");
}

/// An old value a device returned for a write with no slot, kept as it
/// came by an older release, that isn't a well-formed value but is a run
/// of tags (a string that isn't UTF-8, an unknown character set, more
/// than 10,000 values) loads as unknown: that entry can't be reverted, the
/// rest of the ledger loads, and the file is left as it was.
#[test]
fn an_old_value_a_device_sent_that_does_not_decode_loads_as_unknown() {
    let many = "00".repeat(10_001);
    for bytes in ["7300FFFE", "73094142", many.as_str()] {
        let mut file = saved();
        // Entry 3: the agent's whole State_Text, which has no slot.
        file["entries"][2]["before"]["bytes"] = json!(bytes);
        let dir = written(&file);
        let on_disk = std::fs::read(self::file(dir.path())).unwrap();
        let ledger = Ledger::open(dir.path()).unwrap();
        assert_eq!(ledger.entries().len(), 4);
        let entry = &ledger.entries()[2];
        assert!(!entry.commandable);
        assert_eq!((&entry.before, entry.undo()), (&None, None), "{bytes:.20}");
        assert!(
            ledger.entries()[1].undo().is_some(),
            "the rest still revert"
        );
        let now = std::fs::read(self::file(dir.path())).unwrap();
        assert_eq!(now, on_disk, "left as it was");
    }
}

/// The allowance is only that: a slot's old value, the value written and
/// an old value that isn't even a run of tags still refuse the file.
#[test]
fn a_value_that_does_not_decode_still_refuses_elsewhere() {
    // A slot's old value: the first entry commands priority 8.
    let got = fault(|e| e["before"] = json!({ "bytes": "7300FFFE", "text": "?" }));
    assert!(matches!(got, Fault::Before(_)), "{got:?}");
    let mut file = saved();
    file["entries"][2]["written"]["bytes"] = json!("7300FFFE");
    assert!(matches!(
        refused(&file),
        Refusal::Entry {
            fault: Fault::Written(_),
            ..
        }
    ));
    // A string that says five octets and holds three, a closing tag with
    // no opening one and an opening tag never closed are no run of tags.
    for bytes in ["75050041", "0F", "3E21"] {
        let mut file = saved();
        file["entries"][2]["before"]["bytes"] = json!(bytes);
        let got = refused(&file);
        assert!(
            matches!(
                got,
                Refusal::Entry {
                    fault: Fault::Before(_),
                    ..
                }
            ),
            "{bytes}: {got:?}"
        );
    }
}

/// The read stops one byte past the cap whatever the file holds by then
/// (it can grow after its size was read), and refuses it as too large.
#[test]
fn a_file_that_grows_while_read_is_read_no_further_than_the_cap() {
    let grown = std::io::repeat(b' ').take(MAX_FILE + 1_000);
    let read = check::bounded(grown, 2).unwrap();
    assert_eq!(
        read,
        Err(Refusal::TooLarge {
            bytes: MAX_FILE + 1
        })
    );
    let read = check::bounded(&b"{}"[..], 2).unwrap();
    assert_eq!(read, Ok(b"{}".to_vec()));
}

/// A link in the ledger's place is refused, not followed; a workspace
/// that is itself a link is read through.
#[cfg(unix)]
#[test]
fn a_link_in_the_ledgers_place_is_refused() {
    let real = written(&saved());
    let dir = tempfile::tempdir().unwrap();
    let target = file(real.path());
    std::os::unix::fs::symlink(&target, file(dir.path())).unwrap();
    let error = Ledger::open(dir.path()).expect_err("refused");
    assert_eq!(error.refusal(), Some(&Refusal::NotAFile), "{error}");

    let linked = dir.path().join("workspace");
    std::os::unix::fs::symlink(real.path(), &linked).unwrap();
    assert_eq!(Ledger::open(&linked).unwrap().entries().len(), 4);
}

/// A ledger that can't be read (its workspace is a file) is unreadable,
/// not refused: nothing in it was judged.
#[test]
fn a_ledger_that_cannot_be_read_is_unreadable_not_refused() {
    let dir = tempfile::tempdir().unwrap();
    let not_a_directory = dir.path().join("workspace");
    std::fs::write(&not_a_directory, b"").unwrap();
    let error = Ledger::open(&not_a_directory).expect_err("unreadable");
    assert!(matches!(error, OpenError::Unreadable { .. }), "{error:?}");
    assert_eq!(error.refusal(), None);
    assert_eq!(error.path(), file(&not_a_directory));
}

/// One answer on every platform for a ledger file that isn't found: none
/// yet when the nearest folder above it is a directory, a workspace not
/// made yet included; unreadable under a file, at any depth. Windows says
/// such a path isn't found where Unix says it isn't a directory, so
/// [`check::missing`], which Windows reaches, is also tried directly.
#[test]
fn a_missing_ledger_is_none_yet_only_under_a_directory() {
    let dir = tempfile::tempdir().unwrap();
    let unmade = dir.path().join("not").join("made");
    assert!(Ledger::open(&unmade).unwrap().entries().is_empty());
    assert_eq!(check::missing(&file(&unmade)).unwrap(), None);
    assert_eq!(check::missing(&file(dir.path())).unwrap(), None);

    let not_a_directory = dir.path().join("workspace");
    std::fs::write(&not_a_directory, b"").unwrap();
    let deeper = not_a_directory.join("deeper");
    let error = Ledger::open(&deeper).expect_err("unreadable");
    assert!(matches!(error, OpenError::Unreadable { .. }), "{error:?}");
    let error = check::missing(&file(&not_a_directory)).expect_err("a file");
    assert_eq!(error.kind(), std::io::ErrorKind::NotADirectory, "{error}");
    let error = check::missing(&file(&deeper)).expect_err("under a file");
    assert_eq!(error.kind(), std::io::ErrorKind::NotADirectory, "{error}");
}

/// The ranges' edges: the largest device instance and array index short of
/// 4294967295 load; one more is refused.
#[test]
fn the_ranges_end_where_the_identifiers_do() {
    type Edit = fn(&mut Value);
    let edges: [(Edit, Edit, Fault); 2] = [
        (
            |e| e["device"] = json!(4_194_303),
            |e| e["device"] = json!(4_194_304),
            Fault::Device,
        ),
        (
            |e| e["index"] = json!(u32::MAX - 1),
            |e| e["index"] = json!(u32::MAX),
            Fault::Index,
        ),
    ];
    for (last, past, expected) in edges {
        let mut file = saved();
        // Entry 3, with no slot, takes any property and index.
        last(&mut file["entries"][2]);
        assert!(loads(&file), "{expected:?}");
        let mut file = saved();
        past(&mut file["entries"][2]);
        match refused(&file) {
            Refusal::Entry { fault, .. } => assert_eq!(fault, expected),
            other => panic!("{other:?}"),
        }
    }
}

/// Every property identifier is taken on load and on save, past the 22
/// bits of an instance too (#3332), but the three that name a set of
/// properties to read.
#[test]
fn every_property_but_the_three_special_ones_is_taken() {
    use PropertyIdentifier as P;
    let cases = [
        (P::ALL.to_raw(), false),
        (P::REQUIRED.to_raw(), false),
        (P::OPTIONAL.to_raw(), false),
        (4_194_303, true),
        (4_194_304, true),
        (u32::MAX, true),
    ];
    for (property, taken) in cases {
        let mut file = saved();
        file["entries"][2]["property"] = json!(property);
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(dir.path()).unwrap();
        let mut write = state_text(None, &["A"], Some(&["S1"]));
        write.spec.property = P::from_raw(property);
        ledger.begin(&write, "r", "t", Place::default(), &Origin::tui());
        let stored = ledger.save();
        if taken {
            assert!(loads(&file), "{property}");
            stored.unwrap();
            let read = Ledger::open(dir.path()).unwrap();
            assert_eq!(read.entries()[0].property, property);
        } else {
            match refused(&file) {
                Refusal::Entry { fault, .. } => assert_eq!(fault, Fault::Property),
                other => panic!("{other:?}"),
            }
            let why = stored.unwrap_err();
            assert!(why.contains("which can't be written"), "{why}");
        }
    }
}

/// A Color object's Default_Color (4194330), whose value is two REALs, is
/// recorded, saved and loaded, and its revert puts the old colour back.
#[test]
fn a_default_color_is_kept_and_reverts() {
    let colour = |x: f32, y: f32| {
        let mut bytes = bytes::BytesMut::new();
        for part in [x, y] {
            let part = bacnet_types::primitives::PropertyValue::Real(part);
            bacnet_encoding::primitives::encode_property_value(&mut bytes, &part).unwrap();
        }
        Stored {
            bytes: bytes.to_vec(),
            text: String::new(),
        }
    };
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(dir.path()).unwrap();
    let mut write = state_text(None, &[], None);
    write.spec.object = ObjectIdentifier::new(ObjectType::COLOR, 1).unwrap();
    write.spec.property = PropertyIdentifier::DEFAULT_COLOR;
    write.value = colour(0.5, 0.25);
    write.before = Some(colour(0.3127, 0.329));
    let (place, person) = (Place::default(), Origin::tui());
    ledger
        .recordable(std::slice::from_ref(&write), place, &person)
        .unwrap();
    let id = ledger.begin(&write, "r", "t", place, &person);
    ledger.finish(id, Some(true), &[]);
    ledger.save().unwrap();
    let read = Ledger::open(dir.path()).unwrap();
    let [entry] = read.entries() else {
        panic!("{:?}", read.entries());
    };
    assert_eq!(entry.property(), PropertyIdentifier::DEFAULT_COLOR);
    assert_eq!(entry.written.bytes, colour(0.5, 0.25).bytes);
    assert_eq!(entry.undo().unwrap().bytes, colour(0.3127, 0.329).bytes);
    let undo = crate::safety::plan::undo_preview(read.entries(), &write.spec.address, None);
    let undo = undo.unwrap();
    assert_eq!(
        undo.items[0].spec.property,
        PropertyIdentifier::DEFAULT_COLOR
    );
    assert_eq!(undo.items[0].value.bytes, colour(0.3127, 0.329).bytes);
}

fn loads(file: &Value) -> bool {
    let dir = written(file);
    Ledger::open(dir.path()).is_ok()
}

/// A fold makes a value's text as a load does: an element write folded
/// into an agent's whole write of 300 states, and the original put back
/// under it, are each shown as their first states, cut and marked.
#[test]
fn a_fold_of_a_long_array_is_shown_cut() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(dir.path()).unwrap();
    let (place, agent) = (Place::default(), Origin::mcp("agent"));
    let first = state_text(Some(2), &["A"], Some(&["S2"]));
    let id = ledger.begin(&first, "r", "t", place, &agent);
    ledger.finish(id, Some(true), &[]);
    let long: Vec<String> = (0..300).map(|n| format!("state {n:03}")).collect();
    let long: Vec<&str> = long.iter().map(String::as_str).collect();
    let whole = state_text(None, &long, Some(&long));
    let id = ledger.begin(&whole, "r", "t", place, &agent);
    ledger.finish(id, Some(true), &[]);
    let element = state_text(Some(2), &["B"], Some(&[long[1]]));
    ledger.covered(&element, place, &agent);
    let [entry] = ledger.entries() else {
        panic!("{:?}", ledger.entries());
    };
    for text in [&entry.written.text, &entry.undo().unwrap().text] {
        assert!(text.chars().count() <= MAX_TEXT, "{text}");
        assert!(text.starts_with("(first "), "{text}");
    }
}
