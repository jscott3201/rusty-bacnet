//! A cap on how many of the device's points are subscribed at once (#3138,
//! [`WatchOptions::max_subscriptions`]).
//!
//! The points that may ask for a subscription are ranked: the higher
//! [`PointOptions::priority`] first, then the point the hub was asked to
//! watch first. A point keeps its place while it may still subscribe:
//! queued, starting, subscribed, or polled while it waits to ask again (a
//! full table, a request that went unanswered, the cap). One the device
//! refused, one given up, one held while the device at its address says
//! which it is, and one leaving ask for nothing more.
//!
//! The cap counts what the device may hold, not what the hub asks for: the
//! subscribed points, the point starting, and every subscription the
//! device may still hold that no subscribed point renews ([`Lingering`]).
//! Those are the ones a request or renewal asked for with no answer, the
//! ones the hub stopped renewing (a silent subscription, a capped point, a
//! restarted device, a point held or given up) and the ones being
//! cancelled. Each counts until a cancel of it is answered or its lifetime
//! has passed. The lifetime runs from when the hub last asked for it or
//! renewed it, taken as the moment the hub learned how that request ended,
//! since a resend of it may be the one the device took.
//!
//! A point ranked in subscribes only while a slot is free of all of these;
//! otherwise its start reads it and asks for nothing ([`Why::Capped`]), and
//! it is polled until one frees. Each turn of the scheduler's loop ranks
//! the points again: a subscribed point ranked out is cancelled and polled,
//! a polled point whose subscription may linger is cancelled unless it is
//! ranked in, and a capped point ranked in starts again once a slot is
//! free. A cancel queued goes ahead of a start that may take a slot.
//!
//! While the device is silent its cancels wait, holding no other request
//! up, and go once a probe was answered and the poll after it went, or as
//! the next wait ends if the probe wasn't. A call that cuts into that wait
//! brings none forward ([`again`](super::again)), and one whose probe is out as
//! the wait ends puts it off until that probe is over. Once the device has no
//! points left, they are dropped. A subscription whose cancel went unanswered,
//! never went out, or was dropped, counts until its lifetime has passed, and a
//! scheduler that ends leaves the ones still counting to the next one at its
//! address.
//!
//! [`WatchOptions::max_subscriptions`]: super::super::hub::WatchOptions::max_subscriptions
//! [`PointOptions::priority`]: super::super::PointOptions::priority

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::super::Why;
use super::super::hub::Source;
use super::super::jobs::CancelEnd;
use super::super::shared::Running;
use super::{Device, Done, Holder, Mode, Op, Row};

/// The device's subscriptions as they stand: who may take one.
pub(super) struct Slots {
    max: usize,
    /// The points ranked in.
    ranked: BTreeSet<u32>,
    /// Those whose subscriptions the device may hold.
    held: BTreeSet<u32>,
}

impl Slots {
    /// Whether the point of `process` may take one now.
    pub(super) fn has_for(&self, process: u32) -> bool {
        let others = self.held.len() - usize::from(self.held.contains(&process));
        self.ranked.contains(&process) && others < self.max
    }
}

/// A subscription of the device's that no subscribed point renews.
#[derive(Debug, Clone, Copy)]
struct Linger {
    /// When it lapses at the latest; `None` while a renewal may still go
    /// (its cancel holds its managed subscription until it runs).
    until: Option<Instant>,
    /// A cancel of it is queued or went, or none may go: no other is
    /// queued for it.
    cancelled: bool,
}

/// The subscriptions the device may hold that no subscribed point renews,
/// by subscriber process.
pub(super) struct Lingering {
    held: BTreeMap<u32, Linger>,
    lifetime: Duration,
}

impl Lingering {
    /// None yet, for subscriptions of `lifetime`, or those a scheduler at
    /// the address that ended left (`left`, each until it lapses).
    pub(super) fn new(lifetime: Duration, left: BTreeMap<u32, Instant>) -> Self {
        let held = left
            .into_iter()
            .map(|(process, until)| {
                let until = Some(until);
                (
                    process,
                    Linger {
                        until,
                        cancelled: true,
                    },
                )
            })
            .collect();
        Self { held, lifetime }
    }

