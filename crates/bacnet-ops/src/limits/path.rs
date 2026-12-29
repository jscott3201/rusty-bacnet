//! The path to a network behind a router: whose turn it is there (#3188),
//! and what of its time is owed (#3270).
//!
//! The client sends one confirmed request at a time to such a network, so
//! one that is out holds up those to every other device there. They wait in
//! the [`queue`](super::queue) instead, and one takes the path and its place
//! at the rates in one step: waiting in the client, each would have its
//! place already, and all of them would leave at once as the path gets free.
//!
//! **Who goes next** ([`Rank`]), and what each waits for at the most, after
//! the request that is out and as far as the rates go:
//!
//! 1. What a unit that has begun still sends goes before all others. They
//!    wait for it, but one goes in each pause that it leaves.
//! 2. New units, the application's own requests and those a watch hub sends
//!    for its watches go **in turn**: of the kinds that wait, the one whose
//!    last request is longest ago, and in a kind the one that came first.
//!    So each waits for one request of both other kinds, for itself and for
//!    each of its own kind that came before it. Where nothing went yet a
//!    unit is before an own one, and that before a watch's: a person or a
//!    routine may wait for it, and a watch can do with an older value. An
//!    own one stays before a watch's that came after the last own one had
//!    ended, as nothing was owed to that.
//! 3. **The time a unit had the path is owed to the others that wait there.**
//!    The next unit goes once they have had it for as long, and one of each
//!    kind at least. So long units leave them half of the path's time, as
//!    short ones do.
//! 4. After an own request or a watch's that was out for [`UNANSWERED`] a
//!    unit is next, nothing is owed any more, and then goes the kind that
//!    was put off for it. So a unit waits for one unanswered request at the
//!    most, and the others for a second unit where such requests go
//!    unanswered. A unit's own puts nobody off, or units to a silent device
//!    would stop the others.
//! 5. In the watches' turn those to devices that answer ([`Rank::Watch`])
//!    and those for what may not answer, once **due**, go in turn as well.
//!    So a poll of a device that answers waits for one such ask, for itself
//!    and for each poll that came before it. That is one in all as long as no
//!    application uses the path, as one becomes due at a time. Beside own
//!    requests that keep such asks from their devices several can be due.
//! 6. Of those that are due, one to a device in doubt ([`Rank::Doubt`]) and
//!    one for what is known not to answer ([`Rank::Silent`]) go in turn, one
//!    in doubt first where neither went. So one in doubt waits for one
//!    silent ask, for itself and for each in doubt that came before it, and
//!    not for every silent one that did. And a device that keeps losing
//!    answers leaves the silent ones every second turn.
//!
//! So neither a scan, nor a routine whose units follow each other without a
//! pause, nor any number of silent devices stops the others.
//!
//! **One for what may not answer is due after a wait**, [`QUIET`] times as
//! long as the last such one was out: together they take a quarter of the
//! path's time at the most, however many there are. One in doubt goes before
//! that if nobody else waits. A request to a device that answered until then
//! begins such a wait too, as it goes unanswered, if none is on. It makes
//! none longer, nor does one that waited for none: a device that loses an
//! answer now and then would keep the silent ones from being asked. The
//! application's own requests and units neither begin one nor wait for one.
//!
//! **One wait makes one due.** Such a request waits without its device's
//! gate, and may have to wait for that behind others once it is due. It stays
//! due, as an application that reads the device without a pause would keep it
//! out for good otherwise. But the wait of the others begins again as soon as
//! it is due, and not as it goes: else all whose gates an application has
//! would be due at once, and go in a row later. If it goes in that wait, the
//! others wait [`QUIET`] times as long as it was out, and if it goes in a
//! later one, that is added to what is left. One that nobody polls, or whose
//! gate never comes, holds up the others for one wait: three times as long as
//! the last that went unanswered was out. One that is dropped doesn't.
//!
//! **A unit waits for one timeout of a hub's request at the most** if it was
//! there as that went: the hub sends one that may go more often than its
//! device needs no more often than that while a unit waits
//! ([`Turn::unit_waits`](super::Turn::unit_waits)). An own request may be
//! sent as often as its caller has it.
//!
//! **An own request to a device that left its last own one unanswered gives
//! way** ([`Path::holds_back`]). After an own request that was out for some
//! time and got no answer, the next one to such a device waits for as long
//! again, while a unit or a hub's request to a device that answers waits for
//! the path. So an application that reads a silent device without a pause
//! has half of the path's time at the most, and the polls keep up beside it.
//! There is one clock for the path, and not one for each device, or several
//! such readers would undo that. The time of an ask for what may not answer
//! that goes meanwhile is added. Requests to devices that answer are never
//! held back, nor is the first one to a device that has just gone silent.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::gate::DeviceGate;
use super::renewals::Renewals;

