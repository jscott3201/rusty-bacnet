//! The adapter hook, [`ObjectDatabase::with_object_adapter`], and what it
//! does with an object the claimed Protocol_Revision refuses (#2846).

use crate::prelude::*;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;

use super::{ObjectDatabase, revision};
use crate::traits::BACnetObject;

/// Why [`ObjectDatabase::with_object_adapter`] refused, and the object a
/// refusal took out of the database (#2846).
///
/// It does not convert into [`Error`] by itself: a caller that only wants
/// the error says so (`.map_err(|refused| refused.error)`), which drops the
/// object where the reader can see it.
#[must_use = "a refusal may hold the object taken out of the database"]
pub struct AdapterRefused {
    /// The refusal.
    pub error: Error,
    /// What the callback left in the slot, when that is what was refused:
    /// the database no longer holds it. `None` when the hook refused
    /// before it ran the callback, which leaves the database as it was.
    pub object: Option<Box<dyn BACnetObject>>,
}

impl core::fmt::Debug for AdapterRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AdapterRefused")
            .field("error", &self.error)
            .field(
                "object",
                &self
                    .object
                    .as_ref()
                    .map(|object| object.object_identifier()),
            )
            .finish()
    }
}

impl core::fmt::Display for AdapterRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.error.fmt(f)
    }
}

impl core::error::Error for AdapterRefused {}

impl From<Error> for AdapterRefused {
    fn from(error: Error) -> Self {
        Self {
            error,
            object: None,
        }
    }
}

impl ObjectDatabase {
    /// Install an identity-preserving adapter through scoped structural access.
    ///
    /// The callback must preserve the object's identifier, name and type. It is
    /// responsible for allocating/validating before changing the slot. This hook
    /// neither rebinds clocks nor updates indexes, and does not provide rollback.
    /// Poll ownership is retired before invocation, even if the callback returns
    /// an error or unwinds after modifying the slot. Slot borrows cannot escape.
    /// An installed Audit runtime can reject protected members before the callback.
    ///
    /// # The claimed Protocol_Revision
    ///
    /// The slot is open to any object, so what the callback leaves in it is
    /// held to the claim as an added object is (#2846): rows newer than the
    /// claim, or a [`DeviceObject`](crate::device::DeviceObject) of another
    /// claim, are refused with [`Error::Revision`] in place of the
    /// callback's result. Check first, inside the callback, and the swap
    /// never happens:
    /// [`check_revision`](crate::property_metadata::check_revision)`(claim,
    /// object_type, &wrapper.property_metadata())` with the database's
    /// [`protocol_revision`](Self::protocol_revision).
    ///
    /// The hook can't put back what the callback replaced (a wrapper has
    /// taken the original in), so an object refused here does not stay,
    /// and nothing newer than the claim is ever served. It is taken out
    /// quietly and comes back in [`AdapterRefused::object`]:
    ///
    /// - What a refusal does: the object leaves the name and type indexes
    ///   and the Device's Object_List, Database_Revision moves, and the
    ///   objects that refer to it are judged again, as they are for any
    ///   object that is absent (a Pulse Converter's Input_Reference).
    /// - What it does not do, where [`remove`](Self::remove) would: the
    ///   object is not retired, so a Load Control ends no request, tells
    ///   its application nothing and saves nothing as ended; a Schedule or
    ///   Staging object keeps the slots it holds, and no NULL is queued for
    ///   their targets; an Event Enrollment's evaluator state, its own and
    ///   that of the enrollments monitoring it, is left alone. The object
    ///   comes back exactly as the callback left it.
    ///
    /// So unwrapping the original and giving it to [`add`](Self::add)
    /// restores the device: a refusal is a programming error, and it
    /// commands no output. [`BACnetObject`] has no downcast, so a wrapper
    /// that is to give its original back needs a way of its own; checking
    /// first needs none.
    ///
    /// Some answers come from the built-in object only, never through an
    /// adapter: whether a COV Trend Log is collecting (Enable and its window),
    /// whether an Event Log takes received notifications, and a Pulse
    /// Converter's Input_Reference judging and counting. A wrapped Trend Log
    /// logging by COV keeps no Enable or window gate and no baseline restart,
    /// a wrapped Event Log takes no received notifications, and a wrapped
    /// Pulse Converter counts nothing and its Reliability no longer follows
    /// its Input_Reference. A wrapped Binary Output gives no
    /// [`physical_output`](Self::physical_output).
    ///
    /// ```compile_fail
    /// use bacnet_objects::{database::ObjectDatabase, traits::BACnetObject};
    /// use bacnet_types::primitives::ObjectIdentifier;
    /// fn escape<'a>(db: &'a mut ObjectDatabase, oid: &ObjectIdentifier)
    ///     -> Result<Option<&'a mut Box<dyn BACnetObject>>, bacnet_types::error::Error> {
    ///     db.with_object_adapter(oid, |slot| slot)
    /// }
    /// ```
    pub fn with_object_adapter<R, F>(
        &mut self,
        oid: &ObjectIdentifier,
        adapt: F,
    ) -> Result<Option<R>, AdapterRefused>
    where
        F: for<'slot> FnOnce(&'slot mut Box<dyn BACnetObject>) -> R,
    {
        self.check_removable(oid)?;
        self.trend_poll.retire(oid);
        let claimed = self.protocol_revision();
        let Some(slot) = self.objects.get_mut(oid) else {
            return Ok(None);
        };
        let adapted = adapt(slot);
        if let Err(error) = revision::check_adapted(claimed, slot.as_mut()) {
            let object = self.take_out_quietly(oid);
            return Err(AdapterRefused { error, object });
        }
        Ok(Some(adapted))
    }

    /// Take the object at `oid` out with only what its absence makes
    /// unavoidable: the indexes, the Object_List and Database_Revision,
    /// the Audit runtime's view of who is here, and the judging of Pulse
    /// Converter references to it, which nothing else would do. Unlike
    /// [`remove`](Self::remove) the object itself is not touched (not
    /// retired, its slots not given up, its evaluator state not reset) and
    /// no enrollment's state is marked for a reset, so adding the original
    /// back leaves no trace but Database_Revision.
    fn take_out_quietly(&mut self, oid: &ObjectIdentifier) -> Option<Box<dyn BACnetObject>> {
        let object = self.objects.remove(oid)?;
        // By identifier: the callback may have left another name.
        self.name_index.retain(|_, held| held != oid);
        if let Some(type_set) = self.type_index.get_mut(&oid.object_type()) {
            type_set.retain(|listed| listed != oid);
        }
        self.list_removed(oid);
        self.audit_membership_changed(*oid, false);
        self.membership_changed(*oid, false);
        Some(object)
    }
}

#[cfg(test)]
#[path = "adapter_tests.rs"]
mod tests;
