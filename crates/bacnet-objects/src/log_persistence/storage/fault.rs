//! Test support, not a stable API: a storage in memory that fails a step
//! or stops dead at one on request, and can say what a power loss at that
//! point may have left behind.
//!
//! It is the same engine as the file backend, on memory, with a model of
//! what is durable laid over it. A part's octets are durable as of its
//! last sync; a part created since the last sync of the names may be gone
//! altogether. Everything since is *pending*: a power loss keeps any of
//! those changes and drops the rest, and the last write it keeps may have
//! arrived only in part, or as a file already lengthened and still zero
//! where the octets were to go. A later write kept where an earlier one
//! was dropped leaves zeros in the earlier one's place, as a file system
//! that allocates late does: such a state is marked as holding a *hole*.
//!
//! A sync that fails proves nothing and may have cost the changes it was
//! to cover: they stay in doubt for good, whatever a later sync returns,
//! and only the changes made after it become certain by that later sync.
//!
//! A damaged copy is whole under its name or not there: its octets are
//! written under a name that is not a copy's and then put in place. A
//! copy put in place, or removed, since the names were last synchronized
//! may be there or not.

use crate::prelude::*;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;

use bacnet_types::error::Error;

use super::engine::Engine;
use super::medium::{DamagedCopy, Event, Medium, engine_storage};
use super::memory::{MemoryLogFiles, MemoryMedium, write_into};
use super::{LogPart, WriterExclusion};
use crate::snapshot::backend_failed;
use crate::snapshot::journal::TRANSACTIONS_OFFSET;
use crate::sync::Mutex;

/// A change to a part.
#[derive(Clone, Debug)]
enum Change {
    /// Octets written at an offset.
    Write { offset: usize, octets: Vec<u8> },
    /// The part cut to a length.
    SetLen(usize),
}

/// What a power loss may do with a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    /// No sync has covered it: kept or dropped.
    Unsure,
    /// A sync that was to cover it failed: kept or dropped, whatever a
    /// later sync says.
    Tainted,
    /// A sync covered it, after one that failed on earlier changes: kept.
    Kept,
}

/// What is durable of one part, and what is not yet.
#[derive(Clone, Debug, Default)]
struct Shadow {
    /// The octets as of the last sync with nothing in doubt before it;
    /// `None` while the part does not exist.
    durable: Option<Vec<u8>>,
    /// The part's name is durable.
    named: bool,
    /// The changes since, in order.
    pending: Vec<(Change, Fate)>,
}

#[derive(Debug)]
struct FaultState {
    files: MemoryLogFiles,
    /// The changing steps taken so far.
    steps: usize,
    trace: Vec<String>,
    crash_at: Option<usize>,
    fail_at: Option<usize>,
    crashed: bool,
    shadow: [Shadow; 3],
    /// The damaged copies whose names are durable.
    copies_named: BTreeMap<u32, Vec<u8>>,
}

/// The faults of one [`FaultyLogStorage`], and what its steps came to.
/// Clones share them.
#[derive(Clone, Debug)]
pub struct Faults(Arc<Mutex<FaultState>>);

/// One state a power loss may have left.
#[derive(Debug)]
pub struct CrashState {
    /// The files as a restart finds them.
    pub files: MemoryLogFiles,
    /// A write to the journal's start, where its header and mark are,
    /// arrived only in part.
    pub torn_start: bool,
    /// The journal holds zeros where a write was lost before one that
    /// was kept.
    pub hole: bool,
}

impl Faults {
    /// Faults for a storage on `files`, whose octets as they stand count
    /// as durable.
    pub fn new(files: &MemoryLogFiles) -> Self {
        let contents = files.contents();
        let shadow = contents.parts.map(|durable| Shadow {
            named: durable.is_some(),
            durable,
            pending: Vec::new(),
        });
        Self(Arc::new(Mutex::new(FaultState {
            files: files.clone(),
            steps: 0,
            trace: Vec::new(),
            crash_at: None,
            fail_at: None,
            crashed: false,
            shadow,
            copies_named: contents.damaged,
        })))
    }

