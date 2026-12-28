//! When the device is asked which instance it is (#2603, #2833): one read of
//! its Device object's Object_Identifier by the wildcard instance. And what
//! becomes of a following point while it doesn't say.
//!
//! The question rides in the polls that go by ReadPropertyMultiple, a start
//! asks it if nothing names the device yet, and it is asked alone once the
//! first point is subscribed or polled without it. That goes on while the
//! device names itself. What it does otherwise says when it is asked next:
//!
//! | The device | The question |
//! |---|---|
//! | refuses it ([`refuses_wildcard`]) | goes to it no more for [`REMEMBERED_FOR`]: the client marks the address, for its handles and hubs alike. The next poll after that has it again. If the polls don't ask it, and a point has no name for its device, it goes alone once then ([`Device::name_wanted`]) |
//! | answers with an error that may pass | is left out of the polls and the starts, so a device that always does so costs no request a poll. It goes alone after the first wait of [`WatchOptions::poll_backoff`], and after each such answer the wait is twice as long, up to [`REMEMBERED_FOR`] |
//! | leaves it unanswered, being there | is left out the same way, for [`REMEMBERED_FOR`] each time; not for one lost answer of a device that gave one the last time. Behind a router, left unanswered in a start it goes alone after that first wait, and is left out so long only if that goes unanswered too |
//!
//! A poll that fails as a whole, whatever the error, refuses the question
//! only if the same batch is answered without it, by another
//! ReadPropertyMultiple ([`Riders::blamed`]). Otherwise one of the points may
//! be why, or the device lacks the service, and it counts as an error that
//! may pass: the question goes alone, by ReadProperty, after the first wait.
//!
//! Left out and asked alone, an answer that names the device or refuses the
//! question ends that: it rides in the polls again. The wait after an error
//! that may pass starts from the first again only once a poll that had the
//! question was answered with a name. So a device that says its name alone,
//! and fails each poll that asks for it, is asked no more often than one
//! that never says it. Where no poll asks it, as the device takes no
//! ReadPropertyMultiple or nothing there is polled, its name given alone
//! does that.
//!
//! Alone, the question goes by its own time, however far apart the polls
//! are, if it is over before the next is due ([`Device::early_job`]), and in
//! the gap after that poll otherwise. Behind a router it waits for its turn
//! on the path as a poll does, or, if the device left it unanswered the last
//! time, as any request that is known not to be answered
//! ([`job`](super::job)). In a start there it goes in one turn, with as many
//! attempts as the device needs, and not with all as on the local network:
//! that many turns could take minutes, and the values the start has just read
//! wait for it. So a device that ignores the question holds its first values
//! back by one timeout, or by those attempts.
//!
//! # A following point without a name
//!
//! The values at the address are a following point's only if the device
//! there is its instance. One that an answer confirmed runs on, whatever the
//! next answer is. For any other: once the device's last answer to the
//! question was no name ([`Line::unsaid`]), **it doesn't run there until the
//! device names itself**. It waits, given up as [`Why::Unconfirmed`]
//! ([`Row::waits_for_name`]); then it starts, or is given up for the other
//! device it is ([`Device::unsaid_named`]). An answer lost since changes
//! nothing about that, nor does the client's mark going with the discovery
//! table's row. Meanwhile it goes with its device as others do, if that is
//! silent, announces itself elsewhere, or has a handle that moves
//! ([`moves`](super::moves)). It stays, as others do, while the address
//! answers and the discovery table still has the device there too: that
//! another address claims it says nothing of which one has it.
//!
//! A confirmed point that has to start again, as its subscription wasn't
//! taken, say, needs that name again if the client has forgotten it. It does
//! once another device is announced at the address, and once the discovery
//! table loses the row there, the device not heard from for more than ten
//! minutes. After either, another device may be there: with no name for its
//! last answer, the point waits too. One that is only polled runs on when its
//! device comes back, as it doesn't start again for that.
//!
//! What a start does, nothing having named the device to the client before:
//!
//! | The question which device this is | The following point |
//! |---|---|
//! | is answered with its instance | runs |
//! | is answered with another | is given up for that one ([`Why::Replaced`]) |
//! | is answered with no name, now or the last time it was answered | waits |
//! | was never answered: it went unanswered now, or did before and is left out for that | runs without a name. A lost answer says nothing of which device this is, and the device may be one that never answers it. The table, or a handle, places the instance here, no answer speaks against that, and the device answered for the point itself |
//! | was never asked: the client failed it, or the first read before it, itself | runs without a name, if its subscription or a poll goes through. Nothing speaks against the device either, and the question goes next: at once, or as soon as the link takes it |
//! | isn't asked, the first read being unanswered, or no way to the device known | doesn't run. It starts again, with the question, once the device or its object answers, or a way is known |
//!
//! So two of these run without a name ([`Row::lacks_name`]). The question
//! goes on for them, within the hour, and the first answer to it decides:
//! the point's instance confirms it, another gives it up, and no name has it
//! wait as the others do ([`Device::nameless_wait`]).
//!
//! [`refuses_wildcard`]: super::super::support::refuses_wildcard
//! [`Riders::blamed`]: crate::client::batch::Riders::blamed
//! [`WatchOptions::poll_backoff`]: super::super::hub::WatchOptions::poll_backoff
//! [`Why::Replaced`]: super::super::Why::Replaced
//! [`Why::Unconfirmed`]: super::super::Why::Unconfirmed

