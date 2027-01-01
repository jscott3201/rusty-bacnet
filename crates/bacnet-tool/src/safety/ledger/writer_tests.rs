//! Each writer's own entries (#2988): each writer's entries for a target,
//! the slots each one owns, and which revert waits for which.

use super::tests::{planned, state_text, stored};
use super::*;

pub(super) fn person() -> Origin {
    Origin::tui()
}

pub(super) fn agent() -> Origin {
    Origin::mcp("agent")
}

/// Origins no writer here has: the TUI with a principal, MCP or the CLI
/// without one or with an empty one, and a later release's front end with
/// and without one. A file holding one of the TUI's, MCP's or the CLI's is
/// refused; a later release's front end loads, as nobody's.
fn nobodies() -> [Origin; 7] {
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
        Origin::mcp(""),
        origin(FrontEnd::Cli, None),
        Origin::cli(""),
    ]
}

pub(super) fn empty() -> Ledger {
    Ledger {
        path: PathBuf::new(),
        entries: Vec::new(),
    }
}

/// The invariant `begin` keeps (#2988), which a file need not (a person
/// may delete a stuck entry): two entries of one writer for one target
/// (the device and address, object, property, index and priority) have
/// between them, in the revert order, an entry over them by another writer
/// or at another address. The first pair that doesn't, by id.
pub(super) fn twice(entries: &[Entry]) -> Option<(u64, u64)> {
    let mut order: Vec<&Entry> = entries.iter().collect();
    order.sort_by_key(|e| (e.seq, e.id));
    let target = |e: &Entry| {
        let object = (e.device, e.object_type, e.instance, e.property);
        (e.address.clone(), object, e.index, e.priority)
    };
    for (i, first) in order.iter().enumerate() {
        let same = |e: &&Entry| e.by(&first.origin) && target(e) == target(first);
        let Some(gap) = order[i + 1..].iter().position(same) else {
            continue;
        };
        let between = &order[i + 1..i + 1 + gap];
        let apart = between
            .iter()
            .any(|e| e.overlaps(first) && (e.origin != first.origin || e.address != first.address));
        if !apart {
            return Some((first.id, order[i + 1 + gap].id));
        }
    }
    None
}

