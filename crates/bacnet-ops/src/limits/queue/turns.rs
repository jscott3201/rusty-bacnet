//! What changes the queue: who comes, waits, goes and ends. All of it runs
//! under the queue's lock.

use std::sync::Arc;
use std::task::{Context, Poll};

use tokio::sync::OwnedSemaphorePermit;
use tokio::time::Instant;

use super::super::gate::{DeviceGate, Queued};
use super::super::path::{Path, Rank, Wait};
use super::super::rates::{Could, Rate};
use super::choice::patience;
use super::{
    AT_ONCE, After, CLAIMS, Choice, Chosen, Entry, GRACE, Hold, Key, Lane, Left, Stage, State, of,
};

impl State {
    /// The next number in line, or what one is known by.
    pub(super) fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    pub(super) fn lane(&mut self, network: Option<u16>) -> &mut Lane {
        let spacings = &self.spacings;
        self.lanes.entry(network).or_insert_with(|| {
            let routed = network.is_some_and(|network| network != 0);
            Lane {
                rate: Rate::spaced(spacings.of(network)),
                path: routed.then(Box::default),
                ..Lane::default()
            }
        })
    }

    /// The choice is to be made anew at `at`, if nothing changes.
    pub(super) fn again_at(&mut self, at: Instant) {
        self.next = Some(self.next.map_or(at, |next| next.min(at)));
    }

    /// Whether a request could go at once at the global rate and take no
    /// place from one that waits.
    pub(super) fn has_free_place(&self, now: Instant) -> bool {
        self.all.due().is_none_or(|due| due <= now)
            && self.chosen.is_none_or(|chosen| chosen.at > now)
    }

    /// Whether no place for a request to `network` comes before `until`.
    pub(super) fn none_before(&self, network: Option<u16>, until: Instant) -> bool {
        let lane = self.lanes.get(&network);
        let due = self.all.due().max(lane.and_then(|lane| lane.rate.due()));
        due.is_some_and(|due| due >= until)
    }

    /// `entry` comes to wait.
    pub(super) fn enters(&mut self, entry: Entry, now: Instant) {
        let (network, key, waits) = (entry.network, entry.key, entry.stage == Stage::Waits);
        if let Some(renewal) = entry.renewal {
            self.urgent.insert((renewal.urgent, key.id));
        }
        self.entries.insert(key.id, entry);
        if waits {
            self.joins(network, key, now);
        }
    }

    /// The one with `key` is in line from `now` on. If a place had come and
    /// none that is no unit's waited for it, nothing is owed.
    fn joins(&mut self, network: Option<u16>, key: Key, now: Instant) {
        if Rank::OTHERS.contains(&key.rank) || key.rank.is_renewal() {
            let is_due = |rate: &Rate| rate.due().is_none_or(|due| due <= now);
            let is_owed = |rate: &Rate| rate.owed > 0 && is_due(rate);
            if is_owed(&self.all) && !self.lanes.values().any(|lane| self.others_wait(lane)) {
                self.all.settle();
            }
            let lane = self.lanes.get(&network);
            if lane.is_some_and(|lane| is_owed(&lane.rate) && !self.others_wait(lane)) {
                self.lane(network).rate.settle();
            }
        }
        self.lane(network).comes(key);
    }

    /// The one with `id` is polled `now`: it is back in line if a place went
    /// on without it.
    pub(super) fn arrives(&mut self, id: u64, now: Instant) {
        let Some(entry) = self.entries.get_mut(&id) else {
            return;
        };
        let Stage::Absent(asked) = entry.stage else {
            return;
        };
        if asked.is_some_and(|asked| now >= asked + patience(entry.times)) {
            entry.times = entry.times.saturating_add(1);
        }
        entry.stage = Stage::Waits;
        let (network, key) = (entry.network, entry.key);
        let lane = self.lane(network);
        lane.absent.remove(&key);
        lane.comes(key);
    }

