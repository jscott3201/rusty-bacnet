//! Renewals of subscriptions among the requests that wait (#3241): each takes
//! a place at the rates as any other, and none comes after its subscription's
//! end for want of one, as long as the rate carries them.
//!
//! **Three of four places are theirs** while others wait too, from the moment
//! that one is due ([`in_a_row`]); the fourth goes to one of the others, so
//! polls always go on. The others are all that are no unit's and could go
//! now. Each rate and each path counts for itself. The global rate chooses
//! the network by that, and one with a rate or a path of its own who goes
//! there. Behind a router a renewal that was left unanswered ends their row.
//!
//! **A renewal's turn at the global rate may go to another** on its network,
//! as the turns there say: after three renewals on that path, or after one
//! that was left unanswered. A unit's place may go to another there too, as
//! what the unit owes there is paid. Both leave the row at the global rate as
//! it is. Only a place that was the others' turn ends it, so that one comes
//! to the oldest of all others, on any network (#3321). It comes late beside
//! a unit elsewhere that has most places, and while what that owes is paid on
//! its network. Where the networks with units are slower together than the
//! global rate that is short; where they aren't, it is the longer the longer
//! the units are.
//!
//! **A request that takes no turn on the path** waits for that place: older
//! than the renewals each time, such ones would have half of the renewals'
//! turns. Renewals there that came before it go first at that place too, so
//! one that comes after many waits for these, and requests elsewhere that are
//! younger wait with it. At a rate of the network's own below the global one,
//! requests elsewhere go between two places there and have the others' turn
//! each time. So there it may also go at a renewal's turn, if it is older than
//! the one that the path has next: after three renewals there, or where that
//! one is no renewal. But at any turn it goes there only once a renewal did
//! since the last other, if one waits: else such ones could follow each other
//! and keep all renewals out. So it waits for at most five places for each
//! other that came before it there, and for itself: its own, one of the path's
//! and three renewals'. A unit there comes on top, and so do renewals that
//! were due before it. Renewals have three of these five. With renewals
//! elsewhere the others' turn comes more often, and they have at least three
//! of seven, or one of three where they are left unanswered (#3321).
//!
//! **Beside units** a renewal goes where another request would, and its place
//! counts for nobody: it pays nothing of what units owe, and it isn't the one
//! that goes after eight places of units in a row. What was next is next
//! after it. So units and the other requests share what renewals leave, half
//! each: where renewals paid for the others, 1,000 subscriptions left polls
//! 1.25 of ten places a second beside units one after another, and units 5.
//! A place of theirs that no other request can use is a unit's, if one waits.
//!
//! Between two requests of a unit that has begun only one goes, a renewal or
//! another. That is so after eight, and after each one while an urgent
//! renewal could go (`is_full` in [`queue`](super::queue)). A unit
//! behind a router has its network to itself all the same, but for a request
//! that takes no turn (#3297).
//!
//! **A network with a rate of its own is kept free** for its next unit while
//! places are owed at the global rate and others elsewhere can go: once none
//! are owed at its own rate, or after three renewals in a row there. Renewals
//! there wait until all is paid. A request without a turn does so only once
//! none are owed there (#3297); before that it has the turn after the three.
//! As renewals pay nothing and have three of four of the others' places, the
//! debt is paid more slowly beside them: the longer the unit that owes it, the
//! longer they wait (#3321).
//!
//! **In front is** one that is urgent, half of its margin after it was due
//! ([`Rank::Urgent`]), and of these the one whose subscription ends first; of
//! the others the one that was due first.
//!
//! **One that waits holds no gate.** It takes its device's as its place
//! comes: free, or from a request that waits for its own place, which then
//! goes back to the gate with its number, as for a unit. One whose device is
//! busy is passed over. A unit takes the gate from a renewal that waits.
//!
//! **A request waits for one renewal of its device, or for three urgent
//! ones**, once its own place has come. Before that any number may go first,
//! as they cost it nothing: where hundreds of requests wait each does so for
//! a minute or more, and in that time a device with many subscriptions has
//! more than three to renew
//! ([`Lost`](super::queue::renewals::Lost)).

use std::sync::Arc;

use tokio::time::Instant;

use super::gate::DeviceGate;
use super::path::Rank;
use super::queue::{Ask, Came, Queue};
use super::{RequestLimits, Turn};

/// How many renewals go in a row while another request waits, if the one in
/// front waits as `rank`. For turns of one each until one is urgent,
/// [`Rank::Renewal`] would have 1.
fn in_a_row(rank: Rank) -> u32 {
    match rank {
        Rank::Renewal => 3,
        _ => 3,
    }
}

/// How many renewals went in a row, at a rate or on a path, since another
/// that is no unit's did.
#[derive(Debug, Default)]
pub(super) struct Renewals(u32);

impl Renewals {
    /// Whether the renewal in front, which waits as `rank`, goes before
    /// another request that is no unit's.
    pub(super) fn go_on(&self, rank: Rank) -> bool {
        self.0 < in_a_row(rank)
    }

    /// A request of `rank` went. One of a unit's takes the place after their
    /// row if no `other` could.
    pub(super) fn went(&mut self, rank: Rank, other: bool) {
        if rank.is_renewal() {
            self.0 = self.0.saturating_add(1);
        } else if !rank.is_units() || !other && !self.go_on(rank) {
            self.0 = 0;
        }
    }

    /// Whether one went since the last other.
    pub(super) fn any(&self) -> bool {
        self.0 > 0
    }

    /// Another goes next, if one waits.
    pub(super) fn ends(&mut self) {
        self.0 = u32::MAX;
    }
}

/// What a renewal asks for its place with.
#[derive(Debug, Clone, Copy)]
pub(super) struct Renewal {
    /// Its place in line, drawn as it was due: it keeps that.
    pub(super) number: u64,
    /// When it is urgent.
    pub(super) urgent: Instant,
    /// The end of its subscription's lifetime: it doesn't go from then on.
    pub(super) ends: Instant,
}

/// The turn of a `renewal` at `gate`, once it has come in `queue`. `None` if
/// none comes before its subscription ends.
pub(super) async fn turn(
    queue: &Arc<Queue>,
    renewal: Renewal,
    gate: &Arc<DeviceGate>,
) -> Option<Turn> {
    let asks = Ask {
        network: Some(gate.network),
        rank: Rank::Renewal,
        number: renewal.number,
        // It is charged to no account.
        agent: false,
    };
    loop {
        let waiting = queue.enters_renewal(asks, gate, renewal);
        match waiting.comes(|| Some(renewal.ends)).await {
            Ok(Came::Goes(goes)) => return Some(RequestLimits::turn_of(gate, goes)),
            // A unit took the gate from it.
            Ok(Came::Back(_) | Came::Aside(_)) => {}
            Err(_) => return None,
        }
    }
}