    /// What a scheduler that ends leaves to the next one at the address:
    /// each subscription still counting, until it lapses.
    pub(super) fn left(mut self) -> BTreeMap<u32, Instant> {
        self.lapse();
        let lapses = Instant::now() + self.lifetime;
        let until = |linger: Linger| linger.until.unwrap_or(lapses);
        self.held.into_iter().map(|(p, l)| (p, until(l))).collect()
    }

    /// The subscription of `process` may stay on the device for a lifetime
    /// from now: a request or renewal of it ended unanswered, or the hub
    /// stopped renewing it. A cancel of it may be queued again.
    pub(super) fn lapses(&mut self, process: u32) {
        let lapses = Instant::now() + self.lifetime;
        let linger = self.held.entry(process).or_insert(Linger {
            until: Some(lapses),
            cancelled: false,
        });
        // No renewal goes after now, a cancel's managed subscription's
        // included.
        linger.until = Some(linger.until.map_or(lapses, |until| until.max(lapses)));
        linger.cancelled = false;
    }

    /// A cancel of `process`'s subscription is queued: with the managed
    /// subscription that renews it (`renewing`), or of one that may linger.
    pub(super) fn cancelling(&mut self, process: u32, renewing: bool) {
        if renewing {
            let linger = Linger {
                until: None,
                cancelled: true,
            };
            self.held.insert(process, linger);
        } else if let Some(linger) = self.held.get_mut(&process) {
            linger.cancelled = true;
        }
    }

    /// The cancel of `process`'s subscription ended: gone if the device
    /// answered, else it counts until it lapses.
    pub(super) fn cancelled(&mut self, process: u32, answered: bool) {
        if answered {
            self.held.remove(&process);
        } else if let Some(linger) = self.held.get_mut(&process) {
            let lapses = Instant::now() + self.lifetime;
            linger.until = linger.until.or(Some(lapses));
        }
    }

    /// The point of `process` is given up: what it may hold, `renewed` by
    /// a managed subscription until now or not, counts until it lapses, and
    /// no cancel of it goes.
    pub(super) fn let_go(&mut self, process: u32, renewed: bool) {
        if renewed {
            self.lapses(process);
        }
        if let Some(linger) = self.held.get_mut(&process) {
            linger.cancelled = true;
        }
    }

    /// The point of `process` subscribed: its managed subscription renews
    /// what the device holds of it.
    pub(super) fn subscribed(&mut self, process: u32) {
        self.held.remove(&process);
    }

    /// Whether the subscription of `process` may linger with no cancel of
    /// it queued or sent.
    pub(super) fn uncancelled(&self, process: u32) -> bool {
        let now = Instant::now();
        self.held
            .get(&process)
            .is_some_and(|linger| !linger.cancelled && linger.until.is_none_or(|u| u > now))
    }

    /// Forget the subscriptions whose lifetimes have passed.
    fn lapse(&mut self) {
        let now = Instant::now();
        self.held
            .retain(|_, linger| linger.until.is_none_or(|until| until > now));
    }
}

