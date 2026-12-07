//! The ledger against a model of the device (#2988): random writes and
//! reverts, in and out of order, by three writers to a priority slot and to
//! an array, by element and whole, checked for what the ledger is for. A
//! revert never puts back a value from before another writer's change
//! still in effect: one that would is refused first, naming that writer.
//! Reverting everything newest first then leaves the device as it began.
//!
//! The model keeps, for each place in the device (the array's two elements
//! and the slot), the changes in effect there, oldest first: each write
//! adds one, and a write that puts back what was there before its
//! writer's run of changes takes that run away, as the ledger closes the
//! entry. A revert by one writer may take away only that writer's latest
//! changes, and must leave what is there under them.

use bacnet_ops::format::decode_all;
use bacnet_types::primitives::PropertyValue;

use super::tests::{state_text, stored, texts};
use super::writer_tests::{agent, at, empty, person};
use super::*;

/// The places in the device: the array's elements 1 and 2, and slot 12.
const PLACES: usize = 3;
const SLOT: usize = 2;
const BASE: [&str; PLACES] = ["S1", "S2", "NULL"];

/// A change in effect at a place: its writer and the value it left.
type Change = (usize, String);

/// What the model counted, to show each path was taken.
#[derive(Debug, Default)]
struct Seen {
    covered: u32,
    fresh_after_another: u32,
    folded: u32,
    took_in: u32,
    closed: u32,
    reverted: u32,
    waited_for_another: u32,
    waited_for_own: u32,
    refused_writes: u32,
}

struct Model {
    ledger: Ledger,
    device: [String; PLACES],
    changes: [Vec<Change>; PLACES],
    writers: [Origin; 3],
    next: u32,
    rng: u64,
    steps: Vec<String>,
    seen: Seen,
}

impl Model {
    fn new(seed: u64) -> Self {
        Self {
            ledger: empty(),
            device: BASE.map(String::from),
            changes: Default::default(),
            writers: [person(), agent(), Origin::mcp("another")],
            next: 0,
            rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            steps: Vec::new(),
            seen: Seen::default(),
        }
    }

