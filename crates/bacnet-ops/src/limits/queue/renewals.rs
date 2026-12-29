//! The renewals that wait ([`renewals`](super::super::renewals), #3241): which
//! of them could go, when they are urgent, what they cost their devices' other
//! requests, and when one goes beside units. All of it runs under the queue's
//! lock.

use std::sync::Arc;

use tokio::time::Instant;

use super::super::gate::DeviceGate;
use super::super::path::Rank;
use super::super::rates::Rate;
use super::choice::Others;
use super::{After, Ask, Entry, GaveWay, Hold, Key, Lane, ROW, State};

/// How many urgent renewals may cost a request of their device a place, from
/// when it came until it goes: then none goes before it any more. One that
/// isn't urgent goes before none that lost any.
const URGENT_COST: u32 = 3;

/// What a request of a device lost to that one's renewals: the places that it
/// would have been chosen for while one of them had the gate. A renewal that
/// is quicker than the queue costs it nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in super::super) struct Lost {
    counted: u32,
    /// The number of the renewal that it lost the last one to.
    to: Option<u64>,
}

impl Lost {
    /// So much that no renewal goes before it.
    const ALL: Self = Self {
        counted: u32::MAX,
        to: None,
    };

    /// Whether one more place that it loses to the renewal with that `number`
    /// counts: the first, so this counts renewals. To count places it would
    /// say yes each time.
    fn counts(&self, number: u64) -> bool {
        self.to != Some(number)
    }

    /// It lost a place that counts.
    pub(in super::super) fn loses(&mut self, number: u64) {
        self.counted = self.counted.saturating_add(1);
        self.to = Some(number);
    }

    /// Whether a renewal that waits as `rank` still goes before it.
    fn gives_way_to(&self, rank: Rank) -> bool {
        let most = match rank {
            Rank::Urgent => URGENT_COST,
            _ => 1,
        };
        self.counted < most
    }
}

/// A request in line at a device's gate.
#[derive(Debug, Clone, Copy)]
pub(in super::super) struct InLine {
    pub(in super::super) id: u64,
    pub(in super::super) asks: Ask,
    pub(in super::super) gave: GaveWay,
}

/// A renewal that is out.
pub(super) struct Out {
    pub(super) key: Key,
    pub(super) gate: Arc<DeviceGate>,
}

impl State {
    /// The renewal in front on `lane`, of those that could go as far as their
    /// devices go; whether the path there is free isn't asked.
    pub(super) fn renewal(&self, lane: &Lane) -> Option<Key> {
        let mut renewals = lane.renewals.iter();
        renewals.find(|key| self.renewal_can(key)).copied()
    }

    /// Whom the `renewal` stands for that goes next on its network, if it took
    /// the gate from one: that one's place there is still why it goes.
    pub(super) fn stands_for(&self, renewal: Option<Key>) -> Option<Key> {
        self.entries.get(&renewal?.id)?.instead_of
    }

    /// Whether any but a unit's waits on `lane`. A renewal that can't go
    /// doesn't count.
    pub(super) fn others_wait(&self, lane: &Lane) -> bool {
        lane.any_waits(&Rank::OTHERS) || self.renewal(lane).is_some()
    }

    /// The renewals in line on `network` for `gate`.
    fn renewals_at(
        &self,
        network: Option<u16>,
        gate: &Arc<DeviceGate>,
    ) -> impl Iterator<Item = &Key> {
        let lane = self.lanes.get(&network);
        let renewals = lane.into_iter().flat_map(|lane| &lane.renewals);
        renewals.filter(|key| {
            let entry = self.entries.get(&key.id);
            let of_it = entry.and_then(|entry| entry.gate.as_ref());
            of_it.is_some_and(|of_it| Arc::ptr_eq(of_it, gate))
        })
    }

    /// Whether a renewal is in line on `network` for `gate`. A unit doesn't
    /// claim that then while another has it: one after another could keep the
    /// renewals of their device from it without an end.
    pub(super) fn renewal_waits_at(&self, network: Option<u16>, gate: &Arc<DeviceGate>) -> bool {
        self.renewals_at(network, gate).next().is_some()
    }

    /// Whether one of those goes before a unit that comes to `gate`, as the
    /// one before it had that while they waited: a unit goes before all of
    /// them, and one of them before the next unit, as for another request that
    /// [gave way to one](GaveWay::to_unit).
    pub(super) fn is_renewals_turn(&self, network: Option<u16>, gate: &Arc<DeviceGate>) -> bool {
        gate.is_renewal_next()
            && self
                .renewals_at(network, gate)
                .any(|key| self.renewal_can(key))
    }

    fn renewal_can(&self, key: &Key) -> bool {
        let Some(entry) = self.entries.get(&key.id) else {
            return false;
        };
        match (&entry.hold, &entry.gate) {
            (Hold::InLine, Some(gate)) => self.renewal_can_have(gate, key.rank),
            _ => true,
        }
    }

    /// Whether a renewal that waits as `rank` can have `gate` at once: that
    /// is free, or a request holds it that waits for its place and [gives
    /// way](Lost::gives_way_to).
    fn renewal_can_have(&self, gate: &Arc<DeviceGate>, rank: Rank) -> bool {
        let waits = || {
            let waits = gate.waits().and_then(|id| self.entries.get(&id));
            waits.is_some_and(|waits| {
                !waits.key.rank.is_renewal() && waits.gave.lost.gives_way_to(rank)
            })
        };
        !gate.claimed() && (self.is_free(gate) || waits())
    }