    /// A place goes on without the one with `id`, which didn't come; or it is
    /// `asked` for one among others.
    fn is_absent(&mut self, id: u64, asked: Option<Instant>, after: &mut After) {
        let Some(entry) = self.entries.get_mut(&id) else {
            return;
        };
        entry.stage = Stage::Absent(asked);
        // Also one that no place waits for any more: its task may be there,
        // and have been late only as others were quicker.
        after.wake(&mut entry.waker);
        if asked.is_none() {
            entry.times = entry.times.saturating_add(1);
        }
        let (network, key) = (entry.network, entry.key);
        let lane = self.lane(network);
        lane.home(key).remove(&key);
        lane.absent.insert(key);
        if let (Some(asked), Some(path)) = (asked, lane.path.as_deref_mut()) {
            path.expects = Some(asked + GRACE);
        }
    }

    /// The one that a place was given to was late for it: ask the next in
    /// order at the same time, so the waits of any number that nobody polls
    /// are one. The place is that of the first that comes.
    fn asks_others(&mut self, now: Instant, poller: Option<u64>, after: &mut After) {
        self.asked.clear();
        while self.asked.len() < AT_ONCE {
            let choice = self.choose(now).filter(|choice| choice.at <= now);
            let Some(choice) = choice.filter(|choice| Some(choice.id) != poller) else {
                break;
            };
            self.is_absent(choice.id, Some(now), after);
            self.asked.push(choice.id);
        }
    }

    /// The one with `id` goes: a place went on without those that were asked
    /// with it, are before it in line and didn't come. That counts though the
    /// 50 ms of these aren't over, or the next places would wait for each of
    /// them in turn.
    fn went_on_without(&mut self, id: u64) {
        let asked = std::mem::take(&mut self.asked);
        for before in asked.into_iter().take_while(|asked| *asked != id) {
            if let Some(entry) = self.entries.get_mut(&before)
                && let Stage::Absent(Some(_)) = entry.stage
            {
                entry.stage = Stage::Absent(None);
                entry.times = entry.times.saturating_add(1);
            }
        }
    }

    /// Choose who goes `now`, while the one with `poller` is polled, and wake
    /// it. A unit whose place has come takes its device's gate.
    pub(super) fn look(&mut self, now: Instant, poller: Option<u64>, after: &mut After) {
        self.next = None;
        let before = self.chosen;
        self.chosen = loop {
            self.keeper.wants_none();
            // In this order, as one that gives way keeps no ask from its turn.
            self.give_way(now, after);
            self.asks_are_due(now, after);
            self.renewals_are_urgent(now);
            let choice = self.choose(now);
            if self.turns_come(choice, now, after) {
                continue;
            }
            let Some(choice) = choice else { break None };
            let id = choice.id;
            if choice.at > now {
                self.again_at(choice.at);
                break Some(Chosen {
                    id,
                    at: choice.at,
                    since: None,
                    before: choice.before,
                    given: choice.given,
                });
            }
            let Some(entry) = self.entries.get_mut(&id) else {
                break None;
            };
            if let Hold::InLine = entry.hold {
                self.takes_gate(id, after);
                continue;
            }
            if choice.rank == Rank::First && entry.begun.is_none() {
                entry.begun = Some(now);
                after.wake(&mut entry.watcher);
            }
            let since = before.filter(|chosen| chosen.id == id && poller != Some(id));
            let since = since.and_then(|chosen| chosen.since).unwrap_or(now);
            let patience = patience(entry.times);
            if poller == Some(id) || now < since + patience {
                self.again_at(since + patience);
                break Some(Chosen {
                    id,
                    at: since,
                    since: Some(since),
                    before: choice.before,
                    given: choice.given,
                });
            }
            self.is_absent(id, None, after);
            // One that nobody waits for any more cost no time.
            if !patience.is_zero() {
                self.asks_others(now, poller, after);
            }
        };
        self.has_gate(self.chosen.map(|chosen| chosen.id), after);
        let in_doubt = self
            .lanes
            .values()
            .filter_map(|lane| self.wanted_in_doubt(lane));
        let in_doubt: Vec<_> = in_doubt.cloned().collect();
        in_doubt
            .into_iter()
            .for_each(|gate| self.keeper.wants(gate));
        // Nobody took it.
        after
            .permits
            .extend(self.spare.take().map(|(_, permit)| permit));
        if let Some(chosen) = self.chosen.filter(|_| self.chosen != before)
            && Some(chosen.id) != poller
            && let Some(entry) = self.entries.get_mut(&chosen.id)
        {
            after.wake(&mut entry.waker);
        }
        if !self.lookers.is_empty() && self.has_free_place(now) {
            after
                .wakers
                .extend(self.lookers.drain().map(|(_, waker)| waker));
        }
        self.wake_keeper(after);
    }