use std::time::Duration;

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::super::jobs::Skipped;
use super::super::options::Backoff;
use super::super::support::NameAnswer;
use super::identity::live;
use super::presence::{Line, doubtful};
use super::{Device, Mode, Row, TICK};
use crate::client::REMEMBERED_FOR;

/// What a scheduler knows of how its device answers the question which
/// instance it is.
#[derive(Debug, Default)]
pub(super) struct Naming {
    /// When it last answered it: it named itself, or didn't.
    pub(super) answered: Option<Instant>,
    /// When a request that asked it last went unanswered, the device being
    /// there or not.
    pub(super) missed: Option<Instant>,
    /// Its last answer held no name: it refused the question, or answered
    /// with an error that may pass. A lost answer since changes nothing.
    unsaid: bool,
    /// It answered so in polls only: alone, by ReadProperty, it may leave the
    /// question unanswered.
    untried: bool,
    /// The question is left out of the polls and starts.
    left_out: Option<LeftOut>,
    /// The wait after the last answer that was an error that may pass, since
    /// a poll last had the device's name.
    wait: Duration,
    /// It refused it, or its address was seen marked for that, until then.
    /// The client may forget its mark before that: the discovery table loses
    /// the row of a device it doesn't hear from, and an announcement of
    /// another device there replaces it.
    refused: Option<Instant>,
}

/// The question left out of a device's polls and starts.
#[derive(Debug, Clone, Copy)]
struct LeftOut {
    /// It is asked alone then ([`alone`](super::alone)).
    until: Instant,
    /// How often it was, and left that unanswered, in a row.
    unanswered: u32,
}

impl Line {
    /// Whether the device may be asked, in a poll or a start, which
    /// instance it is.
    pub(super) fn may_name(&self) -> bool {
        self.name.left_out.is_none()
    }

    /// Whether its last answer to that was no name: a following point no
    /// answer confirmed doesn't run there until it names itself.
    pub(super) fn unsaid(&self) -> bool {
        self.name.unsaid
    }

    /// Whether it is asked that again only after a wait: it refused it within
    /// the hour, whether or not the client's mark is still there, or it is
    /// left out for an error that may pass.
    pub(super) fn name_waits(&self, now: Instant) -> bool {
        let refused = self.name.refused.is_some_and(|until| until > now);
        refused || (self.name.unsaid && !self.may_name())
    }

    /// When it is asked that alone, if the polls leave the question out.
    pub(super) fn name_due(&self) -> Option<Instant> {
        self.name.left_out.map(|left| left.until)
    }

    /// The device named itself `at` then.
    pub(super) fn named(&mut self, at: Instant) {
        self.name.answered = Some(at);
        (self.name.unsaid, self.name.untried) = (false, false);
        self.name.left_out = None;
        self.name.refused = None;
    }

    /// The device answered the question, asked `alone` or in a poll, with no
    /// name.
    fn no_name(&mut self, now: Instant, alone: bool) {
        self.name.untried = !alone && (self.name.untried || self.name.answered.is_none());
        self.name.unsaid = true;
        self.name.answered = Some(now);
    }