/// Whether `row` may ask for a subscription, or holds one.
fn wants_slot(row: &Row) -> bool {
    if row.removing || row.shared.is_stopped() {
        return false;
    }
    match row.mode {
        Mode::Queued | Mode::Starting | Mode::Cov(..) => true,
        Mode::Polled | Mode::Waiting => row.capped || row.resubscribe.is_some(),
        // Until the device there says which it is, or for good.
        Mode::Held | Mode::Gone => false,
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// The cap, and the points ranked in for it, in rank order: the first
    /// `max` of those that may ask for a subscription; `None` without a
    /// cap, or when the hub subscribes nothing.
    fn ranked(&self) -> Option<(usize, Vec<u32>)> {
        let options = &self.inner.options;
        let max = options.max_subscriptions.filter(|_| options.subscribe)?;
        let mut ranked: Vec<(Reverse<u32>, u64, u32)> = self
            .rows
            .iter()
            .filter(|(_, row)| wants_slot(row))
            .map(|(process, row)| (Reverse(row.shared.priority()), row.shared.order, *process))
            .collect();
        ranked.sort_unstable();
        Some((max, ranked.into_iter().take(max).map(|(.., p)| p).collect()))
    }

    /// The points whose subscriptions the device may hold now: the
    /// subscribed points, the point starting, and those that linger.
    fn held(&self) -> BTreeSet<u32> {
        let now = Instant::now();
        let rows = self
            .rows
            .iter()
            .filter(|(_, row)| matches!(row.mode, Mode::Cov(..) | Mode::Starting))
            .map(|(process, _)| *process);
        let lingering = self.lingering.held.iter();
        let lingering = lingering
            .filter(|(_, linger)| linger.until.is_none_or(|until| until > now))
            .map(|(process, _)| *process);
        rows.chain(lingering).collect()
    }

    /// Whether the point of `process` may take one of the device's
    /// subscriptions now: ranked in, with a slot free of every other
    /// subscription the device may hold.
    pub(super) fn may_subscribe(&self, process: u32) -> bool {
        self.slots().is_none_or(|slots| slots.has_for(process))
    }

    /// The device's subscriptions as they stand, for the points of several
    /// starts; `None` without a cap.
    pub(super) fn slots(&self) -> Option<Slots> {
        let (max, ranked) = self.ranked()?;
        Some(Slots {
            max,
            ranked: ranked.into_iter().collect(),
            held: self.held(),
        })
    }

    /// Put the first cancel queued ahead of a start queued before it for a
    /// point ranked in: its slot may wait for that cancel.
    pub(super) fn cancels_first(&mut self) {
        let Some((_, ranked)) = self.ranked() else {
            return;
        };
        let Some(at) = self
            .ops
            .iter()
            .position(|op| matches!(op, Op::Cancel { .. }))
        else {
            return;
        };
        let takes = |op: &Op| matches!(op, Op::Start(process) if ranked.contains(process));
        if self.ops.iter().take(at).any(takes)
            && let Some(cancel) = self.ops.remove(at)
        {
            self.ops.push_front(cancel);
        }
    }

    /// Drop the cancels queued: their subscriptions lapse with their
    /// lifetimes, counting until then.
    pub(super) fn drop_cancels(&mut self) {
        // Nor is there a point left to ask for.
        self.ops.retain(|op| !matches!(op, Op::Service(_)));
        let ops = std::mem::take(&mut self.ops);
        for op in ops {
            let Op::Cancel { shared, holder, .. } = op else {
                self.ops.push_back(op);
                continue;
            };
            // Its managed subscription, dropped with the op, stops renewing.
            tracing::debug!(
                "device at {} is silent with no points left: a cancel is left to lapse",
                self.address
            );
            self.done(
                Done::Cancelled(shared.process, holder, CancelEnd::Unsent),
                None,
            );
        }
    }

    /// The point of `process` starts: a cancel of its earlier subscription
    /// still queued would end the one the start makes, which takes its
    /// place on the device. Dropped, it leaves that subscription to lapse
    /// unless the start replaces it.
    pub(super) fn supersede(&mut self, process: u32) {
        self.restarts.starts(process);
        let mine = |op: &Op| matches!(op, Op::Cancel { shared, .. } if shared.process == process);
        if !self.ops.iter().any(mine) {
            return;
        }
        let ops = std::mem::take(&mut self.ops);
        for op in ops {
            if mine(&op) {
                self.inner
                    .registry
                    .cancelling
                    .fetch_sub(1, Ordering::Relaxed);
                self.lingering.lapses(process);
            } else {
                self.ops.push_back(op);
            }
        }
    }

    /// Rank the points again: a subscribed point ranked out is cancelled
    /// and polled, a polled point whose subscription may linger is
    /// cancelled unless it is ranked in, and a capped point ranked in
    /// starts again once a slot is free.
    pub(super) fn rebalance(&mut self) {
        self.lingering.lapse();
        let Some((max, ranked)) = self.ranked() else {
            return;
        };
        let inner = Arc::clone(&self.inner);
        let seq = &inner.registry.seq;
        let mut taken = self.held();
        let mut cancels = Vec::new();
        for (process, row) in &mut self.rows {
            if row.removing || row.shared.is_stopped() {
                // Leaving: its removal cancels what it holds.
                continue;
            }
            let ranked_in = ranked.contains(process);
            if matches!(row.mode, Mode::Queued) && ranked_in {
                // Its start may take a slot.
                taken.insert(*process);
            }
            let lingers = matches!(row.mode, Mode::Polled) && self.lingering.uncancelled(*process);
            let subscribed = matches!(row.mode, Mode::Cov(..));
            if ranked_in || !(subscribed || lingers) {
                continue;
            }
            let wants = wants_slot(row);
            let managed = match std::mem::replace(&mut row.mode, Mode::Polled) {
                Mode::Cov(managed, events) => Some((managed, events)),
                _ => None,
            };
            if wants {
                row.capped = true;
                row.resubscribe = None;
                let state = {
                    let mut entry = row.shared.lock();
                    entry.snapshot.why = Some(Why::Capped);
                    entry.snapshot.state
                };
                let note = Why::Capped.note(&self.address);
                row.shared.set_state(seq, Some(Source::Poll), state, note);
            }
            cancels.push((Arc::clone(&row.shared), managed));
        }
        for (shared, managed) in cancels {
            let running = Running::new(&inner.registry);
            self.queue_cancel(&shared, Holder::Alone(running), managed);
            // Ahead of anything queued: the slot waits for it.
            if let Some(cancel) = self.ops.pop_back() {
                self.ops.push_front(cancel);
            }
        }
        for process in ranked {
            let Some(row) = self.rows.get_mut(&process) else {
                continue;
            };
            // Its own lingering subscription is the one it would replace.
            let free = taken.len() - usize::from(taken.contains(&process)) < max;
            if matches!(row.mode, Mode::Polled) && row.capped && free {
                row.capped = false;
                row.mode = Mode::Queued;
                taken.insert(process);
                self.ops.push_back(Op::Start(process));
            }
        }
    }

    fn has_cancels(&self) -> bool {
        self.ops.iter().any(|op| matches!(op, Op::Cancel { .. }))
    }

    /// Whether a cancel goes `now` in place of the silent device's next probe:
    /// the one before went first and wasn't answered, or there is nothing
    /// to probe for. None does for a call: that asks for a probe, and a cancel
    /// left unanswered starts the next, longer wait.
    pub(super) fn cancel_goes(&mut self, now: Instant) -> bool {
        let waits = self.line.waits(now) || self.line.cuts_for_call(now);
        if !self.line.is_silent() || !self.has_cancels() || waits {
            return false;
        }
        if !self.watches() {
            return true;
        }
        let turn = self.line.cancel_turn;
        self.line.cancel_turn = !turn;
        turn
    }

    /// A probe ended `now`. Was it for a call, and out as the hub's own wait
    /// ended, a cancel queued has its turn as without the call: next if that
    /// turn was its, and after one more wait if it was a probe's, which this
    /// one was then.
    pub(super) fn keep_cancels_turn(&mut self, now: Instant) {
        if !self.has_cancels() || !self.line.stands_for_own(now) {
            return;
        }
        if self.line.cancel_turn {
            // No new wait starts, and `cancel_goes` finds the turn as it is.
            self.line.probe_now();
        }
        self.line.cancel_turn = true;
    }
}

#[cfg(test)]
mod tests;
