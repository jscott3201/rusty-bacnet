//! Who takes the next place, and when that comes: nothing here changes
//! anything. A choice looks at the first of each rank on each network, and
//! never at all that wait.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::super::gate::DeviceGate;
use super::super::path::{Path, Rank};
use super::super::rates::{Could, Rate};
use super::super::renewals::Renewals;
use super::renewals::{hold_back, is_full};
use super::{Entry, Hold, Key, Lane, State, of};

/// Who takes the next place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Choice {
    pub(super) id: u64,
    pub(super) rank: Rank,
    /// When the place comes; now at the earliest.
    pub(super) at: Instant,
    /// The unit whose network was kept for it, and that a renewal goes before
    /// there.
    pub(super) before: Option<u64>,
    /// Units owe the place, and somebody may have it who is none's.
    pub(super) owed: bool,
    /// The number of the new unit that would have it, but for one that takes
    /// no turn and [goes before that](Lane::before_a_unit).
    pub(super) for_unit: Option<u64>,
    /// It is no turn of the others' at the global rate, but one of a renewal
    /// or a unit whose network gives it to another: the renewals' row stays as
    /// it is (#3321).
    pub(super) given: bool,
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

/// Those that are no unit's and could go on one network.
#[derive(Clone, Copy)]
pub(super) struct Others {
    /// The first that is no renewal: by its number the network is in line
    /// for a place that is not a renewal's.
    pub(super) other: Option<Key>,
    /// The renewal in front: for one that is.
    pub(super) renewal: Option<Key>,
    /// Who goes at either, where the network's own rate or path has turns of
    /// its own of these.
    own: Option<Key>,
    /// Who goes at a renewal's turn, where a path has turns of its own: not
    /// one that takes none there, but for [`Lane::lets_turnless`] (#3321).
    best: Option<Key>,
}

impl Others {
    /// Only the one with `key`.
    fn only(key: Key) -> Self {
        let renewal = Some(key).filter(|key| key.rank.is_renewal());
        Self {
            other: renewal.is_none().then_some(key),
            renewal,
            own: None,
            best: None,
        }
    }

    /// `None` if there is nobody.
    fn some(self) -> Option<Self> {
        let any = self.other.or(self.renewal).or(self.own);
        any.map(|_| self)
    }

    /// Who goes there, as far as the network says.
    pub(super) fn first(&self) -> Key {
        let first = self.own.or(self.other).or(self.renewal);
        first.expect("one of them is there")
    }
}

/// What one network has for the next place.
struct Found {
    network: Option<u16>,
    at: Instant,
    unit: Option<ForUnit>,
    others: Option<Others>,
    /// The unit that it is kept for, if a renewal may go there all the same.
    lets: Option<u64>,
}

/// Of a `renewal` and an `other` that could go, the one whose turn it is
/// after `went`.
fn in_turn(went: &Renewals, renewal: Option<Key>, other: Option<Key>) -> Option<Key> {
    let goes = |renewal: &Key| other.is_none() || went.go_on(renewal.rank);
    renewal.filter(goes).or(other)
}

fn oldest(keys: impl IntoIterator<Item = Option<Key>>) -> Option<Key> {
    let keys = keys.into_iter().flatten();
    keys.min_by_key(|key| (key.number, key.id))
}

impl Lane {
    /// Whether what is owed at the rate of this network holds a new unit back
    /// for `other`, which goes there else.
    fn owes(&self, other: Key) -> bool {
        self.rate.owed > 0 && hold_back(&self.rate, [Others::only(other)].into_iter())
    }

    /// Whether what is owed on this network holds a new unit back for `other`,
    /// which could go on its `path`.
    fn holds_unit(&self, path: &Path, other: Key) -> bool {
        path.before_a_unit(other.rank.kind()) || self.owes(other)
    }

