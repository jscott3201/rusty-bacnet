//! How large a request each address's device takes: the client's one memory
//! of it, which its watch hubs and its paged reads
//! ([`Device::point_records`](crate::Device::point_records)) share.
//!
//! A device shows that a ReadPropertyMultiple is too large for it in one of
//! two ways, and each leaves a limit of its own, in properties:
//!
//! - It refuses the answer's size, with an Abort or a Reject. The limit is
//!   half that batch's properties, and stays: the device said so.
//! - It says nothing (#3188). Silence proves less, as one lost answer looks
//!   the same: only a batch that went unanswered though each of its rows
//!   answered alone counts as a miss ([`Client::batch_missed`]), and the
//!   first changes nothing. A second in a row, of that size or larger with
//!   none so large answered in between, makes the limit half the failed
//!   batch's properties. While a limit is being found, a size not answered
//!   since it was last lowered needs one miss, and one that was answered two.
//!   A limit found so stands until one larger request is answered, tried
//!   each [`REMEMBERED_FOR`] ([`Client::take_size_test`]) by the hub whose
//!   miss made it: only that knows which request went unanswered, and
//!   another may be answered though this one never is. A batch always left
//!   unanswered beside others of its size makes none: the hub that polls
//!   its rows splits them. A device that leaves a request for one property
//!   unanswered, which it answers by ReadProperty, has the limit 0 at once:
//!   no ReadPropertyMultiple at all ([`Client::service_missed`]).
//!
//! The memory of an address goes when another device announces itself there,
//! and what the device refused also when the discovery table loses its row,
//! as another may answer there next. What its silence taught doesn't go with
//! the row: it is tested within the hour anyway, and a device that never
//! announces itself loses its row while it is polled.

use std::sync::{Arc, Weak};
use std::time::Duration;

use bacnet_transport::port::TransportPort;
use tokio::time::Instant;

use super::{Client, batch, lock};
use crate::device::DeviceAddress;

/// How long a limit learnt from silence stands before one larger request
/// tests it.
pub(crate) const REMEMBERED_FOR: Duration = Duration::from_secs(3600);

/// What the client knows of the request sizes one address's device takes,
/// all counted in properties of one ReadPropertyMultiple.
#[derive(Debug, Default)]
pub(crate) struct Sizes {
    /// The device's instance, once one was named for it.
    instance: Option<u32>,
    /// Half the smallest batch whose answer's size it refused.
    refused: Option<usize>,
    /// What its silence taught.
    silent: Option<Learnt>,
    /// The batches that went unanswered though their rows answered alone, none
    /// as large as the last answered since, in the order they were lost: each
    /// smaller than the one before, as two in a row make a limit else.
    missed: Vec<Miss>,
    /// The largest batch answered since `silent` was last lowered, below the
    /// last of `missed`: what the device took before says nothing of what it
    /// takes now.
    answered: usize,
}

/// A batch that went unanswered though its rows answered alone.
#[derive(Debug)]
struct Miss {
    size: usize,
    /// When it was given up.
    at: Instant,
    /// What [`Sizes::answered`] was then.
    answered: usize,
}

/// A limit learnt from silence.
#[derive(Debug)]
struct Learnt {
    limit: usize,
    /// When a larger request tests it.
    until: Instant,
    /// Whose miss made it, for as long as that lives ([`Tester`]).
    of: Weak<()>,
}

/// What a hub's scheduler of one device is known by here.
pub(crate) type Tester = Arc<()>;

impl Learnt {
    /// When `tester` may test it: one whose miss it wasn't, only if the one
    /// whose it was is gone, or let an hour more go by.
    fn due(&self, tester: &Tester) -> Instant {
        let own = std::ptr::eq(self.of.as_ptr(), Arc::as_ptr(tester));
        match own || self.of.strong_count() == 0 {
            true => self.until,
            false => self.until + REMEMBERED_FOR,
        }
    }
}

