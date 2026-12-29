//! Who takes the next place, and when that comes: nothing here changes
//! anything. A choice looks at the first of each rank on each network, and
//! never at all that wait.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::super::gate::DeviceGate;
use super::super::path::{Path, Rank};
use super::{Entry, Hold, Key, Lane, ROW, State, of};

/// Who takes the next place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Choice {
    pub(super) id: u64,
    pub(super) rank: Rank,
    /// When the place comes; now at the earliest.
    pub(super) at: Instant,
}

/// For a unit that is next on its network, who goes: itself, or one that is
/// no unit's, in its place.
#[derive(Clone, Copy)]
pub(super) struct ForUnit {
    begun: bool,
    /// The unit's number, by which it is in line.
    number: u64,
    who: Key,
}

/// What one network has for the next place.
struct Found {
    network: Option<u16>,
    at: Instant,
    unit: Option<ForUnit>,
    /// The first of those that are no unit's.
    other: Option<Key>,
}

fn oldest(keys: impl IntoIterator<Item = Option<Key>>) -> Option<Key> {
    let keys = keys.into_iter().flatten();
    keys.min_by_key(|key| (key.number, key.id))
}

impl Lane {
    /// Whether what is owed on this network holds a new unit back for one of
    /// `kind`, which could go on its `path`.
    fn holds_unit(&self, path: &Path, kind: Rank) -> bool {
        path.before_a_unit(kind) || self.rate.owed > 0
    }

    /// Whether `other`, the first there that is no unit's, goes before a new
    /// unit there.
    pub(super) fn holds_unit_for(&self, other: Key) -> bool {
        match self.path.as_deref().filter(|_| other.rank != Rank::Free) {
            Some(path) => self.holds_unit(path, other.rank.kind()),
            None => self.rate.owed > 0,
        }
    }

    /// Whether its own requests hold no unit back at the global rate: they
    /// had their share by the rate of the network, or one of them was out for
    /// so long that a unit is next.
    fn is_settled(&self) -> bool {
        let next = self.path.as_deref().is_some_and(|path| path.unit_next);
        next || !self.rate.interval.is_zero()
    }

    /// Whether its next unit keeps it free of others.
    fn is_kept(&self) -> bool {
        self.path.is_some() || !self.rate.interval.is_zero()
    }

    /// The first that is no unit's and goes on the path, by the turns there;
    /// and its kind.
    fn on_path(&self, path: &Path, watch: Option<Key>) -> Option<(Rank, Key)> {
        let own = self.head(Rank::Own);
        let kind = path.next_of(own.is_some(), watch.is_some())?;
        let key = if kind == Rank::Own { own } else { watch };
        key.map(|key| (kind, key))
    }

    /// The first of a watch's that is in the queue and goes on the path.
    fn of_a_watch(&self, path: &Path) -> Option<Key> {
        let ranks = [Rank::Watch, Rank::DoubtDue, Rank::SilentDue].into_iter();
        let rank = path.of_a_watch(ranks.filter(|rank| self.head(*rank).is_some()))?;
        self.head(rank)
    }
}

impl State {
    /// Whether nobody has `gate`, or goes before others at it.
    pub(super) fn is_free(&self, gate: &Arc<DeviceGate>) -> bool {
        let spare = self.spare.as_ref();
        let spare = spare.is_some_and(|(spare, _)| Arc::ptr_eq(spare, gate));
        gate.is_free() || (spare && !gate.claimed() && !gate.owes())
    }

    /// Whether the gate of the unit whose first request `entry` is can be had
    /// at once: nobody is out on it.
    pub(super) fn can_be_had(&self, entry: &Entry) -> bool {
        let Some(gate) = &entry.gate else { return true };
        let waits = || {
            let waits = gate.waits().and_then(|id| self.entries.get(&id));
            waits.is_some_and(|waits| !waits.gave_way)
        };
        !gate.claimed() && (self.is_free(gate) || waits())
    }