    /// How many changing steps (every step but a read, a lock and a
    /// close) the storage has taken.
    pub fn steps(&self) -> usize {
        self.0.lock().steps
    }

    /// Those steps, in order, as "what part".
    pub fn trace(&self) -> Vec<String> {
        self.0.lock().trace.clone()
    }

    /// Stop dead before changing step `step` (counted from 0): it and
    /// every step after it fail and change nothing, as if the process had
    /// died there.
    pub fn crash_at(&self, step: usize) {
        self.0.lock().crash_at = Some(step);
    }

    /// Fail changing step `step` (counted from 0) once. A write that
    /// fails has written the first half of its octets; any other step has
    /// done nothing.
    pub fn fail_at(&self, step: usize) {
        self.0.lock().fail_at = Some(step);
    }

    /// Whether [`crash_at`](Self::crash_at)'s step was reached.
    pub fn crashed(&self) -> bool {
        self.0.lock().crashed
    }

    /// Every state a power loss now may leave, by the model the
    /// `fault` module describes.
    pub fn crash_states(&self) -> Vec<CrashState> {
        let state = self.0.lock();
        let contents = state.files.contents();
        let copies = copy_sets(&state.copies_named, &contents.damaged);
        let mut leftovers = vec![BTreeMap::new()];
        if !contents.partials.is_empty() {
            leftovers.push(contents.partials);
        }
        let [slot0, slot1, journal] = state.shadow.each_ref().map(candidates);
        let mut states = Vec::new();
        for (slot0, _) in &slot0 {
            for (slot1, _) in &slot1 {
                for (journal, flaws) in &journal {
                    for copies in &copies {
                        for leftover in &leftovers {
                            states.push(CrashState {
                                files: MemoryLogFiles::holding_all(
                                    [slot0.clone(), slot1.clone(), journal.clone()],
                                    copies.clone(),
                                    leftover.clone(),
                                ),
                                torn_start: flaws.torn_start,
                                hole: flaws.hole,
                            });
                        }
                    }
                }
            }
        }
        states
    }
}

/// The sets of damaged copies a power loss may leave: every copy whose
/// name is durable and still there, and any of those put in place or
/// removed since.
fn copy_sets(
    named: &BTreeMap<u32, Vec<u8>>,
    current: &BTreeMap<u32, Vec<u8>>,
) -> Vec<BTreeMap<u32, Vec<u8>>> {
    let mut sure = BTreeMap::new();
    let mut unsure = Vec::new();
    for (number, octets) in named {
        if current.contains_key(number) {
            sure.insert(*number, octets.clone());
        } else {
            unsure.push((*number, octets.clone()));
        }
    }
    for (number, octets) in current {
        if !named.contains_key(number) {
            unsure.push((*number, octets.clone()));
        }
    }
    let mut sets = vec![sure];
    for (number, octets) in unsure {
        let mut with = sets.clone();
        for set in &mut with {
            set.insert(number, octets.clone());
        }
        sets.extend(with);
    }
    sets
}

/// How the last write a power loss kept arrived.
#[derive(Clone, Copy, Debug)]
enum Arrived {
    /// Only its first octets, the part no longer than they reach.
    Short(usize),
    /// Only its first octets, in a part already as long as the whole
    /// write makes it and zero from there.
    Lengthened(usize),
}

/// What is wrong with a part a power loss left, beyond its octets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Flaws {
    /// A write to its first octets, where a journal's header and mark
    /// are, arrived in part.
    torn_start: bool,
    /// Zeros stand where a write was lost before one that was kept.
    hole: bool,
}

/// The most changes in doubt every subset is tried for; past it, only
/// the changes up to some point.
const EVERY_SUBSET: usize = 6;

