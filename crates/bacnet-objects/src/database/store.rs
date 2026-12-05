//! The database's objects, and the index of where each stands with the
//! event summary services (#2920).
//!
//! GetEventInformation, GetAlarmSummary and GetEnrollmentSummary used to
//! read every object of the database on every request. They now read only
//! the objects [`ObjectStore::event_walk`] gives them: those whose
//! [`EventStanding`] is [`Active`](EventStanding::Active) or
//! [`Unknown`](EventStanding::Unknown), and, for a GetEnrollmentSummary
//! whose filters admit them, the [`Quiet`](EventStanding::Quiet) ones.
//!
//! # Keeping the index right
//!
//! An object's event state changes in many places (a detector's commit, an
//! acknowledgment, a reset when detection is turned off, a custom object's
//! own code), and none of them can reach the database. Every one of them
//! runs behind a mutable borrow the database handed out, though, so the
//! index is kept here, at that one place, and a new place that changes
//! event state can't forget it:
//!
//! - the map is private to this module, and each accessor that hands out a
//!   mutable borrow ([`get_mut`](ObjectStore::get_mut),
//!   [`for_each_mut`](ObjectStore::for_each_mut)) does the bookkeeping;
//! - a borrow from `get_mut` can't be followed to its end, so the object is
//!   left *pending* instead: every walk includes it, whatever it was last
//!   asked. The next accessor that takes the store mutably for another
//!   object, when the borrow has necessarily ended, *settles* it: asks its
//!   standing and moves it between the lists if that changed;
//! - at most one object is pending, so what a request reads doesn't depend
//!   on how many writes came before it.
//!
//! So an object is left out of a walk only on its own word, given after its
//! last mutable borrow ended. A walk may include an object that turns out
//! to be in no answer; the services check each object's real state, so that
//! costs time and nothing else.
//!
//! The lists are sorted vectors, each object put in at its place by binary
//! search, not B-tree sets: the same choice, for flash, as the Notification
//! Class map of `bacnet-device-core`'s GetEventInformation.

use crate::collections::HashMap;
use crate::prelude::*;
use bacnet_types::primitives::ObjectIdentifier;

use crate::traits::{BACnetObject, EventStanding};

/// One object and the standing it gave when it was last settled.
struct Slot {
    object: Box<dyn BACnetObject>,
    standing: EventStanding,
}

/// The objects by identifier, with the event index. See the module.
#[derive(Default)]
pub(super) struct ObjectStore {
    slots: HashMap<ObjectIdentifier, Slot>,
    /// The objects last settled as Active or Unknown, in identifier order.
    walked: Vec<ObjectIdentifier>,
    /// The objects last settled as Quiet, in identifier order.
    quiet: Vec<ObjectIdentifier>,
    /// The object a mutable borrow was last handed out for, not settled
    /// yet. It need not be in the store.
    pending: Option<ObjectIdentifier>,
}

/// Which list holds an object of `standing`, if one does.
fn list_of(standing: EventStanding) -> Option<bool> {
    match standing {
        EventStanding::Unknown | EventStanding::Active => Some(true),
        EventStanding::Quiet => Some(false),
        EventStanding::Silent => None,
    }
}

impl ObjectStore {
    pub(super) fn get(&self, oid: &ObjectIdentifier) -> Option<&(dyn BACnetObject + 'static)> {
        self.slots.get(oid).map(|slot| slot.object.as_ref())
    }

