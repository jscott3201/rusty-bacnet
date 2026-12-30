//! The first reads of points that are only polled, several in one request
//! (#3254).
//!
//! **Which points.** Those whose start would send nothing but one read
//! ([`Device::member`]): the hub polls every point, the device refused the
//! service before, or the point has no place under its cap, and no state
//! texts are read for it. The starts of such points are taken together in
//! the order they wait in, up to one request by the limits of a poll. On a
//! device read by ReadProperty only, none are.
//!
//! **A group is one start** for every rule about those: its turn at the
//! device, the rate, its place beside polls and cancels, how often it is sent
//! ([`Line::start_goes`]) and how long the next may take
//! ([`Device::starts_wait`]). What each point has of it is what its own
//! start would have given it ([`Device::started`]).
//!
//! **A group left unanswered**, the device being there, is searched
//! ([`Search`]): one of its points may never answer, or the request may be
//! too large. The points go back to the starts that wait, each for up to two
//! asks alone:
//!
//! | Round | The ask | Answered | Unanswered |
//! |---|---|---|---|
//! | [`First`](Round::First) | the point's first read, by itself | the point has started | the second round |
//! | [`Second`](Round::Second) | the same by ReadProperty | the point has started | a silent object ([`alone`](super::alone)), which has its early third ask |
//!
//! So one lost answer never makes a point unreachable, and a silent point
//! costs the healthy ones of its group one ask and not two.
//!
//! **Each round goes to the end of the queue** as it stands when that round
//! is due: the first as the group is given up, the second as its first is
//! over. What waits then goes before it, and what comes later behind it. So
//! the other groups are read before the search, and a host that goes on
//! adding watches holds up neither the healthy points nor the word on the
//! silent ones. A later start waits for one ask at most for each silent point
//! in the round before it.
//!
//! **Two groups left unanswered in a row** are searched, their first rounds,
//! before any other start goes, as the size of the requests may be why. Once
//! each point of a group has answered alone, that counts as a miss of that
//! size ([`Client::batch_missed`]), and the second makes the next groups
//! smaller. It counts only if the device answered no request as large since,
//! and so does the ask of one point that is lost in its first round and
//! answered in its second ([`Search::answered`]): a request between them may
//! have told already that the size wasn't why.
//!
//! **A device that answered no ReadPropertyMultiple yet** may drop them all:
//! [`service`](super::service) says which point its search begins with, and
//! what goes before its turn.
//!
//! From the first group left unanswered until no start waits, each request
//! goes as often as the device's have to be, which is once for nearly every
//! device. There is no limit on the search but that of any start, that after
//! one left unanswered the next goes only if it is over before the next poll
//! is due, and that a poll that is due goes before the next ask. So the
//! search makes no poll late by more than one ask.
//!
//! **What leaves the search.** A point dropped, moved or given up meanwhile
//! does, and the miss of its group isn't counted. One added again is a new
//! start. A device that turns silent ends it: nothing is known of its points
//! then, and they go in groups again once it is back.
//!
//! Nothing is counted for the points of a group in [`splits`](super::splits),
//! as it isn't sent again as it is. Points known there go singly.
//!
//! [`Line::start_goes`]: super::presence::Line::start_goes
//! [`Client::batch_missed`]: crate::Client

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::super::jobs::group::{Asking, Grouped, Lost, Member};
use super::super::jobs::{Outcome, Round, group};
use super::super::support::{CovSupport, NameAnswer};
use super::slots::Slots;
use super::{Device, Done, Job, Mode, Op};
use crate::client::batch::{MAX_BATCH, Room, joined};
use crate::limits::charged;

/// What a scheduler knows of the groups that went unanswered.
#[derive(Debug, Default)]
pub(super) struct Search {
    groups: Vec<Group>,
    /// How many groups in a row went unanswered, for as long as the first
    /// round of one of them waits.
    in_a_row: u8,
    /// The points to start singly, whatever they need.
    singly: BTreeSet<u32>,
    /// The question which instance the device is stays out of the groups: a
    /// request with it failed, or went unanswered. The polls ask it.
    unnamed: bool,
}

/// A group that went unanswered, the points of it still to be settled.
#[derive(Debug)]
struct Group {
    /// When it was given up.
    at: Instant,
    /// How many properties it asked for, for as long as each of its points
    /// that was asked since answered alone, and no request as large was
    /// answered.
    size: Option<usize>,
    /// The most properties the device answered at once since.
    answered: usize,
    /// The question which instance the device is rode in it.
    rode: bool,
    first: BTreeSet<u32>,
    second: BTreeMap<u32, Once>,
}

