//! A device that leaves every ReadPropertyMultiple unanswered, though it
//! answers ReadProperty (#3254).
//!
//! It says nothing of why, so the search of its first group
//! ([`groups`](super::groups)) would ask for each point in vain before it is
//! read. The probe after the lost group has shown a point that answers
//! ReadProperty, and three requests with that one tell:
//!
//! 1. **The search begins with that point**, its whole first read as for any
//!    other, though it may be of a group that waits.
//! 2. Left unanswered, that is followed by **the one property the probe
//!    read, alone, by ReadPropertyMultiple** ([`asks::service`]), before the
//!    other points.
//! 3. If the device leaves that unanswered too, and a probe finds it there,
//!    **the service is why**. Its silence taught at once that no property
//!    goes that way ([`Client::service_missed`]), for an hour as any size
//!    learnt so, and then a larger poll tests it. The points left start one at
//!    a time, by ReadProperty, and so do all polls go meanwhile.
//!
//! A point read by ReadProperty from the first, as it watches one property and
//! reads no other, has no whole first read to leave unanswered. It is asked by
//! the second step twice then: a lost group and one more lost request say too
//! little.
//!
//! An answer to either ends that: the device takes the service, and the
//! search goes on as for any device. It isn't asked again then, nor is a
//! device that answered a ReadPropertyMultiple before ([`Service::takes`]).
//!
//! **Where the probe was the question** which instance the device is, or its
//! point is gone, none is known. The probe after the next ask may show one.
//! If not, the first points whose read goes unanswered are asked by
//! ReadProperty at once and not in the second round, three at most
//! ([`TRIES`]), as each may be a silent one. The first to answer is the point
//! for the second step. So is one read by ReadProperty in the search anyway,
//! as each point is whose first read is for one property: the first of them
//! is followed by that step at once.
//!
//! [`asks::service`]: super::asks::service
//! [`Client::service_missed`]: crate::Client

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

use bacnet_transport::port::TransportPort;

use super::super::asks::{self, Served};
use super::super::jobs::{IDENTITY_ROW, Round};
use super::{Device, Done, Job, Op};
use crate::limits::charged;

/// How many points are asked by ReadProperty before their turn, to find one
/// that answers it.
const TRIES: u8 = 3;

/// What a scheduler knows of whether its device takes ReadPropertyMultiple.
#[derive(Debug, Default)]
pub(super) struct Service {
    /// It answered one, if only with an error.
    takes: bool,
    /// The point that answered the last probe by ReadProperty; `None` if
    /// that was the question.
    heard: Option<u32>,
    /// The point its search began with, which was that one.
    first: Option<u32>,
    /// The points asked by ReadProperty before their turn.
    tried: u8,
    /// The last of them, for as long as it waits for that.
    before_turn: Option<u32>,
    /// The points for which one alone went unanswered.
    vain: BTreeSet<u32>,
}

impl Service {
    /// The device answered a ReadPropertyMultiple.
    pub(super) fn answered(&mut self) {
        self.takes = true;
    }

    /// A ReadPropertyMultiple for the point of `process` alone went
    /// unanswered, the device being there.
    pub(super) fn in_vain(&mut self, process: u32) {
        if !self.takes {
            self.vain.insert(process);
        }
    }

    /// The device answered a probe: the point of `process`, or the question.
    pub(super) fn heard(&mut self, process: Option<u32>) {
        self.heard = process;
    }

    /// The device is silent: nothing is known of its points.
    pub(super) fn forget(&mut self) {
        *self = Self {
            takes: self.takes,
            ..Self::default()
        };
    }

