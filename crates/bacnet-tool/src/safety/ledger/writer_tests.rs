//! One entry per writer (#2988): each writer's entry for a target, the
//! slots each one owns, and which revert waits for another writer's.

use std::collections::{BTreeMap, BTreeSet};

use super::tests::{planned, state_text, stored};
use super::*;

fn person() -> Origin {
    Origin::tui()
}

fn agent() -> Origin {
    Origin::mcp("agent")
}

/// Origins no writer here has: the TUI with a principal, MCP without one,
/// and a later release's front end with and without one.
fn nobodies() -> [Origin; 4] {
    let later = || FrontEnd::Other("later".into());
    let origin = |front_end, principal: Option<&str>| Origin {
        front_end,
        principal: principal.map(Into::into),
    };
    [
        origin(FrontEnd::Tui, Some("someone")),
        origin(FrontEnd::Mcp, None),
        origin(later(), Some("agent")),
        origin(later(), None),
    ]
}

fn empty() -> Ledger {
    Ledger {
        path: PathBuf::new(),
        entries: Vec::new(),
    }
}

/// AO:1's Present_Value set to `value` (none: relinquished) at `priority`,
/// over `before` (none: an empty slot).
fn at(priority: u8, value: Option<f32>, before: Option<f32>) -> Planned {
    let relinquish = || Stored {
        bytes: NULL.to_vec(),
        text: "NULL".into(),
    };
    let mut item = planned(value.map_or_else(relinquish, stored), before.map(stored));
    item.spec.priority = Some(priority);
    item.priority = Some(priority);
    item
}

/// `item` recorded by `writer` and applied; its entry's id.
fn wrote(ledger: &mut Ledger, item: &Planned, writer: &Origin) -> u64 {
    let id = ledger.begin(item, "r", "t", Place::default(), writer);
    ledger.finish(id, Some(true), &[]);
    id
}

fn entry(ledger: &Ledger, id: u64) -> Entry {
    ledger
        .entries()
        .iter()
        .find(|e| e.id == id)
        .unwrap()
        .clone()
}

/// The person's write and then an agent's to one slot are two entries,
/// each with the value its writer found there. Each writer's next write
/// goes on with its own entry, which keeps its first pre-image.
#[test]
fn each_writer_keeps_its_own_entry_for_a_target() {
    let mut ledger = empty();
    let mine = wrote(&mut ledger, &at(8, Some(42.0), None), &person());
    let theirs = wrote(&mut ledger, &at(8, Some(50.0), Some(42.0)), &agent());
    assert_ne!(mine, theirs);
    let again = at(8, Some(60.0), Some(50.0));
    assert_eq!(wrote(&mut ledger, &again, &person()), mine);
    let again = at(8, Some(70.0), Some(60.0));
    assert_eq!(wrote(&mut ledger, &again, &agent()), theirs);
    let [first, second] = ledger.entries() else {
        panic!("{:?}", ledger.entries());
    };
    assert_eq!((first.id, &first.origin), (mine, &person()));
    assert_eq!(
        (first.before.as_ref(), &first.written),
        (None, &stored(60.0))
    );
    assert_eq!((second.id, &second.origin), (theirs, &agent()));
    let found = Some(&stored(42.0));
    assert_eq!(
        (second.before.as_ref(), &second.written),
        (found, &stored(70.0))
    );
}

/// A slot is its writer's alone: one the person commanded is another
/// commander's to an agent and the other way round, and one written under
/// an origin no writer has is nobody's, not even that origin's.
#[test]
fn a_slot_is_owned_only_by_the_writer_whose_entry_it_is() {
    let item = at(8, Some(42.0), None);
    let owns = |ledger: &Ledger, writer: &Origin| {
        let now = stored(42.0).bytes;
        ledger.owns(&item.spec, Some(8), &now, Place::default(), writer)
    };
    let mut ledger = empty();
    wrote(&mut ledger, &item, &person());
    assert!(owns(&ledger, &person()));
    assert!(!owns(&ledger, &agent()));
    let mut ledger = empty();
    wrote(&mut ledger, &item, &agent());
    assert!(owns(&ledger, &agent()));
    assert!(!owns(&ledger, &Origin::mcp("another")));
    assert!(!owns(&ledger, &person()));
    for nobody in nobodies() {
        let mut ledger = empty();
        wrote(&mut ledger, &item, &nobody);
        assert!(!owns(&ledger, &nobody), "{nobody:?}");
        assert!(!owns(&ledger, &person()), "{nobody:?}");
    }
}

