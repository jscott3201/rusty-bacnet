//! The ledger against a model of the device (#2988): random writes and
//! reverts, in and out of order, by three writers to a priority slot and to
//! an array, by element and whole, checked for what the ledger is for. A
//! revert never puts back a value from before another writer's change
//! still in effect: one that would is refused first, naming that writer.
//! Reverting everything newest first then leaves the device as it began.
//! Writes go to the device at either of two addresses (a second route to
//! it), and one run in three also has element writes whose old value
//! couldn't be read: their entries never revert, so at the end a person
//! deletes each entry that stays from the file. The read before a revert
//! may then find a target changed, but only one a deleted entry written
//! after it was over.
//!
//! The model keeps, for each place in the device (the array's two elements
//! and the slot), the changes made there, oldest first: each write adds
//! one. A revert by one writer may take away only that writer's latest
//! changes, and any run of another writer's over them that left the place
//! as it found it (a put-back, whose entry the ledger closes), and must
//! leave what is there under them.

use bacnet_ops::format::decode_all;
use bacnet_types::primitives::PropertyValue;

use super::tests::{state_text, stored, texts};
use super::writer_tests::{agent, at, empty, person, twice};
use super::*;

/// The places in the device: the array's elements 1 and 2, and slot 12.
const PLACES: usize = 3;
const SLOT: usize = 2;
const BASE: [&str; PLACES] = ["S1", "S2", "NULL"];

/// No writer's number: [`Model::standing`] for nobody's revert.
const NOBODY: usize = 3;

/// The device's second address: the same device by another route.
fn second() -> DeviceAddress {
    DeviceAddress::local(&[10, 0, 0, 101, 0xBA, 0xC0]).unwrap()
}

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
    /// A write at one address over the writer's own entry at the other.
    two_addresses: u32,
    /// An element put back under the writer's whole entry, which closed it.
    closed_by_cover: u32,
    /// An entry left because its old value is unknown.
    unknown_left: u32,
    /// An entry left because its target, read first, had changed.
    read_refused: u32,
    /// An entry the person deleted from the file.
    forgotten: u32,
}

