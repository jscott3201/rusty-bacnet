//! The turns of the renewals that the client sends by itself ([`RenewalTurns`],
//! #3241): each waits in the [`queue`](super::queue) as the
//! [`renewals`] there do.
//!
//! **Behind a router it goes again itself**, as a watch hub's requests do
//! ([`in_turns`](crate::client::contact::in_turns)): with as many attempts in a
//! turn as the device needs, one for nearly every device, and as often in all
//! as the client's settings let a request be sent. Only an attempt that timed
//! out is repeated. The path is free for the others between two, where a
//! renewal to a silent device held it for all of its timeouts. It keeps its
//! place in line, by which it was due.
//!
//! **A device in doubt.** As a renewal of a hub's goes unanswered, the others
//! of its scheduler wait ([`Doubt`]): of a device that is gone each would fail
//! after timeouts of its own, and end its subscription. The hub's probes find
//! out, and any answer lets them go. That is the scheduler's to say, or a
//! later attempt's that is answered. They wait for no longer than three
//! quarters of their margins, so that a device which is slow to come back, or
//! was found silent, keeps its subscriptions if it answers by then.

use std::num::NonZeroU8;
use std::sync::Arc;

use bacnet_client::client::{DueRenewal, RenewalTurn, RenewalTurns, RenewalWait};
use bacnet_types::error::Error;
use tokio::time::Instant;

use super::gate::DeviceGate;
use super::queue::Queue;
use super::renewal_doubt::Doubt;
use super::renewals::{self, Renewal};
use super::sent::{Became, OutTurn};
use super::{RequestLimits, Turn};
use crate::client::tries::Tries;
use crate::device::DeviceAddress;
use crate::raw::timed_out;

impl RequestLimits {
    /// Gives the renewals of managed subscriptions at `device` their turns
    /// under these limits, for
    /// [`with_renewal_turns`](bacnet_client::client::ManagedCovSubscriptionOptions::with_renewal_turns)
    /// of an application that subscribes with the low-level client. A watch
    /// [`Hub`](crate::watch::hub::Hub) does so by itself.
    ///
    /// Such a renewal waits for the device and for its place at the rates as a
    /// request in its [`turn`](Self::turn) does, but goes ahead of the others
    /// in three of four places while both wait, and of all of them once half
    /// of its margin is over. If its turn doesn't come within its
    /// subscription's lifetime, it isn't sent, and fails with
    /// [`Error::LimitReached`]. Behind a router one that goes unanswered goes
    /// again in a turn of its own.
    ///
    /// One rule of a hub's is not among these: once one of its renewals goes
    /// unanswered, the others wait for the device to answer. These don't, so
    /// each finds a silent device by itself.
    pub fn renewals(&self, device: &DeviceAddress) -> Arc<dyn RenewalTurns> {
        Arc::new(self.turns_at(device, None, Doubt::default()))
    }

    /// [`renewals`](Self::renewals) for a scheduler of a watch hub's, which
    /// knows by `tries` how often the device's requests have to be sent. They
    /// wait while there is `doubt`: that begins as one goes unanswered or the
    /// scheduler says so, and ends as one is answered or, again, by its word.
    pub(crate) fn hub_renewals(
        &self,
        device: &DeviceAddress,
        tries: &Tries,
        doubt: &Doubt,
    ) -> Arc<dyn RenewalTurns> {
        Arc::new(self.turns_at(device, Some(tries.clone()), doubt.clone()))
    }

    fn turns_at(&self, device: &DeviceAddress, hub: Option<Tries>, doubt: Doubt) -> Turns {
        Turns {
            queue: Arc::clone(&self.queue),
            gate: self.device_gate(device),
            hub,
            doubt,
        }
    }
}

/// Gives the renewals at one device their turns.
#[derive(Clone)]
struct Turns {
    queue: Arc<Queue>,
    gate: Arc<DeviceGate>,
    /// Of a watch hub's: how often the device's requests have to be sent.
    hub: Option<Tries>,
    /// Of the same scheduler's renewals. An application's own have none:
    /// nobody probes their device.
    doubt: Doubt,
}