impl Sizes {
    /// The device at the address answered a batch of `size`.
    fn answered(&mut self, size: usize) {
        self.answered = self.answered.max(size);
        if self.missed.last().is_some_and(|last| size >= last.size) {
            self.missed.clear();
        }
    }

    /// A batch of `size` was lost `at` then though each of its rows answered
    /// alone, at most `since` properties at once. The new limit, if that makes
    /// one. It is told `now`, and one lost later may have been told before:
    /// they count in the order they were lost.
    fn missed(
        &mut self,
        (size, since): (usize, usize),
        at: Instant,
        now: Instant,
    ) -> Option<usize> {
        let place = self.missed.partition_point(|miss| miss.at <= at);
        // Of one told late, the answers up to the next may be from before or
        // since: they count for both.
        let after = match self.missed.get_mut(place) {
            Some(next) => &mut next.answered,
            None => &mut self.answered,
        };
        let answered = std::mem::replace(after, (*after).min(size.saturating_sub(1)));
        self.missed.insert(place, Miss { size, at, answered });
        let finding = self.silent.is_some();
        let (mut made, mut from) = (None, 0);
        for (n, miss) in self.missed.iter().enumerate() {
            if made.is_some_and(|limit| miss.size > limit) {
                // No news under that limit.
                from = n + 1;
                continue;
            }
            // The second of two in a row, if it was as large as the first.
            let again = n > from && miss.size >= self.missed[n - 1].size;
            if again || (finding || made.is_some()) && miss.size > miss.answered {
                (made, from) = (Some(miss.size / 2), n + 1);
            }
        }
        let limit = made?;
        self.missed.drain(..from);
        if self.missed.is_empty() {
            self.answered = since;
        }
        self.silent = Some(Learnt {
            limit,
            until: now + REMEMBERED_FOR,
            of: Weak::new(),
        });
        Some(limit)
    }

    /// The table changed at the address: `named` is the instance announced
    /// there, `None` for a row lost. Whether anything is left to remember.
    fn changed(&mut self, named: Option<u32>) -> bool {
        match (named, self.instance) {
            (Some(named), Some(known)) => return named == known,
            (Some(_), None) => self.instance = named,
            (None, _) => self.refused = None,
        }
        self.refused.is_some() || self.silent.is_some() || !self.missed.is_empty()
    }
}

