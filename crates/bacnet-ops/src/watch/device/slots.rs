//! A cap on how many of the device's points are subscribed at once (#3138,
//! [`WatchOptions::max_subscriptions`]).
//!
//! The points that hold a subscription or may ask for one are ranked: the
//! higher [`PointOptions::priority`] first, then the point the hub was
//! asked to watch first. The first `max` may subscribe; the start of any
//! other reads the point and asks for nothing ([`Why::Capped`]), and it is
//! polled. Each turn of the scheduler's loop ranks them again: a subscribed
//! point ranked out gives its slot up, its cancel going ahead of anything
//! queued so the device doesn't hold more of the hub's subscriptions than
//! the cap for longer than that cancel takes, and a capped point ranked in
//! starts again, read and subscribed.
//!
//! A point keeps its place while it may still subscribe: queued, starting,
//! subscribed, or polled while it waits to ask again (a full table, a
//! subscription or renewal that went unanswered). One the device refused,
//! one given up and one whose notifications name another device ask for
//! nothing more, and the next point takes the slot.
//!
//! [`WatchOptions::max_subscriptions`]: super::super::hub::WatchOptions::max_subscriptions
//! [`PointOptions::priority`]: super::super::PointOptions::priority

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::sync::Arc;

use bacnet_transport::port::TransportPort;

use super::super::Why;
use super::super::hub::Source;
use super::super::shared::Running;
use super::{Device, Holder, Mode, Op, Row};

/// Why a point ranked out of a capped device's subscriptions is polled.
pub(super) const CAPPED: &str =
    "polled: the device's subscriptions are capped, and points ranked ahead of this one hold them";

/// Whether `row` holds a subscription, or may still ask for one.
fn wants_slot(row: &Row) -> bool {
    if row.removing || row.shared.is_stopped() {
        return false;
    }
    match row.mode {
        Mode::Gone | Mode::Held => false,
        Mode::Polled | Mode::Waiting => row.capped || row.resubscribe.is_some(),
        Mode::Queued | Mode::Starting | Mode::Cov(..) => true,
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// The points that may hold the device's subscriptions now, the first
    /// `max` ranked; `None` without a cap, or when the hub subscribes
    /// nothing.
    fn entitled(&self) -> Option<BTreeSet<u32>> {
        let options = &self.inner.options;
        let max = options.max_subscriptions.filter(|_| options.subscribe)?;
        let mut ranked: Vec<(Reverse<u32>, u64, u32)> = self
            .rows
            .iter()
            .filter(|(_, row)| wants_slot(row))
            .map(|(process, row)| (Reverse(row.shared.priority()), row.shared.order, *process))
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

    /// Rank the points again: a subscribed point ranked out is cancelled and
    /// polled, a capped point ranked in starts again.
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
            match row.mode {
                Mode::Cov(..) if !ranked_in => {
                    let Mode::Cov(managed, _) = std::mem::replace(&mut row.mode, Mode::Polled)
                    else {
                        unreachable!("matched above");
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
                        cancels.push((Arc::clone(&row.shared), target, *managed));
                    }
                }
                Mode::Polled if row.capped && ranked_in => {
                    row.capped = false;
                    row.mode = Mode::Queued;
                    self.ops.push_back(Op::Start(*process));
                }
                _ => {}
            }
        }
        for (shared, target, managed) in cancels {
            let running = Running::new(&inner.registry);
            self.queue_cancel(&shared, Holder::Alone(running), target, Some(managed));
            // Ahead of the start queued for the point that took the slot.
            if let Some(cancel) = self.ops.pop_back() {
                self.ops.push_front(cancel);
            }
        }
    }
}