/// What a power loss may leave of one part: its octets, or `None` for no
/// part, and what is wrong with them.
fn candidates(shadow: &Shadow) -> Vec<(Option<Vec<u8>>, Flaws)> {
    let mut found = BTreeSet::new();
    if !shadow.named {
        found.insert((None, Flaws::default()));
    }
    let Some(durable) = &shadow.durable else {
        found.insert((None, Flaws::default()));
        return found.into_iter().collect();
    };
    let in_doubt = shadow
        .pending
        .iter()
        .filter(|(_, fate)| *fate != Fate::Kept)
        .count();
    // Which of the changes in doubt are kept, in their order.
    let mut choices: Vec<Vec<bool>> = Vec::new();
    if in_doubt <= EVERY_SUBSET {
        choices.push(Vec::new());
        for _ in 0..in_doubt {
            let mut longer = Vec::new();
            for choice in choices {
                for keep in [false, true] {
                    let mut choice = choice.clone();
                    choice.push(keep);
                    longer.push(choice);
                }
            }
            choices = longer;
        }
    } else {
        for upto in 0..=in_doubt {
            choices.push((0..in_doubt).map(|index| index < upto).collect());
        }
    }
    for choice in &choices {
        let mut choice = choice.iter();
        let kept: Vec<bool> = shadow
            .pending
            .iter()
            .map(|(_, fate)| *fate == Fate::Kept || choice.next().copied().unwrap_or(false))
            .collect();
        let (whole, last_write, hole) = apply(durable, &shadow.pending, &kept, None);
        let flaws = Flaws {
            torn_start: false,
            hole,
        };
        found.insert((Some(whole), flaws));
        let Some((index, len)) = last_write else {
            continue;
        };
        // A write a sync covered arrived whole.
        if matches!(shadow.pending.get(index), Some((_, Fate::Kept))) {
            continue;
        }
        for arrived in [0, 1, len / 2, len.saturating_sub(1)] {
            if arrived >= len {
                continue;
            }
            for how in [Arrived::Short(arrived), Arrived::Lengthened(arrived)] {
                let (part, _, hole) = apply(durable, &shadow.pending, &kept, Some((index, how)));
                let flaws = Flaws {
                    torn_start: at_start(&shadow.pending, index),
                    hole,
                };
                found.insert((Some(part), flaws));
            }
        }
    }
    found.into_iter().collect()
}

/// The index and length of the last write a power loss kept, if any.
type LastWrite = Option<(usize, usize)>;

/// `durable` with the `kept` changes of `pending` made in order, the
/// write at `partial`'s index only as far as it says; the index and
/// length of the last write kept; and whether a kept write began past the
/// part's end, leaving zeros where a dropped one would have been.
fn apply(
    durable: &[u8],
    pending: &[(Change, Fate)],
    kept: &[bool],
    partial: Option<(usize, Arrived)>,
) -> (Vec<u8>, LastWrite, bool) {
    let mut octets = durable.to_vec();
    let mut last_write = None;
    let mut hole = false;
    for (index, ((change, _), kept)) in pending.iter().zip(kept).enumerate() {
        if !kept {
            continue;
        }
        match change {
            Change::SetLen(len) => octets.resize(*len, 0),
            Change::Write {
                offset,
                octets: written,
            } => {
                hole |= *offset > octets.len();
                last_write = Some((index, written.len()));
                let arrived = match partial {
                    Some((at, how)) if at == index => Some(how),
                    _ => None,
                };
                match arrived {
                    Some(Arrived::Short(arrived)) => {
                        write_into(
                            &mut octets,
                            *offset,
                            written.get(..arrived).unwrap_or(written),
                        );
                    }
                    Some(Arrived::Lengthened(arrived)) => {
                        let end = offset.saturating_add(written.len());
                        if octets.len() < end {
                            octets.resize(end, 0);
                        }
                        write_into(
                            &mut octets,
                            *offset,
                            written.get(..arrived).unwrap_or(written),
                        );
                    }
                    None => write_into(&mut octets, *offset, written),
                }
            }
        }
    }
    (octets, last_write, hole)
}

/// Whether the write at `index` starts inside the header and mark.
fn at_start(pending: &[(Change, Fate)], index: usize) -> bool {
    matches!(pending.get(index), Some((Change::Write { offset, .. }, _)) if *offset < TRANSACTIONS_OFFSET)
}