/// The first ask of a point alone, which went unanswered.
#[derive(Debug, Clone, Copy)]
pub(super) struct Once {
    /// When it was given up.
    pub(super) at: Instant,
    /// It asked for all the point reads in one ReadPropertyMultiple.
    pub(super) whole: bool,
    /// The most properties the device answered at once since.
    pub(super) answered: usize,
}

impl Search {
    /// Which round of the search the point of `process` waits for, if it is
    /// in one.
    pub(super) fn round(&self, process: u32) -> Option<Round> {
        let mut rounds = self.groups.iter().filter_map(|group| {
            let first = group.first.contains(&process).then_some(Round::First);
            first.or_else(|| group.second.contains_key(&process).then_some(Round::Second))
        });
        rounds.next()
    }

    /// Have the point of `process` asked in the first round. Whether it is:
    /// one of no group lost joins the last if two were in a row, and nothing
    /// else goes before their points.
    pub(super) fn begins_with(&mut self, process: u32) -> bool {
        match (self.round(process), self.groups.last_mut()) {
            (Some(round), _) => round == Round::First,
            (None, Some(group)) if self.in_a_row > 1 => group.first.insert(process),
            _ => false,
        }
    }

    /// The device answered a request for `size` properties: what was lost
    /// before that, and was no larger, wasn't lost for its size.
    pub(super) fn answered(&mut self, size: usize) {
        for group in &mut self.groups {
            group.size = group.size.filter(|lost| *lost > size);
            group.answered = size.max(group.answered);
            for once in group.second.values_mut() {
                once.answered = size.max(once.answered);
            }
        }
    }

    /// The first ask of the point of `process` alone, if it waits for its
    /// second.
    pub(super) fn asked(&self, process: u32) -> Option<Once> {
        let mut asked = self.groups.iter().filter_map(|g| g.second.get(&process));
        asked.next().copied()
    }

    /// Whether no group is searched.
    pub(super) fn is_over(&self) -> bool {
        self.groups.is_empty()
    }

    /// The device is silent: nothing is known of its points.
    pub(super) fn forget(&mut self) {
        *self = Self::default();
    }

    /// The device named itself in a poll: it takes the question in a request.
    pub(super) fn named(&mut self) {
        self.unnamed = false;
    }