    /// Whether `other`, the first there that is no unit's, goes before a new
    /// unit there.
    pub(super) fn holds_unit_for(&self, other: Key) -> bool {
        match self.path.as_deref().filter(|_| other.rank != Rank::Free) {
            Some(path) => self.holds_unit(path, other),
            None => self.owes(other),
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

    /// The first that takes no turn, if it goes before the next new unit
    /// there: one was before it already. It is never next on the path, and
    /// the unit keeps the network free of it, so units that follow each other
    /// could keep it out without an end (#3297). Not where all wait in one
    /// line, at the global rate alone, as nobody is kept out there.
    fn before_a_unit(&self) -> Option<Key> {
        let passed = self.passed.filter(|_| self.is_kept())?;
        self.head(Rank::Free).filter(|key| key.number <= passed)
    }

    /// Whether one that takes no turn on the path may go at a renewal's turn,
    /// if it is older than the `best` there: at a rate of the network's own
    /// below the `global` one, after three renewals in a row there, or where
    /// the path gives its turn to one that is none after fewer. Requests
    /// elsewhere go between two places of such a network and end the renewals'
    /// row at the global rate each time, so the others' turn there would never
    /// come to it (#3321).
    fn lets_turnless(&self, renewal: Option<Key>, best: Option<Key>, global: &Rate) -> bool {
        let over = |renewal: Key| !self.rate.renewals.go_on(renewal.rank);
        let given = best.is_some_and(|best| !best.rank.is_renewal());
        self.rate.interval > global.interval && (given || renewal.is_some_and(over))
    }

    /// Whether one that takes no turn on the path waits until the `renewal`
    /// there went, older or not: at a rate of the network's own below the
    /// `global` one, if none did since another request there. One after another
    /// such ones would keep the path's turn from it, and all renewals out
    /// (#3321).
    fn holds_turnless(&self, renewal: Option<Key>, global: &Rate) -> bool {
        let slower = self.rate.interval > global.interval;
        slower && renewal.is_some() && !self.rate.renewals.any()
    }

    /// The first that is no unit's and goes on the path, by the turns there:
    /// the `renewal` in front, or another, of a watch's this one.
    fn on_path(&self, path: &Path, renewal: Option<Key>, watch: Option<Key>) -> Option<Key> {
        let own = self.head(Rank::Own);
        let kind = path.next_of(own.is_some(), watch.is_some());
        let other = kind.and_then(|kind| if kind == Rank::Own { own } else { watch });
        in_turn(&path.renewals, renewal, other)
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
    /// at once: nobody is out on it, and none of its renewals is next there.
    pub(super) fn can_be_had(&self, entry: &Entry) -> bool {
        let Some(gate) = &entry.gate else { return true };
        let waits = || {
            let waits = gate.waits().and_then(|id| self.entries.get(&id));
            waits.is_some_and(|waits| !waits.gave.to_unit)
        };
        let can = !gate.claimed() && (self.is_free(gate) || waits());
        can && !self.is_renewals_turn(entry.network, gate)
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
        let alone = self.none_on_path(lane);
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

    /// Whether nobody in the queue on `lane` would go on the path there.
    fn none_on_path(&self, lane: &Lane) -> bool {
        let waits = lane.waiting.first();
        waits.is_none_or(|key| key.rank == Rank::Free) && self.renewal(lane).is_none()
    }

    /// The gate of the first one in doubt on `lane`, if that alone keeps it
    /// from going before its wait is over.
    pub(super) fn wanted_in_doubt(&self, lane: &Lane) -> Option<&Arc<DeviceGate>> {
        let free = lane.path.as_deref().is_some_and(Path::is_free);
        if !free || !self.none_on_path(lane) {
            return None;
        }
        let first = lane.asks.first().filter(|key| key.rank == Rank::Doubt)?;
        let gate = self.entries.get(&first.id)?.gate.as_ref()?;
        (!self.is_free(gate)).then_some(gate)
    }

    /// Who goes next on `lane` for its units, and of the others.
    pub(super) fn on_lane(&self, lane: &Lane, now: Instant) -> (Option<ForUnit>, Option<Others>) {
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
            let renewal = path.is_none().then(|| self.renewal(lane)).flatten();
            let own = in_turn(&lane.rate.renewals, renewal, other);
            let own = own.filter(|_| !lane.rate.interval.is_zero());
            let stands = self.stands_for(own);
            let others = Others {
                other: oldest([other, stands]),
                renewal,
                own,
                best: None,
            };
            let others = others.some();
            let other = others.map(|others| others.first());
            if let Some(later) = oldest([there(Rank::Later), lane.head(Rank::Keeping)]) {
                let between = other.filter(|_| is_full(&lane.rate, others.into_iter()));
                return (Some(for_unit(later, between.unwrap_or(later))), others);
            }
            let first = path.is_none().then(|| self.first_able(lane)).flatten();
            let instead = other.filter(|other| lane.owes(*other));
            let unit = first.map(|first| for_unit(first, instead.unwrap_or(first)));
            return (unit, others);
        };
        let all = |renewal: Option<Key>, other: Option<Key>, best: Option<Key>| {
            let waits = lane.holds_turnless(renewal, &self.all);
            let own = oldest([best, free.filter(|_| !waits)]);
            let stands = self.stands_for(own);
            let others = Others {
                other: oldest([other, free, stands]),
                renewal,
                own,
                best: match lane.lets_turnless(renewal, best, &self.all) {
                    true => own,
                    false => best,
                },
            };
            others.some()
        };
        if let Some(later) = oldest([lane.head(Rank::Later), lane.head(Rank::Keeping)]) {
            // Nothing goes on a path between the requests of a unit. One that
            // takes no turn there does, after so many places of units in a row
            // at the network's own rate, or it would wait as long as the unit
            // takes (#3297).
            let others = all(None, None, None);
            let between = free.filter(|_| is_full(&lane.rate, others.into_iter()));
            return (Some(for_unit(later, between.unwrap_or(later))), others);
        }
        let watch = lane.of_a_watch(path);
        let watch = watch.or_else(|| self.in_doubt(lane, path, now));
        let renewal = self.renewal(lane);
        let best = lane.on_path(path, renewal, watch);
        let unit = self.first_able(lane).map(|first| {
            let instead = best.filter(|best| lane.holds_unit(path, *best));
            for_unit(first, instead.unwrap_or(first))
        });
        (unit, all(renewal, lane.on_path(path, None, watch), best))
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
        let key = lane.on_path(path, self.renewal(lane), next(rank))?;
        let unit = || self.first_able(lane).is_some() && !lane.holds_unit(path, key);
        (key.rank.waits() && lane.head(Rank::Later).is_none() && !unit()).then_some(key)
    }

    /// Who takes the next place, and when that comes; `None` if nobody that
    /// waits could take one. Of the networks whose place comes first:
    ///
    /// 1. after so many places of units in a row ([`is_full`]), one
    ///    that is no unit's;
    /// 2. a later request of a unit that has begun;
    /// 3. the first of a new unit, if nothing is owed or no other could go;
    /// 4. the others: three renewals of subscriptions in a row while one that
    ///    is none could go, the one in front first
    ///    ([`renewals`](super::super::renewals)), and the rest in the order
    ///    they came.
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
    ///
    /// So does one that takes no turn, if a new unit went before it there: it
    /// waits for one of them at the most, and of several one goes before each
    /// (#3297). It isn't kept from a place that is owed, where the network has
    /// no rate of its own. That takes nothing from the unit there but the
    /// place after three renewals, which was the unit's while no other could
    /// go.
    pub(super) fn choose(&self, now: Instant) -> Option<Choice> {
        let mut found: Vec<Found> = Vec::new();
        let all = self.all.due().unwrap_or(now).max(now);
        for (network, lane) in &self.lanes {
            let (unit, others) = self.on_lane(lane, now);
            if unit.is_some() || others.is_some() {
                let at = lane.rate.due().map_or(all, |due| due.max(all));
                let network = *network;
                found.push(Found {
                    network,
                    at,
                    unit,
                    others,
                    lets: None,
                });
            }
        }
        let soonest = found.iter().map(|found| found.at).min()?;
        let passed_over = self.keep_networks(&mut found, soonest);
        found.retain(|found| found.at <= soonest);
        let others = found.iter().filter_map(|f| Some((f.network, f.others?)));
        // Those that go between units: of the ones passed over if nobody else
        // can.
        let there = others.clone().map(|(_, others)| others);
        let other = self.of_all(there.clone());
        let (between, full) = match other {
            Some(_) => (other, is_full(&self.all, there)),
            None => {
                let there = passed_over
                    .iter()
                    .filter(|there| self.may_go_between(there));
                let there = there.map(|(_, others)| *others);
                (self.of_all(there.clone()), is_full(&self.all, there))
            }
        };
        let given = between.is_some_and(|(_, given)| given);
        let (other, between) = (other.map(|(key, _)| key), between.map(|(key, _)| key));
        let mut there = others.clone().map(|(_, others)| others);
        let owed = self.all.owed > 0 && hold_back(&self.all, &mut there);
        let (who, given) = if full && between.is_some() {
            (between, given)
        } else {
            let units = found.iter().filter_map(|f| f.unit.map(|u| (f.network, u)));
            let later = units.clone().filter(|(_, unit)| unit.begun);
            let later = later.min_by_key(|(_, unit)| unit.number);
            let mut firsts: Vec<_> = units.filter(|(_, unit)| !unit.begun).collect();
            firsts.sort_unstable_by_key(|(_, unit)| unit.number);
            let goes = |(network, unit): &(Option<u16>, ForUnit)| {
                let settled = || self.lanes.get(network).is_some_and(Lane::is_settled);
                let mut rivals = others.clone().chain(passed_over.iter().copied());
                !owed
                    || unit.who.rank == Rank::First
                        && settled()
                        && rivals.all(|(there, _)| there == *network)
            };
            let first = || firsts.into_iter().find(goes);
            match later.or_else(first) {
                // Another in the unit's place has that by the network's turns.
                Some((_, unit)) => (Some(unit.who), !unit.who.rank.is_units()),
                None => (other, given),
            }
        };
        let instead = |key: Key| match key.rank.is_units() {
            true => key,
            false => self.in_place_of(key).unwrap_or(key),
        };
        let before = |key: Key| {
            let of_it = |found: &&Found| found.others.is_some_and(|others| others.first() == key);
            found.iter().find(of_it)?.lets
        };
        let who = who.map(instead)?;
        let turnless = self.before_the_unit(who);
        let key = turnless.unwrap_or(who);
        Some(Choice {
            id: key.id,
            rank: key.rank,
            at: soonest,
            before: before(key),
            owed,
            for_unit: turnless.map(|_| who.number),
            given,
        })
    }

    /// The one without a turn that goes in the place of `who`, if that is the
    /// first of a new unit.
    fn before_the_unit(&self, who: Key) -> Option<Key> {
        let entry = self.entries.get(&who.id);
        let entry = entry.filter(|_| who.rank == Rank::First)?;
        self.lanes.get(&entry.network)?.before_a_unit()
    }

    /// Of `all` that are no unit's and could go, who does: a renewal or
    /// another, as the global rate has their turns, and where the network has
    /// its own the one that this gives. And whether that is another at a
    /// renewal's turn.
    ///
    /// One that takes no turn on a path doesn't go at a renewal's turn there.
    /// Older than the renewals each time, such ones would have every second
    /// place, and the others' turn after three renewals would never come
    /// (#3321).
    fn of_all(&self, all: impl Iterator<Item = Others> + Clone) -> Option<(Key, bool)> {
        let others = all.clone().filter_map(|there| Some((there.other?, there)));
        let other = others.min_by_key(|(key, _)| (key.number, key.id));
        let renewals = all.filter_map(|there| Some((there.renewal?, there)));
        let renewal = renewals.min_by_key(|(key, _)| *key);
        let (first, second) = (renewal.map(|(key, _)| key), other.map(|(key, _)| key));
        let goes = in_turn(&self.all.renewals, first, second)?;
        let mut there = renewal.into_iter().chain(other);
        let (_, there) = there.find(|(key, _)| *key == goes)?;
        let renewals = goes.rank.is_renewal();
        let who = there.best.filter(|_| renewals).or(there.own);
        let who = who.unwrap_or(goes);
        Some((who, renewals && !who.rank.is_renewal()))
    }

    /// Take the others out of what was `found` on the networks that a unit
    /// keeps free, where one elsewhere goes no later: those of them that
    /// could have gone at the place that comes `soonest`.
    ///
    /// Not one that takes no turn, unless the network has a rate of its own,
    /// where the unit would lose that place: else it would wait until all that
    /// a unit owes is paid to requests elsewhere, the longer the more that one
    /// sent (#3297). At such a rate it stays too while places are owed there
    /// and at the global rate, and three renewals in a row went there: the
    /// turn after them is its own, and the unit waits in any case for what is
    /// owed at the global rate (#3321).
    ///
    /// Nor the renewal that is next there, once for each unit, if the place
    /// is a renewal's and none elsewhere could go: units there that follow
    /// each other without a pause would keep it out until it is too late.
    fn keep_networks(&self, found: &mut [Found], soonest: Instant) -> Vec<(Option<u16>, Others)> {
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
        let elsewhere = elsewhere.filter(|(_, kept)| !**kept);
        let elsewhere = elsewhere.filter_map(|(found, _)| Some((found.at, found.others?)));
        let renewals = elsewhere.clone().any(|(_, there)| there.renewal.is_some());
        let elsewhere = elsewhere.min_by_key(|(at, _)| *at);
        let (elsewhere, other) = (
            elsewhere.map(|(at, _)| at),
            elsewhere.map(|(_, o)| o.first()),
        );
        let lets = |found: &Found| {
            let (_, unit) = able(found).filter(|_| !renewals)?;
            let next = found.others?.first();
            let goes = next.rank.is_renewal()
                && in_turn(&self.all.renewals, Some(next), other) == Some(next);
            let first = self.entries.get(&unit).is_some_and(|unit| !unit.let_go);
            (goes && first).then_some(unit)
        };
        let mut passed_over = Vec::new();
        for (found, _) in found.iter_mut().zip(kept).filter(|(_, kept)| *kept) {
            let lane = self.lanes.get(&found.network);
            let settled = lane.is_some_and(Lane::is_settled);
            found.lets = lets(found).filter(|_| !settled);
            if found.lets.is_some() {
                let there = found.others.iter_mut();
                there.for_each(|others| others.other = None);
            } else if settled || elsewhere.is_some_and(|at| at <= found.at) {
                let others = found.others.take().filter(|_| found.at <= soonest);
                passed_over.extend(others.map(|others| (found.network, others)));
                let lane = lane.filter(|lane| {
                    let rate = &lane.rate;
                    let row_is_over = !rate.renewals.go_on(Rank::Renewal);
                    let owed = self.all.owed > 0 && rate.owed > 0;
                    rate.interval.is_zero() || owed && row_is_over
                });
                let turnless = lane.and_then(|lane| lane.head(Rank::Free));
                found.others = turnless.map(Others::only);
            }
        }
        passed_over
    }

    /// Whether one of these `others`, passed over on `network`, may go between
    /// units if nobody else can: not where a unit is next in any case.
    fn may_go_between(&self, (network, others): &(Option<u16>, Others)) -> bool {
        let lane = self.lanes.get(network);
        let path = lane.and_then(|lane| lane.path.as_deref());
        others.first().rank == Rank::Free || path.is_none_or(|path| !path.unit_next)
    }

    /// Who of `lane` that is no unit's could go `now`, with its place there
    /// and its gate.
    pub(super) fn others_could(&self, lane: &Lane, now: Instant) -> Could {
        if lane.rate.due().is_some_and(|due| due > now) {
            return Could::default();
        }
        let free = lane.path.as_deref().is_none_or(Path::is_free);
        let mut ranks = Rank::OTHERS.into_iter();
        Could {
            renewal: free && self.renewal(lane).is_some(),
            other: ranks.any(|rank| (free || rank == Rank::Free) && lane.head(rank).is_some()),
        }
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
