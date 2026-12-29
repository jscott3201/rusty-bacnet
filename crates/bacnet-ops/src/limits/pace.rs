//! How a request comes to go: its device's gate, then its place in the
//! [`queue`](super::queue), which gives it the path behind a router and its
//! place at the rates in one step.
//!
//! **No request waits for a device's gate while it has a path's turn.** The
//! holder of a gate may wait for a turn, so the other way round two requests
//! could wait for each other. A request of a unit's to another device keeps
//! to that too: the unit holds its gate between its requests, and no turn.

use std::sync::Arc;

use tokio::time::Instant;

use super::gate::DeviceGate;
use super::path::Rank;
use super::queue::{Ask, Came, Goes, PathTurn};
use super::{RequestLimits, TogetherError, Turn};

/// Never over.
pub(super) fn never() -> Option<Instant> {
    None
}

impl RequestLimits {
    /// What a request that comes now asks for its place as: to `network`, if
    /// that is a single one, as `rank`, and of an agent's or not.
    pub(super) fn asks(&self, network: Option<u16>, rank: Rank, agent: bool) -> Ask {
        Ask {
            network,
            rank,
            number: self.queue.number(),
            agent,
        }
    }

    /// The next request of a turn that has its gate, or one that takes none,
    /// which `asks` for its place. Behind a router it has the turn on the
    /// path from there on. No place at or past `until` is waited for.
    pub(super) async fn placed(
        &self,
        asks: Ask,
        gate: Option<&Arc<DeviceGate>>,
        until: impl Fn() -> Option<Instant>,
    ) -> Result<Option<PathTurn>, TogetherError> {
        match self.queue.enters_as(asks, gate).comes(until).await? {
            Came::Goes(goes) => Ok(goes.path),
            // Only one with a gate of its own leaves the queue for that.
            Came::Back(_) => Err(TogetherError::GateHeld),
        }
    }

    /// The turn of a request of no unit's own that `goes`, at `gate`.
    fn turn_of(asks: Ask, gate: &Arc<DeviceGate>, goes: Goes) -> Turn {
        Turn {
            _holds: goes.holds,
            path: goes.path,
            unit: None,
            gate: Arc::clone(gate),
            network: asks.network.unwrap_or_default(),
        }
    }

    /// `gate` and a place for one request that is no unit's own and `asks`
    /// for it so. As a unit takes the gate it gives that up, and queues again
    /// behind the unit; it keeps its number.
    ///
    /// Inside a unit for another device (`inside`) it doesn't wait for a
    /// unit at the gate, nor for a place at or past `until`: it fails.
    pub(super) async fn single(
        &self,
        asks: Ask,
        gate: &Arc<DeviceGate>,
        inside: bool,
        until: impl Fn() -> Option<Instant>,
    ) -> Result<Turn, TogetherError> {
        let refused = TogetherError::GateHeld;
        let mut permit = match inside {
            true => Box::pin(gate.unclaimed(gate.pass())).await.ok_or(refused)?,
            false => gate.pass().await,
        };
        let mut gave_way = false;
        loop {
            let held = match self.queue.enters_single(asks, gate, permit, gave_way) {
                Ok(waiting) => match waiting.comes(&until).await? {
                    Came::Goes(goes) => return Ok(Self::turn_of(asks, gate, goes)),
                    Came::Back(_) => {
                        gave_way = true;
                        None
                    }
                },
                Err(held) => held,
            };
            let again = gate.pass_again(held, asks.number);
            permit = match inside {
                true => Box::pin(gate.unclaimed(again)).await.ok_or(refused)?,
                false => again.await,
            };
        }
    }

    /// [`single`](Self::single) behind a router, for a watch hub's request
    /// that may have to wait there for long ([`Rank::Doubt`] and
    /// [`Rank::Silent`]). It does so without the device's gate, which the
    /// application's own requests to the device would wait for: they may go
    /// long before.
    ///
    /// Once that wait is over and its turn has come it is due, and as any
    /// other: it has the gate, or waits for that, and with it for its place.
    /// Without the gate it would lose the path to others each time, as long
    /// as the application reads that device and another there. So an own
    /// request to the device that came after it waits for it as for any own
    /// one that came before, and then for its answer: one timeout, or as many
    /// as the device needs, and all of the client's for a longer ask that
    /// goes as no unit waits.
    ///
    /// One in doubt goes before its wait is over if nobody else uses the
    /// path. It takes the gate for that only as it goes.
    pub(super) async fn patient(
        &self,
        asks: Ask,
        gate: &Arc<DeviceGate>,
    ) -> Result<Turn, TogetherError> {
        let waiting = self.queue.enters_as(asks, Some(gate));
        match waiting.comes(never).await? {
            Came::Goes(goes) => Ok(Self::turn_of(asks, gate, goes)),
            // Until it goes the wait of the others is on for it.
            Came::Back(_due) => {
                let rank = asks.rank.due();
                self.single(Ask { rank, ..asks }, gate, false, never).await
            }
        }
    }
}
