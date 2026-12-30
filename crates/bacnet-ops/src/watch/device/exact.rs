//! The scheduler of the points that name their device's instance with its
//! address ([`Binding::Exactly`], #3234).
//!
//! It is one of its own for that instance ([`place`](super::super::place)),
//! and does all a scheduler does but ask which device answers, look for it
//! elsewhere or take another name for it. In place of that each answer comes
//! with a proof, and what becomes of the points is here, by the last one:
//!
//! | The proof | The points |
//! |---|---|
//! | holds | go on; those given up start again, and so do those whose start had none |
//! | is refuted: another device is there | all of them are given up together as [`Why::Replaced`], unreachable and with no value. What waits for the device is dropped, cancels too: it isn't there to take them |
//! | is unclear | those a poll or a start asked for in vain are unreachable as [`Why::Unconfirmed`], with the last value that was proven, and polled. Subscribed ones stay as they are, a check read of theirs counted as failed. While the points are given up it changes nothing |
//! | goes unanswered | the instance is silent ([`presence`](super::presence)): the proof is every probe. Given up, they stay so |
//!
//! **Given up**, the instance is probed as a silent one is: one proof after
//! each wait of [`WatchOptions::poll_backoff`], from the first, for all its
//! points. An I-Am at the address, whichever device it names, brings the next
//! forward, at the pace of the questions which device answers ([`Pace`]).
//! `found` is what the other device names itself, asked once. Where several
//! instances at an address are silent or given up, their probes go one at a
//! time, the one that waits longest first ([`Device::probe_turn`]).
//!
//! **What a device says of a subscription** has no proof. So the proof goes
//! alone, before anything else does ([`Device::proof_due`]), and what waits
//! for it counts once one that was asked for since holds, a poll's as well,
//! one for all of them:
//!
//! - a refused renewal: the point's subscription is over then. It is as well
//!   if the proof goes unanswered, as one whose renewal does;
//! - a notification that names another sender: the points are polled then
//!   ([`Why::ForeignSender`]), and subscribed again after a wait. They are
//!   shown as polled until a notification names the instance ([`Trial`]).
//!   The first other sender has the proof go at once and the next at the pace
//!   of [`Pace`], as the polls and starts bring one too;
//! - an accepted renewal, which another device may accept as well
//!   ([`Renewals`]). The proof is left to the next poll then, if one is due
//!   soon ([`Device::left_to_poll`]).
//!
//! An answer to a cancel, or to a point asked alone, says only that something
//! is there. The renewals that wait since one went unanswered ([`Doubt`]) go
//! for that, as they do for an answer with a proof or an unclear one: each
//! asks for no more than an answer. While the instance is silent only a probe
//! ends it, or a renewal that is answered after it waited for as long as it
//! may (#3241). Nothing another scheduler asked for does, nor a notification
//! or an I-Am.
//!
//! **Not caught:** by ReadProperty, a device that is exchanged and exchanged
//! back within one poll, as the proof goes before and after its reads.
//!
//! [`Doubt`]: crate::limits::Doubt
//! [`Binding::Exactly`]: super::super::Binding::Exactly
//! [`WatchOptions::poll_backoff`]: super::super::hub::WatchOptions::poll_backoff

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use tokio::time::Instant;

use super::super::jobs::{IDENTITY_ROW, Outcome, Started};
use super::super::options::Backoff;
use super::super::place::Place;
use super::super::shared::FirstSample;
use super::super::slot::{Notes, Turn};
use super::super::support::NameAnswer;
use super::super::{ToldBy, Why};
use super::alone::Purpose;
use super::identity::given_up_for;
use super::moves::give_up;
use super::pace::Pace;
use super::presence::HOUR;
use super::starts::{may_hold, refusal};
use super::{Device, Mode, Op, Row};
use crate::client::batch::isolate::{Ask, Probes};
use crate::client::batch::proof::{Proof, Unproven};
use crate::client::{failed_locally, unreachable};