/// An origin no writer has is never taken for one writer: two writes
/// under it are two entries, neither merged into the other nor counted as
/// its writer's, and the older one's revert waits for the newer one.
#[test]
fn an_origin_no_writer_has_is_never_the_same_writer() {
    assert!(person().known() && agent().known());
    for nobody in nobodies() {
        assert!(!nobody.known(), "{nobody:?}");
        let mut ledger = empty();
        let first = wrote(&mut ledger, &at(8, Some(42.0), None), &nobody);
        let second = wrote(&mut ledger, &at(8, Some(50.0), Some(42.0)), &nobody);
        assert_ne!(first, second, "{nobody:?}");
        let (older, newer) = (entry(&ledger, first), entry(&ledger, second));
        assert!(!older.by(&nobody), "{nobody:?}");
        assert_eq!(ledger.later(&older).map(|e| e.id), Some(second));
        assert_eq!(ledger.later(&newer), None, "{nobody:?}");
    }
}

/// Which entry a revert waits for: another writer's for the same slot,
/// written after it, at any address; not one for another priority or
/// object, not an older one, and never its own writer's.
#[test]
fn a_revert_waits_only_for_another_writers_later_write_to_its_target() {
    let mut ledger = empty();
    let mine = wrote(&mut ledger, &at(8, Some(42.0), None), &person());
    wrote(&mut ledger, &at(12, Some(1.0), None), &agent());
    let mut other = at(8, Some(2.0), None);
    other.spec.object = ObjectIdentifier::new(ObjectType::ANALOG_OUTPUT, 2).unwrap();
    wrote(&mut ledger, &other, &agent());
    assert_eq!(ledger.later(&entry(&ledger, mine)), None, "other targets");

    let mut moved = at(8, Some(50.0), Some(42.0));
    moved.spec.address = DeviceAddress::local(&[10, 0, 0, 101, 0xBA, 0xC0]).unwrap();
    let theirs = wrote(&mut ledger, &moved, &agent());
    let waits = |ledger: &Ledger, id| ledger.later(&entry(ledger, id)).map(|e| e.id);
    assert_eq!(waits(&ledger, mine), Some(theirs), "at another address");
    assert_eq!(waits(&ledger, theirs), None, "an older entry");

    // The person writes the slot again: the agent's entry waits now.
    assert_eq!(
        wrote(&mut ledger, &at(8, Some(60.0), Some(50.0)), &person()),
        mine
    );
    assert_eq!(waits(&ledger, mine), None, "its own writer's");
    assert_eq!(waits(&ledger, theirs), Some(mine));

    // The person's write to the slot at the other address is an entry of
    // its own, but never one the person's first entry waits for.
    let mut there = at(8, Some(80.0), Some(60.0));
    there.spec.address = moved.spec.address.clone();
    let own = wrote(&mut ledger, &there, &person());
    assert_ne!(own, mine);
    assert_eq!(waits(&ledger, mine), None, "its own writer's, elsewhere");
    assert_eq!(waits(&ledger, theirs), Some(own));
}

/// Elements and whole arrays: another writer's write to another element
/// doesn't hold an element entry back, its whole write does, and a whole
/// entry waits for another writer's later element write.
#[test]
fn an_array_entry_waits_for_another_writers_overlapping_write() {
    let mut ledger = empty();
    let two = state_text(Some(2), &["A"], Some(&["S2"]));
    let two = wrote(&mut ledger, &two, &person());
    let three = state_text(Some(3), &["B"], Some(&["S3"]));
    let three = wrote(&mut ledger, &three, &agent());
    let waits = |ledger: &Ledger, id| ledger.later(&entry(ledger, id)).map(|e| e.id);
    assert_eq!(waits(&ledger, two), None, "another element");

    let whole = state_text(None, &["X", "Y", "Z"], Some(&["S1", "A", "B"]));
    let whole = wrote(&mut ledger, &whole, &agent());
    assert!(ledger.entries().iter().all(|e| e.id != three), "folded");
    assert_eq!(waits(&ledger, two), Some(whole));

    let again = state_text(Some(2), &["C"], Some(&["Y"]));
    assert_eq!(wrote(&mut ledger, &again, &person()), two);
    assert_eq!(waits(&ledger, whole), Some(two));
    assert_eq!(waits(&ledger, two), None);
}

/// A writer is named for a reason as its origin's text quoted, cut at
/// [`WHO_CHARS`] characters.
#[test]
fn a_writer_is_named_quoted_and_cut() {
    assert_eq!(person().who(), "the person at the TUI");
    assert_eq!(agent().who(), "MCP principal \"agent\"");
    let odd = Origin::mcp("ops\u{1b}[2J");
    let who = odd.who();
    assert!(
        !who.contains('\u{1b}') && who.starts_with("MCP principal \""),
        "{who}"
    );
    let long = Origin::mcp("a".repeat(WHO_CHARS + 1));
    let who = long.who();
    assert!(who.contains(&"a".repeat(WHO_CHARS)), "{who}");
    assert!(
        !who.contains(&"a".repeat(WHO_CHARS + 1)) && who.ends_with('…'),
        "{who}"
    );
    let [tui, no_one, later, _] = nobodies().map(|o| o.who());
    assert_eq!(tui, "front end \"tui\" principal \"someone\"");
    assert_eq!(no_one, "MCP with no principal");
    assert_eq!(later, "front end \"later\" principal \"agent\"");
}