    pub(super) fn contains_key(&self, oid: &ObjectIdentifier) -> bool {
        self.slots.contains_key(oid)
    }

    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &ObjectIdentifier> {
        self.slots.keys()
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &(dyn BACnetObject + 'static)> {
        self.slots.values().map(|slot| slot.object.as_ref())
    }

    pub(super) fn iter(
        &self,
    ) -> impl Iterator<Item = (ObjectIdentifier, &(dyn BACnetObject + 'static))> {
        self.slots
            .iter()
            .map(|(&oid, slot)| (oid, slot.object.as_ref()))
    }

    /// Borrow the object at `oid` mutably, leaving it pending.
    ///
    /// A borrow of the object that is already pending is the plain lookup
    /// and one compare, small enough to inline where the lookup did: a
    /// write borrows its object four times, and the count run on #2920
    /// showed each borrow costing about 20 instructions more once this
    /// function stopped inlining. Everything else is out of line in
    /// [`borrow_another`](Self::borrow_another). `#[inline]` alone wasn't
    /// enough: the optimizer kept one shared copy that the write path called.
    #[inline(always)]
    pub(super) fn get_mut(&mut self, oid: &ObjectIdentifier) -> Option<&mut Box<dyn BACnetObject>> {
        if self.pending == Some(*oid) {
            return self.slots.get_mut(oid).map(|slot| &mut slot.object);
        }
        self.borrow_another(*oid)
    }

    /// Settle the pending object, leave `oid` pending in its place and
    /// borrow it. Out of line, and not marked cold: a cold mark on a
    /// function called inside a send future changed that future's layout
    /// (#2820).
    #[inline(never)]
    fn borrow_another(&mut self, oid: ObjectIdentifier) -> Option<&mut Box<dyn BACnetObject>> {
        self.settle();
        self.pending = Some(oid);
        self.slots.get_mut(&oid).map(|slot| &mut slot.object)
    }

    /// Ask the pending object its standing, now that its borrow has ended,
    /// and move it between the lists if that changed.
    fn settle(&mut self) {
        let Some(oid) = self.pending.take() else {
            return;
        };
        if let Some(slot) = self.slots.get_mut(&oid) {
            restand(&mut self.walked, &mut self.quiet, oid, slot);
        }
    }

    /// Put `object` in at `oid`, returning the object it replaces.
    pub(super) fn insert(
        &mut self,
        oid: ObjectIdentifier,
        object: Box<dyn BACnetObject>,
    ) -> Option<Box<dyn BACnetObject>> {
        if self.pending == Some(oid) {
            self.pending = None;
        }
        let standing = standing_of(object.as_ref());
        let replaced = self.slots.insert(oid, Slot { object, standing });
        let before = replaced.as_ref().map(|slot| slot.standing);
        relist(
            &mut self.walked,
            &mut self.quiet,
            oid,
            before,
            Some(standing),
        );
        replaced.map(|slot| slot.object)
    }

    /// Take the object at `oid` out.
    pub(super) fn remove(&mut self, oid: &ObjectIdentifier) -> Option<Box<dyn BACnetObject>> {
        if self.pending == Some(*oid) {
            self.pending = None;
        }
        let slot = self.slots.remove(oid)?;
        relist(
            &mut self.walked,
            &mut self.quiet,
            *oid,
            Some(slot.standing),
            None,
        );
        Some(slot.object)
    }

    /// Visit every object mutably, in no particular order, settling each as
    /// its visit ends.
    pub(super) fn for_each_mut(
        &mut self,
        mut visit: impl FnMut(ObjectIdentifier, &mut Box<dyn BACnetObject>),
    ) {
        self.settle();
        for (&oid, slot) in &mut self.slots {
            // Pending while it is visited: if the visit panics and the
            // panic is caught, the object is still walked, and settled by
            // the next borrow.
            self.pending = Some(oid);
            visit(oid, &mut slot.object);
            restand(&mut self.walked, &mut self.quiet, oid, slot);
            self.pending = None;
        }
    }

    /// The objects of [`event_walk`](Self::event_walk) themselves, in
    /// identifier order.
    ///
    /// A walk that takes the quiet objects, or more than half the store,
    /// passes over the store once and sorts what it keeps: cheaper than a
    /// lookup for each identifier. A short walk looks each one up.
    pub(super) fn event_objects(
        &self,
        with_quiet: bool,
    ) -> Vec<(ObjectIdentifier, &(dyn BACnetObject + 'static))> {
        if !with_quiet && self.walked.len() <= self.slots.len() / 2 {
            return self
                .event_walk(false)
                .filter_map(|oid| Some((oid, self.get(&oid)?)))
                .collect();
        }
        let mut objects: Vec<_> = self
            .slots
            .iter()
            .filter(|&(oid, slot)| {
                self.pending == Some(*oid)
                    || match list_of(slot.standing) {
                        Some(in_walked) => in_walked || with_quiet,
                        None => false,
                    }
            })
            .map(|(&oid, slot)| (oid, slot.object.as_ref()))
            .collect();
        objects.sort_unstable_by_key(|&(oid, _)| oid);
        objects
    }

    /// The objects an event summary request reads, in identifier order: the
    /// Active and Unknown ones and the pending one, and the Quiet ones too
    /// when `with_quiet`.
    pub(super) fn event_walk(&self, with_quiet: bool) -> EventWalk<'_> {
        let quiet: &[ObjectIdentifier] = if with_quiet { &self.quiet } else { &[] };
        // The pending object joins unless the lists walked already hold it.
        let pending = self.pending.filter(|oid| {
            self.slots
                .get(oid)
                .is_some_and(|slot| match list_of(slot.standing) {
                    Some(true) => false,
                    Some(false) => !with_quiet,
                    None => true,
                })
        });
        EventWalk {
            walked: &self.walked,
            quiet,
            pending,
        }
    }
}

/// The standing `object` gives now.
fn standing_of(object: &dyn BACnetObject) -> EventStanding {
    let standing = object.event_standing();
    #[cfg(debug_assertions)]
    check::standing_holds(object, standing);
    standing
}

/// Ask `slot`'s object its standing and move `oid` between the lists if it
/// differs from the one recorded.
fn restand(
    walked: &mut Vec<ObjectIdentifier>,
    quiet: &mut Vec<ObjectIdentifier>,
    oid: ObjectIdentifier,
    slot: &mut Slot,
) {
    let standing = standing_of(slot.object.as_ref());
    if standing != slot.standing {
        relist(walked, quiet, oid, Some(slot.standing), Some(standing));
        slot.standing = standing;
    }
}

/// Move `oid` from the list of `before` to the list of `after`.
fn relist(
    walked: &mut Vec<ObjectIdentifier>,
    quiet: &mut Vec<ObjectIdentifier>,
    oid: ObjectIdentifier,
    before: Option<EventStanding>,
    after: Option<EventStanding>,
) {
    let (before, after) = (before.and_then(list_of), after.and_then(list_of));
    if before == after {
        return;
    }
    if let Some(in_walked) = before {
        let list = if in_walked { &mut *walked } else { &mut *quiet };
        let found = list.binary_search(&oid);
        debug_assert!(found.is_ok(), "{oid:?} isn't in the list it stood in");
        if let Ok(at) = found {
            // Swapped to the end, then popped: see the insert below.
            for index in at + 1..list.len() {
                list.swap(index - 1, index);
            }
            list.pop();
        }
    }
    if let Some(in_walked) = after {
        let list = if in_walked { walked } else { quiet };
        let place = list.binary_search(&oid);
        debug_assert!(place.is_err(), "{oid:?} is already in the list it moves to");
        if let Err(at) = place {
            // Pushed, then swapped down to its place, where `Vec::insert`
            // would move the tail in one call. On Cortex-M that call links
            // a third memmove entry point (`__aeabi_memmove4`) into the
            // `objects` and `points` firmware images, over their
            // `memmove_functions` budgets (2 and 3). The count is what
            // this shape keeps, not octets: measured with `Vec::insert`
            // and `Vec::remove` instead, `.text` is 16 octets smaller on
            // thumbv7m and thumbv7em (objects 126,688 against 126,704,
            // points 160,384 against 160,400 on thumbv7m) and 24 larger
            // on riscv32imac. Objects added in identifier order need no
            // swap.
            list.push(oid);
            for index in (at + 1..list.len()).rev() {
                list.swap(index - 1, index);
            }
        }
    }
}

/// The objects one event summary request reads, in identifier order. From
/// [`ObjectDatabase::event_walk`](super::ObjectDatabase::event_walk).
#[derive(Debug, Clone)]
pub struct EventWalk<'db> {
    walked: &'db [ObjectIdentifier],
    quiet: &'db [ObjectIdentifier],
    pending: Option<ObjectIdentifier>,
}

impl Iterator for EventWalk<'_> {
    type Item = ObjectIdentifier;

