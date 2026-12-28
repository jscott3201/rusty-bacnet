//! What a watch hub knows of a device for the requests it sends there
//! ([`Contact`], #3188), and how each of them goes ([`in_turns`]).
//!
//! **The way.** A device behind a router is reached through the router that
//! its row in the client's discovery table names, and the client forgets
//! that row 10 minutes after the device's last word. That says nothing of
//! the device: a poll or a renewal may come less often. So the contact keeps
//! the router the client last knew, from the row as a request looks it up or
//! from an announcement, and the hub's requests go through that one while
//! the table has no row. A device there is no way to is one the client never
//! knew a router for.
//!
//! **Behind a router the hub repeats a request itself.** The path to a
//! network takes one confirmed request at a time, and one that the client
//! sends again and again would hold it for all of its timeouts. So a request
//! goes with as many attempts as the device needs ([`Tries`]), which is one
//! for nearly every device, and one left unanswered goes again, in a turn of
//! its own ([`path`](crate::limits)), until it was sent as often as the
//! client's settings allow. For the rest of the hub all of these are one
//! request. A write is never repeated: only reads and subscriptions, cancels
//! included, go through here.
//!
//! **A device nobody has heard yet** is asked with one attempt first, and
//! then with all that the client's settings allow in one turn: it may need
//! more than one, and nothing tells yet. So one that is quick has its first
//! value soon behind others that are gone, and one that is slow is found.
//!
//! **Which goes first** the path says, by what the hub knows of each device
//! ([`Whom`]). One is in doubt until it answers a request, and from its first
//! one left unanswered until it answers again. What is known not to answer,
//! a silent device or a silent object of one that answers, says nothing new
//! by leaving one more unanswered: the job says so of its first request
//! ([`Job::quiet`]). A router's refusal of a request is no answer of the
//! device's, and isn't repeated: the router would refuse the next one too.
//!
//! On the local network, where no request waits for another device's, one
//! goes in one turn, and the client repeats it.

use std::future::Future;
use std::num::NonZeroU8;
use std::sync::{Arc, Mutex};

use bacnet_client::client::BACnetClient;
use bacnet_transport::port::TransportPort;
use bacnet_types::MacAddr;
use bacnet_types::error::Error;
use bacnet_types::sync::MutexExt;
use tokio::time::Instant;

use super::tries::{self, Attempts, Tries};
use super::{failed_locally, timed_out, unreachable};
use crate::device::DeviceAddress;
use crate::limits::{HubAsk, RequestLimits, Went, Whom};

/// What a hub knows of one device for its requests there.
#[derive(Debug)]
pub(crate) struct Contact {
    device: DeviceAddress,
    /// How often its requests have to be sent.
    tries: Tries,
    /// How often the client's settings let a request be sent.
    budget: NonZeroU8,
    known: Mutex<Known>,
}

#[derive(Debug, Default)]
struct Known {
    standing: Standing,
    /// The router to its network the client last knew.
    router: Option<MacAddr>,
    /// Its place in line on the path, drawn for a request to what doesn't
    /// answer that hasn't gone yet.
    line: Option<u64>,
}

/// Whether the device may be counted on to answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Standing {
    /// It was asked for nothing yet, or once and didn't answer that.
    #[default]
    Unheard,
    /// It answered its last request.
    Answering,
    /// It didn't.
    InDoubt,
}

impl Contact {
    /// The device at `device`, which nobody has heard yet, for requests that
    /// are sent `budget` times at most.
    pub(crate) fn new(device: DeviceAddress, budget: NonZeroU8) -> Self {
        Self {
            device,
            tries: Tries::default(),
            budget,
            known: Mutex::default(),
        }
    }

    /// [`new`](Self::new), for `client`'s requests.
    pub(crate) fn of<T: TransportPort + 'static>(
        client: &BACnetClient<T>,
        device: DeviceAddress,
    ) -> Self {
        let budget = NonZeroU8::MIN.saturating_add(client.apdu_retries());
        Self::new(device, budget)
    }

    /// How often its requests have to be sent.
    pub(crate) fn tries(&self) -> &Tries {
        &self.tries
    }

    /// A request to it that went another way than [`in_turns`] was left
    /// unanswered.
    pub(crate) fn doubt(&self) {
        self.known.locked().standing = Standing::InDoubt;
    }

    /// Whether its last request went unanswered, for a test.
    #[cfg(test)]
    pub(crate) fn in_doubt(&self) -> bool {
        self.standing() == Standing::InDoubt
    }

    /// The client learnt that `router` leads to its network.
    pub(crate) fn learn(&self, router: &MacAddr) {
        let known = &mut self.known.locked().router;
        if known.as_ref() != Some(router) {
            *known = Some(router.clone());
        }
    }

    /// The router the client last knew.
    pub(crate) fn router(&self) -> Option<MacAddr> {
        self.known.locked().router.clone()
    }

    fn standing(&self) -> Standing {
        self.known.locked().standing
    }

    /// Its place in line, for a request to what doesn't answer: drawn by
    /// `draw`, and the same one until such a request went.
    fn line(&self, draw: impl FnOnce() -> u64) -> u64 {
        *self.known.locked().line.get_or_insert_with(draw)
    }
}

tokio::task_local! {
    /// The job of a hub's whose requests the running code sends.
    static JOB: Arc<Job>;
}