    /// The first new unit on `lane` that has its gate or could have it.
    fn first_able(&self, lane: &Lane) -> Option<Key> {
        let mut firsts = of(&lane.waiting, Rank::First).copied();
        firsts.find(|key| {
            let entry = self.entries.get(&key.id);
            entry.is_some_and(|entry| match entry.hold {
                Hold::InLine => self.can_be_had(entry),
                Hold::Claiming(_) => false,
                _ => true,
            })
        })
    }

    /// The network of `other`, which would go at a place that units owe, if a
    /// new unit there goes in its place or would with its device: one that a
    /// younger one went before, and that nothing holds back there. Not where
    /// all wait in one line, at the global rate alone: a unit is next there
    /// as soon as nothing is owed. Nor for one that takes no turn on the path,
    /// which goes while that is busy.
    pub(super) fn gives_place(&self, other: Key) -> Option<&Lane> {
        let network = self.entries.get(&other.id)?.network;
        let lane = self.lanes.get(&network)?;
        let gives = other.rank != Rank::Free && lane.is_kept();
        (gives && !lane.holds_unit_for(other)).then_some(lane)
    }

    /// The unit that goes in the place of `other`.
    fn in_place_of(&self, other: Key) -> Option<Key> {
        let unit = self.first_able(self.gives_place(other)?)?;
        let overtaken = self.entries.get(&unit.id)?.overtaken;
        overtaken.then_some(unit)
    }

    /// One in doubt that isn't due, but may go as nobody else waits on
    /// `lane`, and its device's gate is free. Who comes while the place waits
    /// for it goes after it: those who read a device by turns come each time
    /// just then.
    fn in_doubt(&self, lane: &Lane, path: &Path, now: Instant) -> Option<Key> {
        if path.expects.is_some_and(|until| until > now) {
            return None;
        }
        let waits = lane.waiting.first();
        let alone = waits.is_none_or(|key| key.rank == Rank::Free);
        let given = self.chosen.filter(|chosen| chosen.since.is_some());
        let may = |key: &&Key| alone || given.is_some_and(|chosen| chosen.id == key.id);
        let asks = lane.asks.iter();
        let mut asks = asks.take_while(|key| key.rank == Rank::Doubt).filter(may);
        let free = |key: &&Key| {
            let entry = self.entries.get(&key.id);
            let gate = entry.and_then(|entry| entry.gate.as_ref());
            gate.is_some_and(|gate| self.is_free(gate))
        };
        asks.find(free).copied()
    }

    /// The gate of the first one in doubt on `lane`, if that alone keeps it
    /// from going before its wait is over.
    pub(super) fn wanted_in_doubt(&self, lane: &Lane) -> Option<&Arc<DeviceGate>> {
        let waits = lane.waiting.first();
        let alone = waits.is_none_or(|key| key.rank == Rank::Free);
        lane.path
            .as_deref()
            .filter(|path| alone && path.is_free())?;
        let first = lane.asks.first().filter(|key| key.rank == Rank::Doubt)?;
        let gate = self.entries.get(&first.id)?.gate.as_ref()?;
        (!self.is_free(gate)).then_some(gate)
    }

    /// Who goes next on `lane` for its units, and of the others.
    pub(super) fn on_lane(&self, lane: &Lane, now: Instant) -> (Option<ForUnit>, Option<Key>) {
        let for_unit = |unit: Key, who: Key| ForUnit {
            begun: unit.rank != Rank::First,
            number: unit.number,
            who,
        };
        let free = lane.head(Rank::Free);
        let path = lane.path.as_deref();
        let Some(path) = path.filter(|path| path.is_free()) else {
            // Without a path, or with nobody to go on it but in its turn.
            let there = |rank| lane.head(rank).filter(|_| path.is_none());
            let other = oldest([there(Rank::Own), there(Rank::Watch), free]);
            if let Some(later) = oldest([there(Rank::Later), lane.head(Rank::Keeping)]) {
                let between = other.filter(|_| lane.rate.row >= ROW);
                return (Some(for_unit(later, between.unwrap_or(later))), other);
            }
            let first = path.is_none().then(|| self.first_able(lane)).flatten();
            let instead = other.filter(|_| lane.rate.owed > 0);
            let unit = first.map(|first| for_unit(first, instead.unwrap_or(first)));
            return (unit, other);
        };
        if let Some(later) = oldest([lane.head(Rank::Later), lane.head(Rank::Keeping)]) {
            // Nothing goes between the requests of a unit on a path.
            return (Some(for_unit(later, later)), free);
        }
        let watch = lane.of_a_watch(path);
        let watch = watch.or_else(|| self.in_doubt(lane, path, now));
        let best = lane.on_path(path, watch);
        let other = oldest([best.map(|(_, key)| key), free]);
        let unit = self.first_able(lane).map(|first| {
            let instead = best.filter(|(kind, _)| lane.holds_unit(path, *kind));
            for_unit(first, instead.map_or(first, |(_, key)| key))
        });
        (unit, other)
    }