    fn next(&mut self) -> Option<ObjectIdentifier> {
        let (walked, quiet) = (self.walked.first().copied(), self.quiet.first().copied());
        let least = [walked, quiet, self.pending].into_iter().flatten().min()?;
        if walked == Some(least) {
            self.walked = &self.walked[1..];
        } else if quiet == Some(least) {
            self.quiet = &self.quiet[1..];
        } else {
            self.pending = None;
        }
        Some(least)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl ExactSizeIterator for EventWalk<'_> {
    fn len(&self) -> usize {
        self.walked.len() + self.quiet.len() + usize::from(self.pending.is_some())
    }
}

/// A debug build's check that an object's standing agrees with what its
/// properties say, at every settle. It catches a built-in type whose
/// standing reads other fields than its Event_State and Acked_Transitions.
#[cfg(debug_assertions)]
mod check {
    use super::*;
    use bacnet_types::enums::PropertyIdentifier as P;
    use bacnet_types::primitives::PropertyValue;

    /// Whether the two properties, as read, show an active event state.
    fn reads_active(object: &dyn BACnetObject) -> bool {
        let state = object.read_property(P::EVENT_STATE, None);
        let acked = object.read_property(P::ACKED_TRANSITIONS, None);
        let off_normal = matches!(state, Ok(PropertyValue::Enumerated(raw)) if raw != 0);
        let unacked = matches!(
            acked,
            Ok(PropertyValue::BitString { ref data, .. }) if data.first().is_some_and(|bits| bits & 0xe0 != 0xe0)
        );
        off_normal || unacked
    }

    /// Whether `object` lends the capability GetEnrollmentSummary counts
    /// it in by. The property rows aren't read here: a Device's sample its
    /// clock, and a check mustn't be seen by the object it checks. The
    /// crate's tests hold every built-in type's rows to its answer.
    fn reports(object: &dyn BACnetObject) -> bool {
        object
            .event_reporting()
            .is_some_and(|reporting| reporting.enrollment_summary_capability().is_some())
    }

    pub(super) fn standing_holds(object: &dyn BACnetObject, standing: EventStanding) {
        match standing {
            EventStanding::Unknown | EventStanding::Active => {}
            EventStanding::Quiet => debug_assert!(
                !reads_active(object),
                "{:?} answers Quiet, but its properties read active",
                object.object_identifier()
            ),
            EventStanding::Silent => debug_assert!(
                !reports(object),
                "{:?} answers Silent, but it reports events",
                object.object_identifier()
            ),
        }
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