    /// Whether the start of `process` goes before its turn.
    pub(super) fn goes_first(&self, process: u32) -> bool {
        self.before_turn == Some(process)
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// The points of a lost group are searched, or a probe was answered
    /// meanwhile: the point that did so is next, if one did. It may wait in a
    /// group that wasn't sent yet. It joins the search if that goes on now,
    /// the second group in a row being lost, and else its group goes first
    /// and tells as much.
    pub(super) fn search_begins(&mut self) {
        if self.service.takes || self.exact.is_some() {
            return;
        }
        // It is under way with one.
        let goes_on = |first: &u32| {
            let there = self.rows.get(first).is_some_and(|row| !row.removing);
            there && self.search.round(*first) == Some(Round::First)
        };
        if self.service.first.as_ref().is_some_and(goes_on) {
            return;
        }
        let place = |ops: &VecDeque<Op>, wanted: &dyn Fn(&u32) -> bool| {
            let mut ops = ops.iter();
            ops.position(|op| matches!(op, Op::Start(process) if wanted(process)))
        };
        let waits = |process: &u32| place(&self.ops, &|start| start == process).is_some();
        let heard = self.service.heard.or(self.service.first);
        let first = heard.filter(waits);
        self.service.first = first;
        let Some(first) = first else {
            return;
        };
        if !self.search.begins_with(first) {
            return;
        }
        let searched = |process: &u32| self.search.round(*process) == Some(Round::First);
        let (from, to) = (
            place(&self.ops, &|start| *start == first),
            place(&self.ops, &searched),
        );
        if let (Some(from), Some(to)) = (from, to)
            && let Some(op) = self.ops.remove(from)
        {
            self.ops.insert(to.min(from), op);
        }
    }

    /// The first read of `process` alone went unanswered in a search, the
    /// device being there, and it waits for its second.
    pub(super) fn first_lost(&mut self, process: u32) {
        if self.service.takes || self.exact.is_some() {
            return;
        }
        if self.service.first == Some(process) {
            return self.ask_service(process);
        }
        if self.service.first.is_some() {
            return;
        }
        if let Some(heard) = self.service.heard
            && self.rows.get(&heard).is_some_and(|row| !row.removing)
        {
            // Started already, by ReadProperty.
            return self.ask_service(heard);
        }
        if self.service.tried >= TRIES {
            return;
        }
        let of = |op: &Op| matches!(op, Op::Start(start) if *start == process);
        if let Some(op) = self
            .ops
            .iter()
            .position(of)
            .and_then(|at| self.ops.remove(at))
        {
            self.service.tried += 1;
            self.service.before_turn = Some(process);
            self.ops.push_front(op);
        }
    }

    /// The point of `process` was read in a search, for `size` properties in
    /// one ReadPropertyMultiple, or by ReadProperty if 0.
    pub(super) fn read_in_search(&mut self, process: u32, size: usize) {
        if size == 0 && !self.service.takes {
            self.ask_service(process);
        }
    }

    /// A group went unanswered, and the device proved by ReadProperty to be
    /// there. Points that name its instance need no other to tell whether it
    /// takes the service: it goes at once for the proof itself.
    pub(super) fn proof_serves(&mut self) {
        if self.exact.is_some() && !self.service.takes {
            self.ask_service(IDENTITY_ROW);
        }
    }

    /// The next request is for one property of the point of `process`, by
    /// ReadPropertyMultiple.
    fn ask_service(&mut self, process: u32) {
        self.ops.retain(|op| !matches!(op, Op::Service(_)));
        self.ops.push_front(Op::Service(process));
    }

    /// The job that asks that; `None` when the point is gone, or the device
    /// took or refused the service since.
    pub(super) fn service_job(&mut self, process: u32) -> Option<Job> {
        if self.service.takes || self.inner.client.refused_rpm(&self.address) {
            return None;
        }
        let ask = match &self.exact {
            Some(exact) => exact.service_ask(),
            None => {
                let row = self.rows.get(&process).filter(|row| !row.removing)?;
                self.watched_ask(row)
            }
        };
        let probes = self.first_probes();
        let attempts = self.line.start_goes(false, None);
        let inner = Arc::clone(&self.inner);
        let account = Arc::clone(&inner.account);
        let place = self.place();
        Some(self.job(async move {
            let served = asks::service(inner, place, (ask, attempts), probes);
            Done::Served(charged(account, served).await)
        }))
    }

    /// What came of it.
    pub(super) fn served(&mut self, served: Served) {
        let Served {
            process,
            at,
            answered,
            unproven,
            probed,
        } = served;
        if answered {
            self.search.answered(1);
            return self.service.answered();
        }
        let after = probed.as_ref().and_then(|probed| probed.end.unproven());
        if let Some(why) = unproven.or(after) {
            return self.judged(why);
        }
        // The client failed it: no word of the device's.
        let Some(probed) = probed else {
            return;
        };
        self.line.doubt();
        self.missed(&[process], at);
        match self.take_probes(probed) {
            Some(true) => {}
            Some(false) => return self.went_silent(asks::UNSERVED),
            None => return,
        }
        if self.service.vain.insert(process) {
            // The point's first read was no ReadPropertyMultiple: a group and
            // this one are too few to tell. The next goes although a poll may
            // be due before it is over, as that would be lost with every
            // attempt; one that is due goes first, so it is late by one ask
            // at most.
            return self.ask_service(process);
        }
        self.line.start_lost(self.one_ask(), true);
        let client = &self.inner.client;
        client.service_missed(&self.address, self.tester());
        self.search.forget();
        self.service.forget();
    }
}