    /// Of the asks for what may not answer that wait on `lane`, the one whose
    /// turn has come there `now` that its wait is over.
    pub(super) fn is_due(&self, lane: &Lane, now: Instant) -> Option<Key> {
        let path = lane.path.as_deref().filter(|path| path.is_free())?;
        let some_may_come = path.expects.is_some_and(|until| until > now);
        if lane.asks.is_empty() || some_may_come || path.quiet(now).is_some() {
            return None;
        }
        let ask = |rank| {
            let mut asks = lane.asks.iter();
            asks.find(|key| key.rank == rank).copied()
        };
        let next = |rank: Rank| match rank {
            Rank::DoubtDue => oldest([lane.head(rank), ask(Rank::Doubt)]),
            Rank::SilentDue => oldest([lane.head(rank), ask(Rank::Silent)]),
            _ => lane.head(rank),
        };
        let ranks = [Rank::Watch, Rank::DoubtDue, Rank::SilentDue].into_iter();
        let rank = path.of_a_watch(ranks.filter(|rank| next(*rank).is_some()))?;
        let (kind, key) = lane.on_path(path, next(rank))?;
        let unit = || self.first_able(lane).is_some() && !lane.holds_unit(path, kind);
        (key.rank.waits() && lane.head(Rank::Later).is_none() && !unit()).then_some(key)
    }

    /// Who takes the next place, and when that comes; `None` if nobody that
    /// waits could take one. Of the networks whose place comes first:
    ///
    /// 1. after [`ROW`] places of units in a row, one that is no unit's;
    /// 2. a later request of a unit that has begun;
    /// 3. the first of a new unit, if nothing is owed or no other could go;
    /// 4. the others, in the order they came.
    ///
    /// So units that have begun, one after another, could keep a new one out
    /// without an end while others there have each place that is owed (#3290).
    /// One that a younger one went before takes turns with those on its
    /// network at such places: it goes instead of one there, unless the
    /// network's own rate or path is the others' next.
    ///
    /// The unit that is next keeps its network free, and so does each that a
    /// younger one went before: others there go only if nobody elsewhere
    /// can. And who holds a unit back on its network goes in its place.
    pub(super) fn choose(&self, now: Instant) -> Option<Choice> {
        let mut found: Vec<Found> = Vec::new();
        let all = self.all.due().unwrap_or(now).max(now);
        for (network, lane) in &self.lanes {
            let (unit, other) = self.on_lane(lane, now);
            if unit.is_some() || other.is_some() {
                let at = lane.rate.due().map_or(all, |due| due.max(all));
                let network = *network;
                found.push(Found {
                    network,
                    at,
                    unit,
                    other,
                });
            }
        }
        let soonest = found.iter().map(|found| found.at).min()?;
        let passed_over = self.keep_networks(&mut found, soonest);
        found.retain(|found| found.at <= soonest);
        let others = || {
            found
                .iter()
                .filter_map(|f| f.other.map(|key| (f.network, key)))
        };
        let other = oldest(others().map(|(_, key)| Some(key)));
        let who = if self.all.row >= ROW && other.is_some() {
            other
        } else if let Some(between) = self.between(&passed_over).filter(|_| self.all.row >= ROW) {
            Some(between)
        } else {
            let units = found.iter().filter_map(|f| f.unit.map(|u| (f.network, u)));
            let later = units.clone().filter(|(_, unit)| unit.begun);
            let later = later.min_by_key(|(_, unit)| unit.number);
            let mut firsts: Vec<_> = units.filter(|(_, unit)| !unit.begun).collect();
            firsts.sort_unstable_by_key(|(_, unit)| unit.number);
            let owed = self.all.owed > 0 && other.is_some();
            let goes = |(network, unit): &(Option<u16>, ForUnit)| {
                let settled = || self.lanes.get(network).is_some_and(Lane::is_settled);
                let mut rivals = others().chain(passed_over.iter().copied());
                !owed
                    || unit.who.rank == Rank::First
                        && settled()
                        && rivals.all(|(there, _)| there == *network)
            };
            let first = || firsts.into_iter().find(goes);
            later.or_else(first).map(|(_, unit)| unit.who).or(other)
        };
        let instead = |key: Key| match key.rank.is_units() {
            true => key,
            false => self.in_place_of(key).unwrap_or(key),
        };
        who.map(instead).map(|key| Choice {
            id: key.id,
            rank: key.rank,
            at: soonest,
        })
    }

