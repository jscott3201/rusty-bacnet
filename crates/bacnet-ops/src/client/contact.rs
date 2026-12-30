//! What a watch hub knows of a device for the requests it sends there
//! ([`Contact`], #3188), and how each of them goes ([`in_turns`]).
//!
//! **The way.** A device behind a router is reached through the router that
//! its row in the client's discovery table names, and the client forgets
//! that row 10 minutes after the device's last word. That says nothing of
//! the device: a poll or a renewal may come less often. So the contact keeps
//! a router, and the hub's requests go through that one while the table has
//! no row: the one its last answered request went through, or the one of an
//! announcement since. That a row names one teaches nothing, as it may
//! outlive the router. Only until either came is the row's kept as it is
//! found. So a device there is no way to is one the client never knew a
//! router for.
//!
//! Another device's announcement may name a router that doesn't lead to this
//! one. So the one of the last answer is remembered beside it: a request
//! goes the new way first, and then the two ways in turn until one is
//! answered. An announcement of a wrong one costs the device one request,
//! with all of its attempts if it is a poll's: those go the way that was
//! known as the poll began.
//!
//! **A silent device's probes** ask in turn for its name and for a point, and
//! every fourth has all attempts. Were the ways strictly in turn, each of
//! those would go the same way for good. So a way has two probes in a row
//! after every eight ([`SAME_AGAIN`]). Any 16 of them ask for both, both
//! ways and at both lengths, unless a unit cut a longer one of them short:
//! what that one was for takes longer once. Only the probes count for that:
//! what else goes meanwhile, a cancel say, has turns of its own
//! ([`Kind::Beside`]).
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
//! **A longer ask**, one with more attempts than the device needs, would keep
//! a unit waiting for all of the client's timeouts. So whether it goes that
//! long is decided as its turn comes: while a unit waits it goes with as many
//! as the device needs, and the longer one is still to go. That is the next
//! turn of a request that goes in several, and otherwise the scheduler's to
//! do ([`Job::cut_short`]). So a device that answers at once is found however
//! many units follow each other, and one that needs more attempts than it
//! did only once they leave a pause.
//!
//! **Which goes first** the path says, by what the hub knows of each device
//! ([`Whom`]). One is in doubt until it answers a request, and from its first
//! one left unanswered until it answers again. What is known not to answer,
//! a silent device or a silent object of one that answers, says nothing new
//! by leaving one more unanswered: the job says so of its first request
//! ([`Kind::Quiet`]). A router's refusal of a request is no answer of the
//! device's, and isn't repeated: the router would refuse the next one too.
//!
//! On the local network, where no request waits for another device's, one
//! goes in one turn, and the client repeats it. But an address may have more
//! than one scheduler, for points that name an instance with it (#3234), and
//! theirs do wait for each other. So a silent instance there is probed with
//! all attempts once an hour, and not every fourth time as one that is alone
//! at its address (`watch/device/exact.rs`).

use std::future::Future;
use std::num::NonZeroU8;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bacnet_client::client::{BACnetClient, Station};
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
    /// Set as an answer comes by another router than the one kept: the last
    /// announcement of the other devices there may have named that one.
    strayed: Arc<AtomicBool>,
}