/// The steps of a storage on memory, each changing one counted, failed or
/// stopped at as [`Faults`] says.
#[derive(Debug)]
pub(super) struct FaultMedium {
    inner: MemoryMedium,
    files: MemoryLogFiles,
    faults: Faults,
}

fn injected(detail: &'static str) -> Error {
    Error::Persistence(backend_failed(detail).in_format("log storage"))
}

const CRASHED: &str = "stopped by an injected crash";
const FAILED: &str = "failed by an injected fault";

impl FaultMedium {
    /// Count a changing step. `Ok(true)` when it is the one to fail.
    fn step(&self, what: &str, part: Option<LogPart>) -> Result<bool, Error> {
        let mut state = self.faults.0.lock();
        if state.crashed {
            return Err(injected(CRASHED));
        }
        let index = state.steps;
        if state.crash_at.is_some_and(|at| index >= at) {
            state.crashed = true;
            return Err(injected(CRASHED));
        }
        state.steps = index.saturating_add(1);
        let line = match part {
            Some(part) => format!("{what} {}", part.name()),
            None => what.to_string(),
        };
        state.trace.push(line);
        Ok(state.fail_at == Some(index))
    }

    fn alive(&self) -> Result<(), Error> {
        if self.faults.0.lock().crashed {
            return Err(injected(CRASHED));
        }
        Ok(())
    }

    fn shadow(&self, part: LogPart, change: impl FnOnce(&mut Shadow)) {
        if let Some(shadow) = self.faults.0.lock().shadow.get_mut(part.index()) {
            change(shadow);
        }
    }

    fn write(
        &mut self,
        what: &str,
        part: LogPart,
        offset: usize,
        octets: &[u8],
    ) -> Result<(), Error> {
        let fail = self.step(what, Some(part))?;
        let octets = if fail {
            octets.get(..octets.len() / 2).unwrap_or_default()
        } else {
            octets
        };
        self.inner.write_at(part, offset, octets)?;
        self.shadow(part, |shadow| {
            let change = Change::Write {
                offset,
                octets: octets.to_vec(),
            };
            shadow.pending.push((change, Fate::Unsure));
        });
        if fail {
            return Err(injected(FAILED));
        }
        Ok(())
    }

    /// The names in the copies' directory are durable as they stand.
    fn copies_named(&self) {
        let damaged = self.files.contents().damaged;
        self.faults.0.lock().copies_named = damaged;
    }
}

impl Medium for FaultMedium {
    fn take_lock(&mut self) -> Result<WriterExclusion, Error> {
        self.alive()?;
        self.inner.take_lock()
    }

    fn release_lock(&mut self) {
        self.inner.release_lock();
    }

    fn len(&mut self, part: LogPart) -> Result<Option<u64>, Error> {
        self.alive()?;
        self.inner.len(part)
    }

    fn read(&mut self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
        self.alive()?;
        self.inner.read(part, offset, buffer)
    }

    fn create(&mut self, part: LogPart) -> Result<(), Error> {
        if self.step("create", Some(part))? {
            return Err(injected(FAILED));
        }
        self.inner.create(part)?;
        self.shadow(part, |shadow| {
            *shadow = Shadow {
                durable: Some(Vec::new()),
                named: false,
                pending: Vec::new(),
            };
        });
        Ok(())
    }

    fn write_at(&mut self, part: LogPart, offset: usize, octets: &[u8]) -> Result<(), Error> {
        self.write("write", part, offset, octets)
    }

    fn append(&mut self, part: LogPart, octets: &[u8]) -> Result<(), Error> {
        let end = self.inner.end(part);
        self.write("append", part, end, octets)
    }

    fn set_len(&mut self, part: LogPart, len: usize) -> Result<(), Error> {
        if self.step("truncate", Some(part))? {
            return Err(injected(FAILED));
        }
        self.inner.set_len(part, len)?;
        self.shadow(part, |shadow| {
            shadow.pending.push((Change::SetLen(len), Fate::Unsure));
        });
        Ok(())
    }