/// What a scheduler knows of the instance its points name.
pub(super) struct Exact {
    instance: u32,
    proof: Proof,
    /// Another device answers at the address: the instance it names itself,
    /// if it does.
    replaced: Option<Option<u32>>,
    /// The number of the scheduler's last job.
    job: u64,
    /// That of the last one in which a proof held.
    held: u64,
    /// The proof is to go alone, unless one held in a job after that one.
    wanted: Option<u64>,
    /// The client failed the last that went alone: it goes again then.
    again: Option<Instant>,
    /// The sender a notification named in place of the device, and the last
    /// job as the first of them came.
    foreign: Option<(u32, u64)>,
    /// The wait its points are polled for, as the device named another sender,
    /// and when it ends or ended.
    misnamed: Option<(Instant, Duration)>,
    /// The points that subscribed again after that.
    trials: BTreeMap<u32, Trial>,
    /// The points whose renewals were refused, each with the last job then.
    refused: BTreeMap<u32, u64>,
    renewals: Renewals,
    /// When the scheduler last looked at the renewals.
    looked: Instant,
    /// The points whose start had no proof.
    unstarted: BTreeSet<u32>,
    /// The pace of the proofs for a foreign sender.
    asks: Pace,
    /// That of those for an announcement, and whether one waits for its turn.
    cues: Pace,
    cued: bool,
    /// The silent instance said that it is back since its last probe went: by
    /// an I-Am, a notification or the notice of a restart.
    back: bool,
    /// The place of its probe among those at the address, while that waits.
    turn: Option<Turn>,
}

/// A subscription of a point whose device named another sender before. It may
/// do so again, for good if that is its habit: so the point is shown as
/// polled, for [`Why::ForeignSender`], until a notification names the
/// instance, for any of its points. If the device sends none, that is until
/// one APDU timeout is over, as nothing polls the point.
#[derive(Debug, Clone, Copy)]
struct Trial {
    /// When the point's start went: a notification since may be of this
    /// subscription, and may come before the answer to it.
    went: Instant,
    ends: Instant,
}

/// A renewal the device accepted.
#[derive(Debug, Clone, Copy)]
struct Renewal {
    /// The scheduler's last look before it, one tick (250 ms) earlier at the
    /// most. So a notification that came just before it counts as one sent
    /// for it: the proof doesn't go for it then, and an exchange in that time
    /// shows with the next renewal.
    since: Instant,
    /// The scheduler's last job as it did.
    job: u64,
    /// When whatever has to follow it is late.
    late: Instant,
}

/// The renewals a device accepted, for the one proof that goes for them.
///
/// Another device may accept them as well. But a device sends a notification
/// after each (Clause 13.14.2), and that names its sender. So the proof goes
/// alone only if, one APDU timeout after an accepted renewal, neither has
/// come since that: a notification that names the instance, for any of its
/// points, or a proof that held. After such a proof the next goes no sooner
/// than a lifetime less the renewal margin later. That is one request for an
/// instance and lifetime at most, however its renewals are spread, and none
/// for a device that notifies as it has to. The time counts from when it held,
/// as it may wait for its place at a request rate for long (#3241).
///
/// It is owed until then: left to a poll ([`Device::left_to_poll`]), it goes
/// alone after all if that poll doesn't come in time or its proof doesn't
/// hold.
#[derive(Debug, Default)]
struct Renewals {
    /// Those not late yet, in order: one a tick at most, and so no more than
    /// there are ticks in an APDU timeout.
    fresh: VecDeque<Renewal>,
    /// The last that is. What came since that came since all before it too.
    late: Option<Renewal>,
    /// No proof goes for one before then.
    next: Option<Instant>,
    /// When the proof was to go that is left to a poll since.
    left: Option<Instant>,
    /// The last that went for one hasn't held yet.
    out: bool,
}

impl Renewals {
    /// Some were `accepted`, or none, by `now`.
    fn look(&mut self, accepted: Option<Renewal>, now: Instant) {
        self.fresh.extend(accepted);
        while let Some(renewal) = self.fresh.pop_front_if(|renewal| renewal.late <= now) {
            self.late = Some(renewal);
        }
    }

    /// Whether the proof is to go for them at `now`, the device last having
    /// been `named` then, and proven in the job `held`.
    fn proof_due(&mut self, (named, held): (Option<Instant>, u64), now: Instant) -> bool {
        let told = |renewal: &mut Renewal| {
            named.is_some_and(|named| named >= renewal.since) || held > renewal.job
        };
        if self.late.take_if(told).is_some() {
            self.left = None;
        }
        self.late.is_some() && self.next.is_none_or(|next| next <= now)
    }