impl<T: TransportPort + 'static> Client<T> {
    /// The most properties one ReadPropertyMultiple of
    /// [`Device::point_records`](crate::Device::point_records) asks the
    /// device at `device` for, once a larger batch was too large for it:
    /// half that batch's properties, so it holds for any
    /// [`InventoryOptions`](crate::InventoryOptions), whose objects ask for
    /// more or fewer each. `None` while no batch was, and 32 properties
    /// apply.
    ///
    /// The smaller of two limits holds. A batch of several objects whose
    /// answer the device couldn't send (an abort or reject for the answer's
    /// size, or a request too long for the link or a router's path) leaves
    /// one that only shrinks: a device whose buffer was full once keeps the
    /// smaller batches, which cost more requests but are never refused for
    /// their size again. A device that left a watch's larger polls
    /// unanswered, though it answered each of their points alone, has one
    /// for an hour (#3188); it is 1 if the device left a request for one
    /// property unanswered that it answers by ReadProperty (#3254), though a
    /// watch then reads it by ReadProperty only. A timeout of point records
    /// themselves leaves both as they were.
    ///
    /// Both go when a device there announces another instance. The first
    /// goes too when the discovery table loses its row at that address, and
    /// every device's does when a burst of the table's changes overran the
    /// client's channel: the next point records start again from 32, and
    /// cost one refused request to learn it again. An
    /// [`inventory`](crate::Device::inventory) keeps its own count, which
    /// starts at 16 objects for each inventory and never reads or sets this.
    pub fn rpm_limit(&self, device: &DeviceAddress) -> Option<usize> {
        self.sweep();
        let now = Instant::now();
        let all = lock(&self.shared.sizes);
        let sizes = all.get(device)?;
        let learnt = sizes.silent.as_ref().filter(|learnt| learnt.until > now);
        let learnt = learnt.map(|learnt| learnt.limit.max(1));
        sizes.refused.into_iter().chain(learnt).min()
    }

    /// Remember that the device at `device`, instance `instance`, takes
    /// at most `properties` properties a ReadPropertyMultiple of point
    /// records, when that is fewer than before.
    pub(crate) fn settle_rpm_limit(
        &self,
        device: &DeviceAddress,
        instance: u32,
        properties: usize,
    ) {
        if properties >= batch::MAX_BATCH_PROPERTIES {
            return;
        }
        self.sweep();
        self.at_sizes(device, |sizes| {
            if sizes.instance.is_some_and(|known| known != instance) {
                *sizes = Sizes::default();
            }
            sizes.instance = Some(instance);
            sizes.refused = Some(sizes.refused.map_or(properties, |old| old.min(properties)));
        });
    }

    /// How large a hub's batches to the device at `device` are: within what
    /// it refused and what its silence taught.
    pub(crate) fn batch_room(&self, device: &DeviceAddress) -> batch::Room {
        self.sweep();
        let mut room = batch::Room::default();
        if let Some(sizes) = lock(&self.shared.sizes).get(device) {
            let learnt = sizes.silent.as_ref().map(|learnt| learnt.limit);
            for limit in [sizes.refused, learnt].into_iter().flatten() {
                room.batch = room.batch.min(limit);
            }
            room.row = learnt.unwrap_or(room.row);
        }
        room
    }

    /// How large a request that tests the limit its silence taught may be to
    /// the device at `device`: within what it refused.
    pub(crate) fn test_room(&self, device: &DeviceAddress) -> batch::Room {
        let mut room = batch::Room::default();
        let refused = lock(&self.shared.sizes).get(device).and_then(|s| s.refused);
        room.batch = room.batch.min(refused.unwrap_or(usize::MAX));
        room
    }

    /// The device at `device` answered a hub's batches, the largest of `size`
    /// properties, 0 when it answered none. Nothing is kept of a device that
    /// never left one unanswered.
    pub(crate) fn batch_answered(&self, device: &DeviceAddress, size: usize) {
        if let Some(sizes) = lock(&self.shared.sizes).get_mut(device) {
            sizes.answered(size);
        }
    }

    /// The device at `device` left a batch unanswered that may come to count
    /// ([`batch_missed`](Self::batch_missed)): what it answers from here is
    /// kept.
    pub(crate) fn batch_lost(&self, device: &DeviceAddress) {
        self.at_sizes(device, |_| ());
    }

    /// The device at `device` left the batch of `size` properties that
    /// `tester` sent, given up `at` then, unanswered though each of its rows
    /// answered alone, at most `since` properties at once. Whether that makes
    /// a new limit.
    pub(crate) fn batch_missed(
        &self,
        device: &DeviceAddress,
        (size, since): (usize, usize),
        at: Instant,
        tester: &Tester,
    ) -> bool {
        let limit = self.at_sizes(device, |sizes| {
            let limit = sizes.missed((size, since), at, Instant::now())?;
            if let Some(learnt) = &mut sizes.silent {
                learnt.of = Arc::downgrade(tester);
            }
            Some(limit)
        });
        if let Some(limit) = limit {
            tracing::info!(
                "device at {device}: requests for {size} properties go unanswered, though each \
                 is answered alone; asking for at most {limit} at once"
            );
        }
        limit.is_some()
    }

    /// The device at `device` left a ReadPropertyMultiple for one property
    /// unanswered that it answers by ReadProperty, as `tester` found: it is
    /// read by ReadProperty only, until a larger request tests that.
    pub(crate) fn service_missed(&self, device: &DeviceAddress, tester: &Tester) {
        self.at_sizes(device, |sizes| {
            sizes.missed.clear();
            sizes.answered = 0;
            sizes.silent = Some(Learnt {
                limit: 0,
                until: Instant::now() + REMEMBERED_FOR,
                of: Arc::downgrade(tester),
            });
        });
        tracing::info!(
            "device at {device}: ReadPropertyMultiple goes unanswered, even for one property that \
             ReadProperty reads; reading by ReadProperty"
        );
    }

    /// When `tester` tests the limit that `device`'s silence taught, if any
    /// did.
    pub(crate) fn size_test_due(&self, device: &DeviceAddress, tester: &Tester) -> Option<Instant> {
        let all = lock(&self.shared.sizes);
        let learnt = all.get(device)?.silent.as_ref()?;
        Some(learnt.due(tester))
    }

    /// Whether a request of `tester`'s for `size` properties to `device`
    /// tests the limit silence taught, that being due by `soon`. Taking the
    /// test puts the next one off by [`REMEMBERED_FOR`], so one hub makes it.
    pub(crate) fn take_size_test(
        &self,
        device: &DeviceAddress,
        (size, soon): (usize, Instant),
        tester: &Tester,
    ) -> bool {
        let mut all = lock(&self.shared.sizes);
        match all.get_mut(device).and_then(|sizes| sizes.silent.as_mut()) {
            Some(learnt) if learnt.due(tester) <= soon && size > learnt.limit => {
                learnt.until = Instant::now() + REMEMBERED_FOR;
                true
            }
            _ => false,
        }
    }

    /// The test of the limit silence taught didn't tell whether it stands
    /// still: it didn't go, say, or another request the device at `device`
    /// left unanswered made that limit too. The next is due `at` then.
    pub(crate) fn test_size_again(&self, device: &DeviceAddress, at: Instant) {
        let mut all = lock(&self.shared.sizes);
        if let Some(learnt) = all.get_mut(device).and_then(|sizes| sizes.silent.as_mut()) {
            learnt.until = at;
        }
    }

    /// The device at `device` answered the test of the limit silence
    /// taught, a request of `size` properties: that limit is over. One it
    /// `refused` for the answer's size leaves the limit that teaches.
    pub(crate) fn size_tested(&self, device: &DeviceAddress, size: usize, refused: bool) {
        self.at_sizes(device, |sizes| {
            sizes.silent = None;
            if refused {
                let half = (size / 2).max(1);
                sizes.refused = Some(sizes.refused.map_or(half, |old| old.min(half)));
            } else {
                sizes.answered(size);
            }
        });
        match refused {
            true => tracing::info!(
                "device at {device} refuses requests for {size} properties as too large, where it \
                 left them unanswered before"
            ),
            false => {
                tracing::info!("device at {device} answers requests for {size} properties again");
            }
        }
    }

    /// Change what is known of `device`'s sizes.
    fn at_sizes<R>(&self, device: &DeviceAddress, change: impl FnOnce(&mut Sizes) -> R) -> R {
        let mut all = lock(&self.shared.sizes);
        if !all.contains_key(device) {
            crate::device::keep_room(&mut all, |_| true);
        }
        change(all.entry(device.clone()).or_default())
    }

    /// Forget what the table's changes put in doubt: at each address
    /// `changed`, with the instance announced there or `None` for a row
    /// lost, and at every address when a burst of them was `missed`.
    pub(crate) fn forget_sizes(&self, changed: &[(DeviceAddress, Option<u32>)], missed: bool) {
        let mut all = lock(&self.shared.sizes);
        if missed {
            all.retain(|_, sizes| sizes.changed(None));
        }
        for (address, named) in changed {
            if all
                .get_mut(address)
                .is_some_and(|sizes| !sizes.changed(*named))
            {
                all.remove(address);
            }
        }
    }
}

#[cfg(test)]
#[path = "sizes_tests.rs"]
mod tests;
