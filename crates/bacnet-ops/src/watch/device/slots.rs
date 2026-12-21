//! A cap on how many of the device's points are subscribed at once (#3138,
//! [`WatchOptions::max_subscriptions`]).
//!
//! The points that hold a subscription or may ask for one are ranked: the
//! higher [`PointOptions::priority`] first, then the point the hub was
//! asked to watch first. The first `max` may subscribe; the start of any
//! other reads the point and asks for nothing ([`Why::Capped`]), and it is
//! polled. Each turn of the scheduler's loop ranks them again: a point
//! ranked out that holds a subscription, or may hold one (a subscription
//! or renewal that went unanswered), gives its slot up, its cancel going
//! ahead of anything queued, and a capped point ranked in starts again,
//! read and subscribed.
//!
//! A point keeps its place while it may still subscribe: queued, starting,
//! subscribed, or polled while it waits to ask again (a full table, a
//! subscription or renewal that went unanswered). One the device refused,
//! one given up and one whose notifications name another device ask for
//! nothing more, and the next point takes the slot.
//!
//! A slot is let go only once the device can't hold the point's
//! subscription past a cancel: a start keeps its slot until it ends, its
//! point removed meanwhile or not, and a point held while the device at
//! its address says which it is keeps its slot, ahead of any rank, while a
//! start of it may have subscribed. A start that may take a slot waits for
//! the cancels queued, which go first. While the device backs off those
//! cancels aren't dropped but wait, and the start with them: a dropped
//! cancel would leave its subscription on the device beside the one that
//! took its slot.
//!
//! [`WatchOptions::max_subscriptions`]: super::super::hub::WatchOptions::max_subscriptions
//! [`PointOptions::priority`]: super::super::PointOptions::priority

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::sync::Arc;

use bacnet_client::client::ManagedCovSubscription;
use bacnet_transport::port::TransportPort;

use super::super::Why;
use super::super::hub::Source;
use super::super::shared::Running;
use super::{Device, Holder, Mode, Op, Row};

/// Why a point ranked out of a capped device's subscriptions is polled.
pub(super) const CAPPED: &str =
    "polled: the device's subscriptions are capped, and points ranked ahead of this one hold them";

/// Whether `row` holds a subscription, may hold one, or may still ask for
/// one.
fn wants_slot(row: &Row) -> bool {
    match row.mode {
        // It may subscribe until it ends, its point leaving or not.
        Mode::Starting => true,
        _ if row.removing || row.shared.is_stopped() => false,
        Mode::Gone => false,
        // Until the device there says which it is.
        Mode::Held => row.maybe_subscribed,
        Mode::Polled | Mode::Waiting => row.capped || row.resubscribe.is_some(),
        Mode::Queued | Mode::Cov(..) => true,
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// The points that may hold the device's subscriptions now: the points
    /// held with a subscription they may have made, then the first ranked,
    /// `max` in all; `None` without a cap, or when the hub subscribes
    /// nothing.
    fn entitled(&self) -> Option<BTreeSet<u32>> {
        let options = &self.inner.options;
        let max = options.max_subscriptions.filter(|_| options.subscribe)?;
        let mut ranked: Vec<(bool, Reverse<u32>, u64, u32)> = self
            .rows
            .iter()
            .filter(|(_, row)| wants_slot(row))
            .map(|(process, row)| {
                let unheld = !matches!(row.mode, Mode::Held);
                let priority = Reverse(row.shared.priority());
                (unheld, priority, row.shared.order, *process)
            })
            .collect();
        ranked.sort_unstable();
        Some(ranked.into_iter().take(max).map(|(.., p)| p).collect())
    }

    /// Whether the point of `process` may take one of the device's
    /// subscriptions now.
    pub(super) fn may_subscribe(&self, process: u32) -> bool {
        self.entitled()
            .is_none_or(|entitled| entitled.contains(&process))
    }

    /// Put a cancel queued ahead of a start that may take a capped device's
    /// slot: the device may hold its subscription until it is answered.
    /// Whether such a start waits for a cancel.
    pub(super) fn cancels_first(&mut self) -> bool {
        let Some(entitled) = self.entitled() else {
            return false;
        };
        let takes = |op: &Op| matches!(op, Op::Start(process) if entitled.contains(process));
        if !self.ops.iter().any(takes) {
            return false;
        }
        let cancel = |op: &Op| matches!(op, Op::Cancel { .. });
        if let Some(at) = self.ops.iter().position(cancel).filter(|at| *at > 0)
            && let Some(op) = self.ops.remove(at)
        {
            self.ops.push_front(op);
        }
        self.ops.front().is_some_and(cancel)
    }

    /// Rank the points again: a point ranked out that holds or may hold a
    /// subscription is cancelled and polled, a capped point ranked in
    /// starts again.
    pub(super) fn rebalance(&mut self) {
        let Some(entitled) = self.entitled() else {
            return;
        };
        let inner = Arc::clone(&self.inner);
        let seq = &inner.registry.seq;
        let mut cancels = Vec::new();
        for (process, row) in &mut self.rows {
            if !wants_slot(row) {
                // Leaving: its removal cancels what it holds.
                continue;
            }
            let ranked_in = entitled.contains(process);
            let holds = match row.mode {
                Mode::Cov(..) => true,
                Mode::Polled => row.maybe_subscribed,
                _ => false,
            };
            if holds && !ranked_in {
                let managed: Option<ManagedCovSubscription> =
                    match std::mem::replace(&mut row.mode, Mode::Polled) {
                        Mode::Cov(managed, _) => Some(*managed),
                        _ => None,
                    };
                row.capped = true;
                row.resubscribe = None;
                row.maybe_subscribed = false;
                let state = {
                    let mut entry = row.shared.lock();
                    entry.snapshot.why = Some(Why::Capped);
                    entry.snapshot.state
                };
                let note = Some(CAPPED.to_string());
                row.shared.set_state(seq, Some(Source::Poll), state, note);
                if let Some(target) = row.target.clone() {
                    cancels.push((Arc::clone(&row.shared), target, managed));
                }
            } else if matches!(row.mode, Mode::Polled) && row.capped && ranked_in {
                row.capped = false;
                row.mode = Mode::Queued;
                self.ops.push_back(Op::Start(*process));
            }
        }
        for (shared, target, managed) in cancels {
            let running = Running::new(&inner.registry);
            self.queue_cancel(&shared, Holder::Alone(running), target, managed);
            // Ahead of the start queued for the point that took the slot.
            if let Some(cancel) = self.ops.pop_back() {
                self.ops.push_front(cancel);
            }
        }
    }
}

#[cfg(test)]
mod tests;