/// A request out for so long holds up the others as an unanswered one does:
/// a unit goes next. Where a caller doesn't say what became of it
/// ([`Turn::send`](super::Turn::send)) it counts as unanswered.
pub(super) const UNANSWERED: Duration = Duration::from_secs(1);

/// How many times as long as a request to a device that may not answer took
/// the next one to such a device waits.
const QUIET: u32 = 3;

/// What a request waits as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    /// A later request of a unit that has begun: before all the others.
    Later,
    /// One more request in a turn that keeps its path: like a unit's later
    /// one at the rates.
    Keeping,
    /// The first request of a unit.
    First,
    /// A renewal of a subscription that has waited for half of its margin
    /// ([`renewals`](super::renewals)).
    Urgent,
    /// Another renewal that is due.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the client's hook for renewals uses it next")
    )]
    Renewal,
    /// Another of the application's own.
    Own,
    /// A watch hub's, to a device that answered its last one.
    Watch,
    /// [`Doubt`](Self::Doubt) once it is due.
    DoubtDue,
    /// [`Silent`](Self::Silent) once it is due.
    SilentDue,
    /// One that is no one device's and takes no path, as a Who-Is.
    Free,
    /// A watch hub's, to a device in doubt: its last one wasn't answered, or
    /// it has answered none yet.
    Doubt,
    /// A watch hub's, for what is known not to answer: a silent device, or a
    /// silent object of one that answers.
    Silent,
}

impl Rank {
    /// Those that take a place as no unit's, but for renewals, and for the
    /// ones that go in doubt before they are due.
    pub(super) const OTHERS: [Self; 5] = [
        Self::Own,
        Self::Watch,
        Self::DoubtDue,
        Self::SilentDue,
        Self::Free,
    ];

    /// Whether it takes its place as a unit's.
    pub(super) fn is_units(self) -> bool {
        self <= Self::First
    }

    pub(super) fn is_renewal(self) -> bool {
        matches!(self, Self::Urgent | Self::Renewal)
    }

    /// The kind it goes in turn as on a path; units go as [`First`](Self::First).
    pub(super) fn kind(self) -> Self {
        match self {
            Self::Later | Self::Keeping | Self::First => Self::First,
            Self::Own | Self::Free => Self::Own,
            _ => Self::Watch,
        }
    }

    /// Whether it is for what may not answer.
    fn is_doubtful(self) -> bool {
        self.is_silent() || matches!(self, Self::DoubtDue | Self::Doubt)
    }

    /// Whether it is for what is known not to.
    fn is_silent(self) -> bool {
        matches!(self, Self::SilentDue | Self::Silent)
    }

    /// Whether it waits for others like it.
    pub(super) fn waits(self) -> bool {
        self != self.due()
    }

    /// The same once it is due.
    pub(super) fn due(self) -> Self {
        match self {
            Self::Doubt => Self::DoubtDue,
            Self::Silent => Self::SilentDue,
            other => other,
        }
    }
}

/// Which of a watch's requests go next.
#[derive(Clone, Copy, Default)]
struct Among {
    /// The last that went was for what may not answer.
    doubtful_went: bool,
    /// Of those, the last that went or was due was one in doubt.
    silent_next: bool,
}

