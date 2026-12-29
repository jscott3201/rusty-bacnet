//! Where a scheduler's requests go, and whose answers count there (#3234).
//!
//! A device has one scheduler for its address, for the points that name no
//! instance there, and one more for each instance that points name with the
//! address ([`Binding::Exactly`](super::Binding::Exactly)). What a request
//! has to prove is a matter of its [`Place`]: so no job can send one that
//! doesn't, and points without an instance have the requests they had.
//!
//! What such points say of a device they say of the instance: its silence,
//! what it was found to refuse, and the subscriptions it may hold. The
//! device's gate, the client's rate, the request sizes and the services it
//! takes stay with the address: the client keeps those.

use std::sync::Arc;

use bacnet_transport::port::TransportPort;
use bacnet_types::error::Error;

use super::shared::{DeviceSlot, Shared, Table};
use crate::client::Client;
use crate::client::batch::isolate::Way;
use crate::client::batch::proof::Proof;
use crate::client::tries::Tries;
use crate::device::DeviceAddress;

/// Where a scheduler's requests go.
#[derive(Debug, Clone)]
pub(super) struct Place {
    pub(super) address: DeviceAddress,
    /// What proves that the device there is the one its points name; `None`
    /// for points that name an address alone, or follow an instance.
    pub(super) proof: Option<Proof>,
}

impl Place {
    /// The way there, for requests that have to be sent as often as `tries`
    /// say: it gives nothing without the proof, if there is one.
    ///
    /// # Errors
    ///
    /// No way there is known; nothing is sent.
    pub(super) async fn way<'a, T: TransportPort + 'static>(
        &'a self,
        client: &'a Client<T>,
        tries: &'a Tries,
    ) -> Result<Way<'a, T>, Error> {
        let way = Way::to(client.low_level(), client.limits(), &self.address, tries).await?;
        Ok(match self.proof {
            Some(proof) => way.proving(proof),
            None => way,
        })
    }
}

impl Table {
    /// The scheduler of the points that name `exact` with the address `at`,
    /// or of those there that name none.
    pub(super) fn slot(&self, at: &DeviceAddress, exact: Option<u32>) -> Option<&Arc<DeviceSlot>> {
        match exact {
            None => self.devices.get(at),
            Some(instance) => self.exact.get(&(at.clone(), instance)),
        }
    }

    /// The scheduler that has the point of `shared`.
    pub(super) fn slot_of(&self, shared: &Shared) -> Option<Arc<DeviceSlot>> {
        let exact = shared.point.device.exact();
        self.slot(&shared.at(), exact).cloned()
    }

    /// The schedulers of points that name an instance with the address `at`.
    pub(super) fn exact_at(&self, at: &DeviceAddress) -> impl Iterator<Item = &Arc<DeviceSlot>> {
        // Nearly every hub has none.
        let any = !self.exact.is_empty();
        let there = any.then(|| (at.clone(), 0)..=(at.clone(), u32::MAX));
        let slots = there.map(|there| self.exact.range(there));
        slots.into_iter().flatten().map(|(_, slot)| slot)
    }

    /// Every scheduler.
    pub(super) fn slots(&self) -> impl Iterator<Item = &Arc<DeviceSlot>> {
        self.devices.values().chain(self.exact.values())
    }

    /// The scheduler of `slot`, at `at`, ends.
    pub(super) fn ends(&mut self, at: &DeviceAddress, slot: &Arc<DeviceSlot>) {
        let known = self.slot(at, slot.exact);
        if !known.is_some_and(|known| Arc::ptr_eq(known, slot)) {
            return;
        }
        match slot.exact {
            None => drop(self.devices.remove(at)),
            Some(instance) => drop(self.exact.remove(&(at.clone(), instance))),
        }
    }
}
