//! One rate's booked places, each with a ticket that says whose turn it is
//! first. A place whose wait was abandoned is given back (#2202): a
//! cancelled tool call or a withdrawn job leaves nothing booked, so later
//! requests don't queue behind places nobody sends in. And a request of a
//! unit ([`RequestLimits::together`](super::RequestLimits::together),
//! #3231) takes the next place that hasn't begun, the ones it goes ahead
//! of moving back.
//!
//! A place is an instant and a width: how long until the one after it may
//! go. No two places overlap, whatever moves, so the rate holds. A place
//! moves only to a later instant, and none does once its own has come: its
//! request may be going. So a waiter sleeps until the instant it was given
//! and then asks ([`Schedule::due`]) whether its place has moved, and
//! nobody has to be woken early.

use std::time::Duration;

use tokio::time::Instant;

/// What a request takes its place as, first served first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Class {
    /// A later request of a unit that has begun.
    Later,
    /// The first request of a unit.
    First,
    /// Any other request.
    Other,
}

/// A place's name, and its rank: by class, and in one class by number, the
/// order the requests came in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Ticket {
    pub(super) class: Class,
    /// Unique among the limits' tickets.
    pub(super) number: u64,
}

/// A booked place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) ticket: Ticket,
    /// When its request goes.
    pub(super) at: Instant,
    /// When the place after it may begin.
    end: Instant,
    /// An agent's request, for the meter.
    pub(super) agent: bool,
}

impl Place {
    /// Whether it moves back for a request with `ticket`: it hasn't begun,
    /// and ranks behind.
    fn moves_for(&self, ticket: Ticket, now: Instant) -> bool {
        self.at > now && self.ticket > ticket
    }
}

/// One rate's schedule.
#[derive(Debug, Default)]
pub(super) struct Schedule {
    /// When the place after the last one spent may begin.
    after: Option<Instant>,
    /// The places booked, in the order they go, none overlapping another.
    /// One stays until its request goes, or its waiter gives it back.
    places: Vec<Place>,
}

impl Schedule {
    /// The instant a request with `ticket` booking `interval` now would
    /// go: the first at or after `now` with room for it between the places
    /// that don't move for it.
    pub(super) fn earliest(&self, now: Instant, interval: Duration, ticket: Ticket) -> Instant {
        let mut at = self.after.map_or(now, |after| after.max(now));
        for place in &self.places {
            if place.moves_for(ticket, now) {
                continue;
            }
            if at + interval <= place.at {
                break;
            }
            at = at.max(place.end);
        }
        at
    }

    /// Book the [`earliest`](Self::earliest) place for a request with
    /// `ticket`, `interval` (not zero) wide, moving back the ones that rank
    /// behind it and are in the way: when it goes, unless it is moved.
    pub(super) fn book(
        &mut self,
        now: Instant,
        interval: Duration,
        ticket: Ticket,
        agent: bool,
    ) -> Instant {
        let at = self.earliest(now, interval, ticket);
        let place = Place {
            ticket,
            at,
            end: at + interval,
            agent,
        };
        // Those that don't move for it leave it room, so whichever is in
        // the way moves.
        let crowded = self
            .places
            .iter()
            .any(|other| other.at < place.end && place.at < other.end);
        let i = self.places.partition_point(|other| other.at < at);
        self.places.insert(i, place);
        if crowded {
            self.make_room(now, ticket);
        }
        at
    }

    /// Move the places that rank behind `ticket` back as far as they have
    /// to go to leave the others room, keeping their widths and, in each
    /// class, their order. A gap between places takes up a move, so the
    /// places after it stay.
    fn make_room(&mut self, now: Instant, ticket: Ticket) {
        let (moving, mut fixed): (Vec<Place>, Vec<Place>) = self
            .places
            .drain(..)
            .partition(|place| place.moves_for(ticket, now));
        for class in [Class::Later, Class::First, Class::Other] {
            // Both lists are in time order, so one pass over each does.
            let mut ahead = fixed.iter().peekable();
            let mut free = now;
            let mut moved = Vec::new();
            for place in moving.iter().filter(|place| place.ticket.class == class) {
                let width = place.end - place.at;
                let mut at = place.at.max(free);
                while let Some(other) = ahead.next_if(|other| other.at < at + width) {
                    at = at.max(other.end);
                }
                free = at + width;
                moved.push(Place {
                    at,
                    end: free,
                    ..*place
                });
            }
            fixed.extend(moved);
            fixed.sort_by_key(|place| place.at);
        }
        self.places = fixed;
    }

    /// Whether the instant of the place with `ticket` has come by `now`:
    /// `None` when its request may go, else the instant to ask again at,
    /// later than the one its waiter knew if it was moved.
    pub(super) fn due(&self, now: Instant, ticket: Ticket) -> Option<Instant> {
        let place = &self.places[self.position(ticket)?];
        (place.at > now).then_some(place.at)
    }

    /// The request of the place with `ticket` goes: the place is spent.
    pub(super) fn spend(&mut self, ticket: Ticket) -> Option<Place> {
        let place = self.withdraw(ticket)?;
        self.after = Some(self.after.map_or(place.end, |after| after.max(place.end)));
        Some(place)
    }

    /// Take the place with `ticket` back, its request known not to have
    /// gone, whether its instant has come or not.
    pub(super) fn withdraw(&mut self, ticket: Ticket) -> Option<Place> {
        let i = self.position(ticket)?;
        Some(self.places.remove(i))
    }

    /// Give the place with `ticket` back unless its instant has come by
    /// `now`: then it is spent, and returned.
    pub(super) fn release(&mut self, now: Instant, ticket: Ticket) -> Option<Place> {
        if self.due(now, ticket).is_none() {
            return self.spend(ticket);
        }
        self.withdraw(ticket);
        None
    }

    /// Without spacing a request goes now, whatever spaced requests left
    /// behind them: the next spaced one needn't wait for those spent.
    pub(super) fn unspaced(&mut self) {
        self.after = None;
    }

    /// The places whose instant has come by `now` and whose request hasn't
    /// yet been seen to go.
    pub(super) fn begun(&self, now: Instant) -> impl Iterator<Item = &Place> {
        self.places.iter().take_while(move |place| place.at <= now)
    }

    fn position(&self, ticket: Ticket) -> Option<usize> {
        self.places.iter().position(|place| place.ticket == ticket)
    }
}

#[cfg(test)]
#[path = "schedule_tests.rs"]
mod tests;