impl std::fmt::Debug for Turns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut turns = f.debug_struct("RenewalTurns");
        turns.field("network", &self.gate.network);
        turns.finish_non_exhaustive()
    }
}

/// A renewal, through all of its turns.
#[derive(Clone, Copy)]
struct Asked {
    renewal: Renewal,
    /// Until when it waits while its device is in doubt.
    patient_until: Instant,
    /// How often it was sent so far, and may be in all.
    sent: u8,
    budget: NonZeroU8,
}

impl Asked {
    /// The one that is `due`, with the place in line that has `number`. One
    /// that ends sooner than its margin says has less of everything.
    fn new(due: DueRenewal, number: u64) -> Self {
        let left = due.ends.saturating_duration_since(due.due);
        let margin = due.margin.min(left);
        Self {
            renewal: Renewal {
                number,
                urgent: due.due + margin / 2,
                ends: due.ends,
            },
            patient_until: due.due + margin * 3 / 4,
            sent: 0,
            budget: due.attempts,
        }
    }
}

impl RenewalTurns for Turns {
    fn turn(&self, renewal: DueRenewal) -> RenewalWait {
        // Drawn now, as it is due: the wait may be polled later.
        self.clone().waits(Asked::new(renewal, self.queue.number()))
    }
}

impl Turns {
    fn waits(self, asked: Asked) -> RenewalWait {
        Box::pin(async move {
            let turn = self.comes(&asked).await;
            Box::new(Held::new(self, turn, asked)) as Box<dyn RenewalTurn>
        })
    }

    /// The next turn of the renewal that `asked`; never, if none comes in
    /// time.
    async fn comes(&self, asked: &Asked) -> Turn {
        // One that went already is what the others wait for.
        let until = (asked.sent == 0).then_some(asked.patient_until);
        loop {
            if let Some(until) = until {
                self.doubt.over(until).await;
            }
            tokio::select! {
                // Asked first: the doubt begins before the gate is free, so
                // none goes that could have known.
                biased;
                () = self.doubt.comes(until) => {}
                turn = renewals::turn(&self.queue, asked.renewal, &self.gate) => match turn {
                    Some(turn) => return turn,
                    // Its subscription ends: the client knows when.
                    None => std::future::pending().await,
                },
            }
        }
    }

    /// How often it is sent in one turn; `None` for all at once.
    fn attempts(&self, asked: &Asked) -> Option<NonZeroU8> {
        if self.gate.network == 0 {
            return None;
        }
        let left = asked.budget.get().saturating_sub(asked.sent);
        let left = NonZeroU8::new(left).unwrap_or(NonZeroU8::MIN);
        let needed = self.hub.as_ref().map_or(NonZeroU8::MIN, Tries::needed);
        Some(needed.min(left))
    }
}

/// A renewal's turn, with the renewal that is out in it.
struct Held {
    turns: Turns,
    out: OutTurn,
    asked: Asked,
    attempts: Option<NonZeroU8>,
}

impl Held {
    fn new(turns: Turns, turn: Turn, asked: Asked) -> Self {
        Self {
            out: OutTurn::now(turn),
            attempts: turns.attempts(&asked),
            turns,
            asked,
        }
    }
}

impl RenewalTurn for Held {
    fn attempts(&self) -> Option<NonZeroU8> {
        self.attempts
    }

    fn ended(self: Box<Self>, result: Result<(), &Error>) -> Option<RenewalWait> {
        let Self {
            turns,
            out,
            mut asked,
            attempts,
        } = *self;
        let became = Became::of(result);
        match became {
            Became::Answered => turns.doubt.ends(),
            Became::Unanswered if turns.hub.is_some() => turns.doubt.begins(),
            Became::Unanswered | Became::Unsent => {}
        }
        // Not before that: the others go as this lets go of the device.
        out.ends(became);
        asked.sent = asked.sent.saturating_add(attempts?.get());
        let again = result.is_err_and(timed_out) && asked.sent < asked.budget.get();
        again.then(|| turns.waits(asked))
    }
}