    /// Take the others out of what was `found` on the networks that a unit
    /// keeps free, where one elsewhere goes no later: those of them that
    /// could have gone at the place that comes `soonest`.
    fn keep_networks(&self, found: &mut [Found], soonest: Instant) -> Vec<(Option<u16>, Key)> {
        let able = |found: &Found| {
            let unit = found.unit.filter(|unit| unit.who.rank == Rank::First);
            unit.map(|unit| (unit.number, unit.who.id))
        };
        let Some(next) = found.iter().filter_map(able).min() else {
            return Vec::new();
        };
        let overtaken = |id: u64| self.entries.get(&id).is_some_and(|entry| entry.overtaken);
        let kept: Vec<bool> = found
            .iter()
            .map(|found| {
                let keeps = |unit: (u64, u64)| unit == next || overtaken(unit.1);
                able(found).is_some_and(keeps)
                    && self.lanes.get(&found.network).is_some_and(Lane::is_kept)
            })
            .collect();
        let elsewhere = found.iter().zip(&kept);
        let elsewhere = elsewhere.filter(|(found, kept)| !**kept && found.other.is_some());
        let elsewhere = elsewhere.map(|(found, _)| found.at).min();
        let mut passed_over = Vec::new();
        for (found, _) in found.iter_mut().zip(kept).filter(|(_, kept)| *kept) {
            let settled = || self.lanes.get(&found.network).is_some_and(Lane::is_settled);
            if settled() || elsewhere.is_some_and(|at| at <= found.at) {
                let other = found.other.take().filter(|_| found.at <= soonest);
                passed_over.extend(other.map(|key| (found.network, key)));
            }
        }
        passed_over
    }

    /// Of those `passed_over`, who goes between units after [`ROW`] places if
    /// nobody else can: none where a unit is next in any case.
    fn between(&self, passed_over: &[(Option<u16>, Key)]) -> Option<Key> {
        let may = |(network, key): &&(Option<u16>, Key)| {
            let lane = self.lanes.get(network);
            let path = lane.and_then(|lane| lane.path.as_deref());
            key.rank == Rank::Free || path.is_none_or(|path| !path.unit_next)
        };
        oldest(passed_over.iter().filter(may).map(|(_, key)| Some(*key)))
    }

    /// Whether one of `lane` that is no unit's could go `now`, with its place
    /// there and its gate.
    pub(super) fn others_could(&self, lane: &Lane, now: Instant) -> bool {
        let free = lane.path.as_deref().is_none_or(Path::is_free);
        let mut ranks = Rank::OTHERS.into_iter();
        lane.rate.due().is_none_or(|due| due <= now)
            && ranks.any(|rank| (free || rank == Rank::Free) && lane.head(rank).is_some())
    }
}

/// How long a place waits for one that a place went on without `times`
/// before: 50 ms at first, and twice as long each time, but not more than
/// five times.
pub(super) fn patience(times: u32) -> Duration {
    match times {
        0..5 => super::GRACE * (1 << times),
        _ => Duration::ZERO,
    }
}