    /// The points in it.
    fn points(&self) -> Vec<u32> {
        let mut points = Vec::new();
        for group in &self.groups {
            points.extend(group.first.iter().chain(group.second.keys()));
        }
        points
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// The start of `process` as one of several in a request within `room`:
    /// the one place that says which points can share one. `None` if it can't.
    /// `slots` are the device's subscriptions, if they are capped.
    fn member(&self, process: u32, room: Room, slots: Option<&Slots>) -> Option<Member> {
        let options = &self.inner.options;
        let row = self.rows.get(&process)?;
        let shared = &row.shared;
        if self.search.singly.contains(&process) || self.halves(process) {
            return None;
        }
        let exact = shared.point.device.exact();
        let client = &self.inner.client;
        let known = client.cov_known_of(&self.address, exact, &shared.sends());
        let outcome = if !options.subscribe {
            Outcome::PollOnly
        } else if known == CovSupport::Refused {
            Outcome::Refused
        } else if slots.is_some_and(|slots| !slots.has_for(process)) {
            Outcome::Capped
        } else {
            return None;
        };
        let member = Member::new(options, shared, row.alone.mute(), (outcome, known))?;
        (joined(std::slice::from_ref(&member.row), room) > 0).then_some(member)
    }

    /// The points read in one request with that of `process`, whose start is
    /// next: those of the starts behind it, up to one of a search, that can
    /// be. None if it has to go by itself. Their starts are off the queue.
    fn members(&mut self, process: u32, room: Room) -> Vec<Member> {
        if self.search.round(process).is_some() || self.inner.client.refused_rpm(&self.address) {
            return Vec::new();
        }
        // Once for all of them, however many wait.
        let slots = self.slots();
        let slots = slots.as_ref();
        let Some(first) = self.member(process, room, slots) else {
            return Vec::new();
        };
        let starts = self.ops.iter().filter_map(|op| match op {
            Op::Start(process) => Some(*process),
            _ => None,
        });
        // One that waits behind the search goes behind it.
        let starts = starts.take_while(|process| self.search.round(*process).is_none());
        let others = starts.filter_map(|process| self.member(process, room, slots));
        let mut members: Vec<Member> = std::iter::once(first)
            .chain(others.take(MAX_BATCH))
            .collect();
        let rows: Vec<_> = members.iter().map(|member| member.row.clone()).collect();
        members.truncate(joined(&rows, room));
        if members.len() < 2 {
            return Vec::new();
        }
        let taken = |process: &u32| members.iter().any(|member| member.process() == *process);
        self.ops
            .retain(|op| !matches!(op, Op::Start(process) if taken(process)));
        members
    }

    /// The job that reads the point of `process`, whose start is next, in one
    /// request with others. `None` when it has to start by itself.
    pub(super) fn group_job(&mut self, process: u32) -> Option<Job> {
        let room = self.inner.client.batch_room(&self.address);
        let members = self.members(process, room);
        if members.is_empty() {
            return None;
        }
        let mut probes = self.first_probes();
        // Nothing shows yet how many attempts a slow one needs.
        probes.in_full = !self.line.known;
        let client = &self.inner.client;
        let refuses = client.wildcard_refused(&self.address);
        // Lost with them, it would cost a request budget.
        let doubtful = self.search.unnamed || self.line.name_doubtful().is_some();
        let rides = self.line.may_name() && !refuses && !doubtful && self.exact.is_none();
        let known = self.known();
        let (mut answers, mut heard) = (true, None);
        for member in &members {
            let process = member.process();
            self.supersede(process);
            let Some(row) = self.rows.get_mut(&process) else {
                continue;
            };
            answers &= row.alone.answers();
            heard = heard.max(row.alone.needed.take());
            row.starts(known);
        }
        let asking = Asking {
            members,
            room,
            attempts: self.line.start_goes(answers, heard),
            rides,
            name: (self.line.may_name(), self.line.unsaid()),
            probes,
        };
        let inner = Arc::clone(&self.inner);
        let account = Arc::clone(&inner.account);
        let place = self.place();
        Some(self.job(async move {
            let grouped = charged(account, group::group(inner, place, asking)).await;
            Done::Grouped(Box::new(grouped))
        }))
    }

    /// The start of several points ended, as `grouped` says.
    pub(super) fn grouped(&mut self, grouped: Grouped) {
        let Grouped {
            started,
            answered,
            singly,
            unread,
            unproven,
            lost,
            naming,
            named,
            size,
        } = grouped;
        self.search.answered(size);
        if answered {
            self.search.in_a_row = 0;
            self.service.answered();
        }
        if let Some(named) = named {
            self.search.unnamed = !named;
        }
        if let Some((naming, alone)) = naming {
            if let (NameAnswer::Named(_), false) = (naming, alone) {
                self.line.named_in_poll(Instant::now());
            }
            self.asked_along(Some(naming), alone);
        }
        for (process, started) in started {
            self.started(process, started, std::time::Duration::ZERO);
        }
        if let Some(why) = unproven {
            return self.starts_unproven(why, &unread);
        }
        self.search.singly.extend(&singly);
        self.start_again(&singly, true);
        self.start_again(&unread, true);
        if let Some(lost) = lost {
            self.group_lost(lost);
        }
    }

    /// A group's request went unanswered: on a silent device its points wait
    /// for the device, and otherwise they are searched.
    fn group_lost(&mut self, lost: Lost) {
        self.line.doubt();
        self.missed(&lost.asked, lost.at);
        if lost.rode {
            self.line.name.missed = Some(lost.at);
        }
        if let Some(why) = lost.probed.end.unproven() {
            return self.starts_unproven(why, &lost.asked);
        }
        let there = self.take_probes(lost.probed);
        let left = self.start_again(&lost.asked, there != Some(true));
        match there {
            Some(true) => {}
            Some(false) => return self.went_silent(&lost.error.to_string()),
            // The client failed the probe: each start finds out by itself.
            None => return self.search.singly.extend(&left),
        }
        let all = left.len() == lost.asked.len();
        let mut group = Group {
            at: lost.at,
            size: all.then_some(lost.size),
            answered: 0,
            rode: lost.rode,
            first: left.into_iter().collect(),
            second: BTreeMap::new(),
        };
        if lost.asked.len() > 1 {
            self.search.in_a_row = self.search.in_a_row.saturating_add(1);
        } else {
            // Asked alone, as its answer with others was too large: that was
            // its first round.
            group.size = None;
            let first = std::mem::take(&mut group.first).into_iter();
            let once = Once {
                at: lost.at,
                whole: lost.by_rpm,
                answered: 0,
            };
            group.second = first.map(|process| (process, once)).collect();
        }
        if !(group.first.is_empty() && group.second.is_empty()) {
            self.search.groups.push(group);
        }
        self.inner.client.batch_lost(&self.address);
        self.search_begins();
        self.proof_serves();
        self.line.start_lost(self.one_ask(), true);
    }

    /// The points of `processes` wait for their start again: before all other
    /// starts if `ahead`, and else behind them. Those that do; one dropped
    /// meanwhile is done.
    fn start_again(&mut self, processes: &[u32], ahead: bool) -> Vec<u32> {
        let mut waiting = Vec::with_capacity(processes.len());
        for process in processes {
            let Some(row) = self.rows.get_mut(process) else {
                continue;
            };
            if row.removing || row.shared.is_stopped() {
                let row = self.rows.remove(process).expect("looked up above");
                self.cancel(row, None);
                continue;
            }
            row.mode = Mode::Queued;
            waiting.push(*process);
        }
        let starts = waiting.iter().map(|process| Op::Start(*process));
        match ahead {
            true => starts.rev().for_each(|start| self.ops.push_front(start)),
            false => self.ops.extend(starts),
        }
        waiting
    }

    /// The point of `process` went unanswered in the first round of its
    /// group's search, the device being there: the second is next.
    /// What was lost was asked for as `once` says.
    pub(super) fn asked_once(&mut self, process: u32, once: Once) {
        let groups = &mut self.search.groups;
        let Some(group) = groups.iter_mut().find(|g| g.first.contains(&process)) else {
            return;
        };
        group.second.insert(process, once);
        self.start_again(&[process], false);
        self.first_asked(process);
        if once.whole {
            self.service.in_vain(process);
        }
        self.first_lost(process);
        self.line.start_lost(self.one_ask(), true);
    }

    /// The point of `process` is settled, or gone, whether or not it was
    /// searched for: it `answered` alone, all it reads, or not.
    pub(super) fn searched(&mut self, process: u32, answered: bool) {
        self.search.singly.remove(&process);
        let groups = &mut self.search.groups;
        let of =
            |group: &Group| group.first.contains(&process) || group.second.contains_key(&process);
        let Some(group) = groups.iter_mut().find(|group| of(group)) else {
            return;
        };
        group.size = group.size.filter(|_| answered);
        group.second.remove(&process);
        self.first_asked(process);
    }

    /// The point of `process` is out of the first round of its group, if it
    /// was in it. The second goes to the end of the queue once the first is
    /// over, and with that the group is.
    fn first_asked(&mut self, process: u32) {
        let mut over = Vec::new();
        for group in &mut self.search.groups {
            if group.first.remove(&process) && group.first.is_empty() {
                over.extend(group.second.keys());
            }
        }
        if !over.is_empty() {
            let second = |op: &Op| matches!(op, Op::Start(process) if over.contains(process));
            let ops = std::mem::take(&mut self.ops);
            let (back, rest): (VecDeque<Op>, _) = ops.into_iter().partition(second);
            self.ops = rest;
            self.ops.extend(back);
        }
        // The question may be why, if it wasn't answered since and no group
        // without it is lost too.
        let without = self.search.groups.iter().any(|group| !group.rode);
        let unnamed = self.line.name_doubtful().is_some() && !without;
        let done = |group: &Group| group.first.is_empty() && group.second.is_empty();
        let missed: Vec<_> = self
            .search
            .groups
            .iter()
            .filter(|g| done(g))
            .filter(|g| !(g.rode && unnamed))
            .filter_map(|g| Some(((g.size?, g.answered), g.at)))
            .collect();
        self.search.groups.retain(|group| !done(group));
        for ((size, since), at) in missed {
            // The device is known since to take less: a request that large is
            // no news.
            if size <= self.inner.client.batch_room(&self.address).batch {
                self.batch_missed((size, since), at);
            }
        }
    }

    /// The points of the search that no longer wait for their start leave it:
    /// they were given up, say.
    pub(super) fn search_left(&mut self) {
        let points = self.search.points().into_iter();
        for process in points.chain(self.search.singly.clone()) {
            let row = self.rows.get(&process);
            if !row.is_some_and(|row| matches!(row.mode, Mode::Queued)) {
                self.searched(process, false);
            }
        }
        if self
            .search
            .groups
            .iter()
            .all(|group| group.first.is_empty())
        {
            self.search.in_a_row = 0;
        }
    }

    /// Whether the starts wait for a poll that is due, as a group is searched:
    /// its points are asked for one by one, so a slow device's would hold the
    /// poll up for long, though each was answered.
    pub(super) fn search_waits(&self) -> bool {
        !self.search.is_over() && self.reads_any() && self.poll_next(Instant::now()).is_none()
    }

    /// Whether `op` may go now, for the search: two groups in a row having
    /// gone unanswered, a start only if it is of their first rounds.
    pub(super) fn has_turn(&self, op: &Op) -> bool {
        match op {
            Op::Start(process) if self.search.in_a_row > 1 => {
                let first = self.search.round(*process) == Some(Round::First);
                first || self.service.goes_first(*process)
            }
            _ => true,
        }
    }
}