    fn roll(&mut self, below: u64) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng % below
    }

    fn fresh(&mut self) -> u32 {
        self.next += 1;
        self.next
    }

    /// What the steps so far were, for a failure.
    fn trail(&self) -> String {
        self.steps.join("; ")
    }

    /// One random step.
    fn step(&mut self) {
        let w = usize::try_from(self.roll(3)).unwrap();
        match self.roll(20) {
            0..=4 => {
                let i = usize::try_from(self.roll(2)).unwrap();
                let value = format!("v{}", self.fresh());
                let item = element(i, &value, &self.device[i]);
                self.write(w, &item, &[(i, value)], true);
            }
            5..=7 => {
                let values = [self.fresh(), self.fresh()].map(|n| format!("v{n}"));
                let item = whole(&values, [&self.device[0], &self.device[1]]);
                let changes = [(0, values[0].clone()), (1, values[1].clone())];
                self.write(w, &item, &changes, true);
            }
            8..=10 => {
                let value = self.fresh().to_string();
                self.slot(w, Some(value), true);
            }
            11 => self.slot(w, None, true),
            12 => {
                // Put back what was there before this writer's run.
                let run = self.run(SLOT, w);
                let under = self.under(SLOT, run);
                self.slot(w, (under != "NULL").then_some(under), true);
            }
            13 => {
                // A write the device refuses: by element, whole or slot.
                let values = [self.fresh(), self.fresh()].map(|n| format!("v{n}"));
                let item = match self.roll(3) {
                    0 => element(0, &values[0], &self.device[0]),
                    1 => whole(&values, [&self.device[0], &self.device[1]]),
                    _ => at(12, Some(1.5), self.device[SLOT].parse().ok()),
                };
                self.write(w, &item, &[], false);
            }
            _ => {
                let count = self.ledger.entries().len() as u64;
                if count > 0 {
                    let pick = usize::try_from(self.roll(count)).unwrap();
                    let entry = self.ledger.entries()[pick].clone();
                    self.revert(&entry, false);
                }
            }
        }
        self.apart();
    }

    /// Writer `w`'s slot write of `value` (none: a relinquish).
    fn slot(&mut self, w: usize, value: Option<String>, applied: bool) {
        let number = |text: &str| text.parse::<f32>().ok();
        let item = at(
            12,
            value.as_deref().and_then(number),
            number(&self.device[SLOT]),
        );
        let value = value.unwrap_or_else(|| "NULL".into());
        self.write(w, &item, &[(SLOT, value)], applied);
    }

    /// Writer `w`'s write of `item`, which leaves `changes` when applied,
    /// recorded as the desk records it.
    fn write(&mut self, w: usize, item: &Planned, changes: &[(usize, String)], applied: bool) {
        let writer = self.writers[w].clone();
        self.steps.push(format!("{w} writes {changes:?}"));
        let backup = self.ledger.entries().to_vec();
        let mine = |e: &Entry| e.by(&writer) && e.overlaps_planned(item);
        let had_own = backup.iter().any(mine);
        let id = self.ledger.begin(item, "r", "t", Place::default(), &writer);
        if !applied {
            self.seen.refused_writes += 1;
            if id != COVERED {
                self.ledger.finish(id, Some(false), &backup);
            }
            let mut now = self.ledger.entries().to_vec();
            now.sort_by_key(|e| e.id);
            let mut was = backup;
            was.sort_by_key(|e| e.id);
            assert_eq!(now, was, "{}", self.trail());
            return;
        }
        let fresh = id != COVERED && backup.iter().all(|e| e.id != id);
        if id == COVERED {
            self.seen.covered += 1;
        } else if fresh && had_own {
            self.seen.fresh_after_another += 1;
        }
        let shrank = self.ledger.entries().len() < backup.len() + usize::from(fresh);
        if fresh && shrank {
            self.seen.folded += 1;
        } else if id != COVERED && shrank {
            self.seen.took_in += 1;
        }
        for (place, value) in changes {
            self.device[*place] = value.clone();
            // A write that leaves what was under the writer's run (or what
            // is there, with no run) changes nothing: its entry closes.
            let run = self.run(*place, w);
            if self.under(*place, run) == *value {
                let keep = self.changes[*place].len() - run;
                self.changes[*place].truncate(keep);
            } else {
                self.changes[*place].push((w, value.clone()));
            }
        }
        if id == COVERED {
            self.ledger.covered(item, Place::default(), &writer);
        } else {
            self.ledger.finish(id, Some(true), &backup);
            if self.ledger.entries().iter().all(|e| e.id != id) {
                self.seen.closed += 1;
            }
        }
    }

    /// How many of the latest changes at `place` are writer `w`'s in a row.
    fn run(&self, place: usize, w: usize) -> usize {
        let changes = self.changes[place].iter().rev();
        changes.take_while(|(by, _)| *by == w).count()
    }

    /// What `place` holds under its latest `depth` changes.
    fn under(&self, place: usize, depth: usize) -> String {
        let changes = &self.changes[place];
        match changes.len().checked_sub(depth + 1) {
            Some(at) => changes[at].1.clone(),
            None => BASE[place].to_string(),
        }
    }

    /// Revert `entry` as the desk does: wait for an entry after it, naming
    /// another writer's first; else read its target and put the old value
    /// back. `all` is the newest-first revert of everything, which never
    /// waits.
    fn revert(&mut self, entry: &Entry, all: bool) {
        let w = self.writer(&entry.origin);
        self.steps.push(format!("revert {} (writer {w})", entry.id));
        if let Some(later) = self.ledger.later(entry) {
            assert!(!all, "newest first waited: {}", self.trail());
            assert_ne!(later.origin, entry.origin, "{}", self.trail());
            self.seen.waited_for_another += 1;
            return;
        }
        if let Some(newer) = self.ledger.newer(entry) {
            assert!(!all, "newest first waited: {}", self.trail());
            assert_eq!(newer.origin, entry.origin, "{}", self.trail());
            self.seen.waited_for_own += 1;
            return;
        }
        let places = places(entry);
        let now = self.encoded(entry, &places);
        // An entry nothing came after holds what the device does: the read
        // never refuses here.
        assert_eq!(now, entry.written.bytes, "the read: {}", self.trail());
        let undo = entry.undo().expect("the model knows every old value");
        let values = decoded(&undo, entry.commandable);
        assert_eq!(values.len(), places.len(), "{}", self.trail());
        for (place, value) in places.into_iter().zip(values) {
            let run = self.run(place, w);
            let Some(depth) = (0..=run).find(|&depth| self.under(place, depth) == value) else {
                panic!(
                    "the revert of entry {} put back {value} at {place}, from before another \
                     writer's change {:?}: {}",
                    entry.id,
                    self.changes[place],
                    self.trail()
                );
            };
            let keep = self.changes[place].len() - depth;
            self.changes[place].truncate(keep);
            self.device[place] = value;
        }
        self.ledger.remove(entry.id);
        self.seen.reverted += 1;
    }

    fn writer(&self, origin: &Origin) -> usize {
        self.writers.iter().position(|w| w == origin).unwrap()
    }

    /// What the device holds at `places`, encoded as `entry` wrote it.
    fn encoded(&self, entry: &Entry, places: &[usize]) -> Vec<u8> {
        if entry.commandable {
            return slot_bytes(&self.device[SLOT]);
        }
        let values: Vec<&str> = places.iter().map(|&p| self.device[p].as_str()).collect();
        texts(&values).bytes
    }

    /// Two entries of one writer for one target have another writer's
    /// entry that overlaps them between them: one writer's writes merge
    /// until another's comes after.
    fn apart(&self) {
        let mut entries = self.ledger.entries().to_vec();
        entries.sort_by_key(|e| (e.seq, e.id));
        for (i, first) in entries.iter().enumerate() {
            let same = |e: &Entry| {
                e.origin == first.origin
                    && (
                        e.address.clone(),
                        e.object_type,
                        e.instance,
                        e.property,
                        e.index,
                    ) == (
                        first.address.clone(),
                        first.object_type,
                        first.instance,
                        first.property,
                        first.index,
                    )
                    && e.priority == first.priority
            };
            let Some(gap) = entries[i + 1..].iter().position(same) else {
                continue;
            };
            let between = &entries[i + 1..i + 1 + gap];
            let other = between
                .iter()
                .any(|e| e.origin != first.origin && e.overlaps(first));
            assert!(other, "two entries with nothing between: {}", self.trail());
        }
        // And the file's own check, which a save makes too, agrees.
        let checked = super::check::entries(self.ledger.entries());
        assert_eq!(checked, Ok(()), "{}", self.trail());
    }
}

