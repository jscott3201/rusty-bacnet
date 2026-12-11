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
//! where the octets were to go. Changes that leave a gap before a later
//! write are left out: a file system that orders data before the length
//! does not make them, and what one that does not leaves is damage the
//! journal's replay is tested against on its own.

use crate::prelude::*;
use alloc::collections::BTreeSet;
use alloc::sync::Arc;

use bacnet_types::error::Error;

use super::engine::{DamagedCopy, Engine, Event, Medium, Part, engine_storage};
use super::memory::{MemoryLogFiles, MemoryMedium, write_into};
use crate::snapshot::backend_failed;
use crate::snapshot::journal::TRANSACTIONS_OFFSET;
use crate::sync::Mutex;

/// A change to a part that no sync has covered.
#[derive(Clone, Debug)]
enum Change {
    /// Octets written at an offset.
    Write { offset: usize, octets: Vec<u8> },
    /// The part cut to a length.
    SetLen(usize),
}

/// What is durable of one part, and what is not yet.
#[derive(Clone, Debug, Default)]
struct Shadow {
    /// The octets as of the last sync; `None` while the part does not
    /// exist.
    durable: Option<Vec<u8>>,
    /// The part's name is durable.
    named: bool,
    /// The changes since the last sync, in order.
    pending: Vec<Change>,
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
        let damaged = state.files.contents().damaged;
        let [slot0, slot1, journal] = state.shadow.each_ref().map(candidates);
        let mut states = Vec::new();
        for (slot0, _) in &slot0 {
            for (slot1, _) in &slot1 {
                for (journal, torn_start) in &journal {
                    states.push(CrashState {
                        files: MemoryLogFiles::holding(
                            [slot0.clone(), slot1.clone(), journal.clone()],
                            damaged.clone(),
                        ),
                        torn_start: *torn_start,
                    });
                }
            }
        }
        states
    }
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

/// The most pending changes every subset is tried for; past it, only the
/// changes up to some point.
const EVERY_SUBSET: usize = 6;

/// What a power loss may leave of one part: its octets, or `None` for no
/// part, and whether a write to its first octets, where a journal's header
/// and mark are, arrived in part.
fn candidates(shadow: &Shadow) -> Vec<(Option<Vec<u8>>, bool)> {
    let mut found = BTreeSet::new();
    if !shadow.named {
        found.insert((None, false));
    }
    let Some(durable) = &shadow.durable else {
        found.insert((None, false));
        return found.into_iter().collect();
    };
    let count = shadow.pending.len();
    let mut kept_sets: Vec<Vec<bool>> = Vec::new();
    if count <= EVERY_SUBSET {
        kept_sets.push(Vec::new());
        for _ in 0..count {
            let mut longer = Vec::new();
            for kept in kept_sets {
                for keep in [false, true] {
                    let mut kept = kept.clone();
                    kept.push(keep);
                    longer.push(kept);
                }
            }
            kept_sets = longer;
        }
    } else {
        for upto in 0..=count {
            kept_sets.push((0..count).map(|index| index < upto).collect());
        }
    }
    for kept in &kept_sets {
        let Some((whole, last_write)) = apply(durable, &shadow.pending, kept, None) else {
            continue;
        };
        found.insert((Some(whole), false));
        let Some((index, len)) = last_write else {
            continue;
        };
        for arrived in [0, 1, len / 2, len.saturating_sub(1)] {
            if arrived >= len {
                continue;
            }
            for how in [Arrived::Short(arrived), Arrived::Lengthened(arrived)] {
                if let Some((part, _)) = apply(durable, &shadow.pending, kept, Some((index, how))) {
                    found.insert((Some(part), at_start(&shadow.pending, index)));
                }
            }
        }
    }
    found.into_iter().collect()
}

/// The index and length of the last write a power loss kept, if any.
type LastWrite = Option<(usize, usize)>;

/// `durable` with the `kept` changes of `pending` made in order, the
/// write at `partial`'s index only as far as it says; and the index and
/// length of the last write kept. `None` when a kept write would start
/// past the part's end.
fn apply(
    durable: &[u8],
    pending: &[Change],
    kept: &[bool],
    partial: Option<(usize, Arrived)>,
) -> Option<(Vec<u8>, LastWrite)> {
    let mut octets = durable.to_vec();
    let mut last_write = None;
    for (index, (change, kept)) in pending.iter().zip(kept).enumerate() {
        if !kept {
            continue;
        }
        match change {
            Change::SetLen(len) => octets.resize(*len, 0),
            Change::Write {
                offset,
                octets: written,
            } => {
                if *offset > octets.len() {
                    return None;
                }
                last_write = Some((index, written.len()));
                match partial {
                    Some((at, Arrived::Short(arrived))) if at == index => {
                        write_into(&mut octets, *offset, written.get(..arrived)?);
                    }
                    Some((at, Arrived::Lengthened(arrived))) if at == index => {
                        let end = offset.saturating_add(written.len());
                        if octets.len() >= end {
                            // Nothing to lengthen: an overwrite arrives
                            // short or whole.
                            return None;
                        }
                        octets.resize(end, 0);
                        write_into(&mut octets, *offset, written.get(..arrived)?);
                    }
                    _ => write_into(&mut octets, *offset, written),
                }
            }
        }
    }
    Some((octets, last_write))
}