impl Among {
    /// The place of `rank` in the watches' turn, the lowest first.
    fn place(self, rank: Rank) -> usize {
        match rank.is_doubtful() {
            true => 1 + usize::from(rank.is_silent() != self.silent_next),
            false if self.doubtful_went => 0,
            false => 3,
        }
    }
}

/// Those that are no unit's and wait there as a request ends.
#[derive(Clone, Copy)]
pub(super) struct Wait {
    pub(super) own: bool,
    /// A watch's that is in line.
    pub(super) watch: bool,
    /// One for what may not answer, which isn't due.
    pub(super) asks: bool,
    pub(super) renewal: bool,
}

/// What is known of a request that went.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Note {
    /// Its caller says nothing: it counts by its time.
    Unsaid,
    /// Its caller sent nothing, as far as it says.
    Nothing,
    /// It is out.
    Out,
    /// Its device answered.
    Answered,
    /// It didn't, and its caller knows as of then.
    Unanswered(Instant),
    /// Its caller gave it up then.
    GivenUp(Instant),
}

/// The request that has the path.
pub(super) struct Out {
    /// The number of the turn it has.
    turn: u64,
    rank: Rank,
    gate: Arc<DeviceGate>,
    /// When the turn began, and when its last request went: more than one
    /// goes in a turn that keeps its path.
    since: Instant,
    gone: Instant,
    note: Note,
}

/// The path to one network, all of it under the queue's lock.
pub(super) struct Path {
    out: Option<Out>,
    /// The kinds that go in turn, the next one first; a renewal is a watch's
    /// here.
    turns: [Rank; 3],
    /// Own requests and a watch's among themselves, the next kind first. A
    /// renewal changes nothing here: a watch's requests would lose their
    /// turns to those of an application by it.
    beside_units: [Rank; 2],
    among: Among,
    /// The renewals that went in a row there.
    pub(super) renewals: Renewals,
    /// The time that units had it while others waited, less what those had
    /// since.
    owed: Duration,
    /// The next unit goes, whatever is owed there: another was out for
    /// [`UNANSWERED`].
    pub(super) unit_next: bool,
    /// The end of the wait after the last request for what may not answer.
    quiet_until: Option<Instant>,
    /// The number of the last such one that was due, while it hasn't gone,
    /// and the end of the wait that began with that.
    due: Option<(u64, Instant)>,
    /// How long the last such one that went unanswered was out.
    lost: Duration,
    /// Until when own requests to devices that left the last one unanswered
    /// give way.
    own_until: Option<Instant>,
    /// A device that has been marked as silent answered.
    pub(super) answered: bool,
    /// Until when some that were asked for a place may still come: nobody
    /// goes for want of another meanwhile.
    pub(super) expects: Option<Instant>,
}

impl Default for Path {
    fn default() -> Self {
        Self {
            out: None,
            turns: [Rank::First, Rank::Own, Rank::Watch],
            beside_units: [Rank::Own, Rank::Watch],
            among: Among::default(),
            renewals: Renewals::default(),
            owed: Duration::ZERO,
            unit_next: false,
            quiet_until: None,
            due: None,
            lost: UNANSWERED,
            own_until: None,
            answered: false,
            expects: None,
        }
    }
}

impl Path {
    pub(super) fn is_free(&self) -> bool {
        self.out.is_none()
    }

    /// Of `ranks`, those of a watch's that wait, the one that goes next.
    pub(super) fn of_a_watch(&self, ranks: impl Iterator<Item = Rank>) -> Option<Rank> {
        ranks.min_by_key(|rank| self.among.place(*rank))
    }

    /// Which goes next, if an own one waits (`own`), or a watch's (`watch`).
    pub(super) fn next_of(&self, own: bool, watch: bool) -> Option<Rank> {
        let waits = |kind: &Rank| match kind {
            Rank::Own => own,
            Rank::Watch => watch,
            _ => false,
        };
        self.beside_units.into_iter().find(waits)
    }