    /// Those for what may not answer whose wait is over, and whose turn has
    /// come on their path, are due.
    fn asks_are_due(&mut self, now: Instant, after: &mut After) {
        while let Some((network, key)) = self
            .lanes
            .iter()
            .find_map(|(network, lane)| Some((*network, self.is_due(lane, now)?)))
        {
            self.makes_due(network, key, now, after);
        }
        let paths = self.lanes.values().filter(|lane| !lane.asks.is_empty());
        let paths = paths.filter_map(|lane| lane.path.as_deref());
        let ends = paths.flat_map(|path| {
            let expects = path.expects.filter(|until| *until > now);
            [path.quiet(now), expects].into_iter().flatten()
        });
        if let Some(end) = ends.min() {
            self.again_at(end);
        }
    }

    /// The one with `key` is due: it takes its device's gate and is one of the
    /// others from here on, or is to wait for that.
    fn makes_due(&mut self, network: Option<u16>, key: Key, now: Instant, after: &mut After) {
        let lane = self.lane(network);
        lane.asks.remove(&key);
        if let Some(path) = lane.path.as_deref_mut() {
            path.makes_due(key.id, key.rank, now);
        }
        let Some(entry) = self.entries.get_mut(&key.id) else {
            return;
        };
        entry.due = true;
        let gate = entry.gate.as_ref().filter(|gate| gate.is_free());
        let permit = gate.and_then(|gate| gate.take_now());
        let (Some(gate), Some(permit)) = (gate, permit) else {
            return self.tells(key.id, Left::Back, after);
        };
        gate.waits_as(key.id);
        entry.hold = Hold::Single(Some(permit));
        entry.key.rank = key.rank.due();
        after.wake(&mut entry.waker);
        let key = entry.key;
        self.joins(network, key, now);
    }