    /// It refused the question: nothing is left to ask alone while that
    /// stands.
    fn refused(&mut self, alone: bool) {
        let now = Instant::now();
        self.no_name(now, alone);
        self.name.left_out = None;
        self.name.refused = Some(now + REMEMBERED_FOR);
    }

    /// Whether it answered the question in polls only, and with no name.
    pub(super) fn untried(&self) -> bool {
        self.name.untried
    }

    /// The device named itself in a poll, `at` then: the question may ride
    /// in them.
    pub(super) fn named_in_poll(&mut self, at: Instant) {
        self.named(at);
        self.wait_anew();
    }

    /// The device answered the question with an error that may pass: it is
    /// asked alone after a wait, the `first` or twice the last.
    fn put_off(&mut self, first: Duration, alone: bool) {
        let now = Instant::now();
        let backoff = Backoff {
            first,
            longest: REMEMBERED_FOR.max(first),
        };
        self.name.wait = backoff.next(self.name.wait);
        self.no_name(now, alone);
        self.name.left_out = Some(LeftOut {
            until: now + self.name.wait,
            unanswered: 0,
        });
        self.name.refused = None;
    }

    /// The next error that may pass is followed by the first wait again.
    pub(super) fn wait_anew(&mut self) {
        self.name.wait = Duration::ZERO;
    }

    /// How often in a row it left the question unanswered, asked alone.
    pub(super) fn unnamed(&self) -> u32 {
        self.name.left_out.map_or(0, |left| left.unanswered)
    }

    /// The question goes alone then: asked so before, it wasn't sent; or
    /// nothing else asks it ([`Device::name_wanted`]).
    pub(super) fn ask_name(&mut self, at: Instant) {
        self.name.refused = None;
        self.name.left_out = Some(LeftOut {
            until: at,
            unanswered: self.unnamed(),
        });
    }

    /// Whether it left the question unanswered when it was last asked;
    /// since when.
    pub(super) fn name_doubtful(&self) -> Option<Instant> {
        doubtful(self.name.missed, self.name.answered)
    }

    /// A request that asked the device its name went unanswered, though the
    /// device is there. The question is left out from here, unless it
    /// answered that when it was last asked; left out already, one lost
    /// answer leaves the wait as it was.
    pub(super) fn nameless(&mut self) {
        self.nameless_for(REMEMBERED_FOR);
    }

    /// The same, but the question goes alone after `next` if the device
    /// hasn't answered it before.
    fn nameless_for(&mut self, next: Duration) {
        let now = Instant::now();
        let answers = self.name.answered.is_some() && self.name_doubtful().is_none();
        self.name.missed = Some(now);
        let wait = match (answers, self.name.left_out) {
            (true, None) => return,
            (true, Some(_)) => self.name.wait,
            (false, _) => next,
        };
        self.name.left_out = Some(LeftOut {
            until: now + wait,
            unanswered: self
                .name
                .left_out
                .map_or(0, |left| self.one_more(left.unanswered)),
        });
    }
}

impl Row {
    /// Whether the point was given up only because its device didn't say
    /// which it is: it starts again once the device does.
    pub(super) fn waits_for_name(&self) -> bool {
        self.unsaid && matches!(self.mode, Mode::Gone) && !self.removing
    }