    /// Whether another of `kind` goes before a unit that waits, as far as
    /// this path goes.
    pub(super) fn before_a_unit(&self, kind: Rank) -> bool {
        let place = |kind| self.turns.iter().position(|turn| *turn == kind);
        place(kind) < place(Rank::First) || !self.owed.is_zero()
    }

    /// The request with the number `turn` takes the path `now`, as `rank`
    /// and with its device's `gate`; or goes in the turn that has it.
    pub(super) fn takes(&mut self, turn: u64, rank: Rank, gate: &Arc<DeviceGate>, now: Instant) {
        if rank == Rank::Keeping {
            if let Some(mut out) = self.out.take() {
                self.heard(&out, now);
                out.gone = now;
                // One that said what became of the last will say it of this.
                if out.note != Note::Unsaid {
                    out.note = Note::Nothing;
                }
                self.out = Some(out);
            }
            return;
        }
        if rank == Rank::First {
            self.owed = Duration::ZERO;
            self.unit_next = false;
        }
        // A unit's time there is paid by renewals too: none waits for more.
        self.renewals.went(rank, true);
        self.out = Some(Out {
            turn,
            rank,
            gate: Arc::clone(gate),
            since: now,
            gone: now,
            note: Note::Unsaid,
        });
    }

    /// The one that has the path, if that is `turn`: it has it no more until
    /// it is [put back](Self::puts_back).
    pub(super) fn without(&mut self, turn: u64) -> Option<Out> {
        self.out.take_if(|out| out.turn == turn)
    }

    pub(super) fn puts_back(&mut self, out: Out) {
        self.out = Some(out);
    }

    /// What the caller of `turn` says of its request; what it said before.
    pub(super) fn note(&mut self, turn: u64, note: Note) -> Option<Note> {
        let out = self.out.as_mut().filter(|out| out.turn == turn)?;
        Some(std::mem::replace(&mut out.note, note))
    }

    /// Whether `turn` has the path, as no unit's.
    pub(super) fn has(&self, turn: u64) -> bool {
        let out = self.out.as_ref();
        out.is_some_and(|out| out.turn == turn && !out.rank.is_units())
    }

    /// `turn` has ended `now`, while others `wait` there: its kind is the last
    /// to go. Whether it was out for so long that a unit goes next.
    pub(super) fn ended(&mut self, turn: u64, now: Instant, wait: Wait) -> bool {
        let Some(out) = self.out.take_if(|out| out.turn == turn) else {
            return false;
        };
        self.heard(&out, now);
        let time = now.saturating_duration_since(out.gone);
        let held = now.saturating_duration_since(out.since);
        let went = out.rank.kind();
        self.goes_last(went);
        if !out.rank.is_renewal() {
            self.beside_units.sort_by_key(|rank| *rank == went);
        }
        // With none of a watch's waiting, an own one went ahead of none.
        if went == Rank::Own && !(wait.watch || wait.asks) {
            self.beside_units = [Rank::Own, Rank::Watch];
            if !wait.renewal {
                self.goes_last(Rank::Watch);
            }
        }
        let others = wait.own || wait.watch || wait.renewal;
        let long = went != Rank::First && time >= UNANSWERED;
        self.owed = match went {
            Rank::First if others => self.owed + held,
            Rank::First => Duration::ZERO,
            _ if long => Duration::ZERO,
            _ => self.owed.saturating_sub(held),
        };
        if long {
            self.turns.sort_by_key(|rank| *rank != Rank::First);
            self.unit_next = true;
        }
        self.asked(&out, went, time);
        long
    }

