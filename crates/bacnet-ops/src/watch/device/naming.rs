//! When the device is asked which instance it is (#2603, #2833): one read of
//! its Device object's Object_Identifier by the wildcard instance.
//!
//! The question rides in the polls that go by ReadPropertyMultiple, a start
//! asks it if nothing names the device yet, and it is asked alone once the
//! first point is subscribed or polled without it. That goes on while the
//! device names itself. What it does otherwise says when it is asked next:
//!
//! | The device | The question |
//! |---|---|
//! | refuses it ([`refuses_wildcard`]) | goes to it no more for [`REMEMBERED_FOR`]: the client marks the address, for its handles and hubs alike. The next poll after that has it again. If the polls don't ask it, and a point has no name for its device, it goes alone once then ([`Device::name_wanted`]) |
//! | answers with an error that may pass, alone or for the whole poll | is left out of the polls and the starts, so a device that always does so costs no request a poll. It goes alone after the first wait of [`WatchOptions::poll_backoff`], and after each such answer the wait is twice as long, up to [`REMEMBERED_FOR`] |
//! | leaves it unanswered, being there | is left out the same way, for [`REMEMBERED_FOR`] each time; not for one lost answer of a device that gave one the last time |
//!
//! Left out and asked alone, an answer that names the device or refuses the
//! question ends that: it rides in the polls again. The wait after an error
//! that may pass starts from the first again only once a poll that had the
//! question was answered with a name. So a device that says its name alone,
//! and fails each poll that asks for it, is asked no more often than one
//! that never says it.
//!
//! **A following point** whose device refused the question, or answered with
//! an error that may pass, is given up as [`Why::Unconfirmed`], as nothing
//! says that this is its device. It waits for the name: once the device names
//! itself the point starts, or is given up for the other device it is
//! ([`Device::unsaid_named`]).
//!
//! [`refuses_wildcard`]: super::super::support::refuses_wildcard
//! [`WatchOptions::poll_backoff`]: super::super::hub::WatchOptions::poll_backoff
//! [`Why::Unconfirmed`]: super::super::Why::Unconfirmed

use std::time::Duration;

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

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

    /// Whether it answered that with an error that may pass when it was last
    /// asked, and is asked again alone.
    pub(super) fn unsaid(&self) -> bool {
        !self.may_name() && self.name.answered.is_some() && self.name_doubtful().is_none()
    }

    /// Whether it is to be asked that alone, by `now`.
    pub(super) fn name_due(&self, now: Instant) -> bool {
        self.name.left_out.is_some_and(|left| left.until <= now)
    }

    /// The device named itself `at` then, or refused to: it answers the
    /// question.
    pub(super) fn named(&mut self, at: Instant) {
        self.name.answered = Some(at);
        self.name.left_out = None;
        self.name.refused = None;
    }

    /// The device named itself in a poll, `at` then: the question may ride
    /// in them.
    pub(super) fn named_in_poll(&mut self, at: Instant) {
        self.named(at);
        self.name.wait = Duration::ZERO;
    }

    /// The device answered the question with an error that may pass: it is
    /// asked alone after a wait, the `first` or twice the last.
    fn put_off(&mut self, first: Duration) {
        let now = Instant::now();
        let backoff = Backoff {
            first,
            longest: REMEMBERED_FOR.max(first),
        };
        self.name.wait = backoff.next(self.name.wait);
        self.name.answered = Some(now);
        self.name.left_out = Some(LeftOut {
            until: now + self.name.wait,
            unanswered: 0,
        });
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
        let now = Instant::now();
        let answers = self.name.answered.is_some() && self.name_doubtful().is_none();
        self.name.missed = Some(now);
        let wait = match (answers, self.name.left_out) {
            (true, None) => return,
            (true, Some(_)) => self.name.wait,
            (false, _) => REMEMBERED_FOR,
        };
        self.name.left_out = Some(LeftOut {
            until: now + wait,
            unanswered: self.name.left_out.map_or(0, |left| left.unanswered + 1),
        });
    }
}

impl Row {
    /// Whether the point was given up only because its device didn't say
    /// which it is: it starts again once the device does.
    pub(super) fn waits_for_name(&self) -> bool {
        self.unsaid && matches!(self.mode, Mode::Gone) && !self.removing
    }
}

impl<T: TransportPort + 'static> Device<T> {
    /// The device answered the question with an error that may pass.
    pub(super) fn name_unsaid(&mut self) {
        let first = self.inner.options.poll_backoff.first;
        self.line.put_off(first);
    }

    /// The device refused the question, and its address is marked for that.
    pub(super) fn name_refused(&mut self) {
        self.line.name.refused = Some(Instant::now() + REMEMBERED_FOR);
    }

    /// What came of the question a start asked, if it did. An answer that
    /// names the device is the start's to use.
    pub(super) fn start_asked(&mut self, asked: Option<NameAnswer>) {
        match asked {
            Some(NameAnswer::Silent) => self.line.nameless(),
            Some(NameAnswer::Unsaid) => self.name_unsaid(),
            Some(NameAnswer::Refused) => self.name_refused(),
            Some(NameAnswer::Named(_) | NameAnswer::Unasked) | None => {}
        }
    }

    /// What came of the question, asked in a job of its own.
    pub(super) fn name_asked(&mut self, asked: NameAnswer) {
        match asked {
            NameAnswer::Named(found) => self.settle(found, None),
            NameAnswer::Unsaid => self.name_unsaid(),
            NameAnswer::Refused => self.name_refused(),
            NameAnswer::Silent | NameAnswer::Unasked => {}
        }
    }

    /// Have the question go alone at `now` though nothing left it out: the
    /// hour the device refused it for is over, no poll asked it since, and a
    /// point has no answer that names its device. Left out, and the address
    /// marked since, it goes once that hour is over.
    pub(super) fn name_wanted(&mut self, now: Instant) {
        let marked = |device: &Self| device.inner.client.wildcard_refused_until(&device.address);
        if !self.line.may_name() {
            if self.line.name_due(now + TICK)
                && let Some(until) = marked(self)
            {
                self.line.ask_name(until + TICK);
            }
            return;
        }
        let waits = self.rows.values().any(Row::waits_for_name);
        if !waits && (self.known().is_some() || !self.rows.values().any(live)) {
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
