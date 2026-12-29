//! The ways to the watched devices behind routers, as announcements name
//! them (#3188). What a scheduler keeps of its device's way is in its
//! [`Contact`], which learns it from the answers to its own requests too.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use bacnet_types::MacAddr;

use super::shared::{DeviceSlot, Registry, Table};
use crate::client::contact::Contact;
use crate::device::DeviceAddress;

impl Table {
    /// The scheduler's slot of the device at `at`, for the points that name
    /// `exact` there or for those that name no instance, and whether it is a
    /// new one, for which a scheduler is to be started, with its contact by
    /// `contact`.
    pub(super) fn device(
        &mut self,
        (at, exact): (&DeviceAddress, Option<u32>),
        contact: impl FnOnce() -> Contact,
    ) -> (Arc<DeviceSlot>, bool) {
        if let Some(known) = self.slot(at, exact) {
            return (Arc::clone(known), false);
        }
        if !at.is_local() {
            self.routers.entry(at.network()).or_default();
        }
        let contact = contact().straying(&self.strayed);
        let slot = Arc::new(DeviceSlot::new(contact, exact));
        let known = Arc::clone(&slot);
        match exact {
            None => drop(self.devices.insert(at.clone(), known)),
            Some(instance) => drop(self.exact.insert((at.clone(), instance), known)),
        }
        (slot, true)
    }

    /// The next announcement on each network names a way that may be new.
    fn no_last_router(&mut self) {
        self.routers.values_mut().for_each(|last| *last = None);
    }
}

impl Registry {
    /// A device at `at` announced itself through `router`: the way there,
    /// and another way to every device there that there is a way to. That is
    /// no news if the last one on its network came through the same router,
    /// unless a device answered by another since. It costs nothing for a
    /// network no watched device is on.
    pub(super) fn announced_through(&self, at: &DeviceAddress, router: &MacAddr) {
        let mut table = self.table();
        if table.strayed.swap(false, Ordering::Relaxed) {
            table.no_last_router();
        }
        let Some(last) = table.routers.get_mut(&at.network()) else {
            return;
        };
        let known = last.replace(router.clone()).as_ref() == Some(router);
        for device in table.devices.get(at).into_iter().chain(table.exact_at(at)) {
            device.contact.learn(router);
        }
        if known {
            return;
        }
        let exact = table.exact.iter().map(|((to, _), device)| (to, device));
        let there = table.devices.iter().chain(exact);
        let there = there.filter(|(to, _)| to.network() == at.network());
        for (_, device) in there.filter(|(_, device)| device.contact.router().is_some()) {
            device.contact.learn(router);
        }
    }

    /// Announcements were missed, so the next one on each network may name
    /// another router than the last.
    pub(super) fn missed_routers(&self) {
        self.table().no_last_router();
    }
}

#[cfg(test)]
mod tests;