/// AO:1's Present_Value set to `value` (none: relinquished) at `priority`,
/// over `before` (none: an empty slot).
pub(super) fn at(priority: u8, value: Option<f32>, before: Option<f32>) -> Planned {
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
/// each with the value its writer found there. A writer's next write goes
/// on with its own entry, which keeps its first pre-image, only while no
/// other writer's entry came after it; otherwise it starts a fresh entry
/// from what is there now.
#[test]
fn each_writer_keeps_its_own_entries_for_a_target() {
    let mut ledger = empty();
    let mine = wrote(&mut ledger, &at(8, Some(42.0), None), &person());
    let again = at(8, Some(45.0), Some(42.0));
    assert_eq!(wrote(&mut ledger, &again, &person()), mine, "merged");
    let theirs = wrote(&mut ledger, &at(8, Some(50.0), Some(45.0)), &agent());
    assert_ne!(mine, theirs);
    let again = at(8, Some(55.0), Some(50.0));
    assert_eq!(wrote(&mut ledger, &again, &agent()), theirs, "merged");
    let fresh = wrote(&mut ledger, &at(8, Some(60.0), Some(55.0)), &person());
    assert!(fresh != mine && fresh != theirs, "after the agent's");
    let held: Vec<_> = ledger
        .entries()
        .iter()
        .map(|e| (e.id, e.origin.clone(), e.before.clone(), e.written.clone()))
        .collect();
    let expected = [
        (mine, person(), None, stored(45.0)),
        (theirs, agent(), Some(stored(45.0)), stored(55.0)),
        (fresh, person(), Some(stored(55.0)), stored(60.0)),
    ];
    assert_eq!(held, expected);
}

/// The review's sequence (#2988), at priority 12: the agent writes 60 over
/// an empty slot, the person 70 over it, the agent 80. The agent's 80 is a
/// fresh entry, from 70: reverting newest first puts back 70, then 60,
/// then empties the slot. The agent's first entry waits for the person's,
/// which waits for the agent's second; the slot is the agent's only while
/// it holds 80.
#[test]
fn an_agents_write_after_the_persons_starts_a_fresh_entry() {
    let mut ledger = empty();
    let first = wrote(&mut ledger, &at(12, Some(60.0), None), &agent());
    let persons = wrote(&mut ledger, &at(12, Some(70.0), Some(60.0)), &person());
    let second = wrote(&mut ledger, &at(12, Some(80.0), Some(70.0)), &agent());
    assert!(second != first && second != persons);
    let undo = |id| entry(&ledger, id).undo();
    assert_eq!(undo(second), Some(stored(70.0)));
    assert_eq!(undo(persons), Some(stored(60.0)));
    assert_eq!(undo(first), Some(Stored::null()));
    let later = |id| ledger.later(&entry(&ledger, id)).map(|e| e.id);
    let newer = |id| ledger.newer(&entry(&ledger, id)).map(|e| e.id);
    assert_eq!((later(first), newer(first)), (Some(persons), Some(second)));
    assert_eq!(
        (later(persons), newer(persons)),
        (Some(second), Some(second))
    );
    assert_eq!((later(second), newer(second)), (None, None));
    let order: Vec<u64> = ledger.newest_first().iter().map(|e| e.id).collect();
    assert_eq!(order, [second, persons, first]);
    let item = at(12, Some(80.0), None);
    let owns = |value: f32, writer: &Origin| {
        let now = stored(value).bytes;
        ledger.owns(&item.spec, Some(12), &now, Place::default(), writer)
    };
    assert!(owns(80.0, &agent()));
    assert!(!owns(60.0, &agent()), "its first entry has others after it");
    assert!(!owns(70.0, &person()));
}

/// The review's array sequence (#2988): the agent writes State_Text
/// whole, the person `[2]`, the agent `[2]` again. The agent's whole entry
/// doesn't cover its second write, which the person's came between: that
/// write is an entry of its own, from the person's value, and the whole
/// entry waits for both.
#[test]
fn an_element_write_after_another_writers_is_not_covered() {
    let mut ledger = empty();
    let whole = state_text(None, &["X", "Y", "Z"], Some(&["S1", "S2", "S3"]));
    let whole = wrote(&mut ledger, &whole, &agent());
    let persons = state_text(Some(2), &["P"], Some(&["Y"]));
    let persons = wrote(&mut ledger, &persons, &person());
    let item = state_text(Some(2), &["Q"], Some(&["P"]));
    let id = ledger.begin(&item, "r", "t", Place::default(), &agent());
    assert_ne!(id, COVERED);
    ledger.finish(id, Some(true), &[]);
    assert_eq!(entry(&ledger, id).before, Some(super::tests::texts(&["P"])));
    let newer = |id| ledger.newer(&entry(&ledger, id)).map(|e| e.id);
    assert_eq!(
        ledger.later(&entry(&ledger, whole)).map(|e| e.id),
        Some(persons)
    );
    assert_eq!(newer(whole), Some(id));
    assert_eq!(
        ledger.later(&entry(&ledger, persons)).map(|e| e.id),
        Some(id)
    );
    assert_eq!(newer(id), None);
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
    // The one-shot CLI is a writer of its own (#2979), even for the OS
    // user an agent's principal names.
    assert!(!owns(&ledger, &Origin::cli("agent")));
    let mut ledger = empty();
    wrote(&mut ledger, &item, &Origin::cli("agent"));
    assert!(owns(&ledger, &Origin::cli("agent")));
    assert!(!owns(&ledger, &agent()) && !owns(&ledger, &person()));
    assert!(!owns(&ledger, &Origin::cli("another")));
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
    assert!(person().known() && agent().known() && Origin::cli("ops").known());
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

    // The person writes the slot again: a fresh entry, which the agent's
    // waits for now, and which waits for none.
    let again = wrote(&mut ledger, &at(8, Some(60.0), Some(50.0)), &person());
    assert_ne!(again, mine);
    assert_eq!(waits(&ledger, again), None, "its own writer's");
    assert_eq!(waits(&ledger, theirs), Some(again));
    assert_eq!(waits(&ledger, mine), Some(theirs));

    // The person's write to the slot at the other address is an entry of
    // its own: the person's last entry waits for it as its own writer's
    // newer one, never as another writer's.
    let mut there = at(8, Some(80.0), Some(60.0));
    there.spec.address = moved.spec.address.clone();
    let own = wrote(&mut ledger, &there, &person());
    assert_ne!(own, again);
    assert_eq!(waits(&ledger, again), None, "its own writer's, elsewhere");
    let newer = ledger.newer(&entry(&ledger, again)).map(|e| e.id);
    assert_eq!(newer, Some(own));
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

    // The person's `[2]` after the agent's whole write is a fresh entry.
    let again = state_text(Some(2), &["C"], Some(&["Y"]));
    let again = wrote(&mut ledger, &again, &person());
    assert_ne!(again, two);
    assert_eq!(waits(&ledger, whole), Some(again));
    assert_eq!(waits(&ledger, again), None);
    assert_eq!(waits(&ledger, two), Some(whole));
}

/// A whole write folds only the writer's element entries that no entry
/// came after: one another writer wrote over stays, below the whole
/// entry, whose old value keeps the other writer's element (#2988).
#[test]
fn a_whole_write_folds_no_element_another_writer_wrote_over() {
    let mut ledger = empty();
    let one = wrote(
        &mut ledger,
        &state_text(Some(1), &["A"], Some(&["S1"])),
        &agent(),
    );
    let two = wrote(
        &mut ledger,
        &state_text(Some(2), &["B"], Some(&["S2"])),
        &agent(),
    );
    let over = state_text(Some(2), &["P"], Some(&["B"]));
    let over = wrote(&mut ledger, &over, &person());
    let whole = state_text(None, &["X", "Y", "Z"], Some(&["A", "P", "S3"]));
    let whole = wrote(&mut ledger, &whole, &agent());
    let ids: Vec<u64> = ledger.entries().iter().map(|e| e.id).collect();
    assert_eq!(ids, [two, over, whole], "the first element folded");
    let before = entry(&ledger, whole).before.map(|b| b.bytes);
    assert_eq!(before, Some(super::tests::texts(&["S1", "P", "S3"]).bytes));
    let later = |id| ledger.later(&entry(&ledger, id)).map(|e| e.id);
    assert_eq!(later(two), Some(over));
    assert_eq!(later(over), Some(whole));
    assert_ne!(one, whole);
}

/// The agent's whole entry, the person's `[2]` after it, the agent's `[1]`
/// then (a fresh entry, the person's being after the whole one), and the
/// person's reverted. The agent's next whole write goes on with its whole
/// entry, nobody else's change being after it, and takes in its `[1]`
/// entry, which that write writes over: reverting the whole entry then
/// puts back the original, and nothing is left to find the array changed.
#[test]
fn a_whole_write_takes_in_its_writers_element_entries_since() {
    let mut ledger = empty();
    let whole = state_text(None, &["X", "Y", "Z"], Some(&["S1", "S2", "S3"]));
    let whole = wrote(&mut ledger, &whole, &agent());
    let persons = state_text(Some(2), &["P"], Some(&["Y"]));
    let persons = wrote(&mut ledger, &persons, &person());
    let one = wrote(
        &mut ledger,
        &state_text(Some(1), &["A"], Some(&["X"])),
        &agent(),
    );
    assert_ne!(one, whole);
    assert_eq!(
        ledger.newer(&entry(&ledger, persons)),
        None,
        "another element"
    );
    ledger.remove(persons);
    let again = state_text(None, &["U", "V", "W"], Some(&["A", "Y", "Z"]));
    assert_eq!(wrote(&mut ledger, &again, &agent()), whole);
    let [only] = ledger.entries() else {
        panic!("{:?}", ledger.entries());
    };
    let undo = only.undo().map(|u| u.bytes);
    assert_eq!(undo, Some(super::tests::texts(&["S1", "S2", "S3"]).bytes));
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
    let [tui, no_one, later, _, empty, cli_no_one, cli_empty] = nobodies().map(|o| o.who());
    assert_eq!(tui, "front end \"tui\" principal \"someone\"");
    assert_eq!(no_one, "MCP with no principal");
    assert_eq!(later, "front end \"later\" principal \"agent\"");
    assert_eq!(empty, "MCP principal \"\"");
    assert_eq!(Origin::cli("ops").who(), "CLI principal \"ops\"");
    assert_eq!(cli_no_one, "CLI with no principal");
    assert_eq!(cli_empty, "CLI principal \"\"");
}

/// A list's mark beside an entry quotes its principal and front end
/// (#2988), so a principal such as `a] [mcp: b` reads as one string, never
/// as two marks; the person's entries carry none.
#[test]
fn an_entrys_mark_quotes_what_the_file_says() {
    assert_eq!(person().mark(), None);
    assert_eq!(agent().mark().as_deref(), Some("mcp: \"agent\""));
    let two = Origin::mcp("a] [mcp: b").mark().unwrap();
    assert_eq!(two, "mcp: \"a] [mcp: b\"");
    assert_eq!(Origin::cli("ops").mark().as_deref(), Some("cli: \"ops\""));
    let marks = nobodies().map(|o| o.mark().unwrap());
    let [tui, no_one, later, bare, empty, cli_no_one, cli_empty] = marks;
    assert_eq!((cli_no_one, cli_empty), ("cli".into(), "cli: \"\"".into()));
    assert_eq!(tui, "\"tui\": \"someone\"");
    assert_eq!(no_one, "mcp");
    assert_eq!(
        (later, bare),
        ("\"later\": \"agent\"".into(), "\"later\"".into())
    );
    assert_eq!(empty, "mcp: \"\"");
    let long = Origin::mcp("a".repeat(WHO_CHARS + 1)).mark().unwrap();
    assert!(long.ends_with("\"…") && !long.contains(&"a".repeat(WHO_CHARS + 1)));
}