/// Element `i` (from 0) of State_Text set to `value` over `was`.
fn element(i: usize, value: &str, was: &str) -> Planned {
    let index = u32::try_from(i + 1).unwrap();
    state_text(Some(index), &[value], Some(&[was]))
}

fn whole(values: &[String; 2], was: [&str; 2]) -> Planned {
    let values = [values[0].as_str(), values[1].as_str()];
    state_text(None, &values, Some(&was))
}

/// The places `entry` wrote.
fn places(entry: &Entry) -> Vec<usize> {
    match (entry.commandable, entry.index) {
        (true, _) => vec![SLOT],
        (false, Some(index)) => vec![usize::try_from(index).unwrap() - 1],
        (false, None) => vec![0, 1],
    }
}

fn slot_bytes(value: &str) -> Vec<u8> {
    match value.parse::<f32>() {
        Ok(number) => stored(number).bytes,
        Err(_) => NULL.to_vec(),
    }
}

/// The model's values in `stored`.
fn decoded(stored: &Stored, commandable: bool) -> Vec<String> {
    decode_all(&stored.bytes)
        .unwrap()
        .into_iter()
        .map(|value| match value {
            PropertyValue::CharacterString(text) if !commandable => text,
            PropertyValue::Real(number) if commandable => number.to_string(),
            PropertyValue::Null if commandable => "NULL".into(),
            other => panic!("{other:?}"),
        })
        .collect()
}

impl Entry {
    /// True when `item` writes a target this entry overlaps.
    fn overlaps_planned(&self, item: &Planned) -> bool {
        self.object_type == item.spec.object.object_type().to_raw()
            && self.property == item.spec.property.to_raw()
            && self.priority == item.priority
            && (self.index == item.spec.index || self.index.is_none() || item.spec.index.is_none())
    }
}

/// Random runs of up to 40 steps by the person and two agents, each then
/// reverted newest first; every revert on the way is checked as above.
#[test]
fn reverts_never_undo_another_writers_change() {
    let mut total = Seen::default();
    for seed in 1..=10_000 {
        let mut model = Model::new(seed);
        let steps = 4 + model.roll(37);
        for _ in 0..steps {
            model.step();
        }
        while let Some(entry) = model.ledger.newest_first().into_iter().next() {
            model.revert(&entry, true);
        }
        let base = BASE.map(String::from);
        assert_eq!(model.device, base, "{}", model.trail());
        let left: Vec<usize> = model.changes.iter().map(Vec::len).collect();
        assert_eq!(left, [0; PLACES], "{}", model.trail());
        let seen = &model.seen;
        total.covered += seen.covered;
        total.fresh_after_another += seen.fresh_after_another;
        total.folded += seen.folded;
        total.took_in += seen.took_in;
        total.closed += seen.closed;
        total.reverted += seen.reverted;
        total.waited_for_another += seen.waited_for_another;
        total.waited_for_own += seen.waited_for_own;
        total.refused_writes += seen.refused_writes;
    }
    let each = [
        total.covered,
        total.fresh_after_another,
        total.folded,
        total.closed,
        total.reverted,
        total.waited_for_another,
        total.refused_writes,
    ];
    assert!(each.iter().all(|&n| n > 1_000), "{total:?}");
    // A writer's own newer entry over an older one with nobody's between
    // takes a whole entry, another writer's element after it, the
    // writer's own element and that other one reverted: rare, but taken.
    // So does a whole write that goes on with its entry over the writer's
    // own element entries since.
    assert!(total.waited_for_own > 0 && total.took_in > 0, "{total:?}");
}