/// Whether the write at `index` starts inside the header and mark.
fn at_start(pending: &[Change], index: usize) -> bool {
    matches!(pending.get(index), Some(Change::Write { offset, .. }) if *offset < TRANSACTIONS_OFFSET)
}

/// The steps of a storage on memory, each changing one counted, failed or
/// stopped at as [`Faults`] says.
#[derive(Debug)]
pub(super) struct FaultMedium {
    inner: MemoryMedium,
    faults: Faults,
}

fn injected(detail: &'static str) -> Error {
    Error::Persistence(backend_failed(detail).in_format("log storage"))
}

const CRASHED: &str = "stopped by an injected crash";
const FAILED: &str = "failed by an injected fault";

impl FaultMedium {
    /// Count a changing step. `Ok(true)` when it is the one to fail.
    fn step(&self, what: &str, part: Option<Part>) -> Result<bool, Error> {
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

    fn shadow(&self, part: Part, change: impl FnOnce(&mut Shadow)) {
        if let Some(shadow) = self.faults.0.lock().shadow.get_mut(part.index()) {
            change(shadow);
        }
    }

    fn write(&mut self, what: &str, part: Part, offset: usize, octets: &[u8]) -> Result<(), Error> {
        let fail = self.step(what, Some(part))?;
        let octets = if fail {
            octets.get(..octets.len() / 2).unwrap_or_default()
        } else {
            octets
        };
        self.inner.write_at(part, offset, octets)?;
        self.shadow(part, |shadow| {
            shadow.pending.push(Change::Write {
                offset,
                octets: octets.to_vec(),
            });
        });
        if fail {
            return Err(injected(FAILED));
        }
        Ok(())
    }
}

impl Medium for FaultMedium {
    fn take_lock(&mut self) -> Result<(), Error> {
        self.alive()?;
        self.inner.take_lock()
    }

    fn release_lock(&mut self) {
        self.inner.release_lock();
    }

    fn read(&mut self, part: Part, max: usize) -> Result<Option<Vec<u8>>, Error> {
        self.alive()?;
        self.inner.read(part, max)
    }

    fn create(&mut self, part: Part) -> Result<(), Error> {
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

    fn write_at(&mut self, part: Part, offset: usize, octets: &[u8]) -> Result<(), Error> {
        self.write("write", part, offset, octets)
    }

    fn append(&mut self, part: Part, octets: &[u8]) -> Result<(), Error> {
        let end = self.inner.len(part);
        self.write("append", part, end, octets)
    }

    fn set_len(&mut self, part: Part, len: usize) -> Result<(), Error> {
        if self.step("truncate", Some(part))? {
            return Err(injected(FAILED));
        }
        self.inner.set_len(part, len)?;
        self.shadow(part, |shadow| shadow.pending.push(Change::SetLen(len)));
        Ok(())
    }

    fn sync(&mut self, part: Part) -> Result<(), Error> {
        if self.step("sync", Some(part))? {
            return Err(injected(FAILED));
        }
        self.inner.sync(part)?;
        let durable = self.inner.contents(part);
        self.shadow(part, |shadow| {
            shadow.durable = durable;
            shadow.pending.clear();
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
        Ok(())
    }

    fn close(&mut self, part: Part) {
        self.inner.close(part);
    }

    fn damaged(&mut self) -> Result<Vec<DamagedCopy>, Error> {
        self.alive()?;
        self.inner.damaged()
    }

    fn keep_damaged(&mut self, number: u32, octets: &[u8]) -> Result<bool, Error> {
        if self.step("keep damaged", None)? {
            return Err(injected(FAILED));
        }
        self.inner.keep_damaged(number, octets)
    }

    fn remove_damaged(&mut self, number: u32) -> Result<(), Error> {
        if self.step("remove damaged", None)? {
            return Err(injected(FAILED));
        }
        self.inner.remove_damaged(number)
    }

    fn report(&self, event: Event) {
        let line = match event {
            Event::DamagedCopies(copies) => format!("report: {copies} damaged copies kept"),
            Event::Kept(number) => format!("report: kept damaged copy {number}"),
            Event::NotRemoved(number) => format!("report: damaged copy {number} not removed"),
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
            inner: MemoryMedium::new(files),
            faults: faults.clone(),
        }))
    }
}

engine_storage!(FaultyLogStorage);