    /// Whether that one, due at `now`, is left to a poll that is due at
    /// `poll`: for no longer than `most`, however often that is put off.
    fn left_to(&mut self, poll: Instant, now: Instant, most: Duration) -> bool {
        poll <= *self.left.get_or_insert(now) + most
    }

    /// It goes alone at `now`. The next goes no sooner than after `apart`.
    fn proof_goes(&mut self, now: Instant, apart: Duration) {
        (self.late, self.left) = (None, None);
        self.next = Some(now + apart);
        self.out = true;
    }

    /// A proof held at `now`: that one, if it is out. One that is owed still,
    /// for a renewal accepted meanwhile, is left to a poll from here on.
    fn held(&mut self, now: Instant, apart: Duration) {
        self.left = None;
        if std::mem::take(&mut self.out) {
            self.next = Some(now + apart);
        }
    }
}

impl Exact {
    /// For points that name `instance`; `None` if that proves nothing.
    pub(super) fn of(instance: u32) -> Option<Self> {
        Some(Self {
            instance,
            proof: Proof::of(instance)?,
            replaced: None,
            job: 0,
            held: 0,
            wanted: None,
            again: None,
            foreign: None,
            misnamed: None,
            trials: BTreeMap::new(),
            refused: BTreeMap::new(),
            renewals: Renewals::default(),
            looked: Instant::now(),
            unstarted: BTreeSet::new(),
            asks: Pace::default(),
            cues: Pace::default(),
            cued: false,
            back: false,
            turn: None,
        })
    }

    /// The scheduler's next job goes: a probe that has its turn, or something
    /// else in place of one that waits for it.
    pub(super) fn job_goes(&mut self) {
        self.job += 1;
        self.turn = None;
    }

    /// Whether the refusal of the renewal of `process` counts: a proof held
    /// that was asked for since it was seen. The first time the proof is to
    /// go.
    pub(super) fn refusal_counts(&mut self, process: u32) -> bool {
        let Some(seen) = self.refused.get(&process) else {
            self.refused.insert(process, self.job);
            self.wanted = Some(self.job);
            return false;
        };
        let counts = self.held > *seen;
        if counts {
            self.refused.remove(&process);
        }
        counts
    }