#[derive(Debug, Default)]
struct Known {
    standing: Standing,
    /// The router to its network that is kept.
    router: Option<MacAddr>,
    /// An answer or an announcement showed that one, and not only a row.
    shown: bool,
    /// The one its last answer came by.
    answered: Option<MacAddr>,
    /// How many requests went unanswered since the last announcement, each
    /// the way whose turn it was. While the device is silent that is its
    /// probes, and one of any kind if it was the first.
    missed: u32,
    /// How many of those [`Kind::Beside`] them did.
    beside: u32,
    /// The one its last request went through.
    used: Option<MacAddr>,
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

/// After so many probes in turn the next goes the same way as the last: two
/// of those with all attempts, one for each of what they ask for.
const SAME_AGAIN: u32 = 8;

impl Known {
    /// The router the next request of `kind` goes through if the client
    /// knows none.
    fn way(&self, kind: Kind) -> Option<&MacAddr> {
        let beside = if kind == Kind::Beside { self.beside } else { 0 };
        let turn = self.missed + self.missed / SAME_AGAIN + beside;
        let answered = self.answered.as_ref().filter(|_| turn % 2 == 1);
        answered.or(self.router.as_ref())
    }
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
            strayed: Arc::default(),
        }
    }

    /// The same, which sets `strayed` as an answer shows another way than the
    /// one kept.
    pub(crate) fn straying(self, strayed: &Arc<AtomicBool>) -> Self {
        Self {
            strayed: Arc::clone(strayed),
            ..self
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

    /// Its last request, which was of `kind`, went unanswered.
    pub(crate) fn missed(&self, kind: Kind) {
        let mut known = self.known.locked();
        if known.used.as_ref() != known.way(kind) {
            return;
        }
        // The first one had the announced way's turn, whatever it was.
        match kind == Kind::Beside && known.missed > 0 {
            true => known.beside += 1,
            false => known.missed += 1,
        }
    }

    /// Whether its last request went unanswered, for a test.
    #[cfg(test)]
    pub(crate) fn in_doubt(&self) -> bool {
        self.standing() == Standing::InDoubt
    }

    /// An announcement showed that `router` leads to its network.
    pub(crate) fn learn(&self, router: &MacAddr) {
        let mut known = self.known.locked();
        known.router = Some(router.clone());
        (known.shown, known.missed, known.beside) = (true, 0, 0);
    }

    /// Its next request goes through `router`, by the row there is.
    pub(crate) fn goes_by(&self, router: &MacAddr) {
        let mut known = self.known.locked();
        known.used = Some(router.clone());
        if !known.shown {
            known.router = Some(router.clone());
        }
    }

    /// The router its next request, one of `kind`, goes through, of those
    /// that are kept.
    pub(crate) fn kept(&self, kind: Kind) -> Option<MacAddr> {
        let mut known = self.known.locked();
        known.used = known.way(kind).cloned();
        known.used.clone()
    }

    /// Between how many ways its requests take turns.
    pub(crate) fn ways(&self) -> u32 {
        let known = self.known.locked();
        let other = |answered| known.router.as_ref() != Some(answered);
        1 + u32::from(known.answered.as_ref().is_some_and(other))
    }

    /// It answered its last request, so the way that one went leads there.
    pub(crate) fn answered(&self) {
        let mut known = self.known.locked();
        known.standing = Standing::Answering;
        let Some(used) = known.used.clone() else {
            return;
        };
        known.shown = true;
        known.answered = Some(used.clone());
        if known.router.as_ref() != Some(&used) {
            known.router = Some(used);
            self.strayed.store(true, Ordering::Relaxed);
        }
    }

    /// It answered a renewal that went by `path`, so that way led there last.
    /// The client sends those, and no job of the hub's: they have no part in
    /// the turns, and an announcement since may name a newer way.
    ///
    /// The hub hears of one a little late: at the scheduler's next tick, or as
    /// the subscription's cancel goes. If the device answered by another way
    /// in that time, another renewal say, the older of the two may count until
    /// its next answer. A cancel that goes there is lost, and the subscription
    /// ends with its lifetime.
    pub(crate) fn renewed(&self, path: &Station) {
        if let Station::Routed { router, .. } = path {
            self.known.locked().answered = Some(router.clone());
        }
    }

    /// The router of its last answer, a cancel's way.
    fn cancels(&self) -> Option<MacAddr> {
        self.known.locked().answered.clone()
    }

    /// The router that is kept.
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

/// What a job's requests are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Whatever may answer.
    Usual,
    /// The first is for what is known not to answer: a silent device's probe
    /// among others.
    Quiet,
    /// Something else that goes to a silent device between its probes.
    Beside,
}

/// One job of a hub's for a device: a poll, a start, an ask.
#[derive(Debug)]
pub(crate) struct Job {
    contact: Arc<Contact>,
    pub(crate) kind: Kind,
    went: Went,
    /// A longer ask of it went with fewer attempts, as a unit waited.
    cut_short: AtomicBool,
}

impl Job {
    pub(crate) fn new(contact: Arc<Contact>, kind: Kind) -> Arc<Self> {
        Arc::new(Self {
            contact,
            kind,
            went: Went::default(),
            cut_short: AtomicBool::new(false),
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

    /// Whether its request for what may not answer waits only for its turn
    /// any more, and not for others like it.
    pub(crate) fn is_due(&self) -> bool {
        self.went.is_due()
    }

    /// Whether an ask of it that was to have more attempts than the device
    /// needs went with only as many as that, as a unit waited.
    pub(crate) fn cut_short(&self) -> bool {
        self.cut_short.load(Ordering::Relaxed)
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
/// hub's job keeps it if that is answered.
pub(crate) fn takes_router(device: &DeviceAddress, router: &MacAddr) {
    let _ = JOB.try_with(|job| {
        if job.contact.device == *device {
            job.contact.goes_by(router);
        }
    });
}

/// A request to `device` goes by `path`, which was looked up before others
/// were: a hub's job keeps that router if it is answered.
pub(crate) fn goes_by(device: &DeviceAddress, path: &Station) {
    if let Station::Routed { router, .. } = path {
        takes_router(device, router);
    }
}

/// The way a hub's job cancels a subscription at `device`: the one of the
/// device's last answer. The subscription's own last request went by `last`,
/// and was a renewal the job hears of only now if it is `renewed`.
pub(crate) fn cancels_by(device: &DeviceAddress, last: Station, renewed: bool) -> Station {
    let Ok(contact) = JOB.try_with(|job| job.contact(device)) else {
        return last;
    };
    if renewed {
        contact.renewed(&last);
    }
    let Station::Routed {
        router,
        network,
        mac,
        one_station,
    } = last
    else {
        return last;
    };
    Station::Routed {
        router: contact.cancels().unwrap_or(router),
        network,
        mac,
        one_station,
    }
}

/// The router a hub's job kept for `device`, for a request there: the
/// client's table has no row for it.
pub(crate) fn kept_router(device: &DeviceAddress) -> Option<MacAddr> {
    let kept = JOB.try_with(|job| {
        let of_it = job.contact.device == *device;
        of_it.then(|| job.contact.kept(job.kind)).flatten()
    });
    kept.ok().flatten()
}

/// Whether `error` refused a request as too long for the link, for the path
/// or for the device: that didn't get there, and nothing answered.
pub(crate) fn too_long(error: &Error) -> bool {
    matches!(
        error,
        Error::SendTooLong { .. } | Error::RoutedPathTooLong { .. } | Error::Segmentation(_)
    )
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
        let turn = limits.turn(device).await?;
        return match sending {
            Some((tries, attempts)) => turn.send(pin!(tries.count(attempts, request()))).await,
            None => turn.send(pin!(request())).await,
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
        // What the device needs, and what goes unless a unit waits.
        let (short, whole) = match turns {
            Some(_) if unheard && sent > 0 => (NonZeroU8::MIN, Attempts::InOne),
            Some(least) => {
                let left = NonZeroU8::new(budget.saturating_sub(sent)).unwrap_or(NonZeroU8::MIN);
                let most = match unheard {
                    true => NonZeroU8::MIN,
                    false => needed.max(least).min(left),
                };
                (most, Attempts::Most(most))
            }
            // A number of them, or all: that many in this turn.
            None => (needed, attempts),
        };
        let quiet = job.kind == Kind::Quiet && job.went().is_none();
        let to = match contact.standing() {
            _ if quiet => Whom::Silent,
            Standing::Answering => Whom::Answering,
            Standing::Unheard | Standing::InDoubt => Whom::InDoubt,
        };
        let asks = HubAsk {
            to,
            number: quiet.then(|| contact.line(|| limits.number())),
        };
        let turn = limits.hub_turn(device, asks).await?;
        if quiet {
            contact.known.locked().line = None;
        }
        let attempts = match whole.most(contact.budget) > short && turn.unit_waits() {
            true => {
                // One that goes in several turns has the others later.
                job.cut_short.fetch_or(turns.is_none(), Ordering::Relaxed);
                Attempts::Most(short)
            }
            false => whole,
        };
        sent = attempts.most(contact.budget).saturating_add(sent).get();
        let last = turns.is_none() || sent >= budget;
        let came = turn.send(pin!(tries.count(attempts, request()))).await;
        match &came {
            Err(error) if unreachable(error) => {
                contact.missed(job.kind);
                if !quiet && (last || !unheard) {
                    contact.doubt();
                }
                if !last && timed_out(error) {
                    continue;
                }
            }
            Err(error) if failed_locally(error) || too_long(error) => {}
            _ => contact.answered(),
        }
        return came;
    }
}

#[cfg(test)]
#[path = "contact_tests.rs"]
mod tests;
