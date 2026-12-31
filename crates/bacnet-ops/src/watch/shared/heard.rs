//! What was heard of a device, told to the schedulers it concerns: where it
//! moved, that it announced itself or restarted, and that such may have been
//! missed.

use std::sync::Arc;

use bacnet_types::sync::MutexExt;

use super::{DeviceSlot, Registry};
use crate::device::DeviceAddress;

impl Registry {
    /// A handle following `instance` moved it from `from` to `to`: tell
    /// the scheduler of the device at `from`, if it has one.
    pub(in crate::watch) fn moved(&self, instance: u32, from: &DeviceAddress, to: DeviceAddress) {
        let device = self.table().devices.get(from).cloned();
        if let Some(device) = device {
            *device.moved.locked() = Some((instance, to));
            device.wake.notify_one();
        }
    }

    /// A device at `at` announced itself as `instance`, by an I-Am the
    /// table took at `when`: tell that address's scheduler, if it has one,
    /// and those that gave points up for `instance` at another address.
    pub(in crate::watch) fn announced(
        &self,
        at: &DeviceAddress,
        instance: u32,
        when: Option<std::time::Instant>,
    ) {
        let (here, others) = {
            let table = self.table();
            let others: Vec<Arc<DeviceSlot>> = table
                .replaced
                .get(&instance)
                .into_iter()
                .flatten()
                .filter(|address| *address != at)
                .filter_map(|address| table.devices.get(address).cloned())
                .collect();
            let here = table.devices.get(at).into_iter().chain(table.exact_at(at));
            (here.cloned().collect::<Vec<_>>(), others)
        };
        for device in here {
            if device.hear(instance, when) {
                device.wake.notify_one();
            }
        }
        for other in others {
            other.elsewhere(instance);
            other.wake.notify_one();
        }
    }

    /// The device at `at`, `instance`, said it restarted.
    pub(in crate::watch) fn restarted(&self, at: &DeviceAddress, instance: u32) {
        let table = self.table();
        for device in table.devices.get(at).into_iter().chain(table.exact_at(at)) {
            if device.restarted(instance) {
                device.wake.notify_one();
            }
        }
    }

    /// Points at `at` are given up for another device there: `instance`
    /// announcing itself elsewhere is told to `at`'s scheduler.
    pub(in crate::watch) fn index_replaced(&self, instance: u32, at: &DeviceAddress) {
        let mut table = self.table();
        table
            .replaced
            .entry(instance)
            .or_default()
            .insert(at.clone());
    }

    /// `at` has no point given up for `instance` any more (`None`: for any).
    pub(in crate::watch) fn unindex_replaced(&self, instance: Option<u32>, at: &DeviceAddress) {
        let mut table = self.table();
        table.replaced.retain(|known, addresses| {
            if instance.is_none_or(|instance| instance == *known) {
                addresses.remove(at);
            }
            !addresses.is_empty()
        });
    }

    /// Announcements may have been missed (the receiver fell behind): every
    /// scheduler reads the discovery table at its address again.
    pub(in crate::watch) fn missed(&self) {
        let devices: Vec<Arc<DeviceSlot>> = self.table().slots().cloned().collect();
        for device in devices {
            device.miss();
            device.wake.notify_one();
        }
    }
}