    /// The question by which a device tells whether it takes
    /// ReadPropertyMultiple at all: it answered the same by ReadProperty.
    pub(super) fn service_ask(&self) -> Ask<u32> {
        let device = ObjectIdentifier::new(ObjectType::DEVICE, self.instance);
        Ask {
            key: IDENTITY_ROW,
            object: device.expect("the proof has the same instance"),
            property: (PropertyIdentifier::OBJECT_IDENTIFIER, None),
        }
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// Where the scheduler's requests go, and what their answers prove.
    pub(super) fn place(&self) -> Place {
        Place {
            address: self.address.clone(),
            proof: self.exact.as_ref().map(|exact| exact.proof),
        }
    }

    /// Whether another device answers at the address than the one its points
    /// name with it.
    pub(super) fn is_replaced(&self) -> bool {
        let exact = self.exact.as_ref();
        exact.is_some_and(|exact| exact.replaced.is_some())
    }

    /// Whether the point of `row` was given up for that, and waits for its
    /// device.
    pub(super) fn is_awaited(&self, row: &Row) -> bool {
        let exact = self.exact.as_ref().filter(|exact| exact.replaced.is_some());
        exact.is_some_and(|exact| given_up_for(row, exact.instance))
    }

    /// Whether any point was, and does.
    pub(super) fn waits_for_device(&self) -> bool {
        self.rows.values().any(|row| self.is_awaited(row))
    }

    /// What tells whether the device is there, for one whose points name it:
    /// the proof, `count` times.
    pub(super) fn proofs(&self, count: u8, in_full: bool) -> Option<Probes<u32>> {
        self.exact.as_ref()?;
        let tries = self.line.tries.clone();
        Some(Probes::of_the_proof(usize::from(count), in_full, tries))
    }

    /// The next probe of a silent instance, which is to go with every attempt
    /// the client's settings allow, or not, by its number.
    ///
    /// That is for one alone at its address. While another scheduler is there,
    /// for another instance or for the points of the address alone, its
    /// requests wait for this one at the device's gate. So it goes as often as
    /// the instance's requests had to be when it last answered, which is once
    /// for nearly every device, and with every attempt once an hour: a device
    /// that got slower in its silence than one timeout is found by that. The
    /// schedulers of a hub with other settings, on the same client, aren't
    /// seen.
    pub(super) fn silent_proof(&self, in_full: bool) -> Option<Probes<u32>> {
        self.exact.as_ref()?;
        let in_full = match self.is_alone_there() {
            true => in_full,
            false => self.line.hourly.is_some_and(|at| at <= Instant::now()),
        };
        self.proofs(1, in_full)
    }

    /// The probe with every attempt goes as its hour is over, and not after
    /// the wait that is on then.
    pub(super) fn probe_hourly(&mut self) {
        if self.exact.is_some() && !self.is_alone_there() {
            self.line.by_the_hour(Instant::now());
        }
    }

    /// The turn of a silent device's next probe, which is to go `now`. `None`
    /// for an instance while another's there is out, or waits for longer
    /// ([`Turn`]): then this asks again at the next tick.
    ///
    /// The device's gate is first come, first served. An I-Am at the address
    /// brings the probes of all its silent instances forward, and a request
    /// for one that answers would wait for each of them there. So one is out
    /// at a time. From about ten instances on their probes take longer than
    /// the waits between them, and one is due at any time: the order gives
    /// each its turn. One that said it is back goes before those that say
    /// nothing. Behind a router the path has an order of its own
    /// ([`contact`](crate::client::contact)).
    pub(super) fn probe_turn(&mut self, now: Instant) -> Option<Option<Turn>> {
        let exact = self.exact.as_mut().filter(|_| self.address.is_local());
        let Some(exact) = exact else {
            return Some(None);
        };
        let since = self.line.waited().unwrap_or(now);
        let turn = exact.turn.take().unwrap_or_else(|| Turn::of(&self.slot));
        let comes = {
            let table = self.inner.registry.table();
            turn.comes(table.exact_at(&self.address), since, exact.back)
        };
        if !comes {
            exact.turn = Some(turn);
            return None;
        }
        exact.back = false;
        Some(Some(turn))
    }

    /// No probe of a silent instance is to go now.
    pub(super) fn no_turn(&mut self) {
        if let Some(exact) = &mut self.exact {
            exact.turn = None;
        }
    }

    /// Whether the hub has no other scheduler at the address.
    pub(super) fn is_alone_there(&self) -> bool {
        let table = self.inner.registry.table();
        let exact = table.exact_at(&self.address).count();
        exact + usize::from(table.devices.contains_key(&self.address)) <= 1
    }

    /// Whether the proof is to go alone at `now`, the device being there for
    /// all that is known.
    pub(super) fn proof_due(&mut self, now: Instant) -> bool {
        let apart = self.renewals_apart();
        let named = self.slot.last_named();
        let Some(exact) = &mut self.exact else {
            return false;
        };
        let wanted = exact.wanted.is_some_and(|seen| exact.held <= seen);
        let renewed = exact.renewals.proof_due((named, exact.held), now);
        let alone = renewed && !self.left_to_poll(now);
        if let Some(exact) = self.exact.as_mut().filter(|_| alone) {
            exact.renewals.proof_goes(now, apart);
        }
        alone || wanted
    }

    /// Whether the proof that is due at `now` for renewals is left to the next
    /// poll, which has it too: if that is due within the time of one request
    /// with every attempt, and reads any point or check by then. Beside
    /// others at its address each of the two may wait for a silent one's
    /// longest probe, and a poll after a proof for two of them.
    fn left_to_poll(&mut self, now: Instant) -> bool {
        let poll = self.next_poll(now);
        let most = self.inner.client.request_budget();
        let exact = self.exact.as_mut().zip(poll);
        exact.is_some_and(|(exact, poll)| exact.renewals.left_to(poll, now, most))
    }

    /// How long after an answer a subscription is renewed.
    fn renewals_apart(&self) -> Duration {
        let options = &self.inner.options;
        options.lifetime.duration() - options.renewal_margin
    }

    /// The client failed the proof that went alone.
    pub(super) fn proof_failed(&mut self) {
        let wait = self.inner.options.poll_backoff.first;
        if let Some(exact) = &mut self.exact {
            exact.wanted = None;
            exact.again = Some(Instant::now() + wait);
        }
    }

    /// A device answered, and didn't prove to be the points'.
    pub(super) fn judged(&mut self, why: Unproven) {
        match why {
            Unproven::Refuted => self.refuted(),
            Unproven::Unclear => self.unclear(),
        }
    }

    /// The proof held in the job that ended.
    pub(super) fn proven(&mut self) {
        let apart = self.renewals_apart();
        let Some(exact) = &mut self.exact else {
            return;
        };
        exact.held = exact.job;
        exact.renewals.held(Instant::now(), apart);
        (exact.wanted, exact.again) = (exact.wanted.filter(|seen| *seen >= exact.held), None);
        let (instance, was) = (exact.instance, exact.replaced.take());
        let unstarted = std::mem::take(&mut exact.unstarted);
        let held = exact.held;
        let foreign = exact.foreign.take_if(|(_, seen)| *seen < held);
        if was.is_some() {
            exact.cued = false;
            // What the other one names itself is no news any more.
            self.ops.retain(|op| !matches!(op, Op::Other));
            if self.revive(instance) {
                tracing::info!(
                    "device {instance} answers at {} again; its watches start again",
                    self.address
                );
            }
        }
        for process in unstarted {
            let row = self.rows.get_mut(&process);
            if let Some(row) = row.filter(|row| matches!(row.mode, Mode::Polled) && !row.removing) {
                row.mode = Mode::Queued;
                self.ops.push_back(Op::Start(process));
            }
        }
        if let Some((sender, _)) = foreign {
            let again = self.misnamed();
            self.poll_instead(instance, sender, again);
        }
    }

    /// The device proved to be the points', after a notification from there
    /// named another sender: when they subscribe again, and the wait until
    /// then.
    ///
    /// That needn't be the device's own habit. Another one may have sent it
    /// and be gone, as the proof waits for its turn or was lost. So the
    /// points are polled for the first wait of [`WatchOptions::retry_cov`],
    /// and for twice as long each time, up to an hour, or to that backoff's
    /// longest if it is longer: a device that does name another sender costs
    /// one subscription and one cancel for each such wait and point. The
    /// first wait is next once a notification has named the instance. The
    /// points share the wait, whenever each subscribed.
    ///
    /// [`WatchOptions::retry_cov`]: super::super::hub::WatchOptions::retry_cov
    fn misnamed(&mut self) -> Option<(Instant, Duration)> {
        let retry_cov = self.inner.options.retry_cov;
        let waits = Backoff {
            longest: retry_cov.longest.max(HOUR),
            ..retry_cov
        };
        let (now, named) = (Instant::now(), self.slot.last_named());
        let exact = self.exact.as_mut()?;
        let known = exact.misnamed;
        let unnamed =
            |(until, wait): &(Instant, Duration)| named.is_none_or(|named| named < *until - *wait);
        exact.misnamed = known.filter(|(until, _)| *until > now).or_else(|| {
            let last = known.filter(unnamed);
            let wait = waits.next(last.map_or(Duration::ZERO, |(_, wait)| wait));
            Some((now + wait, wait))
        });
        exact.misnamed
    }

    /// The point of `process` subscribed, its start having gone at `went`:
    /// its note if that is a [`Trial`], for which it is shown as polled.
    pub(super) fn tries(&mut self, process: u32, went: Instant) -> Option<String> {
        let exact = self.exact.as_mut()?;
        let note = self.rows.get(&process)?.shared.misnamed(&self.address)?;
        let ends = Instant::now() + self.inner.client.low_level().apdu_timeout();
        exact.trials.insert(process, Trial { went, ends });
        Some(note)
    }

    /// The points of the trials that are `over` are shown as subscribed, but
    /// those that aren't any more.
    fn tried(&mut self, over: impl Fn(&Trial) -> bool) {
        let Some(exact) = &mut self.exact else {
            return;
        };
        let seq = &self.inner.registry.seq;
        for (process, _) in exact.trials.extract_if(.., |_, trial| over(trial)) {
            let row = self.rows.get(&process);
            if let Some(row) = row.filter(|row| matches!(row.mode, Mode::Cov(..))) {
                row.shared.subscribed(seq);
            }
        }
    }

    /// All trials are over, as nothing more is found out by them: the device
    /// turns silent, or doesn't say which it is.
    pub(super) fn trials_end(&mut self) {
        self.tried(|_| true);
    }

    /// Another device answers at the address: every point is given up for
    /// that, and what waits for the device is dropped.
    fn refuted(&mut self) {
        let Some(exact) = &mut self.exact else {
            return;
        };
        let backoff = self.inner.options.poll_backoff;
        let first = exact.replaced.is_none();
        // Whatever announced itself before, and also while this proof was out:
        // that may be older than the answer or newer, and nothing says which.
        // If it was the points' device, the next proof finds it, one wait
        // later at the most. A proof for a call leaves that as it was.
        let cued = std::mem::take(&mut exact.cued);
        if self.line.replaced(backoff, Instant::now(), first) {
            exact.cued = cued;
            return;
        }
        if !first {
            return;
        }
        exact.replaced = Some(None);
        exact.refused.clear();
        exact.unstarted.clear();
        exact.trials.clear();
        (exact.foreign, exact.wanted, exact.again) = (None, None, None);
        tracing::info!(
            "another device answers at {} now, not device {}; its watches stop until that is back",
            self.address,
            exact.instance
        );
        self.search.forget();
        self.service.forget();
        self.checking = None;
        // Not to another device: they lapse where they are.
        self.drop_cancels();
        self.ops.clear();
        self.restarts.given_up(true);
        let processes: Vec<u32> = self.rows.keys().copied().collect();
        for process in processes {
            self.give_up_replaced(process);
        }
        self.ops.push_back(Op::Other);
    }

    /// The point of `process` is given up, as another device answers there.
    pub(super) fn give_up_replaced(&mut self, process: u32) {
        let (Some(exact), Some(row)) = (&self.exact, self.rows.get_mut(&process)) else {
            return;
        };
        let (at, watched, found) = (&self.address, exact.instance, exact.replaced.flatten());
        let note = match found {
            Some(found) => format!(
                "device {found} answers at {at} now, not device {watched}; \
                 nothing from there is taken as this point's"
            ),
            None => format!(
                "another device answers at {at} now, not device {watched}, and which one isn't \
                 known; nothing from there is taken as this point's"
            ),
        };
        // No start of it runs any more: one that leaves does so as any other.
        row.removing = false;
        let why = Why::Replaced { watched, found };
        let seq = &self.inner.registry.seq;
        give_up(row, (why, note), seq, watched, &mut self.lingering);
    }

    /// What the device that answers in place of the points' said, asked which
    /// it is.
    pub(super) fn other_named(&mut self, asked: NameAnswer) {
        let exact = self.exact.as_mut().filter(|exact| exact.replaced.is_some());
        let (Some(exact), Some(found)) = (exact, asked.instance()) else {
            return;
        };
        let instance = exact.instance;
        if found == instance {
            // It is back meanwhile, or two devices are there: the proof says.
            return self.cue();
        }
        exact.replaced = Some(Some(found));
        let rows = self.rows.iter();
        let given_up = rows.filter(|(_, row)| given_up_for(row, instance));
        let processes: Vec<u32> = given_up.map(|(process, _)| *process).collect();
        for process in processes {
            self.give_up_replaced(process);
        }
    }

    /// A device answered, and didn't say whether it is the points'.
    fn unclear(&mut self) {
        if self.is_replaced() {
            let backoff = self.inner.options.poll_backoff;
            self.line.replaced(backoff, Instant::now(), false);
            return;
        }
        self.there();
        let wait = self.inner.options.retry_cov.first;
        let Some(exact) = &mut self.exact else {
            return;
        };
        (exact.wanted, exact.again) = (None, None);
        let refused = std::mem::take(&mut exact.refused);
        self.trials_end();
        // Whoever refused them, they are over: the polls find out who is
        // there.
        for process in refused.into_keys() {
            let Some(row) = self.rows.get_mut(&process) else {
                continue;
            };
            let Mode::Cov(managed, _) = &row.mode else {
                continue;
            };
            let why = Why::Lapsed(super::renewal_failure(managed));
            row.mode = Mode::Polled;
            self.lingering.lapses(process);
            row.resubscribe = Some((Instant::now() + wait, wait));
            self.unconfirmed_exact(process, Some(why));
        }
    }

    /// The device didn't say whether it is that of the point of `process`,
    /// which is polled, for `why` if that is new.
    pub(super) fn unconfirmed_exact(&mut self, process: u32, why: Option<Why>) {
        let (Some(row), Some(exact)) = (self.rows.get_mut(&process), &self.exact) else {
            return;
        };
        // It goes first in the next poll.
        row.alone.first = true;
        let note = format!(
            "the device at {} didn't say whether it is device {}; it is asked again with the \
             next poll",
            self.address, exact.instance
        );
        let seq = &self.inner.registry.seq;
        row.shared.unconfirmed(seq, why, &note);
    }

    /// The start of `process` ended with a device's answer that didn't prove
    /// it to be the point's: `started` has the values that did before.
    pub(super) fn start_unproven(&mut self, process: u32, why: Unproven, started: Started) {
        if started.asked_again || may_hold(&started.outcome) {
            self.lingering.lapses(process);
        }
        self.judged(why);
        if !self.is_replaced() {
            self.start_unclear(process, Some(started));
        }
    }

    /// The starts of several points ended so, with no value for any.
    pub(super) fn starts_unproven(&mut self, why: Unproven, processes: &[u32]) {
        self.judged(why);
        if !self.is_replaced() {
            for process in processes {
                self.start_unclear(*process, None);
            }
        }
    }

    /// The device didn't say whether it is that of the point of `process`,
    /// which started, as `started` says: it is polled, and starts again once
    /// a proof holds, or as one whose subscription has no answer.
    fn start_unclear(&mut self, process: u32, started: Option<Started>) {
        self.searched(process, false);
        let (every, retry_cov) = {
            let options = &self.inner.options;
            (options.poll_every, options.retry_cov)
        };
        let Some(row) = self.rows.get_mut(&process) else {
            return;
        };
        if row.removing || row.shared.is_stopped() {
            let row = self.rows.remove(&process).expect("looked up above");
            return self.cancel(row, None);
        }
        let now = Instant::now();
        row.mode = Mode::Polled;
        row.capped = false;
        let wait = retry_cov.next(row.resubscribe.map_or(Duration::ZERO, |(_, wait)| wait));
        row.resubscribe = Some((now + wait, wait));
        let mut why = None;
        if let Some(started) = started
            && let (Some(Ok(rows)), Some(read_at)) = (started.first, started.read_at)
        {
            // Read before that, with a proof.
            row.alone.answered = Some(read_at.0);
            let shared = Arc::clone(&row.shared);
            shared.lock().reference.measured(started.increment);
            let _first_sample = FirstSample {
                shared: &shared,
                values: Some(Ok(rows.clone())),
                read_at,
            };
            let seq = &self.inner.registry.seq;
            shared.read(seq, rows, false, Some(read_at.0), read_at);
            if let Outcome::Asked(Err(error)) = &started.outcome {
                why = Some(refusal(&shared, error));
            }
        }
        if let Some(exact) = &mut self.exact {
            exact.unstarted.insert(process);
        }
        // The answer stands in for a poll.
        self.schedule.read_first(now, every);
        self.unconfirmed_exact(process, why);
    }

    /// Something answered for the point of `process`, asked alone at `at` for
    /// `purpose` with no proof. So its value isn't taken: the point goes back
    /// among the others, and its value comes with theirs.
    pub(super) fn heard_alone(&mut self, purpose: Purpose, process: u32, at: Instant) {
        let now = Instant::now();
        let needed = self.line.tries.needed();
        // The other renewals wait no longer, as for any answer.
        self.line.renewal_doubt.ends();
        let Some(row) = self.rows.get_mut(&process) else {
            return;
        };
        match purpose {
            Purpose::Proof => row.alone.proven(),
            Purpose::Mute(property) => row.alone.speaks(property),
            Purpose::Object => {
                let starts = matches!(row.mode, Mode::Polled);
                if starts {
                    row.alone.needed = Some(needed);
                }
                self.point_answered(process, now);
                if starts {
                    self.line.start_again(now - at);
                }
            }
            Purpose::Name => {}
        }
    }

    /// Take in what the receiver noted at the address.
    pub(super) fn heard_exact(&mut self, notes: Notes) {
        let now = Instant::now();
        let subscribed = |row: &Row| matches!(row.mode, Mode::Cov(..) | Mode::Starting);
        let any = self.rows.values().any(subscribed);
        let cap = self.lifetime();
        let Some(exact) = &mut self.exact else {
            return;
        };
        if let Some(sender) = notes.senders.last().filter(|_| any) {
            // From the first of them on, or a proof would never be new.
            let seen = exact.foreign.map_or(exact.job, |(_, seen)| seen);
            exact.foreign = Some((*sender, seen));
            exact.foreign_turn(now, cap);
        }
        let instance = exact.instance;
        let restarted = notes.restart == Some(instance);
        let mut announced = notes.announced.iter();
        let announced = announced.any(|(found, fresh)| *fresh && *found == instance);
        let says = match (restarted, announced) {
            (true, _) => Some(ToldBy::RestartNotification),
            (_, true) => Some(ToldBy::IAm),
            _ => None,
        };
        if self.line.is_silent() {
            exact.back |= says.is_some();
            if !notes.announced.is_empty() || notes.missed || restarted {
                self.cue();
            }
            return;
        }
        if let Some(told_by) = says {
            self.restart_cue(instance, told_by);
        }
    }

    /// Something at the address announced itself while the points' device
    /// isn't there: the next proof goes now, or in its turn.
    fn cue(&mut self) {
        let (now, cap) = (Instant::now(), self.lifetime());
        let Some(exact) = &mut self.exact else {
            return;
        };
        exact.cued = !exact.cues.ready(now);
        if !exact.cued {
            exact.cues.spend(now, cap);
            self.line.probe_now();
        }
    }

    /// What is due by `now`, every tick, some renewals having been `accepted`
    /// since the last, or none.
    pub(super) fn exact_due(&mut self, now: Instant, accepted: bool) {
        let silent = self.line.is_silent();
        let (cap, timeout) = (
            self.lifetime(),
            self.inner.client.low_level().apdu_timeout(),
        );
        let Some(exact) = &mut self.exact else {
            return;
        };
        let since = std::mem::replace(&mut exact.looked, now);
        let named = self.slot.last_named();
        exact.back = silent && (exact.back || named.is_some_and(|at| at >= since));
        let rows = &self.rows;
        exact
            .refused
            .retain(|process, _| rows.contains_key(process));
        if silent {
            // Its next probe is the proof.
            exact.refused.clear();
            exact.again = None;
            if exact.cued && exact.cues.ready(now) {
                self.cue();
            }
            return;
        }
        let renewal = Renewal {
            since,
            job: exact.job,
            late: now + timeout,
        };
        exact.renewals.look(accepted.then_some(renewal), now);
        if exact.foreign.is_some() {
            exact.foreign_turn(now, cap);
        }
        if exact.again.take_if(|at| *at <= now).is_some() {
            exact.wanted = Some(exact.job);
        }
        // Another sender named since: its proof decides.
        if exact.foreign.is_none() {
            self.tried(|trial| trial.ends <= now || named.is_some_and(|at| at >= trial.went));
        }
    }
}

impl Exact {
    /// The proof for a foreign sender goes alone if its turn has come.
    fn foreign_turn(&mut self, now: Instant, cap: Duration) {
        if self.asks.ready(now) {
            self.asks.spend(now, cap);
            self.wanted = Some(self.job);
        }
    }
}

/// Whether `error`, a renewal's, is an answer, which refused it.
pub(super) fn refuses(error: &Error) -> bool {
    !unreachable(error) && !failed_locally(error)
}

#[cfg(test)]
mod tests;