    fn sync(&mut self, part: LogPart) -> Result<(), Error> {
        if self.step("sync", Some(part))? {
            // What it was to cover stays in doubt, whatever comes later.
            self.shadow(part, |shadow| {
                for (_, fate) in &mut shadow.pending {
                    if *fate == Fate::Unsure {
                        *fate = Fate::Tainted;
                    }
                }
            });
            return Err(injected(FAILED));
        }
        self.inner.sync(part)?;
        let durable = self.inner.contents(part);
        self.shadow(part, |shadow| {
            if shadow
                .pending
                .iter()
                .any(|(_, fate)| *fate == Fate::Tainted)
            {
                for (_, fate) in &mut shadow.pending {
                    if *fate == Fate::Unsure {
                        *fate = Fate::Kept;
                    }
                }
            } else {
                shadow.durable = durable;
                shadow.pending.clear();
            }
        });
        Ok(())
    }

    fn sync_names(&mut self) -> Result<(), Error> {
        if self.step("sync names", None)? {
            return Err(injected(FAILED));
        }
        for shadow in &mut self.faults.0.lock().shadow {
            shadow.named = shadow.durable.is_some();
        }
        self.copies_named();
        Ok(())
    }

    fn close(&mut self, part: LogPart) {
        self.inner.close(part);
    }

    fn damaged(&mut self) -> Result<Vec<DamagedCopy>, Error> {
        self.alive()?;
        self.inner.damaged()
    }

    fn keep_damaged(&mut self, number: u32, most: usize) -> Result<bool, Error> {
        self.alive()?;
        if self.files.contents().damaged.contains_key(&number) {
            return Ok(false);
        }
        // As the file backend does it: the octets under a name that is
        // not a copy's, then that file put in place, then the directory.
        let journal = self.inner.contents(LogPart::Journal).unwrap_or_default();
        let copy: Vec<u8> = journal.into_iter().take(most).collect();
        let fail = self.step("copy damaged", None)?;
        let written = if fail {
            copy.get(..copy.len() / 2).unwrap_or_default().to_vec()
        } else {
            copy.clone()
        };
        self.files
            .change(|disk| disk.partials.insert(number, written));
        if fail || self.step("place damaged", None)? {
            return Err(injected(FAILED));
        }
        self.files.change(|disk| {
            disk.partials.remove(&number);
            disk.damaged.insert(number, copy);
        });
        // A directory sync that fails is logged, not a failure: the copy
        // is in place.
        if !self.step("sync damaged", None)? {
            self.copies_named();
        }
        Ok(true)
    }

    fn remove_damaged(&mut self, copy: DamagedCopy) -> Result<(), Error> {
        if self.step("remove damaged", None)? {
            return Err(injected(FAILED));
        }
        self.inner.remove_damaged(copy)
    }

    fn report(&self, event: Event) {
        let line = match event {
            Event::DamagedCopies(copies) => format!("report: {copies} damaged copies kept"),
            Event::Kept(number) => format!("report: kept damaged copy {number}"),
            Event::NotRemoved(number) => format!("report: damaged copy {number} not removed"),
            Event::NumbersSpent => "report: damaged copy numbers spent".to_string(),
        };
        self.faults.0.lock().trace.push(line);
    }
}

/// A [`LogStorage`](super::LogStorage) on [`MemoryLogFiles`] that takes
/// the steps the file backend takes and fails or stops at the one its
/// [`Faults`] name.
#[derive(Debug)]
pub struct FaultyLogStorage(Engine<FaultMedium>);

impl FaultyLogStorage {
    /// A storage on the files `faults` was made for.
    pub fn new(faults: &Faults) -> Self {
        let files = faults.0.lock().files.clone();
        Self(Engine::new(FaultMedium {
            inner: MemoryMedium::new(files.clone()),
            files,
            faults: faults.clone(),
        }))
    }
}

engine_storage!(FaultyLogStorage);