    /// Whether the point follows an instance and runs though no answer named
    /// its device. One whose object is silent starts again before it does.
    pub(super) fn lacks_name(&self) -> bool {
        let runs = match self.mode {
            Mode::Polled => !self.alone.is_silent(),
            Mode::Cov(..) => true,
            _ => false,
        };
        let follows = self.shared.point.device.instance().is_some();
        runs && follows && !self.removing && self.shared.confirmed().is_none()
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// The device answered the question, asked `alone` or in a poll, with an
    /// error that may pass.
    pub(super) fn name_unsaid(&mut self, alone: bool) {
        let first = self.inner.options.poll_backoff.first;
        self.line.put_off(first, alone);
        self.nameless_wait();
    }

    /// The device refused the question, asked `alone` or in a poll, and its
    /// address is marked for that.
    pub(super) fn name_refused(&mut self, alone: bool) {
        self.line.refused(alone);
        self.nameless_wait();
    }

    /// The device named itself now, in a poll or alone. Where no poll asks
    /// it, none would bring the first wait back: this does.
    pub(super) fn name_told(&mut self) {
        self.line.named(Instant::now());
        if !self.reads_any() || self.inner.client.refused_rpm(&self.address) {
            self.line.wait_anew();
        }
    }

    /// Whether the device refused the question and doesn't have it for an
    /// hour, as its address is marked or as this scheduler keeps to it.
    pub(super) fn name_refuses(&self) -> bool {
        let until = self.line.name.refused;
        until.is_some_and(|until| until > Instant::now())
            || self.inner.client.wildcard_refused(&self.address)
    }

    /// The device was asked and gave no name: the following points that run
    /// without one wait for it from here, and those that wait already note
    /// when it is asked again.
    fn nameless_wait(&mut self) {
        let nameless = |row: &Row| row.lacks_name() || row.waits_for_name();
        let rows = self.rows.iter().filter(|(_, row)| nameless(row));
        let nameless: Vec<u32> = rows.map(|(process, _)| *process).collect();
        for process in nameless {
            self.unconfirmed(process, Skipped::Unconfirmed);
        }
    }

    /// What came of the question asked along with a start, which asks it
    /// `alone`, or in a poll, if it was. A poll's answer that names the
    /// device is its own to use.
    pub(super) fn asked_along(&mut self, asked: Option<NameAnswer>, alone: bool) {
        match asked {
            // Behind a router a start asks it in one turn, and one lost answer
            // shows nothing: it goes once more before it is left out for long.
            Some(NameAnswer::Silent) if alone && !self.address.is_local() => {
                let first = self.inner.options.poll_backoff.first;
                self.line.nameless_for(first);
            }
            Some(NameAnswer::Silent) => self.line.nameless(),
            Some(NameAnswer::Unsaid) => self.name_unsaid(alone),
            Some(NameAnswer::Refused) => self.name_refused(alone),
            Some(NameAnswer::Named(found)) => self.settle(found, None),
            Some(NameAnswer::Unasked) | None => {}
        }
    }

    /// What came of the question, asked in a job of its own.
    pub(super) fn name_asked(&mut self, asked: NameAnswer) {
        match asked {
            NameAnswer::Named(found) => self.settle(found, None),
            NameAnswer::Unsaid => self.name_unsaid(true),
            NameAnswer::Refused => self.name_refused(true),
            NameAnswer::Silent | NameAnswer::Unasked => {}
        }
    }

    /// Have the question go alone at `now` though nothing left it out: a
    /// following point waits for the answer, or runs without it; or, in the
    /// `gap` after a poll that didn't ask it, no answer names the device.
    /// Refused, it goes once that hour is over, and so does one left out
    /// whose address was marked since. It doesn't go for a point if the
    /// device named itself to the client meanwhile, to a handle or another
    /// hub: that is the answer.
    pub(super) fn name_wanted(&mut self, now: Instant, gap: bool) {
        let nameless = |row: &Row| row.waits_for_name() || row.lacks_name();
        let waits = self.rows.values().any(nameless);
        if waits && let Some(found) = self.inner.client.said(&self.address) {
            self.settle(found, None);
            return;
        }
        let marked = |device: &Self| device.inner.client.wildcard_refused_until(&device.address);
        if !self.line.may_name() {
            if self.line.name_due().is_some_and(|due| due <= now + TICK)
                && let Some(until) = marked(self)
            {
                self.line.ask_name(until + TICK);
            }
            return;
        }
        if !waits && (!gap || self.known().is_some() || !self.rows.values().any(live)) {
            return;
        }
        self.line.name.refused = marked(self).or(self.line.name.refused);
        let wanted = match self.line.name.refused {
            Some(until) => until <= now,
            None => waits,
        };
        if wanted {
            self.line.ask_name(now);
        }
    }

    /// The device named itself `found`, which settles the points that waited
    /// for its name as it does the held ones: they start, or are given up
    /// for `found` if they follow another.
    pub(super) fn unsaid_named(&mut self, found: u32) {
        let seq = &self.inner.registry.seq;
        for row in self.rows.values_mut().filter(|row| row.waits_for_name()) {
            row.unsaid = false;
            row.moved = None;
            row.mode = Mode::Held;
            if row.shared.identity() == Some(found) {
                row.shared.revive(seq);
            }
        }
    }
}