/// One write in a sequence: the person's (true) or the agent's, at a
/// priority, of 1, 2 or nothing (a relinquish).
type Step = (bool, u8, Option<u8>);

/// Every order of writes by the person and an agent, up to four across
/// two priorities and five at one, each of 1, 2 or a relinquish (so
/// writes repeat values and put old ones back), checked against a plain
/// model:
///
/// - each writer has at most one entry per slot, holding what it found
///   there before its first write and its last write, and none once its
///   last write put back what it found;
/// - while the last writer to a slot has an entry for it, every other
///   writer's entry for that slot waits for that one, which waits for
///   none;
/// - reverting everything newest first as the desk does (waiting, and
///   reading the slot first) empties each slot only one writer wrote.
#[test]
fn every_order_of_two_writers_keeps_their_entries_apart() {
    let mut runs = 0;
    for (priorities, longest) in [(&[8, 12][..], 4), (&[8][..], 5)] {
        let mut choices: Vec<Step> = Vec::new();
        for person in [true, false] {
            for &priority in priorities {
                for value in [Some(1), Some(2), None] {
                    choices.push((person, priority, value));
                }
            }
        }
        for len in 1..=longest {
            for n in 0..choices.len().pow(len) {
                let mut rest = n;
                let steps: Vec<Step> = (0..len)
                    .map(|_| {
                        let step = choices[rest % choices.len()];
                        rest /= choices.len();
                        step
                    })
                    .collect();
                check(&steps);
                runs += 1;
            }
        }
    }
    assert_eq!(runs, 22_620 + 9_330);
}

/// Each of a slot's writers' entries in the model's terms: what the writer
/// found before its first write, and its last write.
type Model = BTreeMap<(bool, u8), (Option<u8>, Option<u8>)>;

fn check(steps: &[Step]) {
    let mut ledger = empty();
    let mut slots: BTreeMap<u8, Option<u8>> = BTreeMap::new();
    let mut model = Model::new();
    let mut last: BTreeMap<u8, bool> = BTreeMap::new();
    let mut writers: BTreeMap<u8, BTreeSet<bool>> = BTreeMap::new();
    for &(person, priority, value) in steps {
        let writer = if person {
            Origin::tui()
        } else {
            Origin::mcp("agent")
        };
        let found = slots.get(&priority).copied().flatten();
        let item = at(priority, value.map(f32::from), found.map(f32::from));
        wrote(&mut ledger, &item, &writer);
        slots.insert(priority, value);
        let own = model.entry((person, priority)).or_insert((found, value));
        own.1 = value;
        if own.0 == own.1 {
            model.remove(&(person, priority));
        }
        last.insert(priority, person);
        writers.entry(priority).or_default().insert(person);
    }

    let read = |value: &Stored| [1, 2].into_iter().find(|&v| stored(f32::from(v)) == *value);
    let held: Model = ledger
        .entries()
        .iter()
        .map(|e| {
            let found = e.before.as_ref().and_then(read);
            (
                (e.origin.is_tui(), e.priority.unwrap()),
                (found, read(&e.written)),
            )
        })
        .collect();
    assert_eq!(held.len(), ledger.entries().len(), "{steps:?}");
    assert_eq!(held, model, "{steps:?}");

    for (&priority, &person) in &last {
        let at_slot = |e: &&Entry| e.priority == Some(priority);
        let mut entries = ledger.entries().iter().filter(at_slot);
        let Some(newest) = entries.clone().find(|e| e.origin.is_tui() == person) else {
            continue;
        };
        assert_eq!(ledger.later(newest), None, "{steps:?}");
        for other in entries.by_ref().filter(|e| e.origin.is_tui() != person) {
            let waits = ledger.later(other).map(|e| e.id);
            assert_eq!(waits, Some(newest.id), "{steps:?}");
        }
    }

    for entry in ledger.newest_first() {
        if ledger.later(&entry).is_some() {
            continue;
        }
        let priority = entry.priority.unwrap();
        let now = slots.get(&priority).copied().flatten();
        let undo = entry.undo().as_ref().and_then(read);
        if now != read(&entry.written) && now != undo {
            continue;
        }
        slots.insert(priority, undo);
        ledger.remove(entry.id);
    }
    for (priority, who) in writers.iter().filter(|(_, who)| who.len() == 1) {
        assert_eq!(slots[priority], None, "{steps:?}: {who:?}");
        let left = ledger
            .entries()
            .iter()
            .any(|e| e.priority == Some(*priority));
        assert!(!left, "{steps:?}");
    }
}