/// One job of a hub's for a device: a poll, a start, an ask.
#[derive(Debug)]
pub(crate) struct Job {
    contact: Arc<Contact>,
    /// Its first request is for what is known not to answer.
    quiet: bool,
    went: Went,
}

impl Job {
    pub(crate) fn new(contact: Arc<Contact>, quiet: bool) -> Arc<Self> {
        Arc::new(Self {
            contact,
            quiet,
            went: Went::default(),
        })
    }

    /// Run `job`, this one.
    pub(crate) fn run<F: Future>(
        self: &Arc<Self>,
        job: F,
    ) -> impl Future<Output = F::Output> + use<F> {
        JOB.scope(Arc::clone(self), self.went.of(job))
    }

    /// When its first request went, as it may have waited for long before;
    /// `None` until then.
    pub(crate) fn went(&self) -> Option<Instant> {
        self.went.at()
    }

    /// The job the running code belongs to.
    fn current() -> Option<Arc<Self>> {
        JOB.try_with(Arc::clone).ok()
    }

    /// What is known of `device`: another than the job's is asked where one
    /// may have moved to, and nobody has heard it yet.
    fn contact(&self, device: &DeviceAddress) -> Arc<Contact> {
        match self.contact.device == *device {
            true => Arc::clone(&self.contact),
            false => Arc::new(Contact::new(device.clone(), self.contact.budget)),
        }
    }
}

/// When the first request of the hub's job that the running code belongs to
/// went; `None` until then.
pub(crate) fn went() -> Option<Instant> {
    Job::current()?.went()
}

/// Whether the running code belongs to a hub's job, whose requests go by
/// [`in_turns`].
pub(crate) fn of_a_hub() -> bool {
    JOB.try_with(|_| ()).is_ok()
}

/// The client's table names `router` for `device`, for a request there: a
/// hub's job keeps it.
pub(crate) fn takes_router(device: &DeviceAddress, router: &MacAddr) {
    let _ = JOB.try_with(|job| {
        if job.contact.device == *device {
            job.contact.learn(router);
        }
    });
}

/// The router a hub's job kept for `device`, which the client's table has no
/// row for.
pub(crate) fn kept_router(device: &DeviceAddress) -> Option<MacAddr> {
    let kept = JOB.try_with(|job| {
        let of_it = job.contact.device == *device;
        of_it.then(|| job.contact.router()).flatten()
    });
    kept.ok().flatten()
}

/// Send `request`, a read or a subscription, to `device` in a turn of its
/// own there: a hub's to a device behind a router again after each turn it
/// goes unanswered in, as the module's docs say, and any other once.
///
/// # Errors
///
/// The request's own, the last one's if it went several times.
pub(crate) async fn in_turns<R, F>(
    limits: &RequestLimits,
    device: &DeviceAddress,
    mut request: impl FnMut() -> F,
) -> Result<R, Error>
where
    F: Future<Output = Result<R, Error>>,
{
    let sending = tries::sending();
    let job = Job::current().filter(|_| !device.is_local());
    let Some(job) = job else {
        let _turn = limits.turn(device).await?;
        return match sending {
            Some((tries, attempts)) => tries.count(attempts, request()).await,
            None => request().await,
        };
    };
    let contact = job.contact(device);
    let (tries, attempts) = sending.unwrap_or_else(|| (contact.tries.clone(), Attempts::Budget));
    let unheard = contact.standing() == Standing::Unheard;
    let budget = contact.budget.get();
    // Of a request that goes in turns, how often it is sent in each.
    let turns = match attempts {
        Attempts::Budget => Some(NonZeroU8::MIN),
        Attempts::Turns(least) => Some(least),
        _ => None,
    };
    let mut sent = 0;
    loop {
        // Not of `tries`, which may be a poll's own.
        let needed = contact.tries.needed();
        let (attempts, last) = match turns {
            Some(_) if unheard && sent == 0 => (Attempts::Most(NonZeroU8::MIN), budget == 1),
            Some(_) if unheard => (Attempts::InOne, true),
            Some(least) => {
                let left = NonZeroU8::new(budget - sent).unwrap_or(NonZeroU8::MIN);
                let most = needed.max(least).min(left);
                (Attempts::Most(most), most == left)
            }
            // A number of them, or all: that many in this turn.
            None => (attempts, true),
        };
        let quiet = job.quiet && job.went().is_none();
        let to = match contact.standing() {
            _ if quiet => Whom::Silent,
            Standing::Answering => Whom::Answering,
            Standing::Unheard | Standing::InDoubt => Whom::InDoubt,
        };
        let asks = HubAsk {
            to,
            long: attempts.most(contact.budget) > needed.max(turns.unwrap_or(needed)),
            number: quiet.then(|| contact.line(|| limits.number())),
        };
        let turn = limits.hub_turn(device, asks).await?;
        if quiet {
            contact.known.locked().line = None;
        }
        let came = tries.count(attempts, request()).await;
        match &came {
            Err(error) if unreachable(error) => {
                turn.unanswered();
                if !quiet && (last || !unheard) {
                    contact.doubt();
                }
                if !last && timed_out(error) {
                    sent += attempts.most(contact.budget).get();
                    continue;
                }
            }
            Err(error) if failed_locally(error) => {}
            _ => contact.known.locked().standing = Standing::Answering,
        }
        return came;
    }
}
