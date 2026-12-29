//! How a watch hub's requests take their turns (#3188): behind a router
//! after the application's own, and by what the hub knows of the device
//! ([`path`](super::path)).

use bacnet_types::sync::MutexExt;
use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use tokio::sync::watch;
use tokio::time::Instant;

use super::pace::never;
use super::path::{Note, Rank};
use super::queue::{Ask, PathTurn};
use super::{RequestLimits, TogetherError, Turn, account, paid};
use crate::device::DeviceAddress;

/// What a hub says of a request, for its turn on the path behind a router.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HubAsk {
    /// What the request is for.
    pub(crate) to: Whom,
    /// Its place in line, drawn before ([`RequestLimits::number`]): it goes
    /// by when that was.
    pub(crate) number: Option<u64>,
}

/// What a hub's request is for, by whether it may count on an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whom {
    /// A device that answered its last request.
    Answering,
    /// One that didn't, or hasn't answered any yet.
    InDoubt,
    /// What is known not to answer.
    Silent,
}

tokio::task_local! {
    static WENT: Went;
}

/// When the first request of a hub's job went. It may have waited for long
/// before: for the device's gate, or for the path to its network.
#[derive(Debug, Clone, Default)]
pub(crate) struct Went(Arc<State>);

#[derive(Debug, Default)]
struct State {
    at: OnceLock<Instant>,
    due: AtomicBool,
}

impl Went {
    pub(crate) fn at(&self) -> Option<Instant> {
        self.0.at.get().copied()
    }

    /// Whether the wait of its request for what may not answer is over: it
    /// waits only for its turn among all.
    pub(crate) fn is_due(&self) -> bool {
        self.0.due.load(Ordering::Relaxed)
    }

    /// Run `job`, whose first request this tells of.
    pub(crate) fn of<F: Future>(&self, job: F) -> impl Future<Output = F::Output> + use<F> {
        WENT.scope(self.clone(), job)
    }
}

/// A request of the running code goes now, wherever to.
pub(super) fn goes_now() {
    // The first one counts.
    let _ = WENT.try_with(|went| went.0.at.set(Instant::now()));
}

/// The wait of the running code's request for what may not answer is over.
pub(super) fn is_due() {
    let _ = WENT.try_with(|went| went.0.due.store(true, Ordering::Relaxed));
}

impl RequestLimits {
    /// [`turn`](Self::turn) for a watch hub's request, which `asks` for the
    /// turn on the path there so. A hub's requests go in no unit.
    ///
    /// # Errors
    ///
    /// None: only a unit's requests are refused.
    pub(crate) async fn hub_turn(
        &self,
        device: &DeviceAddress,
        asks: HubAsk,
    ) -> Result<Turn, TogetherError> {
        let kept = asks.number;
        let account = account::current();
        let account = account.as_deref();
        let network = device.network();
        let gate = self.device_gate(device);
        let rank = match asks.to {
            // Nothing waits for a silent device on the local network.
            Whom::Answering => Rank::Watch,
            _ if network == 0 => Rank::Watch,
            Whom::InDoubt => Rank::Doubt,
            Whom::Silent => Rank::Silent,
        };
        let asks = |number| Ask {
            network: Some(network),
            rank,
            number,
            agent: account::is_agent(account),
        };
        let number = || kept.unwrap_or_else(|| self.number());
        if rank == Rank::Watch {
            let wait = pin!(async { self.single(asks(number()), &gate, false, never).await });
            return paid(account, None, wait).await;
        }
        let wait = pin!(async { self.patient(asks(number()), &gate).await });
        paid(account, None, wait).await
    }

    /// A place in line on a path, for a request that may ask for its turn
    /// there more than once ([`HubAsk::number`]).
    pub(crate) fn number(&self) -> u64 {
        self.queue.number()
    }

    /// Whether a hub's request for what is known not to answer needn't wait
    /// on `network` for the last such one: its turn comes among those of the
    /// hubs.
    pub(crate) fn asks_silent(&self, network: u16) -> bool {
        self.queue.asks_silent(network)
    }

    /// A silent device on `network` answers again: said to all that asked
    /// to be told ([`back`](Self::back)). Nobody on the local network does.
    pub(crate) fn answers_again(&self, network: u16) {
        let back = self.back.locked().get(&network).cloned();
        if let Some(back) = back {
            back.send_replace(());
        }
    }

    /// Told of each silent device on `network` that answers again from now
    /// on; `None` for the local one.
    pub(crate) fn back(&self, network: u16) -> Option<watch::Receiver<()>> {
        (network != 0).then(|| self.back.locked().entry(network).or_default().subscribe())
    }
}

impl Turn {
    /// Whether the first request of a unit waits for the path that this one,
    /// a hub's, has: always `false` on the local network.
    pub(crate) fn unit_waits(&self) -> bool {
        self.path.as_ref().is_some_and(PathTurn::unit_waits)
    }

    /// The device left the hub's request, which went, unanswered: behind a
    /// router the next one to a device in doubt waits.
    pub(crate) fn unanswered(&self) {
        if let Some(path) = &self.path {
            path.note(Note::Unanswered(Instant::now()));
        }
    }
}