    /// The request of `out`, which went as `went`, took `time`: whether it
    /// was for what may not answer, or wasn't answered, says when the next
    /// such one goes.
    fn asked(&mut self, out: &Out, went: Rank, time: Duration) {
        if went != Rank::Watch {
            return;
        }
        let unanswered = matches!(out.note, Note::Unanswered(_));
        let doubtful = out.rank.is_doubtful();
        if !out.rank.is_renewal() {
            self.among.doubtful_went = doubtful;
        } else if unanswered {
            self.renewals.ends();
        }
        if doubtful {
            self.among.silent_next = !out.rank.is_silent();
            // It isn't the own requests' time.
            if let Some(until) = self.own_until.as_mut().filter(|until| out.gone < **until) {
                *until += time;
            }
        }
        if !doubtful && !unanswered {
            return;
        }
        let wait = (QUIET + 1) * time;
        self.quiet_until = match self.quiet_until.filter(|until| *until > out.gone) {
            // One that was due before counts as if it had gone at the end of
            // the wait that is on.
            Some(until) if doubtful && !out.rank.waits() => Some(until + wait),
            // Any other took no turn of theirs.
            Some(until) => Some(until),
            None => Some(out.gone + wait),
        };
        if unanswered || time >= UNANSWERED {
            self.lost = time;
        }
    }

    /// What became of the request that went last in `out`, as far as it is
    /// known `now`: an answer ends its device's mark, whoever asked, and an
    /// own one without one sets it, and the clock of those that give way.
    fn heard(&mut self, out: &Out, now: Instant) {
        let long = now.saturating_duration_since(out.gone) >= UNANSWERED;
        let end = match out.note {
            Note::Unanswered(end) | Note::GivenUp(end) => end,
            Note::Out => now,
            Note::Unsaid if long => now,
            Note::Unsaid | Note::Nothing => return,
            Note::Answered => {
                self.answered |= out.gate.is_silent();
                out.gate.set_silent(false);
                return;
            }
        };
        if out.rank == Rank::Own {
            out.gate.set_silent(true);
            let until = end + end.saturating_duration_since(out.gone);
            self.own_until = self.own_until.max(Some(until));
        }
    }

    fn goes_last(&mut self, kind: Rank) {
        // Stable, so the others keep their order.
        self.turns.sort_by_key(|rank| *rank == kind);
    }

    /// Until when own requests to silent devices give way, if they do `now`.
    pub(super) fn holds_back(&self, now: Instant) -> Option<Instant> {
        self.own_until.filter(|until| *until > now)
    }

    /// The end of the wait of those for what may not answer, if that is on.
    pub(super) fn quiet(&self, now: Instant) -> Option<Instant> {
        let until = self.quiet_until.max(self.due.map(|(_, until)| until));
        until.filter(|until| *until > now)
    }

    /// The one with the number `due`, which waited as `rank`, is due `now`,
    /// and the wait of the others begins.
    pub(super) fn makes_due(&mut self, due: u64, rank: Rank, now: Instant) {
        self.due = Some((due, now + QUIET * self.lost));
        self.among.silent_next = !rank.is_silent();
    }

    /// The one with the number `due` has gone, or was dropped.
    pub(super) fn no_longer_due(&mut self, due: u64) {
        self.due.take_if(|(number, _)| *number == due);
    }

    /// As if a unit's request had just ended.
    #[cfg(test)]
    pub(super) fn unit_went(&mut self) {
        self.goes_last(Rank::First);
    }
}

#[cfg(test)]
#[path = "path_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "path_kinds_tests.rs"]
mod kinds_tests;

#[cfg(test)]
#[path = "path_doubt_tests.rs"]
mod doubt_tests;

#[cfg(test)]
#[path = "path_among_tests.rs"]
mod among_tests;

#[cfg(test)]
#[path = "path_patient_tests.rs"]
mod patient_tests;

#[cfg(test)]
#[path = "path_places_tests.rs"]
mod places_tests;

#[cfg(test)]
#[path = "path_random_tests.rs"]
pub(super) mod random_tests;

#[cfg(test)]
#[path = "path_clock_tests.rs"]
mod clock_tests;

#[cfg(test)]
#[path = "path_reader_tests.rs"]
mod reader_tests;

#[cfg(test)]
#[path = "path_unanswered_tests.rs"]
mod unanswered_tests;