    /// The one with `id` has `left` the queue; it is told so as it is polled.
    fn tells(&mut self, id: u64, left: Left, after: &mut After) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.stage = Stage::Left(left);
            after.wake(&mut entry.waker);
        }
    }

    /// An own request to a device that left its last own one unanswered gives
    /// way while its path's clock runs, and a unit or a hub's request to a
    /// device that answers waits there: it leaves the queue and its device's
    /// gate. It is back once it needn't any more.
    fn give_way(&mut self, now: Instant, after: &mut After) {
        let (mut held, mut back) = (Vec::new(), Vec::new());
        let mut next = None;
        let renewals = self.lanes.iter().filter(|(_, lane)| {
            let path = lane.path.as_deref();
            let clock = path.is_some_and(|path| path.holds_back(now).is_some());
            clock && self.renewal(lane).is_some()
        });
        let renewals: Vec<_> = renewals.map(|(network, _)| *network).collect();
        for (network, lane) in &mut self.lanes {
            let Some(path) = lane.path.as_deref_mut() else {
                continue;
            };
            let until = path.holds_back(now);
            let answered = std::mem::take(&mut path.answered);
            let expects = path.expects.filter(|until| *until > now);
            let is_free = path.is_free();
            let waits = |rank| lane.head(rank).is_some();
            let to = expects.is_some() || waits(Rank::First) || waits(Rank::Watch);
            let to = to || renewals.contains(network);
            let entries = &self.entries;
            let silent = |key: &&Key| {
                let gate = entries.get(&key.id).and_then(|entry| entry.gate.as_ref());
                gate.is_some_and(|gate| gate.is_silent())
            };
            let of_it = |key: &Key| (*network, *key);
            let fresh = std::mem::take(&mut lane.fresh);
            let gave_way = std::mem::replace(&mut lane.gives_way, until.is_some() && to);
            match (gave_way, lane.gives_way) {
                (_, false) => {}
                (true, true) => {
                    let fresh = fresh.iter().filter(|key| lane.waiting.contains(key));
                    held.extend(fresh.filter(silent).map(of_it));
                }
                (false, true) => {
                    held.extend(of(&lane.waiting, Rank::Own).filter(silent).map(of_it));
                }
            }
            if lane.held.is_empty() {
                continue;
            }
            if until.is_none() || (!to && is_free) {
                back.extend(lane.held.iter().map(of_it));
            } else if answered {
                back.extend(lane.held.iter().filter(|key| !silent(key)).map(of_it));
            }
            next = [next, until, expects].into_iter().flatten().min();
        }
        if let Some(next) = next {
            self.again_at(next);
        }
        for (network, key) in held {
            self.is_held(network, key, after);
        }
        for (network, key) in back {
            self.is_back(network, key, now, after);
        }
    }

    /// The one with `key` gives way as its device is silent. One in a turn
    /// that has the gate keeps that.
    fn is_held(&mut self, network: Option<u16>, key: Key, after: &mut After) {
        let lane = self.lane(network);
        lane.waiting.remove(&key);
        lane.held.insert(key);
        let Some(entry) = self.entries.get_mut(&key.id) else {
            return;
        };
        entry.stage = Stage::Held;
        if let Hold::Single(permit) = &mut entry.hold {
            after.permits.extend(permit.take());
            entry
                .gate
                .iter()
                .for_each(|gate| gate.waits_no_more(key.id));
        }
    }

    /// The one with `key` needn't give way any more.
    fn is_back(&mut self, network: Option<u16>, key: Key, now: Instant, after: &mut After) {
        self.lane(network).held.remove(&key);
        let Some(entry) = self.entries.get_mut(&key.id) else {
            return;
        };
        if let (Hold::Single(permit), Some(gate)) = (&mut entry.hold, &entry.gate) {
            *permit = Some(gate)
                .filter(|gate| gate.is_free())
                .and_then(|gate| gate.take_now());
            if permit.is_none() {
                return self.tells(key.id, Left::Back, after);
            }
            gate.waits_as(key.id);
        }
        entry.stage = Stage::Waits;
        self.joins(network, key, now);
    }

    /// A place is there. The units whose turn it was before that of `choice`,
    /// at their network's rate and on its path too, but whose devices are
    /// busy, claim them once that is [`CLAIMS`] ago. Whether any did, or was
    /// refused as another unit has its device.
    fn turns_come(&mut self, choice: Option<Choice>, now: Instant, after: &mut After) -> bool {
        let first = |lane: &Lane| lane.head(Rank::First).is_some();
        if !self.lanes.values().any(first) {
            return false;
        }
        if let Some(due) = self.all.due().filter(|due| *due > now) {
            self.again_at(due);
            return false;
        }
        // At a place that is owed, one that was overtaken, in place of this.
        let mut instead = None;
        let before = match choice {
            None => u64::MAX,
            Some(choice) if choice.at > now => return false,
            Some(Choice {
                for_unit: Some(number),
                ..
            }) => number,
            Some(choice) => match self.entries.get(&choice.id) {
                Some(entry) if entry.key.rank == Rank::First => entry.key.number,
                Some(entry) if entry.key.rank.is_units() => return false,
                Some(entry) if choice.owed => {
                    instead = Some(entry.key);
                    u64::MAX
                }
                Some(_) => u64::MAX,
                None => return false,
            },
        };
        let is_free = |lane: &Lane| lane.path.as_deref().is_none_or(Path::is_free);
        let lanes: Vec<&Lane> = match instead {
            Some(other) => self.gives_place(other).into_iter().collect(),
            None => self.lanes.values().collect(),
        };
        let (mut busy, mut comes) = (Vec::new(), None);
        for lane in lanes.into_iter().filter(|lane| is_free(lane)) {
            let firsts = of(&lane.waiting, Rank::First);
            let firsts = firsts.take_while(|key| key.number < before);
            let there = firsts.filter(|key| {
                let entry = self.entries.get(&key.id);
                entry.is_some_and(|e| {
                    let waits = matches!(e.hold, Hold::InLine) && !self.can_be_had(e);
                    waits && (instead.is_none() || e.overtaken)
                })
            });
            let mut there = there.map(|key| key.id).peekable();
            if there.peek().is_none() {
                continue;
            }
            if let Some(due) = lane.rate.due().filter(|due| *due > now) {
                comes = [comes, Some(due)].into_iter().flatten().min();
                continue;
            }
            let (_, others) = self.on_lane(lane, now);
            if others.is_none_or(|others| !lane.holds_unit_for(others.first())) {
                busy.extend(there);
            }
        }
        if let Some(comes) = comes {
            self.again_at(comes);
        }
        let mut changed = false;
        for id in busy {
            let Some(entry) = self.entries.get_mut(&id) else {
                continue;
            };
            if entry.nested && entry.gate.as_ref().is_some_and(|gate| gate.claimed()) {
                let (network, key) = (entry.network, entry.key);
                self.lane(network).waiting.remove(&key);
                self.tells(id, Left::Refused, after);
                changed = true;
                continue;
            }
            let (network, gate) = (entry.network, entry.gate.clone());
            let units = gate.filter(|gate| gate.claimed());
            if units.is_some_and(|gate| self.renewal_waits_at(network, &gate)) {
                // It is told as the other unit ends.
                self.entries.entry(id).and_modify(|entry| entry.came = None);
                continue;
            }
            let Some(entry) = self.entries.get_mut(&id) else {
                continue;
            };
            let claims = *entry.came.get_or_insert(now) + CLAIMS;
            if claims <= now {
                self.claims(id, after);
                changed = true;
                continue;
            }
            // Free, it is a renewal's next: asked for, it would come at once.
            let gate = entry.gate.clone().filter(|gate| !self.is_free(gate));
            gate.into_iter().for_each(|gate| self.keeper.wants(gate));
            self.again_at(claims);
        }
        changed
    }

    /// The unit whose first request has `id`, or the renewal with that, takes
    /// its device's gate, as nobody is out on that. If somebody took it since,
    /// it hasn't it.
    fn takes_gate(&mut self, id: u64, after: &mut After) {
        let Some(entry) = self.entries.get(&id) else {
            return;
        };
        let Some(gate) = entry.gate.clone() else {
            return;
        };
        let renewal = entry.key.rank.is_renewal();
        let of_it = |spare: &mut (Arc<DeviceGate>, _)| Arc::ptr_eq(&spare.0, &gate);
        let permit = match (gate.waits(), self.spare.take_if(of_it)) {
            (_, Some((_, permit))) => Some(permit),
            (Some(waits), None) => self.gives_gate_to(id, waits, after),
            (None, None) => gate.take_now(),
        };
        if permit.is_none() {
        } else if renewal {
            // Until it goes, a unit takes that, or it isn't the one that is
            // chosen any more.
            self.has_gate(None, after);
            self.took_gate = Some(id);
            gate.waits_as(id);
            self.holds(id, Hold::Single(permit), after);
        } else {
            gate.unit_comes();
            after.claimed.push(gate);
            self.holds(id, Hold::Claimed(permit), after);
        }
    }

    /// The unit whose request has `id` claims its device's gate: all but the
    /// one that is out give way.
    pub(super) fn claims(&mut self, id: u64, after: &mut After) {
        let Some(entry) = self.entries.get_mut(&id) else {
            return;
        };
        let Some(gate) = entry.gate.clone() else {
            return;
        };
        if !matches!(entry.hold, Hold::InLine) {
            return;
        }
        // In the semaphore's queue already, if the keeper asked there.
        let scout = self.keeper.scout_of(&gate);
        gate.unit_comes();
        let waits = gate.waits();
        let permit = waits.and_then(|waits| self.gives_gate_to(id, waits, after));
        let hold = match (permit, scout) {
            (Some(permit), scout) => {
                after.acquires.extend(scout);
                Hold::Claimed(Some(permit))
            }
            (None, Some(scout)) => Hold::Claiming(scout),
            (None, None) => match gate.queued() {
                Queued::Held(permit) => Hold::Claimed(permit),
                Queued::Waits(acquire) => Hold::Claiming(acquire),
            },
        };
        after.claimed.push(gate);
        self.holds(id, hold, after);
    }

    /// The one with `id` has `hold` of its device's gate from here on.
    fn holds(&mut self, id: u64, hold: Hold, after: &mut After) {
        let Some(entry) = self.entries.get_mut(&id) else {
            return;
        };
        let claimed = matches!(hold, Hold::Claimed(_));
        let gate = entry.gate.clone().filter(|_| claimed);
        let network = entry.network;
        after.lets_go(std::mem::replace(&mut entry.hold, hold));
        after.wake(&mut entry.watcher);
        if claimed && entry.stage == Stage::AtGate {
            entry.stage = Stage::Waits;
            let key = entry.key;
            self.lane(network).waiting.insert(key);
        }
        if let Some(gate) = gate {
            gate.set_renewal_next(self.renewal_waits_at(network, &gate));
        }
    }

    /// Poll the claim of the request of a unit with `id`, if it has one, in
    /// the semaphore's queue of its device's gate. Whether it got that.
    pub(super) fn polls_gate(&mut self, id: u64, cx: &mut Context<'_>, after: &mut After) -> bool {
        let hold = self.entries.get_mut(&id).map(|entry| &mut entry.hold);
        let Some(Hold::Claiming(acquire)) = hold else {
            return false;
        };
        let Poll::Ready(permit) = acquire.as_mut().poll(cx) else {
            return false;
        };
        self.holds(id, Hold::Claimed(permit.ok()), after);
        true
    }

    /// [`gives_gate`](Self::gives_gate) for the one with the id `waits`, to
    /// the unit whose first request has `id`, or the renewal with that, at the
    /// place that has come.
    fn gives_gate_to(
        &mut self,
        id: u64,
        waits: u64,
        after: &mut After,
    ) -> Option<OwnedSemaphorePermit> {
        let waiting = self.entries.get(&waits);
        let gave = waiting.is_some_and(|entry| entry.gave.to_unit);
        let there = waiting.map(|entry| (entry.network, entry.key));
        let lane = |(network, key)| self.lanes.get(&network).zip(Some(key));
        let could = there
            .and_then(lane)
            .is_some_and(|(lane, key)| lane.waiting.contains(&key));
        let mut left = Left::Back;
        if let Some(taker) = self.entries.get_mut(&id) {
            taker.went_ahead = could;
            if taker.key.rank.is_renewal() {
                left = Left::Aside;
                taker.instead_of = there.filter(|_| could).map(|(_, key)| key);
                taker.gave.to_unit = gave;
            }
        }
        self.gives_gate(waits, left, after)
    }

    /// The one with `id`, which waits with its device's gate, gives that to a
    /// unit or a renewal, and is to take it anew: it has `left` for that.
    fn gives_gate(
        &mut self,
        id: u64,
        left: Left,
        after: &mut After,
    ) -> Option<OwnedSemaphorePermit> {
        let entry = self.entries.get_mut(&id)?;
        let Hold::Single(permit) = &mut entry.hold else {
            return None;
        };
        let permit = permit.take();
        entry.gate.iter().for_each(|gate| gate.waits_no_more(id));
        let (network, key) = (entry.network, entry.key);
        let lane = self.lane(network);
        lane.home(key).remove(&key);
        lane.absent.remove(&key);
        self.tells(id, left, after);
        permit
    }

    /// Why the one with `id` has left the queue, if it did, and whether it is
    /// due: it is forgotten.
    pub(super) fn left(&mut self, id: u64) -> Option<(Left, bool)> {
        let entry = self.entries.get(&id)?;
        let (Stage::Left(left), due) = (entry.stage, entry.due) else {
            return None;
        };
        self.forgets(id);
        Some((left, due))
    }

    /// The one with `id` leaves, wherever it is; false if it had before.
    pub(super) fn leaves(&mut self, id: u64, after: &mut After) -> bool {
        let Some(mut entry) = self.forgets(id) else {
            return false;
        };
        let (network, key) = (entry.network, entry.key);
        if entry.due {
            self.no_longer_due(network, id);
        }
        let lane = self.lane(network);
        for keys in [
            &mut lane.waiting,
            &mut lane.renewals,
            &mut lane.absent,
            &mut lane.asks,
            &mut lane.held,
        ] {
            keys.remove(&key);
        }
        if let Some(gate) = &entry.gate {
            gate.waits_no_more(id);
            if let Hold::Claiming(_) | Hold::Claimed(_) = entry.hold {
                gate.unit_leaves();
            }
        }
        after.wake(&mut entry.watcher);
        after.wake(&mut entry.waker);
        after.lets_go(entry.hold);
        self.chosen.take_if(|chosen| chosen.id == id);
        true
    }

    /// The one with `id` is no more; what it was.
    fn forgets(&mut self, id: u64) -> Option<Entry> {
        let entry = self.entries.remove(&id)?;
        if let Some(renewal) = entry.renewal {
            self.urgent.remove(&(renewal.urgent, id));
        }
        Some(entry)
    }

    pub(super) fn no_longer_due(&mut self, network: Option<u16>, id: u64) {
        if let Some(path) = self.lane(network).path.as_deref_mut() {
            path.no_longer_due(id);
        }
    }

    /// The one with `id`, which was chosen, goes `now`: what it had. `None` if
    /// it had waited without its device's gate and that isn't free any more.
    pub(super) fn goes(&mut self, id: u64, now: Instant, after: &mut After) -> Option<Entry> {
        let entry = self.entries.get_mut(&id)?;
        if entry.key.rank == Rank::Doubt {
            let permit = entry.gate.as_ref()?.take_now()?;
            entry.hold = Hold::Single(Some(permit));
        }
        self.place_goes(now);
        let mut entry = self.forgets(id)?;
        let (network, key) = (entry.network, entry.key);
        self.lane(network).home(key).remove(&key);
        if let Some(gate) = entry.gate.as_ref().filter(|_| key.rank.is_renewal()) {
            let gate = Arc::clone(gate);
            gate.set_renewal_next(false);
            self.renewals_out.push(super::renewals::Out { key, gate });
        }
        if entry.due {
            self.no_longer_due(network, id);
        }
        self.went_on_without(id);
        let unit = key.rank.is_units();
        let lanes = self.lanes.values();
        let ahead = entry.went_ahead;
        let could = |lanes: &mut dyn Iterator<Item = &Lane>| {
            let could = |lane| self.others_could(lane, now);
            let all = lanes.filter(|_| unit).map(could);
            all.fold(Could::default(), |all, there| Could {
                renewal: all.renewal || there.renewal,
                other: all.other || there.other || ahead,
            })
        };
        let waits = unit && lanes.clone().any(|lane| self.others_wait(lane));
        let lane = self.lanes.get(&network);
        let (could, could_there) = (could(&mut lanes.clone()), could(&mut lane.into_iter()));
        let waits_there = lane.is_some_and(|lane| self.others_wait(lane));
        let row = self.all.renewals;
        self.all.takes(now, key.rank, could, waits);
        if self.chosen.is_some_and(|chosen| chosen.given) {
            self.all.renewals = row;
        }
        let lane = self.lane(network);
        lane.rate.takes(now, key.rank, could_there, waits_there);
        if let (Some(path), Some(gate)) = (lane.path.as_deref_mut(), &entry.gate) {
            path.takes(id, key.rank, gate, now);
        }
        match key.rank {
            Rank::First => {
                self.overtakes(key);
                let last = self.last;
                self.lane(network).passed = Some(last);
            }
            Rank::Free => self.lane(network).passed = None,
            _ => {}
        }
        self.meter.went(now, entry.agent);
        let chosen = self.chosen.take();
        if let Some(unit) = chosen.and_then(|chosen| self.entries.get_mut(&chosen.before?)) {
            unit.let_go = true;
        }
        // The next place comes later: they look when.
        after
            .wakers
            .extend(self.lookers.drain().map(|(_, waker)| waker));
        entry.gate.iter().for_each(|gate| gate.waits_no_more(id));
        after.wake(&mut entry.watcher);
        Some(entry)
    }

    /// The unit with `key` begins before those that came earlier.
    fn overtakes(&mut self, key: Key) {
        for lane in self.lanes.values() {
            for keys in [&lane.waiting, &lane.absent] {
                let firsts = keys.iter().filter(|other| other.rank == Rank::First);
                for older in firsts.take_while(|other| other.number < key.number) {
                    if let Some(entry) = self.entries.get_mut(&older.id) {
                        entry.overtaken = true;
                    }
                }
            }
        }
    }

    /// The turn with the number `turn` on the path to `network` has ended.
    pub(super) fn ended(&mut self, network: Option<u16>, turn: u64) {
        let lane = self.lanes.get(&network);
        let renewal = lane.is_some_and(|lane| self.renewal(lane).is_some());
        let lane = self.lane(network);
        let wait = Wait {
            own: lane.any_waits(&[Rank::Own]),
            watch: lane.any_waits(&[Rank::Watch, Rank::DoubtDue, Rank::SilentDue]),
            asks: !lane.asks.is_empty(),
            renewal,
        };
        let path = lane.path.as_deref_mut();
        let long = path.is_some_and(|path| path.ended(turn, Instant::now(), wait));
        if long {
            lane.rate.forgive();
        }
    }
}