    /// A place goes to the one that is chosen `now`: what the renewals that
    /// are out cost those that wait at their devices' gates.
    pub(super) fn place_goes(&mut self, now: Instant) {
        for at in 0..self.renewals_out.len() {
            let counts = |lost: Lost, renewal: Key| lost.counts(renewal.number);
            self.costs(at, now, counts);
        }
    }

    /// The renewal with `id` is out no more `now`. If nobody took the place
    /// that is there, the one that waits at the gate would have.
    pub(super) fn renewal_ends(&mut self, id: u64, now: Instant) {
        let mut out = self.renewals_out.iter();
        let Some(at) = out.position(|out| out.key.id == id) else {
            return;
        };
        let counts = |lost: Lost, renewal: Key| lost.to != Some(renewal.number);
        self.costs(at, now, counts);
        self.renewals_out.swap_remove(at);
    }

    /// If the one that is first in line at the gate of the renewal `at` this
    /// place of those that are out would take the place that comes `now`, had
    /// it the gate, it loses that; asked only if that `counts`.
    fn costs(&mut self, at: usize, now: Instant, counts: impl Fn(Lost, Key) -> bool) {
        let out = &self.renewals_out[at];
        let (gate, renewal) = (Arc::clone(&out.gate), out.key);
        let first = gate.first_in_line();
        if let Some(first) = first.filter(|first| counts(first.gave.lost, renewal))
            && self.would_go(&first, &gate, renewal.id, now)
        {
            gate.loses(first.id, renewal.number);
        }
    }

    /// Whether `one`, which waits at `gate`, would be chosen `now` if it had
    /// that, and the renewal with the id `out` had neither that nor the path.
    /// The choice is made again with it in the queue. The device's other
    /// renewals are left out of that: else the next of them would go before
    /// it once more, and it would lose nothing.
    fn would_go(&mut self, one: &InLine, gate: &Arc<DeviceGate>, out: u64, now: Instant) -> bool {
        let network = one.asks.network;
        let mut entry = Entry::new(one.asks, one.id, Some(gate), Hold::Single(None));
        entry.gave = GaveWay {
            lost: Lost::ALL,
            ..one.gave
        };
        let key = entry.key;
        let lane = self.lane(network);
        if lane.gives_way && key.rank == Rank::Own && gate.is_silent() {
            return false;
        }
        lane.waiting.insert(key);
        let path = lane.path.as_deref_mut();
        let turn = path.and_then(|path| path.without(out));
        self.entries.insert(key.id, entry);
        gate.waits_as(key.id);
        let choice = self.choose(now);
        gate.waits_no_more(key.id);
        self.entries.remove(&key.id);
        let lane = self.lane(network);
        lane.waiting.remove(&key);
        if let (Some(path), Some(turn)) = (lane.path.as_deref_mut(), turn) {
            path.puts_back(turn);
        }
        choice.is_some_and(|choice| choice.id == key.id && choice.at <= now)
    }

    /// Of the renewals only the one that is `chosen` has its device's gate, if
    /// it took that: another that was before it lets that go, as it holds
    /// nothing while it waits.
    pub(super) fn has_gate(&mut self, chosen: Option<u64>, after: &mut After) {
        let Some(id) = self.took_gate.take_if(|id| Some(*id) != chosen) else {
            return;
        };
        if let Some(entry) = self.entries.get_mut(&id) {
            after.lets_go(std::mem::replace(&mut entry.hold, Hold::InLine));
            (entry.instead_of, entry.gave.to_unit) = (None, false);
            entry.gate.iter().for_each(|gate| gate.waits_no_more(id));
        }
    }

    /// Those that have waited for half of their margins are urgent `now`.
    pub(super) fn renewals_are_urgent(&mut self, now: Instant) {
        while let Some(&(urgent, id)) = self.urgent.first() {
            if urgent > now {
                return self.again_at(urgent);
            }
            self.urgent.pop_first();
            let Some(entry) = self.entries.get_mut(&id) else {
                continue;
            };
            let (network, before) = (entry.network, entry.key);
            entry.key.rank = Rank::Urgent;
            entry.key.ends = entry.renewal.map(|renewal| renewal.ends);
            let key = entry.key;
            let lane = self.lane(network);
            for keys in [&mut lane.renewals, &mut lane.absent] {
                if keys.remove(&before) {
                    keys.insert(key);
                }
            }
        }
    }
}

/// Whether one of these `others`, which could go, holds a unit back at `rate`:
/// not if they are renewals that had all their places in a row there.
pub(super) fn hold_back(rate: &Rate, mut others: impl Iterator<Item = Others>) -> bool {
    let go_on = |renewal: Key| rate.renewals.go_on(renewal.rank);
    others.any(|there| there.other.is_some() || there.renewal.is_some_and(go_on))
}

/// Whether one of these `others` goes at `rate` though a unit has begun, as
/// units had as many places in a row there as they get: one while an urgent
/// renewal could go, or a long unit would leave the renewals a place in nine
/// for as long as it takes. Only one goes between two places of units.
pub(super) fn is_full(rate: &Rate, others: impl Iterator<Item = Others> + Clone) -> bool {
    let urgent = |there: Others| there.renewal.is_some_and(|key| key.rank == Rank::Urgent);
    let row = if others.clone().any(urgent) { 1 } else { ROW };
    rate.row >= row && !rate.between && hold_back(rate, others)
}