impl Seen {
    fn add(&mut self, run: &Seen) {
        self.covered += run.covered;
        self.fresh_after_another += run.fresh_after_another;
        self.folded += run.folded;
        self.took_in += run.took_in;
        self.closed += run.closed;
        self.reverted += run.reverted;
        self.waited_for_another += run.waited_for_another;
        self.waited_for_own += run.waited_for_own;
        self.refused_writes += run.refused_writes;
        self.two_addresses += run.two_addresses;
        self.closed_by_cover += run.closed_by_cover;
        self.unknown_left += run.unknown_left;
        self.read_refused += run.read_refused;
        self.forgotten += run.forgotten;
    }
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
    /// Element writes may have an unknown old value.
    rough: bool,
    /// The entries a person deleted from the file.
    forgotten: Vec<Entry>,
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
            steps: vec![format!("seed {seed}")],
            seen: Seen::default(),
            rough: seed.is_multiple_of(3),
            forgotten: Vec::new(),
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
        match self.roll(22) {
            0..=4 => {
                let i = usize::try_from(self.roll(2)).unwrap();
                let value = format!("v{}", self.fresh());
                let mut item = element(i, &value, &self.device[i]);
                if self.rough && self.roll(4) == 0 {
                    item.before = None;
                }
                self.write(w, item, &[(i, value)], true);
            }
            5..=7 => {
                let values = [self.fresh(), self.fresh()].map(|n| format!("v{n}"));
                let item = whole(&values, [&self.device[0], &self.device[1]]);
                let changes = [(0, values[0].clone()), (1, values[1].clone())];
                self.write(w, item, &changes, true);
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
                self.write(w, item, &[], false);
            }
            14 | 15 => {
                // Put an element back as it was before this writer's run.
                let i = usize::try_from(self.roll(2)).unwrap();
                let under = self.under(i, self.run(i, w));
                let item = element(i, &under, &self.device[i]);
                self.write(w, item, &[(i, under)], true);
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

    /// Revert everything newest first; an entry that stays is deleted from
    /// the file, as a person would, and the next one is reverted.
    fn revert_all(&mut self) {
        while let Some(entry) = self.ledger.newest_first().into_iter().next() {
            if !self.revert(&entry, true) {
                self.steps.push(format!("forget {}", entry.id));
                self.ledger.remove(entry.id);
                self.forgotten.push(entry);
                self.seen.forgotten += 1;
            }
        }
    }

    /// With every entry reverted and none deleted, no change stands at any
    /// place: what is left is writes that left a place as they found it.
    fn settled(&self) {
        let base = BASE.map(String::from);
        assert_eq!(self.device, base, "{}", self.trail());
        for place in 0..PLACES {
            let left = self.standing(place, NOBODY);
            let changes = &self.changes[place];
            assert!(left.is_empty(), "{changes:?} at {place}: {}", self.trail());
        }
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
        self.write(w, item, &[(SLOT, value)], applied);
    }

    /// `item` at the device's second address one time in four.
    fn placed(&mut self, mut item: Planned) -> Planned {
        if self.roll(4) == 0 {
            item.spec.address = second();
        }
        item
    }

    /// Writer `w`'s write of `item` (at either address), which leaves
    /// `changes` when applied, recorded as the desk records it.
    fn write(&mut self, w: usize, item: Planned, changes: &[(usize, String)], applied: bool) {
        let item = self.placed(item);
        self.record(w, &item, changes, applied);
    }

    /// [`write`](Self::write) of `item` where it is.
    fn record(&mut self, w: usize, item: &Planned, changes: &[(usize, String)], applied: bool) {
        let writer = self.writers[w].clone();
        let at_second = item.spec.address == second();
        let step = format!("{w} writes {changes:?} (second address: {at_second})");
        self.steps.push(step);
        let backup = self.ledger.entries().to_vec();
        let mine = |e: &Entry| e.by(&writer) && e.overlaps_planned(item);
        let had_own = backup.iter().any(mine);
        let elsewhere = |e: &Entry| mine(e) && e.address.as_ref() != Some(&item.spec.address);
        if applied && backup.iter().any(elsewhere) {
            self.seen.two_addresses += 1;
        }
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
            self.changes[*place].push((w, value.clone()));
        }
        if id == COVERED {
            let count = self.ledger.entries().len();
            self.ledger.covered(item, Place::default(), &writer);
            if self.ledger.entries().len() < count {
                self.seen.closed_by_cover += 1;
            }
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

    /// The changes at `place` a revert by writer `w` must leave in place,
    /// each with its position in [`changes`](Self::changes): all of them
    /// but a write of the value already there, by anyone, and each run of
    /// another writer's that left the place as it found it (a put-back,
    /// whose entry the ledger closed), since no change of theirs is then
    /// in effect. Taking one out can join the runs around it into one that
    /// did too, so this goes on until none is left; `w`'s own runs stay,
    /// since its other entries may still put back what they wrote. This
    /// guards what a revert puts back, not the order of reverts: the read
    /// before each revert does that.
    fn standing(&self, place: usize, w: usize) -> Vec<(usize, usize, String)> {
        let changes = self.changes[place].iter().enumerate();
        let mut left: Vec<(usize, usize, String)> = changes
            .map(|(at, (by, value))| (at, *by, value.clone()))
            .collect();
        loop {
            let under = |i: usize| i.checked_sub(1).map_or(BASE[place], |i| left[i].2.as_str());
            let mut cut = (0..left.len())
                .find(|&i| left[i].2 == under(i))
                .map(|i| i..i + 1);
            let mut start = 0;
            while cut.is_none() && start < left.len() {
                let by = left[start].1;
                let run = left[start..].iter().take_while(|c| c.1 == by).count();
                if by != w && left[start + run - 1].2 == under(start) {
                    cut = Some(start..start + run);
                }
                start += run;
            }
            match cut {
                Some(run) => drop(left.drain(run)),
                None => return left,
            }
        }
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
    /// another writer's first; else leave it when its old value is unknown,
    /// or read its target and put the old value back. `all` is the
    /// newest-first revert of everything, which never waits. True when it
    /// reverted.
    fn revert(&mut self, entry: &Entry, all: bool) -> bool {
        let w = self.writer(&entry.origin);
        self.steps.push(format!("revert {} (writer {w})", entry.id));
        if let Some(later) = self.ledger.later(entry) {
            assert!(!all, "newest first waited: {}", self.trail());
            assert_ne!(later.origin, entry.origin, "{}", self.trail());
            self.seen.waited_for_another += 1;
            return false;
        }
        if let Some(newer) = self.ledger.newer(entry) {
            assert!(!all, "newest first waited: {}", self.trail());
            assert_eq!(newer.origin, entry.origin, "{}", self.trail());
            self.seen.waited_for_own += 1;
            return false;
        }
        let Some(undo) = entry.undo() else {
            let trail = self.trail();
            assert!(self.rough, "the model knows every old value: {trail}");
            self.seen.unknown_left += 1;
            return false;
        };
        let places = places(entry);
        let now = self.encoded(entry, &places);
        // An entry nothing came after holds what the device does: the read
        // refuses only once a person has deleted an entry over it, written
        // after it, whose change then stands.
        if now != entry.written.bytes {
            let over = |f: &Entry| f.overlaps(entry) && (f.seq, f.id) > (entry.seq, entry.id);
            let explained = self.forgotten.iter().any(over);
            assert!(explained, "the read: {}", self.trail());
            self.seen.read_refused += 1;
            return false;
        }
        let values = decoded(&undo, entry.commandable);
        assert_eq!(values.len(), places.len(), "{}", self.trail());
        for (place, value) in places.into_iter().zip(values) {
            // Only through `w`'s latest run of what stands.
            let standing = self.standing(place, w);
            let run = standing.iter().rev().take_while(|c| c.1 == w).count();
            let top = |depth: usize| standing.len().checked_sub(depth + 1);
            let under = |depth: usize| top(depth).map_or(BASE[place], |i| standing[i].2.as_str());
            let Some(depth) = (0..=run).find(|&depth| under(depth) == value) else {
                panic!(
                    "the revert of entry {} put back {value} at {place}, from before another \
                     writer's change {:?}: {}",
                    entry.id,
                    self.changes[place],
                    self.trail()
                );
            };
            // From the lowest of `w`'s changes it took away: what stands
            // under that, a run taken out above included, stays.
            let keep = match depth {
                0 => self.changes[place].len(),
                depth => standing[standing.len() - depth].0,
            };
            self.changes[place].truncate(keep);
            self.device[place] = value;
        }
        self.ledger.remove(entry.id);
        self.seen.reverted += 1;
        true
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

    /// Two entries of one writer for one target have an entry over them by
    /// another writer, or at the other address, between them: one writer's
    /// writes merge until another change comes after ([`twice`]). And the
    /// file's own check, which a save makes too, takes the entries.
    fn apart(&self) {
        let pair = twice(self.ledger.entries());
        let trail = self.trail();
        assert_eq!(pair, None, "two entries with nothing between: {trail}");
        let checked = super::check::entries(self.ledger.entries());
        assert_eq!(checked, Ok(()), "{trail}");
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

/// Seed `seed`'s run of up to 40 random steps, then reverted newest first,
/// every revert on the way checked as above. Unless a person deleted an
/// entry, the device ends as it began and no change stands.
fn run(seed: u64) -> Model {
    let mut model = Model::new(seed);
    let steps = 4 + model.roll(37);
    for _ in 0..steps {
        model.step();
    }
    model.revert_all();
    if model.forgotten.is_empty() {
        model.settled();
    }
    model
}

/// Random runs by the person and two agents ([`run`]).
#[test]
fn reverts_never_undo_another_writers_change() {
    let mut total = Seen::default();
    for seed in 1..=10_000 {
        total.add(&run(seed).seen);
    }
    let each = [
        total.covered,
        total.fresh_after_another,
        total.folded,
        total.closed,
        total.reverted,
        total.waited_for_another,
        total.refused_writes,
        total.two_addresses,
        total.unknown_left,
        total.forgotten,
    ];
    assert!(each.iter().all(|&n| n > 1_000), "{total:?}");
    // A writer's own newer entry over an older one with nobody's between
    // takes a whole entry, another writer's element after it, the
    // writer's own element and that other one reverted: rare, but taken.
    // So does a whole write that goes on with its entry over the writer's
    // own element entries since, an element put back that closes the
    // writer's whole entry, and a read that finds an entry's target
    // changed once a person deleted the entry over it.
    assert!(total.waited_for_own > 0 && total.took_in > 0, "{total:?}");
    assert!(
        total.closed_by_cover > 0 && total.read_refused > 0,
        "{total:?}"
    );
}

/// A deleted entry excuses a revert's read finding its target changed only
/// for an entry it was over: an agent's slot entry, then the person's
/// element entry with an unknown old value, which the person deletes. The
/// slot found holding another value (as a ledger fault would leave it)
/// fails the model, the deleted entry being for another target.
#[test]
#[should_panic(expected = "the read: seed 3")]
fn a_deleted_entry_excuses_only_a_read_it_was_over() {
    let mut model = Model::new(3);
    assert!(model.rough);
    let slot = at(12, Some(5.0), None);
    model.record(1, &slot, &[(SLOT, "5".into())], true);
    let mut unknown = element(0, "v1", BASE[0]);
    unknown.before = None;
    model.record(0, &unknown, &[(0, "v1".into())], true);
    model.device[SLOT] = "7".into();
    model.revert_all();
}
